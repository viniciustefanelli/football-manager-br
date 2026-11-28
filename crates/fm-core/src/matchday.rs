//! Rodada: lê elencos e estado, simula tudo em memória e grava a rodada inteira numa transação.
//!
//! A simulação acontece ANTES da transação (assim a pausa do intervalo, em que o usuário muda
//! tática ou faz trocas, nunca segura trava de escrita). A semente de cada partida é
//! `sha256(career_id | match_id)`: reabrir o save antes da rodada dá o mesmo resultado.
use crate::date::Date;
use crate::db::{game_date, meta_get};
use crate::engine::lineup::{auto_lineup, effective, lineup_value, validate};
use crate::engine::*;
use crate::error::{FmError, Result};
use crate::ids::*;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

/// Jogos de recuperação: a forma física volta, ao fim da rodada, a `fôlego_final + 38` (teto 100).
const RECOVERY_PLAYED: f64 = 38.0;
/// Quem não jogou recupera 20 pontos de forma.
const RECOVERY_RESTED: i64 = 20;

#[derive(Debug, Clone)]
pub struct SquadMember {
    pub card: PlayerCard,
    pub injured_matches: i64,
    pub suspended_matches: i64,
    pub yellow_cards: i64,
}

impl SquadMember {
    pub fn available(&self) -> bool {
        self.injured_matches == 0 && self.suspended_matches == 0
    }
    pub fn unavailable_reason(&self) -> Option<&'static str> {
        if self.injured_matches > 0 {
            Some("lesionado")
        } else if self.suspended_matches > 0 {
            Some("suspenso")
        } else {
            None
        }
    }
}

pub fn load_squad(conn: &Connection, club: &ClubId) -> Result<Vec<SquadMember>> {
    let today = game_date(conn)?;
    let mut stmt = conn.prepare(
        "SELECT p.id,p.name,p.primary_position,p.current_ability,p.trait1,p.trait2,p.birth_date,
                COALESCE(s.fitness,100),COALESCE(s.injured_matches,0),COALESCE(s.suspended_matches,0),COALESCE(s.yellow_cards,0)
         FROM players p LEFT JOIN player_status s ON s.player_id=p.id WHERE p.club_id=?1 ORDER BY p.id",
    )?;
    let rows = stmt.query_map([club], |r| {
        Ok((r.get::<_, PlayerId>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<i64>>(4)?,
            r.get::<_, Option<i64>>(5)?, r.get::<_, String>(6)?, r.get::<_, i64>(7)?, r.get::<_, i64>(8)?, r.get::<_, i64>(9)?, r.get::<_, i64>(10)?))
    })?;
    let mut out = vec![];
    for row in rows {
        let (id, name, pos, ca, t1, t2, birth, fit, inj, sus, yel) = row?;
        let natural = Role::parse(&pos).ok_or_else(|| FmError::Integrity(format!("posição desconhecida {pos:?} do jogador {id}")))?;
        let tr = |t: Option<i64>| t.and_then(|v| u8::try_from(v).ok());
        out.push(SquadMember {
            card: PlayerCard { id, name, natural, ability: ca as f64, traits: [tr(t1), tr(t2)],
                               age: Date::parse(&birth)?.age_on(today), fitness: fit as f64 },
            injured_matches: inj, suspended_matches: sus, yellow_cards: yel,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedSetup {
    pub formation: String,
    pub tactics: Tactics,
    pub xi: Vec<PlayerId>,
    pub bench: Vec<PlayerId>,
}

pub fn get_setup(conn: &Connection, club: &ClubId) -> Result<Option<SavedSetup>> {
    let head = conn
        .query_row(
            "SELECT formation,mentality,pressing,def_line,tempo,width,style FROM club_setup WHERE club_id=?1",
            [club],
            |r| Ok((r.get::<_, String>(0)?, [r.get::<_, i8>(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?])),
        )
        .optional()?;
    let Some((formation, t)) = head else { return Ok(None) };
    let slots: Vec<(i64, PlayerId)> = conn
        .prepare("SELECT slot,player_id FROM lineup_slots WHERE club_id=?1 ORDER BY slot")?
        .query_map([club], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?;
    Ok(Some(SavedSetup {
        formation,
        tactics: Tactics { mentality: t[0], pressing: t[1], def_line: t[2], tempo: t[3], width: t[4], style: t[5] },
        xi: slots.iter().filter(|(s, _)| *s < 11).map(|(_, p)| p.clone()).collect(),
        bench: slots.iter().filter(|(s, _)| *s >= 11).map(|(_, p)| p.clone()).collect(),
    }))
}

/// Grava a tática e a escalação do usuário. Valida tudo antes de tocar no banco.
pub fn save_setup(conn: &mut Connection, club: &ClubId, s: &SavedSetup) -> Result<()> {
    formation_by_name(&s.formation).ok_or_else(|| FmError::Rule(format!("formação desconhecida: {}", s.formation)))?;
    if !s.tactics.is_valid() {
        return Err(FmError::Rule("tática fora de -2..=2".into()));
    }
    if s.xi.len() != 11 {
        return Err(FmError::Rule(format!("a escalação precisa de 11 titulares, veio {}", s.xi.len())));
    }
    if s.bench.len() > 7 {
        return Err(FmError::Rule("o banco tem no máximo 7 reservas".into()));
    }
    let all: Vec<&PlayerId> = s.xi.iter().chain(&s.bench).collect();
    if all.iter().collect::<HashSet<_>>().len() != all.len() {
        return Err(FmError::Rule("jogador repetido na escalação".into()));
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for p in &all {
        let ok: i64 = tx.query_row("SELECT COUNT(*) FROM players WHERE id=?1 AND club_id=?2", params![p, club], |r| r.get(0))?;
        if ok != 1 {
            return Err(FmError::Rule(format!("o jogador {p} não pertence ao clube")));
        }
    }
    tx.execute("DELETE FROM lineup_slots WHERE club_id=?1", [club])?;
    for (i, p) in all.iter().enumerate() {
        tx.execute("INSERT INTO lineup_slots(club_id,slot,player_id) VALUES(?1,?2,?3)", params![club, i as i64, p])?;
    }
    let t = &s.tactics;
    tx.execute(
        "INSERT INTO club_setup(club_id,formation,mentality,pressing,def_line,tempo,width,style) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(club_id) DO UPDATE SET formation=excluded.formation,mentality=excluded.mentality,pressing=excluded.pressing,
           def_line=excluded.def_line,tempo=excluded.tempo,width=excluded.width,style=excluded.style",
        params![club, s.formation, t.mentality, t.pressing, t.def_line, t.tempo, t.width, t.style],
    )?;
    tx.commit()?;
    Ok(())
}

pub struct BuiltSetup {
    pub setup: TeamSetup,
    pub warnings: Vec<String>,
}

/// Monta a escalação do clube: a salva pelo usuário (reparada se alguém ficou indisponível) ou a automática.
pub fn build_setup(conn: &Connection, club: &ClubId) -> Result<BuiltSetup> {
    let name: String = conn.query_row("SELECT name FROM clubs WHERE id=?1", [club], |r| r.get(0))?;
    let squad = load_squad(conn, club)?;
    let mut warnings = vec![];
    let mut avail: Vec<PlayerCard> = squad.iter().filter(|m| m.available()).map(|m| m.card.clone()).collect();
    // sem jogadores suficientes: escala indisponíveis (os menos lesionados), em condição ruim
    if avail.len() < 14 {
        let mut out: Vec<&SquadMember> = squad.iter().filter(|m| !m.available()).collect();
        out.sort_by_key(|m| m.injured_matches + m.suspended_matches);
        for m in out.into_iter().take(14 - avail.len()) {
            let mut c = m.card.clone();
            c.fitness = c.fitness.min(50.0);
            warnings.push(format!("{name}: {} ({}) escalado por falta de jogadores", c.name, m.unavailable_reason().unwrap_or("")));
            avail.push(c);
        }
    }
    if avail.len() < 11 {
        return Err(FmError::Rule(format!("{name} tem só {} jogadores", avail.len())));
    }
    let saved = get_setup(conn, club)?;
    let (formation, xi, bench, tactics) = match saved {
        Some(sv) => {
            let f = formation_by_name(&sv.formation).ok_or_else(|| FmError::Integrity(format!("formação salva inválida: {}", sv.formation)))?;
            let by_id: HashMap<&PlayerId, &PlayerCard> = avail.iter().map(|c| (&c.id, c)).collect();
            let mut slots: Vec<Option<PlayerCard>> = sv.xi.iter().map(|id| by_id.get(id).map(|c| (*c).clone())).collect();
            slots.resize(11, None);
            for (i, id) in sv.xi.iter().enumerate() {
                if slots[i].is_none() {
                    let who = squad.iter().find(|m| &m.card.id == id).map(|m| (m.card.name.clone(), m.unavailable_reason().unwrap_or("indisponível")));
                    if let Some((n, why)) = who {
                        warnings.push(format!("{name}: {n} {why}; escalação ajustada"));
                    }
                }
            }
            let mut used: HashSet<PlayerId> = slots.iter().flatten().map(|c| c.id.clone()).collect();
            for i in 0..11 {
                if slots[i].is_none() {
                    let best = avail.iter().filter(|c| !used.contains(&c.id))
                        .max_by(|a, b| effective(a, f.slots[i]).total_cmp(&effective(b, f.slots[i])))
                        .ok_or_else(|| FmError::Rule(format!("{name}: sem jogador para completar a escalação")))?;
                    used.insert(best.id.clone());
                    slots[i] = Some(best.clone());
                }
            }
            let xi: Vec<PlayerCard> = slots.into_iter().flatten().collect();
            let mut bench: Vec<PlayerCard> = sv.bench.iter().filter_map(|id| by_id.get(id).map(|c| (*c).clone())).filter(|c| !used.contains(&c.id)).collect();
            let mut rest: Vec<&PlayerCard> = avail.iter().filter(|c| !used.contains(&c.id) && !bench.iter().any(|b| b.id == c.id)).collect();
            rest.sort_by(|a, b| b.ability.total_cmp(&a.ability));
            if !bench.iter().any(|b| b.natural == Role::GK) {
                if let Some(gk) = rest.iter().position(|c| c.natural == Role::GK) {
                    if bench.len() < 7 {
                        bench.push(rest.remove(gk).clone());
                    }
                }
            }
            for c in rest {
                if bench.len() >= 7 {
                    break;
                }
                bench.push(c.clone());
            }
            (f, xi, bench, sv.tactics)
        }
        None => {
            let mut best: Option<(f64, &'static Formation, Vec<PlayerCard>, Vec<PlayerCard>)> = None;
            for f in FORMATIONS {
                let (xi, bench) = auto_lineup(&avail, &f.slots)?;
                let v = lineup_value(&xi, &f.slots);
                if best.as_ref().map_or(true, |b| v > b.0 + 1e-9) {
                    best = Some((v, f, xi, bench));
                }
            }
            let (_, f, xi, bench) = best.unwrap();
            (f, xi, bench, Tactics::NEUTRAL)
        }
    };
    validate(&xi, &bench)?;
    Ok(BuiltSetup { setup: TeamSetup { club_id: club.clone(), name, formation, lineup: xi, bench, tactics, ai: true }, warnings })
}

/// ID do evento derivado de (partida, sequência): único, permanente e reproduzível
/// (reabrir o save e refazer a rodada gera exatamente os mesmos registros).
pub fn event_id(match_id: &MatchId, seq: usize) -> String {
    let h = Sha256::digest(format!("evento|{match_id}|{seq}").as_bytes());
    let mut b: [u8; 16] = h[..16].try_into().unwrap();
    b[6] = (b[6] & 0x0F) | 0x50; // versão 5
    b[8] = (b[8] & 0x3F) | 0x80; // variante RFC 4122
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub fn match_seed(career_id: &str, match_id: &MatchId) -> u64 {
    let h = Sha256::digest(format!("{career_id}|{match_id}").as_bytes());
    u64::from_be_bytes(h[..8].try_into().unwrap())
}

#[derive(Debug, Clone)]
pub struct MatchSummary {
    pub match_id: MatchId,
    pub competition: String,
    pub round: i64,
    pub home_id: ClubId,
    pub away_id: ClubId,
    pub home: String,
    pub away: String,
    pub goals: [u32; 2],
    /// (minuto, lado, nome do autor)
    pub scorers: Vec<(u32, usize, String)>,
    pub involves_user: bool,
}

#[derive(Debug, Clone)]
pub struct RoundReport {
    pub date: Date,
    pub matches: Vec<MatchSummary>,
    pub warnings: Vec<String>,
}

/// Chamado na partida do usuário aos 45 minutos: recebe a partida em andamento e o lado do usuário (0 ou 1).
pub type HalftimeHook<'a> = &'a mut dyn FnMut(&mut MatchSim, usize);

struct Simulated {
    id: MatchId,
    home: ClubId,
    away: ClubId,
    formations: [&'static str; 2],
    outcome: MatchOutcome,
    summary: MatchSummary,
}

/// Joga todas as partidas da próxima data pendente.
pub fn play_next_round(conn: &mut Connection, user: Option<&ClubId>, mut hook: Option<HalftimeHook>) -> Result<RoundReport> {
    let career = meta_get(conn, "career_id")?.ok_or_else(|| FmError::Integrity("meta.career_id ausente".into()))?;
    let date: Option<String> = conn.query_row("SELECT MIN(match_date) FROM matches WHERE status='scheduled'", [], |r| r.get(0))?;
    let date = Date::parse(&date.ok_or_else(|| FmError::Rule("não há partidas pendentes".into()))?)?;
    let rows: Vec<(MatchId, String, i64, ClubId, ClubId, String, String)> = conn
        .prepare("SELECT m.id,c.name,m.round,m.home_club_id,m.away_club_id,h.name,a.name FROM matches m
                  JOIN competitions c ON c.id=m.competition_id JOIN clubs h ON h.id=m.home_club_id JOIN clubs a ON a.id=m.away_club_id
                  WHERE m.status='scheduled' AND m.match_date=?1 ORDER BY m.id")?
        .query_map([date.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
        .collect::<std::result::Result<_, _>>()?;

    let mut warnings = vec![];
    let mut sims: Vec<Simulated> = vec![];
    for (id, comp, round, home, away, hname, aname) in rows {
        let (mut h, mut a) = (build_setup(conn, &home)?, build_setup(conn, &away)?);
        warnings.extend(h.warnings.drain(..));
        warnings.extend(a.warnings.drain(..));
        let involves = user.map_or(false, |u| *u == home || *u == away);
        let user_side = if user == Some(&home) { 0 } else { 1 };
        let interactive = involves && hook.is_some();
        if interactive {
            if user_side == 0 { h.setup.ai = false } else { a.setup.ai = false }
        }
        let formations = [h.setup.formation.name, a.setup.formation.name];
        let names: HashMap<PlayerId, String> = h.setup.lineup.iter().chain(&h.setup.bench).chain(&a.setup.lineup).chain(&a.setup.bench)
            .map(|c| (c.id.clone(), c.name.clone())).collect();
        let mut sim = MatchSim::new(h.setup, a.setup, match_seed(&career, &id))?;
        if interactive {
            sim.play_until(45);
            if let Some(hk) = hook.as_mut() {
                hk(&mut sim, user_side);
            }
        }
        let outcome = sim.finish();
        let scorers = outcome.events.iter().filter(|e| e.kind == EventKind::Goal)
            .map(|e| (e.minute, e.side, names.get(&e.player).cloned().unwrap_or_default())).collect();
        let summary = MatchSummary { match_id: id.clone(), competition: comp, round, home_id: home.clone(), away_id: away.clone(),
                                     home: hname, away: aname, goals: outcome.goals, scorers, involves_user: involves };
        sims.push(Simulated { id, home, away, formations, outcome, summary });
    }

    // grava a rodada inteira ou nada
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for s in &sims {
        persist(&tx, s)?;
    }
    tx.execute("UPDATE game_state SET game_date=?1 WHERE id=1", [date.to_string()])?;
    tx.commit()?;
    Ok(RoundReport { date, matches: sims.into_iter().map(|s| s.summary).collect(), warnings })
}

fn persist(tx: &Transaction, s: &Simulated) -> Result<()> {
    let o = &s.outcome;
    let n = tx.execute(
        "UPDATE matches SET home_goals=?2,away_goals=?3,status='played' WHERE id=?1 AND status='scheduled'",
        params![s.id, o.goals[0], o.goals[1]],
    )?;
    if n != 1 {
        return Err(FmError::Rule(format!("partida {} já foi jogada ou não existe", s.id)));
    }
    let clubs = [&s.home, &s.away];
    for side in 0..2 {
        let t = &o.stats[side];
        tx.execute(
            "INSERT INTO match_team_stats(match_id,club_id,formation,possession,shots,shots_on_target,corners,fouls,yellow,red,injuries,subs)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![s.id, clubs[side], s.formations[side], t.possession_pct, t.shots, t.shots_on_target, t.corners, t.fouls, t.yellow, t.red, t.injuries, t.subs],
        )?;
    }
    for (seq, e) in o.events.iter().enumerate() {
        tx.execute(
            "INSERT INTO match_events(id,match_id,seq,minute,kind,club_id,player_id,other_player_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![event_id(&s.id, seq), s.id, seq as i64, e.minute, e.kind.as_str(), clubs[e.side], e.player, e.other],
        )?;
    }
    for p in &o.players {
        tx.execute(
            "INSERT INTO match_player_stats(match_id,player_id,club_id,started,minutes,goals,assists,shots,shots_on_target,yellow,red,rating_x10)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![s.id, p.id, clubs[p.side], p.started as i64, p.minutes, p.goals, p.assists, p.shots, p.shots_on_target, p.yellow, p.red, p.rating_x10],
        )?;
    }
    // estado dos jogadores: primeiro conta a rodada para quem estava de fora, depois aplica o que aconteceu nesta partida
    for c in clubs {
        tx.execute("INSERT INTO player_status(player_id) SELECT id FROM players WHERE club_id=?1 ON CONFLICT DO NOTHING", [c])?;
        tx.execute(
            "UPDATE player_status SET injured_matches=MAX(0,injured_matches-1), suspended_matches=MAX(0,suspended_matches-1)
             WHERE player_id IN (SELECT id FROM players WHERE club_id=?1)",
            [c],
        )?;
        tx.execute(
            "UPDATE player_status SET fitness=MIN(100, fitness+?3)
             WHERE player_id IN (SELECT id FROM players WHERE club_id=?1)
               AND player_id NOT IN (SELECT player_id FROM match_player_stats WHERE match_id=?2)",
            params![c, s.id, RECOVERY_RESTED],
        )?;
    }
    for p in &o.players {
        let fitness = (p.fatigue_end + RECOVERY_PLAYED).round().clamp(0.0, 100.0) as i64;
        let yellow_before: i64 = tx.query_row("SELECT yellow_cards FROM player_status WHERE player_id=?1", [&p.id], |r| r.get(0))?;
        let (yellow, suspend) = card_cycle(yellow_before, p.yellow as i64, p.red as i64);
        tx.execute(
            "UPDATE player_status SET fitness=?2, yellow_cards=?3, suspended_matches=suspended_matches+?4,
               injured_matches=MAX(injured_matches,?5) WHERE player_id=?1",
            params![p.id, fitness, yellow, suspend, p.injured_matches],
        )?;
    }
    Ok(())
}

/// Ciclo de cartões: devolve (amarelos acumulados depois, jogos de suspensão a somar).
/// Vermelho (inclusive o do segundo amarelo) = 1 jogo e zera o ciclo; o terceiro amarelo = 1 jogo.
pub fn card_cycle(yellow_before: i64, new_yellow: i64, red: i64) -> (i64, i64) {
    if red > 0 {
        return (0, 1);
    }
    let total = yellow_before + new_yellow;
    if total >= 3 { (total - 3, 1) } else { (total, 0) }
}

#[cfg(test)]
mod tests {
    use super::card_cycle;
    #[test]
    fn id_de_evento_e_deterministico_unico_e_valido() {
        use crate::ids::{LedgerId, MatchId};
        let m = MatchId::new();
        assert_eq!(super::event_id(&m, 3), super::event_id(&m, 3));
        assert_ne!(super::event_id(&m, 3), super::event_id(&m, 4));
        assert_ne!(super::event_id(&m, 3), super::event_id(&MatchId::new(), 3));
        assert!(LedgerId::parse(&super::event_id(&m, 0)).is_ok());
    }

    #[test]
    fn regra_de_cartoes() {
        assert_eq!(card_cycle(0, 0, 0), (0, 0));
        assert_eq!(card_cycle(0, 1, 0), (1, 0));
        assert_eq!(card_cycle(2, 0, 0), (2, 0), "não jogou ou não levou cartão: nada muda");
        assert_eq!(card_cycle(2, 1, 0), (0, 1), "terceiro amarelo: suspenso e ciclo recomeça");
        assert_eq!(card_cycle(1, 2, 0), (0, 1));
        assert_eq!(card_cycle(0, 2, 1), (0, 1), "dois amarelos na partida = vermelho");
        assert_eq!(card_cycle(2, 0, 1), (0, 1), "vermelho direto zera o ciclo");
        assert_eq!(card_cycle(2, 1, 1), (0, 1), "vermelho nunca soma duas suspensões");
    }
}

#[derive(Debug, Clone)]
pub struct ScorerRow {
    pub player_id: PlayerId,
    pub name: String,
    pub club: String,
    pub goals: i64,
    pub assists: i64,
}

/// Artilharia derivada das estatísticas das partidas (nunca armazenada).
pub fn top_scorers(conn: &Connection, competition: &CompetitionId, limit: usize) -> Result<Vec<ScorerRow>> {
    Ok(conn
        .prepare(
            "SELECT p.id,p.name,c.name,SUM(s.goals),SUM(s.assists) FROM match_player_stats s
             JOIN matches m ON m.id=s.match_id JOIN players p ON p.id=s.player_id JOIN clubs c ON c.id=s.club_id
             WHERE m.competition_id=?1 GROUP BY p.id HAVING SUM(s.goals)>0
             ORDER BY SUM(s.goals) DESC, SUM(s.assists) DESC, p.name, p.id LIMIT ?2",
        )?
        .query_map(params![competition, limit as i64], |r| Ok(ScorerRow { player_id: r.get(0)?, name: r.get(1)?, club: r.get(2)?, goals: r.get(3)?, assists: r.get(4)? }))?
        .collect::<std::result::Result<_, _>>()?)
}

pub fn set_user_club(conn: &Connection, club: &ClubId) -> Result<()> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM clubs WHERE id=?1", [club], |r| r.get(0))?;
    if n != 1 {
        return Err(FmError::Rule(format!("clube {club} inexistente")));
    }
    conn.execute("UPDATE clubs SET user_controlled=0 WHERE user_controlled=1", [])?;
    conn.execute("UPDATE clubs SET user_controlled=1 WHERE id=?1", [club])?;
    Ok(())
}

pub fn user_club(conn: &Connection) -> Result<Option<ClubId>> {
    Ok(conn.query_row("SELECT id FROM clubs WHERE user_controlled=1", [], |r| r.get(0)).optional()?)
}
