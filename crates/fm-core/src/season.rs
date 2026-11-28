//! Ciclo de temporadas: criação, encerramento e virada de ano.
use crate::competition;
use crate::date::Date;
use crate::error::{FmError, Result};
use crate::ids::*;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};

pub fn first_match_day(year: i32) -> Date {
    Date::new(year, 1, 15)
}

/// Cria a temporada, uma competição por liga e os calendários. Roda dentro de uma transação.
pub fn start_season(tx: &Transaction, year: i32) -> Result<SeasonId> {
    let id = SeasonId::new();
    tx.execute("INSERT INTO seasons(id,year,status) VALUES(?1,?2,'active')", params![id, year])?;
    let leagues: Vec<(LeagueId, String)> = tx
        .prepare("SELECT id,name FROM leagues ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (lid, name) in leagues {
        competition::create_league_competition(tx, &id, &lid, &format!("{name} {year}"), first_match_day(year))?;
    }
    tx.execute(
        "INSERT INTO game_state(id,game_date) VALUES(1,?1)
         ON CONFLICT(id) DO UPDATE SET game_date=excluded.game_date",
        [Date::new(year, 1, 1).to_string()],
    )?;
    Ok(id)
}

#[derive(Debug, Clone)]
pub struct SeasonRollover {
    pub finished_year: i32,
    pub new_year: i32,
    pub contracts_renewed: usize,
}

/// Encerra a temporada ativa e abre a próxima. Atômico: se algo falhar, a temporada antiga continua intacta.
/// Fase 1: contratos que vencem são renovados automaticamente (a decisão do usuário vem na Fase 4).
pub fn advance_season(conn: &mut Connection) -> Result<SeasonRollover> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (sid, year): (SeasonId, i32) = tx
        .query_row("SELECT id,year FROM seasons WHERE status='active'", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| FmError::Rule("não há temporada ativa".into()))?;
    let pending: i64 = tx.query_row(
        "SELECT COUNT(*) FROM matches m JOIN competitions c ON c.id=m.competition_id
         WHERE c.season_id=?1 AND m.status!='played'", [&sid], |r| r.get(0))?;
    if pending > 0 {
        return Err(FmError::Rule(format!("{pending} partida(s) ainda não foram jogadas")));
    }
    let end_of_year = Date::new(year, 12, 31);

    // salários anuais
    let payroll: Vec<(ClubId, i64)> = tx
        .prepare("SELECT club_id, SUM(salary_cents) FROM contracts WHERE status='active' GROUP BY club_id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (club, total) in payroll {
        tx.execute(
            "INSERT INTO ledger(id,club_id,entry_date,category,amount_cents,ref_id,description)
             VALUES(?1,?2,?3,'salary',?4,NULL,?5)",
            params![LedgerId::new(), club, end_of_year.to_string(), -total, format!("folha salarial {year}")],
        )?;
        tx.execute("UPDATE clubs SET balance_cents=balance_cents-?2 WHERE id=?1", params![club, total])?;
    }

    tx.execute("UPDATE seasons SET status='finished' WHERE id=?1", [&sid])?;
    // pré-temporada: forma plena, lesões curadas, ciclo de amarelos zerado (suspensões pendentes continuam)
    tx.execute("UPDATE player_status SET fitness=100, injured_matches=0, yellow_cards=0", [])?;

    // renovação automática dos contratos que vencem neste ano
    let expiring: Vec<(ContractId, PlayerId, ClubId, i64)> = tx
        .prepare("SELECT id,player_id,club_id,salary_cents FROM contracts
                  WHERE status='active' AND end_date<=?1")?
        .query_map([end_of_year.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    let new_start = Date::new(year + 1, 1, 1);
    for (cid, pid, club, salary) in &expiring {
        tx.execute("UPDATE contracts SET status='ended' WHERE id=?1", [cid])?;
        tx.execute(
            "INSERT INTO contracts(id,player_id,club_id,parent_club_id,kind,status,salary_cents,start_date,end_date,data_quality)
             VALUES(?1,?2,?3,NULL,'permanent','active',?4,?5,?6,'game')",
            params![ContractId::new(), pid, club, salary, new_start.to_string(), Date::new(year + 3, 12, 31).to_string()],
        )?;
    }

    start_season(&tx, year + 1)?;
    tx.commit()?;
    Ok(SeasonRollover { finished_year: year, new_year: year + 1, contracts_renewed: expiring.len() })
}
