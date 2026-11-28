//! Mercado: janelas de transferência, propostas do usuário, propostas recebidas e a rotina da IA
//! (agentes livres, trocas entre clubes da IA, vendas por aperto financeiro).
//!
//! A rotina da IA (`tick`) roda DENTRO da transação da rodada: ou a rodada inteira (resultados, finanças e
//! mercado) é gravada, ou nada. Cada tentativa da IA roda num SAVEPOINT; se violar uma regra (elenco, saldo),
//! só aquela tentativa é desfeita. Tudo é determinístico: semente = sha256(carreira, data) e IDs derivados.
use crate::date::Date;
use crate::error::{FmError, Result};
use crate::ids::*;
use crate::rng::Rng;
use crate::transfer::{self, TransferRequest};
use crate::valuation::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

/// Elenco que a IA tenta manter.
pub const AI_TARGET_SQUAD: i64 = 26;
/// Abaixo disto a IA contrata mesmo sem folga financeira.
pub const AI_EMERGENCY_SQUAD: i64 = 22;
/// Folha anual máxima da IA, como fração de (TV + patrocínio).
pub const PAYROLL_CAP: f64 = 1.45;
/// Dias de validade de uma proposta recebida.
pub const OFFER_DAYS: i64 = 14;
const MAX_PENDING_OFFERS: i64 = 3;

const GROUPS: [(&str, &[&str], i64); 4] = [
    ("goleiro", &["GK"], 3),
    ("defesa", &["CB", "LB", "RB"], 7),
    ("meio", &["DM", "CM", "AM"], 6),
    ("ataque", &["LW", "RW", "ST"], 5),
];

/// Janelas: janeiro a março e julho a agosto.
pub fn window_open(date: Date) -> bool {
    matches!(date.m, 1..=3 | 7 | 8)
}

fn age_of(birth: &str, on: Date) -> Result<i32> {
    Ok(Date::parse(birth)?.age_on(on))
}

/// Preço que o clube vendedor pede: valor de mercado x (1,15 a 1,35 conforme a importância no elenco).
pub fn ask_price_cents(conn: &Connection, player: &PlayerId) -> Result<i64> {
    let today = crate::db::game_date(conn)?;
    let (club, ability, birth): (Option<ClubId>, i64, String) = conn
        .query_row("SELECT club_id,current_ability,birth_date FROM players WHERE id=?1", [player], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?
        .ok_or_else(|| FmError::Rule("jogador inexistente".into()))?;
    let value = market_value_cents(ability as f64, age_of(&birth, today)?) as f64;
    let rank: i64 = match &club {
        Some(c) => conn.query_row("SELECT COUNT(*) FROM players WHERE club_id=?1 AND (current_ability>?2 OR (current_ability=?2 AND id<?3))",
                                  params![c, ability, player], |r| r.get(0))?,
        None => 99,
    };
    let importance = if rank < 11 { 1.0 } else if rank < 18 { 0.5 } else { 0.0 };
    Ok((value * (1.15 + 0.20 * importance)).round() as i64)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferResult {
    Accepted,
    /// O clube vendedor pede esta taxa (centavos).
    CounterFee(i64),
    /// O jogador pede este salário anual (centavos).
    CounterSalary(i64),
    Refused(String),
}

/// Proposta do usuário (ou de qualquer clube) a um jogador de outro clube. Só na janela.
/// Aceita => a transferência é executada na hora.
pub fn make_offer(conn: &mut Connection, buyer: &ClubId, player: &PlayerId, fee: i64, salary: i64, years: i32, today: Date) -> Result<OfferResult> {
    if !window_open(today) {
        return Err(FmError::Rule("a janela de transferências está fechada (abre de janeiro a março e de julho a agosto)".into()));
    }
    if fee < 0 || salary <= 0 || !(1..=5).contains(&years) {
        return Err(FmError::Rule("valores da proposta inválidos".into()));
    }
    let (seller, ability, birth): (Option<ClubId>, i64, String) = conn
        .query_row("SELECT club_id,current_ability,birth_date FROM players WHERE id=?1", [player], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?
        .ok_or_else(|| FmError::Rule("jogador inexistente".into()))?;
    let seller = seller.ok_or_else(|| FmError::Rule("o jogador é agente livre: use 'contratar'".into()))?;
    if &seller == buyer {
        return Err(FmError::Rule("o jogador já é do seu clube".into()));
    }
    if let Err(e) = transfer::check_departure(conn, &seller, player) {
        return Ok(OfferResult::Refused(format!("o clube não vende: {e}")));
    }
    transfer::check_arrival(conn, buyer)?;
    let ask = ask_price_cents(conn, player)?;
    if (fee as f64) < ask as f64 * 0.85 {
        return Ok(OfferResult::Refused(format!("o clube pede pelo menos R$ {:.1} mi", ask as f64 / 1e8)));
    }
    if fee < ask {
        return Ok(OfferResult::CounterFee(ask));
    }
    let age = age_of(&birth, today)?;
    let demand = salary_demand_cents(ability as i32, age, None);
    if salary < demand {
        return Ok(if salary as f64 >= demand as f64 * 0.85 {
            OfferResult::CounterSalary(demand)
        } else {
            OfferResult::Refused(format!("o jogador pede pelo menos R$ {:.0} mil por mês", demand as f64 / 12.0 / 100_000.0))
        });
    }
    transfer::execute_transfer(conn, &TransferRequest { player_id: player.clone(), to_club_id: buyer.clone(), fee_cents: fee, salary_cents: salary, contract_years: years }, today)?;
    Ok(OfferResult::Accepted)
}

#[derive(Debug, Clone)]
pub struct IncomingOffer {
    pub id: String,
    pub player_id: PlayerId,
    pub player_name: String,
    pub buyer_id: ClubId,
    pub buyer_name: String,
    pub fee_cents: i64,
    pub salary_cents: i64,
    pub years: i32,
    pub expires: Date,
}

/// Propostas pendentes por jogadores do clube.
pub fn pending_offers(conn: &Connection, seller: &ClubId) -> Result<Vec<IncomingOffer>> {
    let rows: Vec<(String, PlayerId, String, ClubId, String, i64, i64, i64, String)> = conn
        .prepare("SELECT o.id,o.player_id,p.name,o.buyer_club_id,c.name,o.fee_cents,o.salary_cents,o.years,o.expires_date
                  FROM transfer_offers o JOIN players p ON p.id=o.player_id JOIN clubs c ON c.id=o.buyer_club_id
                  WHERE o.seller_club_id=?1 AND o.status='pending' ORDER BY o.created_date, o.id")?
        .query_map([seller], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))?
        .collect::<std::result::Result<_, _>>()?;
    rows.into_iter().map(|(id, player_id, player_name, buyer_id, buyer_name, fee_cents, salary_cents, years, expires)| {
        Ok(IncomingOffer { id, player_id, player_name, buyer_id, buyer_name, fee_cents, salary_cents, years: years as i32, expires: Date::parse(&expires)? })
    }).collect()
}

/// Responde a uma proposta recebida. Aceitar executa a transferência (ou falha sem mudar nada).
pub fn respond_to_offer(conn: &mut Connection, offer_id: &str, accept: bool, today: Date) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (player, buyer, fee, salary, years, status): (PlayerId, ClubId, i64, i64, i64, String) = tx
        .query_row("SELECT player_id,buyer_club_id,fee_cents,salary_cents,years,status FROM transfer_offers WHERE id=?1", [offer_id],
                   |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .optional()?
        .ok_or_else(|| FmError::Rule("proposta inexistente".into()))?;
    if status != "pending" {
        return Err(FmError::Rule("a proposta não está mais pendente".into()));
    }
    if accept {
        let req = TransferRequest { player_id: player.clone(), to_club_id: buyer, fee_cents: fee, salary_cents: salary, contract_years: years as i32 };
        transfer::apply_transfer(&tx, &req, today, &TransferId::new_derived(&format!("offer|{offer_id}")))?;
        tx.execute("UPDATE transfer_offers SET status='accepted', resolved_date=?2 WHERE id=?1", params![offer_id, today.to_string()])?;
    } else {
        tx.execute("UPDATE transfer_offers SET status='rejected', resolved_date=?2 WHERE id=?1", params![offer_id, today.to_string()])?;
    }
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub player_id: PlayerId,
    pub name: String,
    pub club: String,
    pub position: String,
    pub age: i32,
    pub ability: i64,
    pub ask_cents: i64,
}

/// Busca jogadores de OUTROS clubes, do mais forte para o mais fraco.
pub fn search_players(conn: &Connection, exclude_club: &ClubId, position: Option<&str>, min_ability: i64, max_age: i32, limit: usize) -> Result<Vec<SearchHit>> {
    let today = crate::db::game_date(conn)?;
    let rows: Vec<(PlayerId, String, String, String, String, i64)> = conn
        .prepare("SELECT p.id,p.name,c.name,p.primary_position,p.birth_date,p.current_ability FROM players p JOIN clubs c ON c.id=p.club_id
                  WHERE p.club_id!=?1 AND (?2 IS NULL OR p.primary_position=?2) AND p.current_ability>=?3
                  ORDER BY p.current_ability DESC, p.id LIMIT ?4")?
        .query_map(params![exclude_club, position, min_ability, (limit * 4) as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let mut out = vec![];
    for (player_id, name, club, position, birth, ability) in rows {
        let age = age_of(&birth, today)?;
        if age > max_age {
            continue;
        }
        out.push(SearchHit { ask_cents: ask_price_cents(conn, &player_id)?, player_id, name, club, position, age, ability });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- IA

#[derive(Debug, Clone, Default)]
pub struct TickReport {
    pub free_agent_signings: usize,
    pub trades: usize,
    pub distress_sales: usize,
    pub offers_created: usize,
    pub offers_expired: usize,
}

/// Tentativa isolada: se violar uma regra, desfaz só ela (SAVEPOINT) e devolve None.
fn attempt<T>(tx: &Transaction, f: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    tx.execute_batch("SAVEPOINT mkt")?;
    match f() {
        Ok(v) => {
            tx.execute_batch("RELEASE mkt")?;
            Ok(Some(v))
        }
        Err(FmError::Rule(_)) => {
            tx.execute_batch("ROLLBACK TO mkt; RELEASE mkt")?;
            Ok(None)
        }
        Err(e) => {
            let _ = tx.execute_batch("ROLLBACK TO mkt; RELEASE mkt");
            Err(e)
        }
    }
}

fn tick_seed(career: &str, date: Date) -> u64 {
    let h = Sha256::digest(format!("market|{career}|{date}").as_bytes());
    u64::from_be_bytes(h[..8].try_into().unwrap())
}

struct AiClub {
    id: ClubId,
    balance: i64,
}

/// Clubes da IA: os de elenco mais curto primeiro (disputam os agentes livres antes dos já completos), depois por reputação.
fn ai_clubs(tx: &Transaction) -> Result<Vec<AiClub>> {
    Ok(tx.prepare("SELECT c.id,c.balance_cents FROM clubs c WHERE c.user_controlled=0
                   ORDER BY (SELECT COUNT(*) FROM players p WHERE p.club_id=c.id), c.reputation DESC, c.id")?
        .query_map([], |r| Ok(AiClub { id: r.get(0)?, balance: r.get(1)? }))?
        .collect::<std::result::Result<_, _>>()?)
}

/// Posições em que o clube está abaixo do mínimo (nome do grupo e posições). Vazio se o elenco está equilibrado.
fn deficits(tx: &Transaction, club: &ClubId) -> Result<Vec<&'static [&'static str]>> {
    let mut out = vec![];
    for (_, positions, min) in GROUPS {
        let n: i64 = tx.query_row(
            &format!("SELECT COUNT(*) FROM players WHERE club_id=?1 AND primary_position IN ({})", positions.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(",")),
            [club], |r| r.get(0))?;
        if n < min {
            out.push(positions);
        }
    }
    Ok(out)
}

fn payroll_room(tx: &Transaction, club: &ClubId) -> Result<i64> {
    let p = crate::finance::profile(tx, club)?;
    Ok(((p.tv_annual + p.sponsor_annual) as f64 * PAYROLL_CAP) as i64 - p.payroll_annual)
}

fn sign_best_free_agent(tx: &Transaction, club: &ClubId, positions: Option<&[&str]>, date: Date, id_key: &str) -> Result<bool> {
    let filter = positions.map(|ps| format!(" AND primary_position IN ({})", ps.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(","))).unwrap_or_default();
    let cands: Vec<(PlayerId, String, i64)> = tx
        .prepare(&format!("SELECT id,birth_date,current_ability FROM players WHERE club_id IS NULL{filter} ORDER BY current_ability DESC, id LIMIT 40"))?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let (n, _) = transfer::squad_size(tx, club)?;
    let room = payroll_room(tx, club)?;
    for (player, birth, ability) in cands {
        let age = age_of(&birth, date)?;
        if age > 36 {
            continue;
        }
        let demand = salary_demand_cents(ability as i32, age, None);
        if demand > room && n >= AI_EMERGENCY_SQUAD {
            continue;
        }
        let req = TransferRequest { player_id: player, to_club_id: club.clone(), fee_cents: 0, salary_cents: demand, contract_years: natural_contract_years(age) };
        let tid = TransferId::new_derived(id_key);
        return Ok(attempt(tx, || transfer::apply_transfer(tx, &req, date, &tid))?.is_some());
    }
    Ok(false)
}

/// Mercado da IA numa data de rodada. Chamado dentro da transação da rodada.
pub fn tick(tx: &Transaction, career: &str, date: Date) -> Result<TickReport> {
    let mut rng = Rng::new(tick_seed(career, date));
    let mut rep = TickReport::default();
    let clubs = ai_clubs(tx)?;

    // 1) propostas vencidas
    rep.offers_expired = tx.execute("UPDATE transfer_offers SET status='expired', resolved_date=?2 WHERE status='pending' AND expires_date<?1",
                                    params![date.to_string(), date.to_string()])?;

    // 2) agentes livres: repõe elenco curto e posições descobertas
    for c in &clubs {
        let (n, _) = transfer::squad_size(tx, &c.id)?;
        for slot in 0..2 {
            let (n_now, _) = transfer::squad_size(tx, &c.id)?;
            let gaps = deficits(tx, &c.id)?;
            let short = n_now < AI_TARGET_SQUAD;
            if (!short && gaps.is_empty()) || n_now >= MAX_SQUAD as i64 {
                break;
            }
            if n_now >= AI_EMERGENCY_SQUAD && c.balance <= 0 && gaps.is_empty() {
                break;
            }
            let positions: Option<&[&str]> = gaps.first().copied();
            let key = format!("mkt|{career}|{date}|fa|{}|{slot}|{n}", c.id);
            let mut signed = sign_best_free_agent(tx, &c.id, positions, date, &key)?;
            // sem ninguém na posição carente: se o elenco ainda está curto, completa com qualquer posição
            if !signed && positions.is_some() && short {
                signed = sign_best_free_agent(tx, &c.id, None, date, &format!("{key}|any"))?;
            }
            if signed {
                rep.free_agent_signings += 1;
            } else {
                break;
            }
        }
    }

    if window_open(date) {
        // 3) trocas entre clubes da IA
        for (i, buyer) in clubs.iter().enumerate() {
            if rng.next_f64() > 0.06 {
                continue;
            }
            let seller = &clubs[rng.range(0, clubs.len() as i64 - 1) as usize];
            if seller.id == buyer.id {
                continue;
            }
            // jogador de rotação do vendedor (12º a 22º melhor) que melhora o grupo do comprador
            let cand: Option<(PlayerId, i64)> = tx
                .query_row("SELECT id,current_ability FROM players WHERE club_id=?1 ORDER BY current_ability DESC, id LIMIT 1 OFFSET ?2",
                           params![seller.id, rng.range(11, 21)], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((player, ability)) = cand else { continue };
            let weakest_starter: Option<i64> = tx
                .query_row("SELECT current_ability FROM players WHERE club_id=?1 ORDER BY current_ability DESC, id LIMIT 1 OFFSET 14", [&buyer.id], |r| r.get(0))
                .optional()?;
            if weakest_starter.map_or(true, |w| ability <= w) {
                continue;
            }
            let ask = ask_price_cents(tx, &player)?;
            let bal: i64 = tx.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&buyer.id], |r| r.get(0))?;
            if bal < ask * 3 || payroll_room(tx, &buyer.id)? <= 0 {
                continue;
            }
            let birth: String = tx.query_row("SELECT birth_date FROM players WHERE id=?1", [&player], |r| r.get(0))?;
            let age = age_of(&birth, date)?;
            let req = TransferRequest { player_id: player.clone(), to_club_id: buyer.id.clone(), fee_cents: ask,
                                        salary_cents: salary_demand_cents(ability as i32, age, None), contract_years: natural_contract_years(age) };
            let tid = TransferId::new_derived(&format!("mkt|{career}|{date}|trade|{i}"));
            if attempt(tx, || transfer::apply_transfer(tx, &req, date, &tid))?.is_some() {
                rep.trades += 1;
            }
        }

        // 4) clubes no vermelho vendem um jogador de rotação para o clube mais rico que couber
        let broke: Vec<ClubId> = tx.prepare("SELECT id FROM clubs WHERE user_controlled=0 AND balance_cents<0 ORDER BY balance_cents, id")?
            .query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        let mut rich: Vec<(ClubId, i64)> = tx.prepare("SELECT id,balance_cents FROM clubs WHERE user_controlled=0 AND balance_cents>0 ORDER BY balance_cents DESC, id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
        rich.truncate(8);
        for (k, seller) in broke.iter().enumerate() {
            let cand: Option<(PlayerId, i64)> = tx
                .query_row("SELECT id,current_ability FROM players WHERE club_id=?1 ORDER BY current_ability DESC, id LIMIT 1 OFFSET 9",
                           [seller], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((player, ability)) = cand else { continue };
            let ask = ask_price_cents(tx, &player)?;
            let birth: String = tx.query_row("SELECT birth_date FROM players WHERE id=?1", [&player], |r| r.get(0))?;
            let age = age_of(&birth, date)?;
            for (buyer, bal) in &rich {
                if *bal < ask * 2 {
                    continue;
                }
                let req = TransferRequest { player_id: player.clone(), to_club_id: buyer.clone(), fee_cents: ask,
                                            salary_cents: salary_demand_cents(ability as i32, age, None), contract_years: natural_contract_years(age) };
                let tid = TransferId::new_derived(&format!("mkt|{career}|{date}|distress|{k}"));
                if attempt(tx, || transfer::apply_transfer(tx, &req, date, &tid))?.is_some() {
                    rep.distress_sales += 1;
                    break;
                }
            }
        }

        // 5) propostas da IA por jogadores do usuário
        let users: Vec<ClubId> = tx.prepare("SELECT id FROM clubs WHERE user_controlled=1 ORDER BY id")?
            .query_map([], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
        for user in users {
            let pending: i64 = tx.query_row("SELECT COUNT(*) FROM transfer_offers WHERE seller_club_id=?1 AND status='pending'", [&user], |r| r.get(0))?;
            if pending >= MAX_PENDING_OFFERS || rng.next_f64() > 0.12 {
                continue;
            }
            let squad: Vec<(PlayerId, i64, String)> = tx
                .prepare("SELECT p.id,p.current_ability,p.birth_date FROM players p WHERE p.club_id=?1
                          AND NOT EXISTS(SELECT 1 FROM transfer_offers o WHERE o.player_id=p.id AND o.status='pending')
                          ORDER BY p.current_ability DESC, p.id LIMIT 14")?
                .query_map([&user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<std::result::Result<_, _>>()?;
            if squad.is_empty() {
                continue;
            }
            let (player, ability, birth) = &squad[rng.range(0, squad.len() as i64 - 1) as usize];
            let ask = ask_price_cents(tx, player)?;
            let fee = (ask as f64 * (0.95 + 0.30 * rng.next_f64())).round() as i64;
            // comprador: clube da IA com saldo e vaga
            let mut buyer: Option<ClubId> = None;
            for _ in 0..6 {
                let c = &clubs[rng.range(0, clubs.len() as i64 - 1) as usize];
                let bal: i64 = tx.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&c.id], |r| r.get(0))?;
                let (n, _) = transfer::squad_size(tx, &c.id)?;
                if bal >= fee * 2 && n < MAX_SQUAD as i64 {
                    buyer = Some(c.id.clone());
                    break;
                }
            }
            let Some(buyer) = buyer else { continue };
            let age = age_of(birth, date)?;
            let id = derived_id(&format!("mkt|{career}|{date}|offer|{user}|{player}"));
            tx.execute(
                "INSERT INTO transfer_offers(id,player_id,buyer_club_id,seller_club_id,fee_cents,salary_cents,years,status,created_date,expires_date)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9)",
                params![id, player, buyer, user, fee, salary_demand_cents(*ability as i32, age, None), natural_contract_years(age),
                        date.to_string(), date.add_days(OFFER_DAYS).to_string()],
            )?;
            rep.offers_created += 1;
        }
    }
    Ok(rep)
}
