//! Contratos: renovação negociada, agentes livres e tratamento dos contratos que vencem na virada de temporada.
use crate::date::Date;
use crate::error::{FmError, Result};
use crate::ids::*;
use crate::transfer::{self, TransferRequest};
use crate::valuation::*;
use rusqlite::{params, Connection, Transaction};

#[derive(Debug, Clone)]
pub struct ContractInfo {
    pub player_id: PlayerId,
    pub name: String,
    pub position: String,
    pub age: i32,
    pub ability: i64,
    pub potential: i64,
    /// Salário anual em centavos.
    pub salary_cents: i64,
    pub end_date: Date,
    pub value_cents: i64,
}

fn row_to_info(r: &rusqlite::Row, today: Date) -> rusqlite::Result<(PlayerId, String, String, String, i64, i64, i64, String)> {
    let _ = today;
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
}

fn build(rows: Vec<(PlayerId, String, String, String, i64, i64, i64, String)>, today: Date) -> Result<Vec<ContractInfo>> {
    rows.into_iter().map(|(player_id, name, position, birth, ability, potential, salary_cents, end)| {
        let age = Date::parse(&birth)?.age_on(today);
        Ok(ContractInfo { player_id, name, position, age, ability, potential, salary_cents, end_date: Date::parse(&end)?,
                          value_cents: market_value_cents(ability as f64, age) })
    }).collect()
}

/// Contratos ativos do clube.
pub fn squad_contracts(conn: &Connection, club: &ClubId) -> Result<Vec<ContractInfo>> {
    let today = crate::db::game_date(conn)?;
    let rows = conn
        .prepare("SELECT p.id,p.name,p.primary_position,p.birth_date,p.current_ability,p.potential,k.salary_cents,k.end_date
                  FROM players p JOIN contracts k ON k.player_id=p.id AND k.status='active' WHERE p.club_id=?1 ORDER BY p.current_ability DESC, p.id")?
        .query_map([club], |r| row_to_info(r, today))?.collect::<std::result::Result<Vec<_>, _>>()?;
    build(rows, today)
}

/// Contratos que vencem até o fim do ano da temporada atual.
pub fn expiring(conn: &Connection, club: &ClubId) -> Result<Vec<ContractInfo>> {
    let today = crate::db::game_date(conn)?;
    let limit = Date::new(today.y, 12, 31);
    Ok(squad_contracts(conn, club)?.into_iter().filter(|c| c.end_date <= limit).collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Negotiation {
    Accepted,
    /// O jogador (ou clube) pede este valor anual em centavos.
    Counter { salary_cents: i64 },
    Refused(String),
}

fn judge(offered: i64, demand: i64) -> Negotiation {
    if offered >= demand {
        Negotiation::Accepted
    } else if offered as f64 >= demand as f64 * 0.85 {
        Negotiation::Counter { salary_cents: demand }
    } else {
        Negotiation::Refused(format!("pede pelo menos R$ {:.0} mil por mês", demand as f64 / 12.0 / 100_000.0))
    }
}

fn check_years(years: i32) -> Result<()> {
    if (1..=5).contains(&years) { Ok(()) } else { Err(FmError::Rule("o contrato vai de 1 a 5 anos".into())) }
}

/// Quanto o jogador pede para renovar (anual, centavos).
pub fn renewal_demand(conn: &Connection, player: &PlayerId) -> Result<i64> {
    let today = crate::db::game_date(conn)?;
    let (ability, birth, salary): (i64, String, i64) = conn
        .query_row("SELECT p.current_ability,p.birth_date,k.salary_cents FROM players p JOIN contracts k ON k.player_id=p.id AND k.status='active' WHERE p.id=?1",
                   [player], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|_| FmError::Rule("jogador sem contrato ativo".into()))?;
    Ok(salary_demand_cents(ability as i32, Date::parse(&birth)?.age_on(today), Some(salary)))
}

/// Proposta de renovação (salário anual em centavos). Aceita => o contrato novo vale a partir de hoje.
pub fn negotiate_renewal(conn: &mut Connection, player: &PlayerId, offered: i64, years: i32, today: Date) -> Result<Negotiation> {
    check_years(years)?;
    if offered <= 0 {
        return Err(FmError::Rule("salário inválido".into()));
    }
    let demand = renewal_demand(conn, player)?;
    let r = judge(offered, demand);
    if r == Negotiation::Accepted {
        transfer::renew_contract(conn, player, offered, years, today)?;
    }
    Ok(r)
}

#[derive(Debug, Clone)]
pub struct FreeAgent {
    pub player_id: PlayerId,
    pub name: String,
    pub position: String,
    pub age: i32,
    pub ability: i64,
    pub demand_cents: i64,
}

/// Agentes livres, do mais forte para o mais fraco (opcionalmente só de uma posição).
pub fn free_agents(conn: &Connection, position: Option<&str>, limit: usize) -> Result<Vec<FreeAgent>> {
    let today = crate::db::game_date(conn)?;
    let rows: Vec<(PlayerId, String, String, String, i64)> = conn
        .prepare("SELECT id,name,primary_position,birth_date,current_ability FROM players WHERE club_id IS NULL AND (?1 IS NULL OR primary_position=?1)
                  ORDER BY current_ability DESC, id LIMIT ?2")?
        .query_map(params![position, limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<std::result::Result<_, _>>()?;
    rows.into_iter().map(|(player_id, name, position, birth, ability)| {
        let age = Date::parse(&birth)?.age_on(today);
        Ok(FreeAgent { player_id, name, position, age, ability, demand_cents: salary_demand_cents(ability as i32, age, None) })
    }).collect()
}

/// Contratar um agente livre (sem taxa). Salário anual em centavos.
pub fn sign_free_agent(conn: &mut Connection, club: &ClubId, player: &PlayerId, offered: i64, years: i32, today: Date) -> Result<Negotiation> {
    check_years(years)?;
    let (ability, birth, current): (i64, String, Option<ClubId>) = conn
        .query_row("SELECT current_ability,birth_date,club_id FROM players WHERE id=?1", [player], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|_| FmError::Rule("jogador inexistente".into()))?;
    if current.is_some() {
        return Err(FmError::Rule("o jogador não é agente livre".into()));
    }
    let demand = salary_demand_cents(ability as i32, Date::parse(&birth)?.age_on(today), None);
    let r = judge(offered, demand);
    if r == Negotiation::Accepted {
        transfer::execute_transfer(conn, &TransferRequest { player_id: player.clone(), to_club_id: club.clone(), fee_cents: 0, salary_cents: offered, contract_years: years }, today)?;
    }
    Ok(r)
}

#[derive(Debug, Clone, Default)]
pub struct ExpiryReport {
    pub user_released: Vec<String>,
    pub user_renewed_before: usize,
    pub ai_renewed: usize,
    pub ai_released: usize,
}

/// Tamanho mínimo de elenco que a IA mantém ao decidir renovações.
const AI_KEEP_SQUAD: usize = 24;

fn release_expired(tx: &Transaction, player: &PlayerId, club: &ClubId, date: Date) -> Result<()> {
    tx.execute("UPDATE contracts SET status='ended' WHERE player_id=?1 AND status='active'", [player])?;
    tx.execute("UPDATE players SET club_id=NULL WHERE id=?1", [player])?;
    tx.execute("DELETE FROM lineup_slots WHERE player_id=?1", [player])?;
    transfer::withdraw_offers(tx, player, date)?;
    tx.execute(
        "INSERT INTO transfers(id,player_id,from_club_id,to_club_id,fee_cents,salary_cents,transfer_date,kind) VALUES(?1,?2,?3,NULL,0,0,?4,'release')",
        params![TransferId::new_derived(&format!("expiry|{player}|{date}")), player, club, date.to_string()],
    )?;
    Ok(())
}

/// Contratos que vencem no fim do ano `year`. Usuário: vencidos saem (ele pode renovar antes).
/// IA: renova os melhores (nunca deixa o elenco abaixo de 22 nem sem 2 goleiros) e libera o excedente.
pub fn process_expiries(tx: &Transaction, year: i32) -> Result<ExpiryReport> {
    let end_of_year = Date::new(year, 12, 31);
    let new_start = Date::new(year + 1, 1, 1);
    let mut rep = ExpiryReport::default();
    let clubs: Vec<(ClubId, bool)> = tx.prepare("SELECT id,user_controlled FROM clubs ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? == 1)))?.collect::<std::result::Result<_, _>>()?;
    for (club, is_user) in clubs {
        let all = squad_contracts(tx, &club)?; // ordenado por habilidade
        let (exp, staying): (Vec<_>, Vec<_>) = all.iter().cloned().partition(|c| c.end_date <= end_of_year);
        if exp.is_empty() {
            continue;
        }
        if is_user {
            for c in &exp {
                release_expired(tx, &c.player_id, &club, end_of_year)?;
                rep.user_released.push(c.name.clone());
            }
            continue;
        }
        // IA: ordena os vencidos por valor e decide
        let mut ranked = exp.clone();
        ranked.sort_by(|a, b| b.value_cents.cmp(&a.value_cents).then(a.player_id.cmp(&b.player_id)));
        let mut keep: Vec<&ContractInfo> = vec![];
        for (i, c) in ranked.iter().enumerate() {
            let rank_in_squad = all.iter().position(|x| x.player_id == c.player_id).unwrap_or(99);
            let promising = c.age <= 23 && c.potential - c.ability >= 5;
            if c.age <= 36 && (rank_in_squad < 28 || promising) {
                keep.push(&ranked[i]);
            }
        }
        let gk = |v: &[&ContractInfo]| v.iter().filter(|c| c.position == "GK").count();
        let stay_gk = staying.iter().filter(|c| c.position == "GK").count();
        // completa até o mínimo de elenco e de goleiros
        for c in &ranked {
            let total = staying.len() + keep.len();
            let need_gk = c.position == "GK" && stay_gk + gk(&keep) < MIN_GOALKEEPERS;
            if (total < AI_KEEP_SQUAD || need_gk) && !keep.iter().any(|k| k.player_id == c.player_id) {
                keep.push(c);
            }
        }
        for c in &ranked {
            if keep.iter().any(|k| k.player_id == c.player_id) {
                let demand = salary_demand_cents(c.ability as i32, c.age, Some(c.salary_cents));
                tx.execute("UPDATE contracts SET status='ended' WHERE player_id=?1 AND status='active'", [&c.player_id])?;
                tx.execute(
                    "INSERT INTO contracts(id,player_id,club_id,parent_club_id,kind,status,salary_cents,start_date,end_date,data_quality)
                     VALUES(?1,?2,?3,NULL,'permanent','active',?4,?5,?6,'game')",
                    params![ContractId::new_derived(&format!("renewal|{}|{year}", c.player_id)), c.player_id, club, demand, new_start.to_string(),
                            Date::new(year + natural_contract_years(c.age), 12, 31).to_string()],
                )?;
                rep.ai_renewed += 1;
            } else {
                release_expired(tx, &c.player_id, &club, end_of_year)?;
                rep.ai_released += 1;
            }
        }
    }
    Ok(rep)
}
