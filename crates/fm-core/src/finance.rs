//! FinanceSystem: receitas, despesas e premiação, sempre por lançamentos no livro-caixa.
//!
//! Os valores abaixo são PARÂMETROS DE PROJETO (não vêm de dado real), calibrados nos 20 clubes da Série A
//! importada para que a liga seja sustentável (margem média de ~6%) e desigual: clubes grandes lucram e
//! clubes pequenos ou com elenco inchado apertam. Ver docs/FINANCE.md.
use crate::date::Date;
use crate::error::{FmError, Result};
use crate::ids::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::BTreeMap;

const TV_BASE: i64 = 18_000_000_00;
const SPONSOR_BASE: i64 = 15_000_000_00;
const OPS_FIXED: i64 = 2_500_000_00;
const OPS_PER_SEAT: i64 = 30_00;
/// Elasticidade-preço da demanda: > 1, então existe um preço ótimo (o que enche o estádio).
const ELASTICITY: f64 = 1.3;
const PRIZE_TABLE: [i64; 20] = [12_000_000, 9_000_000, 7_500_000, 6_500_000, 5_500_000, 5_000_000, 4_500_000, 4_000_000, 3_200_000, 2_800_000,
                                2_500_000, 2_200_000, 2_000_000, 1_800_000, 1_500_000, 1_200_000, 1_000_000, 800_000, 600_000, 500_000];

fn rep01(rep: i64) -> f64 {
    rep.clamp(0, 100) as f64 / 100.0
}

/// Receitas de divisões inferiores caem pela metade, em média, a cada nível.
fn tier_factor(tier: i64, base: f64) -> f64 {
    base.powi((tier - 1).max(0) as i32)
}

#[derive(Debug, Clone)]
pub struct Profile {
    pub reputation: i64,
    pub capacity: i64,
    pub tier: i64,
    /// Rodadas da temporada (jogos do clube).
    pub rounds: i64,
    pub payroll_annual: i64,
    pub tv_annual: i64,
    pub sponsor_annual: i64,
    pub ops_annual: i64,
    pub ref_ticket_price: i64,
    /// Preço em vigor (o do clube, ou o de referência se estiver em automático).
    pub ticket_price: i64,
    pub auto_price: bool,
}

pub fn ref_ticket_price_cents(reputation: i64) -> i64 {
    ((6.0 + 16.0 * rep01(reputation)) * 100.0).round() as i64
}

pub fn profile(conn: &Connection, club: &ClubId) -> Result<Profile> {
    let (reputation, capacity, price, tier): (i64, i64, i64, i64) = conn
        .query_row(
            "SELECT c.reputation,c.capacity,c.ticket_price_cents,l.tier FROM clubs c JOIN leagues l ON l.id=c.league_id WHERE c.id=?1",
            [club], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| FmError::Rule(format!("clube {club} inexistente")))?;
    let rounds: i64 = conn.query_row(
        "SELECT COUNT(*) FROM matches m JOIN competitions k ON k.id=m.competition_id JOIN seasons s ON s.id=k.season_id AND s.status='active'
         WHERE m.home_club_id=?1 OR m.away_club_id=?1", [club], |r| r.get(0))?;
    let payroll: i64 = conn.query_row("SELECT COALESCE(SUM(salary_cents),0) FROM contracts WHERE club_id=?1 AND status='active'", [club], |r| r.get(0))?;
    let r = rep01(reputation);
    let reference = ref_ticket_price_cents(reputation);
    Ok(Profile {
        reputation, capacity, tier, rounds: rounds.max(1), payroll_annual: payroll,
        tv_annual: (TV_BASE as f64 * (0.8 + 0.4 * r) * tier_factor(tier, 0.5)).round() as i64,
        sponsor_annual: (SPONSOR_BASE as f64 * (0.5 + 1.2 * r.powf(1.5)) * tier_factor(tier, 0.6)).round() as i64,
        ops_annual: OPS_FIXED + OPS_PER_SEAT * capacity,
        ref_ticket_price: reference,
        ticket_price: if price > 0 { price } else { reference },
        auto_price: price == 0,
    })
}

/// Preço de ingresso do clube: 0 volta ao automático; senão entre 0,5x e 3x o de referência.
pub fn set_ticket_price(conn: &Connection, club: &ClubId, cents: i64) -> Result<()> {
    let p = profile(conn, club)?;
    if cents != 0 && (cents < p.ref_ticket_price / 2 || cents > p.ref_ticket_price * 3) {
        return Err(FmError::Rule(format!(
            "preço fora do limite: de R$ {:.2} a R$ {:.2} (referência R$ {:.2})",
            p.ref_ticket_price as f64 / 200.0, p.ref_ticket_price as f64 * 3.0 / 100.0, p.ref_ticket_price as f64 / 100.0
        )));
    }
    conn.execute("UPDATE clubs SET ticket_price_cents=?2 WHERE id=?1", params![club, cents])?;
    Ok(())
}

/// Pontos por jogo nas últimas 5 partidas (padrão 1,35 sem histórico).
fn recent_ppg(conn: &Connection, club: &ClubId) -> Result<f64> {
    let rows: Vec<(ClubId, i64, i64)> = conn
        .prepare("SELECT home_club_id,home_goals,away_goals FROM matches WHERE status='played' AND (home_club_id=?1 OR away_club_id=?1)
                  ORDER BY match_date DESC, id LIMIT 5")?
        .query_map([club], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<std::result::Result<_, _>>()?;
    if rows.is_empty() {
        return Ok(1.35);
    }
    let pts: i64 = rows.iter().map(|(h, hg, ag)| {
        let (mine, theirs) = if h == club { (hg, ag) } else { (ag, hg) };
        if mine > theirs { 3 } else if mine == theirs { 1 } else { 0 }
    }).sum();
    Ok(pts as f64 / rows.len() as f64)
}

/// Público esperado de um jogo em casa ao preço dado: reputação, fase recente, adversário e preço.
pub fn expected_attendance(conn: &Connection, home: &ClubId, away: &ClubId, price_cents: i64) -> Result<i64> {
    let ph = profile(conn, home)?;
    let opp_rep: i64 = conn.query_row("SELECT reputation FROM clubs WHERE id=?1", [away], |r| r.get(0))?;
    let form = ((recent_ppg(conn, home)? - 1.35) * 0.06).clamp(-0.08, 0.08);
    let fill = (0.12 + 0.60 * rep01(ph.reputation) + form + 0.10 * (rep01(opp_rep) - 0.6)).clamp(0.08, 1.0);
    let elasticity = (price_cents as f64 / ph.ref_ticket_price as f64).powf(-ELASTICITY);
    Ok(((ph.capacity as f64) * fill * elasticity).round().min(ph.capacity as f64).max(0.0) as i64)
}

/// Lança no livro-caixa e atualiza o saldo. `key` identifica a operação: o ID do lançamento é derivado dela.
pub fn post(tx: &Transaction, key: &str, club: &ClubId, date: Date, category: &str, amount: i64, ref_id: Option<&str>, desc: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO ledger(id,club_id,entry_date,category,amount_cents,ref_id,description) VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![derived_id(&format!("ledger|{key}|{club}|{category}")), club, date.to_string(), category, amount, ref_id, desc],
    )?;
    tx.execute("UPDATE clubs SET balance_cents=balance_cents+?2 WHERE id=?1", params![club, amount])?;
    Ok(())
}

/// Itens fixos que cada clube lança por rodada: salários e estrutura (despesas), TV e patrocínio (receitas).
fn per_round_items(tx: &Transaction, key: &str, club: &ClubId, date: Date) -> Result<()> {
    let p = profile(tx, club)?;
    let share = |annual: i64| (annual as f64 / p.rounds as f64).round() as i64;
    post(tx, key, club, date, "salary", -share(p.payroll_annual), None, "folha salarial da rodada")?;
    post(tx, key, club, date, "ops", -share(p.ops_annual), None, "estrutura e manutenção")?;
    post(tx, key, club, date, "tv", share(p.tv_annual), None, "direitos de TV")?;
    post(tx, key, club, date, "sponsor", share(p.sponsor_annual), None, "patrocínio")?;
    Ok(())
}

/// Financeiro de uma partida, chamado ANTES de gravar o resultado (a fase recente não inclui o próprio jogo).
/// Devolve (público, preço do ingresso).
pub fn settle_match(tx: &Transaction, match_id: &MatchId, home: &ClubId, away: &ClubId, date: Date) -> Result<(i64, i64)> {
    let ph = profile(tx, home)?;
    let attendance = expected_attendance(tx, home, away, ph.ticket_price)?;
    post(tx, match_id.as_str(), home, date, "ticket", attendance * ph.ticket_price, Some(match_id.as_str()), "bilheteria")?;
    per_round_items(tx, match_id.as_str(), home, date)?;
    per_round_items(tx, match_id.as_str(), away, date)?;
    Ok((attendance, ph.ticket_price))
}

/// Premiação por posição final (tabela da divisão principal; divisões inferiores recebem 40% por nível abaixo).
pub fn prize_cents(tier: i64, position: usize, n_clubs: usize) -> i64 {
    if n_clubs < 2 || position == 0 || position > n_clubs {
        return 0;
    }
    let idx = (((position - 1) as f64) * 19.0 / (n_clubs - 1) as f64).round() as usize;
    ((PRIZE_TABLE[idx.min(19)] * 100) as f64 * tier_factor(tier, 0.4)).round() as i64
}

pub fn pay_prizes(tx: &Transaction, competition: &CompetitionId, tier: i64, date: Date) -> Result<()> {
    let table = crate::competition::standings(tx, competition)?;
    for (i, row) in table.iter().enumerate() {
        let amount = prize_cents(tier, i + 1, table.len());
        if amount > 0 {
            post(tx, competition.as_str(), &row.club_id, date, "prize", amount, Some(competition.as_str()), &format!("premiação: {}º lugar", i + 1))?;
        }
    }
    Ok(())
}

/// Totais do livro-caixa de um clube por categoria, no ano civil.
pub fn season_summary(conn: &Connection, club: &ClubId, year: i32) -> Result<BTreeMap<String, i64>> {
    let rows: Vec<(String, i64)> = conn
        .prepare("SELECT category,SUM(amount_cents) FROM ledger WHERE club_id=?1 AND entry_date>=?2 AND entry_date<=?3 GROUP BY category")?
        .query_map(params![club, format!("{year:04}-01-01"), format!("{year:04}-12-31")], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn premiacao_decresce_com_a_posicao_e_com_a_divisao() {
        let t1: Vec<i64> = (1..=20).map(|p| prize_cents(1, p, 20)).collect();
        assert!(t1.windows(2).all(|w| w[0] >= w[1]));
        assert_eq!(t1[0], 12_000_000_00);
        assert!(prize_cents(2, 1, 20) < prize_cents(1, 20, 20) * 12);
        assert_eq!(prize_cents(1, 0, 20), 0);
        assert_eq!(prize_cents(1, 21, 20), 0);
        let t: Vec<i64> = (1..=10).map(|p| prize_cents(1, p, 10)).collect();
        assert!(t.windows(2).all(|w| w[0] >= w[1]) && t[0] == t1[0]);
    }
    #[test]
    fn preco_de_referencia_cresce_com_a_reputacao() {
        assert!(ref_ticket_price_cents(80) > ref_ticket_price_cents(50));
        assert_eq!(ref_ticket_price_cents(0), 600);
    }
}
