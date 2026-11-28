//! Calendário de pontos corridos (turno e returno) e classificação.
use crate::date::Date;
use crate::error::{FmError, Result};
use crate::ids::*;
use rusqlite::{params, Connection, Transaction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixture {
    pub round: u32,
    pub home: ClubId,
    pub away: ClubId,
}

/// Método do círculo. N clubes (par ou ímpar) -> turno e returno, cada clube joga uma vez por rodada.
pub fn double_round_robin(clubs: &[ClubId]) -> Vec<Fixture> {
    let mut arr: Vec<Option<ClubId>> = clubs.iter().cloned().map(Some).collect();
    if arr.len() % 2 == 1 {
        arr.push(None); // folga
    }
    let n = arr.len();
    let mut first_leg = vec![];
    for r in 0..n.saturating_sub(1) {
        for i in 0..n / 2 {
            if let (Some(a), Some(b)) = (&arr[i], &arr[n - 1 - i]) {
                let (h, w) = if (r + i) % 2 == 0 { (a, b) } else { (b, a) };
                first_leg.push(Fixture { round: r as u32 + 1, home: h.clone(), away: w.clone() });
            }
        }
        arr[1..].rotate_right(1);
    }
    let legs = (n.saturating_sub(1)) as u32;
    let mut all = first_leg.clone();
    all.extend(first_leg.into_iter().map(|f| Fixture {
        round: f.round + legs,
        home: f.away,
        away: f.home,
    }));
    all
}

/// Cria a competição de uma liga com todos os seus clubes e o calendário completo.
pub fn create_league_competition(
    tx: &Transaction,
    season_id: &SeasonId,
    league_id: &LeagueId,
    name: &str,
    first_match_day: Date,
) -> Result<Option<CompetitionId>> {
    let clubs: Vec<ClubId> = tx
        .prepare("SELECT id FROM clubs WHERE league_id=?1 ORDER BY id")?
        .query_map([league_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    if clubs.len() < 2 {
        return Ok(None);
    }
    let comp = CompetitionId::new();
    tx.execute(
        "INSERT INTO competitions(id,season_id,league_id,name,kind) VALUES(?1,?2,?3,?4,'league')",
        params![comp, season_id, league_id, name],
    )?;
    for c in &clubs {
        tx.execute("INSERT INTO competition_entries(competition_id,club_id) VALUES(?1,?2)", params![comp, c])?;
    }
    for f in double_round_robin(&clubs) {
        let date = first_match_day.add_days(7 * (f.round as i64 - 1));
        tx.execute(
            "INSERT INTO matches(id,competition_id,round,match_date,home_club_id,away_club_id,status)
             VALUES(?1,?2,?3,?4,?5,?6,'scheduled')",
            params![MatchId::new(), comp, f.round, date.to_string(), f.home, f.away],
        )?;
    }
    Ok(Some(comp))
}

/// Registra um resultado. Só aceita partidas ainda não jogadas (nunca sobrescreve resultado).
pub fn record_result(conn: &Connection, match_id: &MatchId, home: u32, away: u32) -> Result<()> {
    let n = conn.execute(
        "UPDATE matches SET home_goals=?2, away_goals=?3, status='played'
         WHERE id=?1 AND status='scheduled'",
        params![match_id, home, away],
    )?;
    if n != 1 {
        return Err(FmError::Rule(format!("partida {match_id} inexistente ou já jogada")));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandingRow {
    pub club_id: ClubId,
    pub played: u32,
    pub won: u32,
    pub drawn: u32,
    pub lost: u32,
    pub goals_for: u32,
    pub goals_against: u32,
    pub points: u32,
}

impl StandingRow {
    pub fn goal_diff(&self) -> i64 {
        self.goals_for as i64 - self.goals_against as i64
    }
}

/// Classificação SEMPRE derivada das partidas (nunca armazenada), logo nunca diverge delas.
/// Desempate: pontos, vitórias, saldo, gols pró, id (determinístico).
pub fn standings(conn: &Connection, competition: &CompetitionId) -> Result<Vec<StandingRow>> {
    let mut rows: Vec<StandingRow> = conn
        .prepare("SELECT club_id FROM competition_entries WHERE competition_id=?1")?
        .query_map([competition], |r| {
            Ok(StandingRow {
                club_id: r.get(0)?, played: 0, won: 0, drawn: 0, lost: 0,
                goals_for: 0, goals_against: 0, points: 0,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    let played: Vec<(ClubId, ClubId, u32, u32)> = conn
        .prepare("SELECT home_club_id,away_club_id,home_goals,away_goals FROM matches
                  WHERE competition_id=?1 AND status='played'")?
        .query_map([competition], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<std::result::Result<_, _>>()?;
    for (h, a, hg, ag) in played {
        for (club, gf, ga) in [(&h, hg, ag), (&a, ag, hg)] {
            let row = rows
                .iter_mut()
                .find(|r| &r.club_id == club)
                .ok_or_else(|| FmError::Integrity(format!("clube {club} fora da competição")))?;
            row.played += 1;
            row.goals_for += gf;
            row.goals_against += ga;
            match gf.cmp(&ga) {
                std::cmp::Ordering::Greater => { row.won += 1; row.points += 3; }
                std::cmp::Ordering::Equal => { row.drawn += 1; row.points += 1; }
                std::cmp::Ordering::Less => row.lost += 1,
            }
        }
    }
    rows.sort_by(|a, b| {
        b.points.cmp(&a.points)
            .then(b.won.cmp(&a.won))
            .then(b.goal_diff().cmp(&a.goal_diff()))
            .then(b.goals_for.cmp(&a.goals_for))
            .then(a.club_id.cmp(&b.club_id))
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn calendario_correto_para_pares_e_impares() {
        for n in [2usize, 3, 4, 7, 10, 20] {
            let clubs: Vec<ClubId> = (0..n).map(|_| ClubId::new()).collect();
            let fx = double_round_robin(&clubs);
            let rounds = if n % 2 == 0 { n - 1 } else { n } * 2;
            assert_eq!(fx.len(), n * (n - 1), "n={n}");
            // cada par ordenado (mandante, visitante) aparece exatamente uma vez
            let pairs: HashSet<_> = fx.iter().map(|f| (f.home.clone(), f.away.clone())).collect();
            assert_eq!(pairs.len(), fx.len(), "jogo duplicado n={n}");
            assert!(fx.iter().all(|f| f.home != f.away));
            // ninguém joga duas vezes na mesma rodada
            for r in 1..=rounds as u32 {
                let mut seen = HashSet::new();
                for f in fx.iter().filter(|f| f.round == r) {
                    assert!(seen.insert(f.home.clone()), "n={n} rodada {r}");
                    assert!(seen.insert(f.away.clone()), "n={n} rodada {r}");
                }
            }
        }
    }
}
