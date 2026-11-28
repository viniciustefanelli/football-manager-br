#![allow(dead_code)]
use fm_core::engine::lineup::auto_lineup;
use fm_core::engine::*;
use fm_core::ids::{ClubId, PlayerId};
use fm_core::rng::Rng;

/// Elenco sintético de 24 jogadores com a distribuição de posições do Brasfoot (GK, LB, RB, CB, CM, ST).
/// `avg` é a habilidade média na escala do jogo (Série A real: 40 a 55).
pub fn squad(avg: f64, seed: u64) -> Vec<PlayerCard> {
    let mut rng = Rng::new(seed);
    let shape = [
        Role::GK, Role::GK, Role::GK, Role::CB, Role::CB, Role::CB, Role::CB, Role::CB, Role::LB, Role::LB, Role::RB, Role::RB,
        Role::CM, Role::CM, Role::CM, Role::CM, Role::CM, Role::CM, Role::CM, Role::CM, Role::ST, Role::ST, Role::ST, Role::ST, Role::ST,
    ];
    shape.iter().enumerate().map(|(i, r)| {
        let tpool: &[u8] = match r {
            Role::GK => &[0, 1, 2, 3],
            Role::CB => &[5, 7, 10, 12],
            Role::LB | Role::RB => &[6, 7, 10, 13, 11],
            Role::CM => &[4, 7, 8, 10, 11, 12],
            _ => &[5, 8, 9, 9, 13],
        };
        let t1 = tpool[rng.range(0, tpool.len() as i64 - 1) as usize];
        let t2 = tpool[rng.range(0, tpool.len() as i64 - 1) as usize];
        PlayerCard {
            id: PlayerId::new(), name: format!("J{i}"), natural: *r, ability: avg + rng.range(-5, 5) as f64,
            traits: [Some(t1), Some(t2)], age: 20 + rng.range(0, 14) as i32, fitness: 100.0,
        }
    }).collect()
}

pub fn setup(name: &str, sq: &[PlayerCard], formation: &str, tactics: Tactics) -> TeamSetup {
    let f = formation_by_name(formation).unwrap();
    let (xi, bench) = auto_lineup(sq, &f.slots).unwrap();
    TeamSetup { club_id: ClubId::new(), name: name.into(), formation: f, lineup: xi, bench, tactics, ai: true }
}

#[derive(Default, Debug, Clone)]
pub struct Agg {
    pub n: f64,
    pub goals: [f64; 2],
    pub wins: [f64; 2],
    pub draws: f64,
    pub shots: [f64; 2],
    pub sot: [f64; 2],
    pub poss: [f64; 2],
    pub fouls: [f64; 2],
    pub yellow: [f64; 2],
    pub red: [f64; 2],
    pub corners: [f64; 2],
    pub injuries: f64,
    pub subs: f64,
    pub zero_zero: f64,
    pub goals_sq: f64,
    /// Cansaço médio (stamina ao fim) dos titulares de cada lado.
    pub fatigue: [f64; 2],
}

impl Agg {
    pub fn avg(&self, v: f64) -> f64 {
        v / self.n
    }
    pub fn total_goals(&self) -> f64 {
        (self.goals[0] + self.goals[1]) / self.n
    }
    pub fn pct(&self, v: f64) -> f64 {
        100.0 * v / self.n
    }
}

pub fn run(home: &TeamSetup, away: &TeamSetup, n: u64, seed0: u64) -> Agg {
    let mut a = Agg::default();
    for k in 0..n {
        let o = simulate(home.clone(), away.clone(), seed0 + k * 7919).unwrap();
        a.n += 1.0;
        let g = o.goals;
        for i in 0..2 {
            a.goals[i] += g[i] as f64;
            a.shots[i] += o.stats[i].shots as f64;
            a.sot[i] += o.stats[i].shots_on_target as f64;
            a.poss[i] += o.stats[i].possession_pct as f64;
            a.fouls[i] += o.stats[i].fouls as f64;
            a.yellow[i] += o.stats[i].yellow as f64;
            a.red[i] += o.stats[i].red as f64;
            a.corners[i] += o.stats[i].corners as f64;
            a.injuries += o.stats[i].injuries as f64;
            a.subs += o.stats[i].subs as f64;
        }
        if g[0] > g[1] { a.wins[0] += 1.0 } else if g[1] > g[0] { a.wins[1] += 1.0 } else { a.draws += 1.0 }
        if g[0] + g[1] == 0 { a.zero_zero += 1.0 }
        a.goals_sq += ((g[0] + g[1]) as f64).powi(2);
        for side in 0..2 {
            let st: Vec<f64> = o.players.iter().filter(|p| p.side == side && p.started).map(|p| p.fatigue_end).collect();
            a.fatigue[side] += st.iter().sum::<f64>() / st.len() as f64;
        }
    }
    a
}
