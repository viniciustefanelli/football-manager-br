//! Transferências e contratos. Toda operação é ATÔMICA: ou tudo acontece, ou nada.
use crate::date::Date;
use crate::error::{FmError, Result};
use crate::valuation::{MAX_SQUAD, MIN_GOALKEEPERS, MIN_SQUAD};
use crate::ids::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

#[derive(Debug, Clone)]
pub struct TransferRequest {
    pub player_id: PlayerId,
    pub to_club_id: ClubId,
    pub fee_cents: i64,
    pub salary_cents: i64,
    pub contract_years: i32,
}

fn contract_end(today: Date, years: i32) -> Date {
    Date::new(today.y + years, 12, 31)
}

fn credit(tx: &Transaction, club: &ClubId, date: Date, category: &str, amount: i64, ref_id: &str, desc: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO ledger(id,club_id,entry_date,category,amount_cents,ref_id,description)
         VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![LedgerId::new(), club, date.to_string(), category, amount, ref_id, desc],
    )?;
    tx.execute("UPDATE clubs SET balance_cents = balance_cents + ?2 WHERE id=?1", params![club, amount])?;
    Ok(())
}

fn new_contract(tx: &Transaction, player: &PlayerId, club: &ClubId, salary: i64, start: Date, end: Date) -> Result<()> {
    tx.execute(
        "INSERT INTO contracts(id,player_id,club_id,parent_club_id,kind,status,salary_cents,start_date,end_date,data_quality)
         VALUES(?1,?2,?3,NULL,'permanent','active',?4,?5,?6,'game')",
        params![ContractId::new(), player, club, salary, start.to_string(), end.to_string()],
    )?;
    Ok(())
}

pub(crate) fn squad_size(conn: &Connection, club: &ClubId) -> Result<(i64, i64)> {
    Ok(conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(primary_position='GK'),0) FROM players WHERE club_id=?1", [club], |r| Ok((r.get(0)?, r.get(1)?)))?)
}

/// Verifica o elenco do clube que PERDE `player` (mínimo de jogadores e de goleiros).
pub(crate) fn check_departure(conn: &Connection, club: &ClubId, player: &PlayerId) -> Result<()> {
    let (n, gk) = squad_size(conn, club)?;
    let is_gk: bool = conn.query_row("SELECT primary_position='GK' FROM players WHERE id=?1", [player], |r| r.get(0))?;
    if n - 1 < MIN_SQUAD as i64 {
        return Err(FmError::Rule(format!("o elenco ficaria com menos de {MIN_SQUAD} jogadores")));
    }
    if is_gk && gk - 1 < MIN_GOALKEEPERS as i64 {
        return Err(FmError::Rule(format!("o clube precisa de pelo menos {MIN_GOALKEEPERS} goleiros")));
    }
    Ok(())
}

/// Verifica o elenco do clube que RECEBE mais um jogador (máximo).
pub(crate) fn check_arrival(conn: &Connection, club: &ClubId) -> Result<()> {
    let (n, _) = squad_size(conn, club)?;
    if n + 1 > MAX_SQUAD as i64 {
        return Err(FmError::Rule(format!("o elenco ficaria com mais de {MAX_SQUAD} jogadores")));
    }
    Ok(())
}

pub fn execute_transfer(conn: &mut Connection, req: &TransferRequest, today: Date) -> Result<TransferId> {
    if req.fee_cents < 0 || req.salary_cents <= 0 || !(1..=5).contains(&req.contract_years) {
        return Err(FmError::Rule("valores de transferência inválidos".into()));
    }
    // IMMEDIATE: pega o lock de escrita já no início; qualquer erro abaixo faz rollback ao sair.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let from: Option<ClubId> = tx
        .query_row("SELECT club_id FROM players WHERE id=?1", [&req.player_id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| FmError::Rule(format!("jogador {} inexistente", req.player_id)))?;
    let buyer_balance: i64 = tx
        .query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&req.to_club_id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| FmError::Rule(format!("clube {} inexistente", req.to_club_id)))?;

    if from.as_ref() == Some(&req.to_club_id) {
        return Err(FmError::Rule("jogador já pertence ao clube comprador".into()));
    }
    if from.is_none() && req.fee_cents != 0 {
        return Err(FmError::Rule("agente livre não tem taxa de transferência".into()));
    }
    if buyer_balance < req.fee_cents {
        return Err(FmError::Rule("saldo insuficiente para a taxa de transferência".into()));
    }
    check_arrival(&tx, &req.to_club_id)?;
    if let Some(seller) = &from {
        check_departure(&tx, seller, &req.player_id)?;
    }

    let id = TransferId::new();
    // 1) encerra o contrato vigente
    tx.execute(
        "UPDATE contracts SET status='ended', end_date=MIN(end_date, ?2)
         WHERE player_id=?1 AND status='active'",
        params![req.player_id, today.to_string()],
    )?;
    // 2) novo contrato + novo clube
    new_contract(&tx, &req.player_id, &req.to_club_id, req.salary_cents, today, contract_end(today, req.contract_years))?;
    tx.execute("UPDATE players SET club_id=?2 WHERE id=?1", params![req.player_id, req.to_club_id])?;
    tx.execute("DELETE FROM lineup_slots WHERE player_id=?1", [&req.player_id])?; // sai da escalação do clube antigo
    // 3) finanças
    if req.fee_cents > 0 {
        credit(&tx, &req.to_club_id, today, "transfer_out", -req.fee_cents, id.as_str(), "compra de jogador")?;
        if let Some(seller) = &from {
            credit(&tx, seller, today, "transfer_in", req.fee_cents, id.as_str(), "venda de jogador")?;
        }
    }
    // 4) histórico
    tx.execute(
        "INSERT INTO transfers(id,player_id,from_club_id,to_club_id,fee_cents,salary_cents,transfer_date,kind)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![id, req.player_id, from, req.to_club_id, req.fee_cents, req.salary_cents, today.to_string(),
                if from.is_none() { "free" } else { "permanent" }],
    )?;
    tx.commit()?;
    Ok(id)
}

/// Multa de rescisão: metade do salário que ainda restaria no contrato.
pub const SEVERANCE_SHARE: f64 = 0.5;

pub fn severance_cents(salary_annual: i64, end: Date, today: Date) -> i64 {
    let days = today.days_until(end).max(0) as f64;
    (salary_annual as f64 * (days / 365.0) * SEVERANCE_SHARE).round() as i64
}

/// Rescinde o contrato: o clube paga a multa e o jogador vira agente livre. Atômico.
pub fn release_player(conn: &mut Connection, player: &PlayerId, today: Date) -> Result<TransferId> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let from: Option<ClubId> = tx
        .query_row("SELECT club_id FROM players WHERE id=?1", [player], |r| r.get(0))
        .optional()?
        .ok_or_else(|| FmError::Rule(format!("jogador {player} inexistente")))?;
    let from = from.ok_or_else(|| FmError::Rule("jogador já é agente livre".into()))?;
    check_departure(&tx, &from, player)?;
    let (salary, end): (i64, String) = tx.query_row(
        "SELECT salary_cents,end_date FROM contracts WHERE player_id=?1 AND status='active'", [player], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let fee = severance_cents(salary, Date::parse(&end)?, today);
    let balance: i64 = tx.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&from], |r| r.get(0))?;
    if balance < fee {
        return Err(FmError::Rule("caixa insuficiente para pagar a multa rescisória".into()));
    }
    tx.execute(
        "UPDATE contracts SET status='ended', end_date=MIN(end_date, ?2) WHERE player_id=?1 AND status='active'",
        params![player, today.to_string()],
    )?;
    tx.execute("UPDATE players SET club_id=NULL WHERE id=?1", [player])?;
    tx.execute("DELETE FROM lineup_slots WHERE player_id=?1", [player])?;
    let id = TransferId::new();
    tx.execute(
        "INSERT INTO transfers(id,player_id,from_club_id,to_club_id,fee_cents,salary_cents,transfer_date,kind)
         VALUES(?1,?2,?3,NULL,0,0,?4,'release')",
        params![id, player, from, today.to_string()],
    )?;
    if fee > 0 {
        crate::finance::post(&tx, id.as_str(), &from, today, "release_fee", -fee, Some(id.as_str()), "multa de rescisão")?;
    }
    tx.commit()?;
    Ok(id)
}

/// Renova o contrato no mesmo clube (encerra o antigo e cria o novo, atomicamente).
pub fn renew_contract(conn: &mut Connection, player: &PlayerId, salary_cents: i64, years: i32, today: Date) -> Result<()> {
    if salary_cents <= 0 || !(1..=5).contains(&years) {
        return Err(FmError::Rule("renovação inválida".into()));
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let club: ClubId = tx
        .query_row("SELECT club_id FROM players WHERE id=?1", [player], |r| r.get::<_, Option<ClubId>>(0))
        .optional()?
        .flatten()
        .ok_or_else(|| FmError::Rule("só é possível renovar jogador com clube".into()))?;
    tx.execute("UPDATE contracts SET status='ended' WHERE player_id=?1 AND status='active'", [player])?;
    new_contract(&tx, player, &club, salary_cents, today, contract_end(today, years))?;
    tx.commit()?;
    Ok(())
}
