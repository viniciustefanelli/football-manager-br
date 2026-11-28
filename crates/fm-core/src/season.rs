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
    pub expiry: crate::contracts::ExpiryReport,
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

    // premiação por posição final (os salários já foram pagos rodada a rodada)
    let comps: Vec<(CompetitionId, i64)> = tx
        .prepare("SELECT c.id,l.tier FROM competitions c JOIN leagues l ON l.id=c.league_id WHERE c.season_id=?1 ORDER BY c.id")?
        .query_map([&sid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<_, _>>()?;
    for (comp, tier) in &comps {
        crate::finance::pay_prizes(&tx, comp, *tier, end_of_year)?;
    }

    tx.execute("UPDATE seasons SET status='finished' WHERE id=?1", [&sid])?;

    // contratos que vencem: o usuário perde os que não renovou; a IA renova os melhores e libera o excedente
    let expiry = crate::contracts::process_expiries(&tx, year)?;
    // pré-temporada: forma plena, lesões curadas, ciclo de amarelos zerado (suspensões pendentes continuam)
    tx.execute("UPDATE player_status SET fitness=100, injured_matches=0, yellow_cards=0", [])?;

    start_season(&tx, year + 1)?;
    tx.commit()?;
    Ok(SeasonRollover { finished_year: year, new_year: year + 1, expiry })
}
