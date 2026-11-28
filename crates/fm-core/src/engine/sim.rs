//! Simulação minuto a minuto.
//!
//! Cada minuto: (1) a posse é sorteada pela força de meio-campo; (2) o time com a bola cria ou não
//! uma chance, comparando seu ataque (pelo meio ou pelos lados) com a defesa do adversário nesse
//! corredor; (3) a chance vira finalização bloqueada, para fora, defendida ou gol; (4) o time sem
//! a bola pode cometer falta (cartões); (5) lesões e cansaço. As táticas entram em pontos
//! diferentes dessa cadeia, cada uma com seu mecanismo (ver `docs/PHASE3.md`).
use super::lineup::{effective, energy, fit};
use super::*;
use crate::error::{FmError, Result};
use crate::rng::Rng;

// Constantes de calibração (ver tests/engine_calibration.rs).
pub(crate) const K_POSS: f64 = 1.0;
pub(crate) const GAMMA: f64 = 0.75;
pub(crate) const Q0: f64 = 0.235;
pub(crate) const DELTA: f64 = 0.5;
pub(crate) const HOME: f64 = 1.14;
const BASE_FOUL: f64 = 0.26;
const P_YELLOW: f64 = 0.18;
const P_DIRECT_RED: f64 = 0.003;
const P_INJURY: f64 = 0.0014;
const BASE_FATIGUE: f64 = 0.42;
const MAX_SUBS: u32 = 5;

fn w_mid(r: Role) -> f64 {
    match r { Role::GK => 0.10, Role::CB => 0.20, Role::LB | Role::RB => 0.30, Role::DM => 0.90, Role::CM => 1.0,
              Role::AM => 0.80, Role::LW | Role::RW => 0.30, Role::ST => 0.20 }
}
fn w_atk_c(r: Role) -> f64 {
    match r { Role::ST => 0.80, Role::AM => 0.70, Role::LW | Role::RW => 0.50, Role::CM => 0.30, Role::DM => 0.08,
              Role::LB | Role::RB => 0.05, Role::CB | Role::GK => 0.0 }
}
fn w_atk_w(r: Role) -> f64 {
    match r { Role::LW | Role::RW => 1.0, Role::LB | Role::RB => 0.45, Role::ST => 0.30, Role::AM => 0.30,
              Role::CM => 0.15, Role::DM | Role::CB | Role::GK => 0.0 }
}
fn w_def_c(r: Role) -> f64 {
    match r { Role::CB => 1.0, Role::DM => 0.65, Role::CM => 0.25, Role::LB | Role::RB => 0.25, Role::AM => 0.05,
              Role::ST | Role::LW | Role::RW => 0.03, Role::GK => 0.0 }
}
fn w_def_w(r: Role) -> f64 {
    match r { Role::LB | Role::RB => 1.0, Role::DM => 0.35, Role::CB => 0.30, Role::CM => 0.25, Role::LW | Role::RW => 0.20,
              Role::AM => 0.03, Role::ST | Role::GK => 0.0 }
}
fn w_shoot(r: Role) -> f64 {
    match r { Role::ST => 1.0, Role::LW | Role::RW => 0.60, Role::AM => 0.55, Role::CM => 0.25, Role::CB => 0.12,
              Role::DM | Role::LB | Role::RB => 0.08, Role::GK => 0.002 }
}
fn w_assist(r: Role) -> f64 {
    match r { Role::AM => 0.90, Role::LW | Role::RW => 0.90, Role::CM => 0.70, Role::LB | Role::RB => 0.50, Role::ST => 0.40,
              Role::DM => 0.30, Role::CB => 0.10, Role::GK => 0.01 }
}
fn w_foul(r: Role) -> f64 {
    match r { Role::DM => 1.4, Role::CB => 1.1, Role::CM => 1.1, Role::LB | Role::RB => 1.0, Role::AM => 0.7,
              Role::ST => 0.7, Role::LW | Role::RW => 0.6, Role::GK => 0.15 }
}

struct PState {
    card: PlayerCard,
    role: Role,
    stamina: f64,
    started: bool,
    in_min: u32,
    out_min: Option<u32>,
    goals: u32,
    assists: u32,
    shots: u32,
    sot: u32,
    yellow: u32,
    red: u32,
    injured_matches: u32,
}

struct Side {
    club: ClubId,
    norm: [f64; 5],
    profile: [f64; 5],
    tactics: Tactics,
    base_mentality: i8,
    ai: bool,
    players: Vec<PState>,
    pitch: Vec<usize>,
    bench: Vec<PlayerCard>,
    subs_used: u32,
    stats: TeamStats,
    poss_min: u32,
}

struct Str {
    mid: f64,
    atk_c: f64,
    atk_w: f64,
    def_c: f64,
    def_w: f64,
    gk: f64,
    pace: f64,
    stamina: f64,
}

pub struct MatchSim {
    rng: Rng,
    minute: u32,
    end_minute: u32,
    sides: [Side; 2],
    events: Vec<Event>,
    score: [u32; 2],
}

fn pick(rng: &mut Rng, w: &[f64]) -> usize {
    let tot: f64 = w.iter().sum();
    if tot <= 0.0 {
        return 0;
    }
    let mut x = rng.next_f64() * tot;
    for (i, v) in w.iter().enumerate() {
        if x < *v {
            return i;
        }
        x -= *v;
    }
    w.len() - 1
}

fn side_of(setup: TeamSetup) -> Result<Side> {
    super::lineup::validate(&setup.lineup, &setup.bench)?;
    if !setup.tactics.is_valid() {
        return Err(FmError::Rule("tática fora de -2..=2".into()));
    }
    let mut players = vec![];
    for (card, role) in setup.lineup.into_iter().zip(setup.formation.slots.iter()) {
        let stamina = card.fitness;
        players.push(PState { card, role: *role, stamina, started: true, in_min: 0, out_min: None, goals: 0, assists: 0,
                              shots: 0, sot: 0, yellow: 0, red: 0, injured_matches: 0 });
    }
    let pitch = (0..players.len()).collect();
    let slots = &setup.formation.slots;
    let norm = [
        slots.iter().map(|r| w_mid(*r)).sum(), slots.iter().map(|r| w_atk_c(*r)).sum(), slots.iter().map(|r| w_atk_w(*r)).sum(),
        slots.iter().map(|r| w_def_c(*r)).sum(), slots.iter().map(|r| w_def_w(*r)).sum(),
    ];
    Ok(Side { club: setup.club_id, norm, profile: setup.formation.profile, tactics: setup.tactics, base_mentality: setup.tactics.mentality, ai: setup.ai, players, pitch,
              bench: setup.bench, subs_used: 0, stats: TeamStats::default(), poss_min: 0 })
}

impl MatchSim {
    pub fn new(home: TeamSetup, away: TeamSetup, seed: u64) -> Result<MatchSim> {
        let mut rng = Rng::new(seed);
        let end_minute = 90 + rng.range(2, 6) as u32;
        Ok(MatchSim { rng, minute: 0, end_minute, sides: [side_of(home)?, side_of(away)?], events: vec![], score: [0, 0] })
    }

    pub fn minute(&self) -> u32 {
        self.minute
    }
    pub fn score(&self) -> [u32; 2] {
        self.score
    }
    pub fn is_finished(&self) -> bool {
        self.minute >= self.end_minute
    }
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn tactics(&self, side: usize) -> Tactics {
        self.sides[side].tactics
    }

    pub fn set_tactics(&mut self, side: usize, t: Tactics) -> Result<()> {
        if !t.is_valid() {
            return Err(FmError::Rule("tática fora de -2..=2".into()));
        }
        self.sides[side].tactics = t;
        self.sides[side].base_mentality = t.mentality;
        Ok(())
    }

    /// Jogadores em campo de um lado (id, nome, espaço, cansaço).
    pub fn on_pitch(&self, side: usize) -> Vec<(PlayerId, String, Role, f64)> {
        let s = &self.sides[side];
        s.pitch.iter().map(|&i| (s.players[i].card.id.clone(), s.players[i].card.name.clone(), s.players[i].role, s.players[i].stamina)).collect()
    }
    pub fn bench(&self, side: usize) -> Vec<(PlayerId, String, Role)> {
        self.sides[side].bench.iter().map(|c| (c.id.clone(), c.name.clone(), c.natural)).collect()
    }
    pub fn subs_left(&self, side: usize) -> u32 {
        MAX_SUBS - self.sides[side].subs_used
    }

    /// Substituição manual: `out` em campo, `inn` no banco, no mesmo espaço.
    pub fn substitute(&mut self, side: usize, out: &PlayerId, inn: &PlayerId) -> Result<()> {
        let s = &self.sides[side];
        if s.subs_used >= MAX_SUBS {
            return Err(FmError::Rule("limite de 5 substituições atingido".into()));
        }
        let pos = s.pitch.iter().position(|&i| &s.players[i].card.id == out).ok_or_else(|| FmError::Rule("jogador a sair não está em campo".into()))?;
        let bpos = s.bench.iter().position(|c| &c.id == inn).ok_or_else(|| FmError::Rule("jogador a entrar não está no banco".into()))?;
        self.do_sub(side, pos, bpos);
        Ok(())
    }

    fn do_sub(&mut self, side: usize, pitch_pos: usize, bench_pos: usize) {
        let minute = self.minute;
        let s = &mut self.sides[side];
        let out_idx = s.pitch[pitch_pos];
        let role = s.players[out_idx].role;
        s.players[out_idx].out_min = Some(minute);
        let card = s.bench.remove(bench_pos);
        let (out_id, in_id) = (s.players[out_idx].card.id.clone(), card.id.clone());
        let stamina = card.fitness;
        s.players.push(PState { card, role, stamina, started: false, in_min: minute, out_min: None, goals: 0, assists: 0, shots: 0, sot: 0,
                                yellow: 0, red: 0, injured_matches: 0 });
        s.pitch[pitch_pos] = s.players.len() - 1;
        s.subs_used += 1;
        s.stats.subs += 1;
        self.events.push(Event { minute, kind: EventKind::Sub, side, player: out_id, other: Some(in_id) });
    }

    fn best_bench_for(&self, side: usize, role: Role) -> Option<(usize, f64)> {
        self.sides[side].bench.iter().enumerate()
            .map(|(i, c)| (i, effective(c, role)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn strengths(&self, i: usize) -> Str {
        let s = &self.sides[i];
        let (mut mid, mut ac, mut aw, mut dc, mut dw, mut gk) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        let (mut pace_n, mut stam) = (0.0_f64, 0.0_f64);
        for &pi in &s.pitch {
            let p = &s.players[pi];
            let base = p.card.ability * fit(p.card.natural, p.role) * energy(p.stamina);
            let t = |x: u8| if p.card.has(x) { 1.0 } else { 0.0 };
            mid += w_mid(p.role) * base * (1.0 + 0.03 * t(tr::PAS) + 0.03 * t(tr::ARM));
            ac += w_atk_c(p.role) * base * (1.0 + 0.04 * t(tr::FIN) + 0.02 * t(tr::DRI) + 0.02 * t(tr::ARM));
            aw += w_atk_w(p.role) * base * (1.0 + 0.04 * t(tr::CRU) + 0.03 * t(tr::CAB) + 0.02 * t(tr::DRI));
            dc += w_def_c(p.role) * base * (1.0 + 0.03 * t(tr::DES) + 0.03 * t(tr::MAR) + 0.015 * t(tr::CAB));
            dw += w_def_w(p.role) * base * (1.0 + 0.03 * t(tr::DES) + 0.03 * t(tr::MAR) + 0.02 * t(tr::VEL));
            if p.role == Role::GK {
                gk = base * (1.0 + 0.02 * (t(tr::REF) + t(tr::COL) + t(tr::DPE) + t(tr::SGO)));
            }
            if matches!(p.role, Role::ST | Role::LW | Role::RW | Role::AM) && p.card.has(tr::VEL) {
                pace_n += 1.0;
            }
            stam += p.stamina;
        }
        let n = s.pitch.len().max(1) as f64;
        Str {
            mid: mid / s.norm[0] * s.profile[0], atk_c: ac / s.norm[1] * s.profile[1], atk_w: aw / s.norm[2] * s.profile[2],
            def_c: dc / s.norm[3] * s.profile[3], def_w: dw / s.norm[4] * s.profile[4],
            gk: if gk > 0.0 { gk } else { 20.0 }, pace: (pace_n / 3.0).min(1.0), stamina: stam / n / 100.0,
        }
    }

    fn ai_manage(&mut self, side: usize) {
        let minute = self.minute;
        let diff = self.score[side] as i32 - self.score[1 - side] as i32;
        {
            let s = &mut self.sides[side];
            if !s.ai {
                return;
            }
            let mut m = s.base_mentality;
            if minute >= 70 && diff < 0 {
                m = (m + 1).min(2);
            }
            if minute >= 80 && diff > 0 {
                m = (m - 1).max(-2);
            }
            s.tactics.mentality = m;
        }
        let limit = if minute < 75 { 3 } else { MAX_SUBS };
        if minute >= 58 && minute % 5 == 0 && self.sides[side].subs_used < limit && !self.sides[side].bench.is_empty() {
            let s = &self.sides[side];
            let tired = s.pitch.iter().enumerate()
                .filter(|(_, &i)| s.players[i].role != Role::GK)
                .min_by(|a, b| s.players[*a.1].stamina.total_cmp(&s.players[*b.1].stamina));
            if let Some((pp, &i)) = tired {
                let p = &s.players[i];
                if p.stamina < 82.0 {
                    let cur = effective(&p.card, p.role) / energy(p.card.fitness) * energy(p.stamina);
                    if let Some((bi, eff)) = self.best_bench_for(side, p.role) {
                        if eff > cur * 0.93 && self.sides[side].bench[bi].natural != Role::GK {
                            self.do_sub(side, pp, bi);
                        }
                    }
                }
            }
        }
    }

    fn remove_from_pitch(&mut self, side: usize, pitch_pos: usize) {
        let minute = self.minute;
        let s = &mut self.sides[side];
        let idx = s.pitch.remove(pitch_pos);
        s.players[idx].out_min = Some(minute);
    }

    fn injury(&mut self, side: usize) {
        let s = &self.sides[side];
        if s.pitch.len() < 8 {
            return;
        }
        let w: Vec<f64> = s.pitch.iter().map(|&i| 30.0 + (100.0 - s.players[i].stamina)).collect();
        let pp = pick(&mut self.rng, &w);
        let idx = self.sides[side].pitch[pp];
        let r = self.rng.next_f64();
        let games = if r < 0.35 { 1 } else if r < 0.60 { 2 } else if r < 0.75 { 3 } else if r < 0.85 { 4 } else if r < 0.93 { 6 } else if r < 0.98 { 10 } else { 20 };
        let (pid, role) = (self.sides[side].players[idx].card.id.clone(), self.sides[side].players[idx].role);
        self.sides[side].players[idx].injured_matches = games;
        self.sides[side].stats.injuries += 1;
        self.events.push(Event { minute: self.minute, kind: EventKind::Injury, side, player: pid, other: None });
        // substituição forçada (também para o lado controlado pelo usuário)
        if self.sides[side].subs_used < MAX_SUBS && !self.sides[side].bench.is_empty() {
            let pick_gk = role == Role::GK;
            let cand = self.sides[side].bench.iter().enumerate()
                .filter(|(_, c)| !pick_gk || c.natural == Role::GK)
                .map(|(i, c)| (i, effective(c, role)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let cand = cand.or_else(|| self.best_bench_for(side, role));
            if let Some((bi, _)) = cand {
                self.do_sub(side, pp, bi);
                return;
            }
        }
        self.remove_from_pitch(side, pp);
    }

    fn foul(&mut self, culprit_side: usize, press_level: f64) {
        let minute = self.minute;
        self.sides[culprit_side].stats.fouls += 1;
        let s = &self.sides[culprit_side];
        let w: Vec<f64> = s.pitch.iter().map(|&i| {
            let p = &s.players[i];
            w_foul(p.role) * if p.card.has(tr::DES) || p.card.has(tr::MAR) { 1.2 } else { 1.0 } * if p.yellow >= 1 { 0.30 } else { 1.0 }
        }).collect();
        if w.is_empty() {
            return;
        }
        let pp = pick(&mut self.rng, &w);
        let idx = s.pitch[pp];
        let r = self.rng.next_f64();
        let pid = self.sides[culprit_side].players[idx].card.id.clone();
        if r < P_DIRECT_RED {
            self.sides[culprit_side].players[idx].red += 1;
            self.sides[culprit_side].stats.red += 1;
            self.events.push(Event { minute, kind: EventKind::Red, side: culprit_side, player: pid, other: None });
            self.remove_from_pitch(culprit_side, pp);
        } else if r < P_DIRECT_RED + P_YELLOW * (1.0 + 0.08 * press_level) {
            self.sides[culprit_side].players[idx].yellow += 1;
            self.sides[culprit_side].stats.yellow += 1;
            self.events.push(Event { minute, kind: EventKind::Yellow, side: culprit_side, player: pid.clone(), other: None });
            if self.sides[culprit_side].players[idx].yellow >= 2 {
                self.sides[culprit_side].players[idx].red += 1;
                self.sides[culprit_side].stats.red += 1;
                self.events.push(Event { minute, kind: EventKind::Red, side: culprit_side, player: pid, other: None });
                self.remove_from_pitch(culprit_side, pp);
            }
        }
    }

    /// Simula um minuto.
    pub fn step(&mut self) {
        if self.is_finished() {
            return;
        }
        self.minute += 1;
        self.ai_manage(0);
        self.ai_manage(1);
        let st = [self.strengths(0), self.strengths(1)];
        let tac = [self.sides[0].tactics, self.sides[1].tactics];
        let f = |v: i8| v as f64;

        // 1) posse
        let mid = |i: usize| {
            let o = 1 - i;
            st[i].mid * if i == 0 { HOME } else { 1.0 } * (1.0 + 0.045 * f(tac[i].style)) * (1.0 + 0.012 * f(tac[i].def_line))
                * (1.0 - 0.03 * f(tac[o].pressing) * st[o].stamina)
        };
        let (m0, m1) = (mid(0).powf(K_POSS), mid(1).powf(K_POSS));
        let h = if self.rng.next_f64() < m0 / (m0 + m1) { 0 } else { 1 };
        let o = 1 - h;
        self.sides[h].poss_min += 1;
        let (th, to) = (tac[h], tac[o]);

        // 2) chance
        let wmix = (f(th.width) + 2.0) / 4.0;
        let hf = |i: usize| if i == 0 { HOME } else { 1.0 };
        let atk = ((1.0 - wmix) * st[h].atk_c + wmix * st[h].atk_w) * hf(h) * (1.0 + 0.06 * f(th.mentality));
        let def = ((1.0 - wmix) * st[o].def_c + wmix * st[o].def_w) * hf(o) * (1.0 - 0.05 * f(to.mentality));
        let ratio = atk / def.max(1.0);
        let cs = (-f(th.style)).max(0.0) / 2.0;
        // contra-ataque: pouco valor-base, rende de verdade com espaço atrás da linha adversária
        // (linha alta), com velocidade nos atacantes e contra quem fica com a bola
        let counter = 1.0 + 0.10 * cs * (0.1 + 0.8 * st[h].pace + 0.45 * f(to.def_line).max(0.0) + 0.20 * f(to.style).max(0.0));
        // estilo é uma troca: posse dá mais bola mas jogada lenta (menos eficiente); contra-ataque abre mão da bola
        let eff_style = 1.0 - 0.03 * f(th.style).max(0.0) - 0.015 * f(th.style).min(0.0);
        let line = 1.0 - 0.035 * f(to.def_line);
        let tempo = 1.0 + 0.07 * (f(th.tempo) + f(to.tempo)) / 2.0;
        let press = 1.0 - 0.02 * f(to.pressing) * st[o].stamina;
        let q = (Q0 * ratio.powf(GAMMA) * counter * eff_style * line * tempo * press).clamp(0.02, 0.8);

        if self.rng.next_f64() < q {
            self.chance(h, o, &st, ratio, cs, wmix);
        } else if self.rng.next_f64() < 0.060 * ratio.sqrt() {
            self.sides[h].stats.corners += 1;
        }

        // 3) falta do time sem a bola
        let foul_p = BASE_FOUL * (1.0 + 0.14 * f(to.pressing)) * (1.0 + 0.05 * (f(th.tempo) + f(to.tempo)) / 2.0);
        if self.rng.next_f64() < foul_p {
            self.foul(o, f(to.pressing));
        }

        // 4) lesões
        for side in 0..2 {
            let p = P_INJURY * (1.0 + 0.10 * f(tac[side].tempo) + 0.10 * f(tac[side].pressing));
            if self.rng.next_f64() < p {
                self.injury(side);
            }
        }

        // 5) cansaço
        for side in 0..2 {
            let t = self.sides[side].tactics;
            let mult = 1.0 + 0.10 * f(t.tempo) + 0.12 * f(t.pressing) + 0.03 * f(t.def_line).abs();
            let s = &mut self.sides[side];
            for &i in &s.pitch.clone() {
                let p = &mut s.players[i];
                let role_f = match p.role { Role::GK => 0.15, Role::CM | Role::DM | Role::AM => 1.1, Role::LW | Role::RW | Role::LB | Role::RB => 1.05, _ => 1.0 };
                let age_f = if p.card.age >= 33 { 1.1 } else { 1.0 };
                let res_f = if p.card.has(tr::RES) { 0.93 } else { 1.0 };
                p.stamina = (p.stamina - BASE_FATIGUE * mult * role_f * age_f * res_f).max(0.0);
            }
        }
    }

    fn chance(&mut self, h: usize, o: usize, st: &[Str; 2], ratio: f64, cs: f64, wmix: f64) {
        let minute = self.minute;
        let side = &self.sides[h];
        // quem finaliza
        let shooters: Vec<f64> = side.pitch.iter().map(|&i| {
            let p = &side.players[i];
            let base = p.card.ability * fit(p.card.natural, p.role) * energy(p.stamina);
            w_shoot(p.role) * (base / 50.0).powi(2) * (1.0 + 0.25 * if p.card.has(tr::FIN) { 1.0 } else { 0.0 })
                * if wmix > 0.5 && p.card.has(tr::CAB) { 1.1 } else { 1.0 }
        }).collect();
        let sp = pick(&mut self.rng, &shooters);
        let sidx = self.sides[h].pitch[sp];
        let fin = {
            let p = &self.sides[h].players[sidx];
            p.card.ability * fit(p.card.natural, p.role) * energy(p.stamina) * (1.0 + 0.04 * if p.card.has(tr::FIN) { 1.0 } else { 0.0 })
        };
        self.sides[h].players[sidx].shots += 1;
        self.sides[h].stats.shots += 1;

        let r = self.rng.next_f64();
        let (p_block, p_off) = (0.20, 0.38);
        if r < p_block {
            if self.rng.next_f64() < 0.45 {
                self.sides[h].stats.corners += 1;
            }
            return;
        }
        if r < p_block + p_off {
            if self.rng.next_f64() < 0.12 {
                self.sides[h].stats.corners += 1;
            }
            return;
        }
        self.sides[h].players[sidx].sot += 1;
        self.sides[h].stats.shots_on_target += 1;
        let p_goal = (0.30 * (fin / st[o].gk.max(1.0)).powf(DELTA) * (1.0 + 0.04 * cs)).clamp(0.03, 0.85);
        let _ = ratio;
        if self.rng.next_f64() < p_goal {
            // assistência em 72% dos gols
            let mut assister: Option<PlayerId> = None;
            let mut a_idx: Option<usize> = None;
            if self.rng.next_f64() < 0.72 {
                let side = &self.sides[h];
                let w: Vec<f64> = side.pitch.iter().enumerate().map(|(k, &i)| {
                    if k == sp {
                        return 0.0;
                    }
                    let p = &side.players[i];
                    let base = p.card.ability * fit(p.card.natural, p.role) * energy(p.stamina);
                    w_assist(p.role) * (base / 50.0).powf(1.5)
                        * (1.0 + 0.3 * if p.card.has(tr::PAS) || p.card.has(tr::ARM) || p.card.has(tr::CRU) { 1.0 } else { 0.0 })
                }).collect();
                if w.iter().sum::<f64>() > 0.0 {
                    let ap = pick(&mut self.rng, &w);
                    let ai = self.sides[h].pitch[ap];
                    assister = Some(self.sides[h].players[ai].card.id.clone());
                    a_idx = Some(ai);
                }
            }
            if let Some(ai) = a_idx {
                self.sides[h].players[ai].assists += 1;
            }
            self.sides[h].players[sidx].goals += 1;
            self.score[h] += 1;
            let pid = self.sides[h].players[sidx].card.id.clone();
            self.events.push(Event { minute, kind: EventKind::Goal, side: h, player: pid, other: assister });
        } else if self.rng.next_f64() < 0.38 {
            self.sides[h].stats.corners += 1;
        }
    }

    pub fn play_until(&mut self, minute: u32) {
        while self.minute < minute && !self.is_finished() {
            self.step();
        }
    }

    pub fn play_to_end(&mut self) {
        while !self.is_finished() {
            self.step();
        }
    }

    pub fn finish(mut self) -> MatchOutcome {
        self.play_to_end();
        let total = self.end_minute;
        let mut lines = vec![];
        for side in 0..2 {
            let conceded = self.score[1 - side];
            let result = (self.score[side] as i32 - self.score[1 - side] as i32).signum();
            let s = &self.sides[side];
            for p in &s.players {
                let out = p.out_min.unwrap_or(total);
                let minutes = out.saturating_sub(p.in_min);
                let mut rating = 6.0 + 1.1 * p.goals as f64 + 0.7 * p.assists as f64 + 0.15 * p.sot as f64 - 0.2 * p.yellow as f64 - 1.2 * p.red as f64
                    + 0.35 * result as f64;
                if matches!(p.role, Role::GK | Role::CB | Role::LB | Role::RB) {
                    if conceded == 0 { rating += 0.4 } else if conceded >= 3 { rating -= 0.3 }
                }
                if minutes < 20 {
                    rating = 6.0 + (rating - 6.0) * 0.5;
                }
                lines.push(PlayerLine {
                    id: p.card.id.clone(), side, started: p.started, minutes, goals: p.goals, assists: p.assists, shots: p.shots,
                    shots_on_target: p.sot, yellow: p.yellow, red: p.red,
                    rating_x10: (rating.clamp(3.0, 10.0) * 10.0).round() as i32, injured_matches: p.injured_matches, fatigue_end: p.stamina,
                });
            }
        }
        let mut stats = [self.sides[0].stats.clone(), self.sides[1].stats.clone()];
        for i in 0..2 {
            stats[i].possession_pct = ((self.sides[i].poss_min as f64) * 100.0 / total as f64).round() as u32;
        }
        let _ = &self.sides[0].club;
        MatchOutcome { goals: self.score, events: self.events, stats, players: lines, minutes: total }
    }
}

/// Simula a partida inteira (substituições por cansaço feitas pelo motor nos lados `ai`).
pub fn simulate(home: TeamSetup, away: TeamSetup, seed: u64) -> Result<MatchOutcome> {
    Ok(MatchSim::new(home, away, seed)?.finish())
}
