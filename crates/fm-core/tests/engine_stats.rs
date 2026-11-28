//! Testes estatísticos do motor: realismo dos números e efeito mensurável de cada tática.
//! Margens definidas a partir da calibração (ver engine_calibration.rs) com folga de vários desvios-padrão.
mod engine_common;
use engine_common::*;
use fm_core::engine::{Tactics, FORMATIONS};
use std::collections::HashSet;

fn tac(m: i8, p: i8, d: i8, t: i8, w: i8, s: i8) -> Tactics {
    Tactics { mentality: m, pressing: p, def_line: d, tempo: t, width: w, style: s }
}

#[test]
fn partida_entre_iguais_tem_numeros_realistas() {
    let (sa, sb) = (squad(46.0, 11), squad(46.0, 22));
    let r = run(&setup("A", &sa, "4-4-2", Tactics::NEUTRAL), &setup("B", &sb, "4-4-2", Tactics::NEUTRAL), 6000, 1);
    let rng = |name: &str, v: f64, lo: f64, hi: f64| assert!((lo..=hi).contains(&v), "{name} = {v:.3}, esperado em [{lo}, {hi}]");
    rng("gols por jogo", r.total_goals(), 2.45, 2.95);
    rng("vitória do mandante %", r.pct(r.wins[0]), 42.0, 51.0);
    rng("empates %", r.pct(r.draws), 22.0, 31.0);
    rng("vitória do visitante %", r.pct(r.wins[1]), 23.0, 33.0);
    rng("finalizações por time", (r.avg(r.shots[0]) + r.avg(r.shots[1])) / 2.0, 9.5, 14.5);
    rng("no alvo por time", (r.avg(r.sot[0]) + r.avg(r.sot[1])) / 2.0, 3.5, 6.2);
    rng("posse do mandante %", r.avg(r.poss[0]), 51.0, 56.0);
    rng("faltas por time", (r.avg(r.fouls[0]) + r.avg(r.fouls[1])) / 2.0, 10.0, 14.5);
    rng("amarelos por time", (r.avg(r.yellow[0]) + r.avg(r.yellow[1])) / 2.0, 1.7, 2.8);
    rng("vermelhos por jogo", r.avg(r.red[0] + r.red[1]), 0.10, 0.35);
    rng("escanteios por time", (r.avg(r.corners[0]) + r.avg(r.corners[1])) / 2.0, 3.8, 6.5);
    rng("lesões por jogo", r.avg(r.injuries), 0.12, 0.45);
    rng("substituições por time", r.avg(r.subs) / 2.0, 3.5, 5.0);
    rng("0 x 0 %", r.pct(r.zero_zero), 4.0, 11.0);
}

#[test]
fn favorito_vence_mais_mas_zebras_existem_e_a_diferenca_importa_gradualmente() {
    let mut win_home = vec![];
    for (ha, aa) in [(46.0, 46.0), (50.0, 46.0), (52.0, 44.0), (54.0, 42.0)] {
        let (sh, sa) = (squad(ha, 11), squad(aa, 22));
        let r = run(&setup("A", &sh, "4-4-2", Tactics::NEUTRAL), &setup("B", &sa, "4-4-2", Tactics::NEUTRAL), 6000, 3);
        win_home.push((r.pct(r.wins[0]), r.pct(r.wins[1])));
    }
    // monotônico: mais diferença, mais vitórias do favorito e menos zebras
    for w in win_home.windows(2) {
        assert!(w[1].0 > w[0].0 + 2.0, "vitórias do favorito deveriam subir: {win_home:?}");
        assert!(w[1].1 < w[0].1, "zebras deveriam cair: {win_home:?}");
    }
    let (fav, zebra) = win_home[3]; // 12 pontos de diferença, favorito em casa
    assert!((66.0..=80.0).contains(&fav), "favorito em casa com 12 pontos: {fav:.1}%");
    assert!(zebra >= 6.0, "a zebra precisa existir (>= 6%), veio {zebra:.1}%");
    // favorito FORA de casa vence menos
    let (sf, su) = (squad(54.0, 11), squad(42.0, 22));
    let r = run(&setup("U", &su, "4-4-2", Tactics::NEUTRAL), &setup("F", &sf, "4-4-2", Tactics::NEUTRAL), 6000, 4);
    assert!(r.pct(r.wins[1]) < fav - 3.0, "favorito fora ({:.1}%) deveria ganhar menos que em casa ({fav:.1}%)", r.pct(r.wins[1]));
    // fora de casa continua claramente favorito: vence muito mais que o azarão mandante
    assert!(r.pct(r.wins[1]) > r.pct(r.wins[0]) + 20.0, "favorito fora {:.1}% x azarão em casa {:.1}%", r.pct(r.wins[1]), r.pct(r.wins[0]));
}

struct Base {
    sa: Vec<fm_core::engine::PlayerCard>,
    sb: Vec<fm_core::engine::PlayerCard>,
}

fn base() -> Base {
    Base { sa: squad(46.0, 11), sb: squad(46.0, 22) }
}

fn exp(b: &Base, a: Tactics, opp: Tactics, n: u64) -> Agg {
    run(&setup("A", &b.sa, "4-4-2", a), &setup("B", &b.sb, "4-4-2", opp), n, 5)
}

#[test]
fn mentalidade_ofensiva_cria_chances_para_os_dois_lados_e_a_defensiva_reduz() {
    let b = base();
    let n = 8000;
    let neu = exp(&b, Tactics::NEUTRAL, Tactics::NEUTRAL, n);
    let atk = exp(&b, tac(2, 0, 0, 0, 0, 0), Tactics::NEUTRAL, n);
    let def = exp(&b, tac(-2, 0, 0, 0, 0, 0), Tactics::NEUTRAL, n);
    assert!(atk.avg(atk.shots[0]) > neu.avg(neu.shots[0]) + 0.7, "ofensiva: mais finalizações próprias");
    assert!(atk.avg(atk.shots[1]) > neu.avg(neu.shots[1]) + 0.4, "ofensiva: o adversário também finaliza mais (risco)");
    assert!(atk.avg(atk.goals[0]) > neu.avg(neu.goals[0]) + 0.06);
    assert!(atk.avg(atk.goals[1]) > neu.avg(neu.goals[1]) + 0.04);
    assert!(def.avg(def.shots[0]) < neu.avg(neu.shots[0]) - 0.8, "defensiva: menos finalizações próprias");
    assert!(def.avg(def.shots[1]) < neu.avg(neu.shots[1]) - 0.4, "defensiva: o adversário finaliza menos");
    assert!(def.avg(def.goals[0]) < neu.avg(neu.goals[0]) - 0.06);
    assert!(def.avg(def.goals[1]) < neu.avg(neu.goals[1]) - 0.02);
}

#[test]
fn pressao_alta_gera_faltas_cartoes_cansaco_e_incomoda_o_adversario() {
    let b = base();
    let n = 8000;
    let neu = exp(&b, Tactics::NEUTRAL, Tactics::NEUTRAL, n);
    let hi = exp(&b, tac(0, 2, 0, 0, 0, 0), Tactics::NEUTRAL, n);
    let lo = exp(&b, tac(0, -2, 0, 0, 0, 0), Tactics::NEUTRAL, n);
    assert!(hi.avg(hi.fouls[0]) > neu.avg(neu.fouls[0]) + 2.0, "pressão alta: mais faltas");
    assert!(hi.avg(hi.yellow[0]) > neu.avg(neu.yellow[0]) + 0.5, "pressão alta: mais amarelos");
    assert!(hi.avg(hi.fatigue[0]) < neu.avg(neu.fatigue[0]) - 4.0, "pressão alta: mais cansaço (fôlego menor)");
    assert!(hi.avg(hi.poss[0]) > neu.avg(neu.poss[0]) + 0.4, "pressão alta: mais posse");
    assert!(hi.avg(hi.shots[1]) < neu.avg(neu.shots[1]) - 0.2, "pressão alta: adversário finaliza menos");
    assert!(lo.avg(lo.fouls[0]) < neu.avg(neu.fouls[0]) - 2.0, "pressão baixa: menos faltas");
    assert!(lo.avg(lo.fatigue[0]) > neu.avg(neu.fatigue[0]) + 3.0, "pressão baixa: poupa fôlego");
}

#[test]
fn ritmo_acelerado_gera_mais_lances_para_os_dois_e_mais_desgaste() {
    let b = base();
    let n = 8000;
    let neu = exp(&b, Tactics::NEUTRAL, Tactics::NEUTRAL, n);
    let fast = exp(&b, tac(0, 0, 0, 2, 0, 0), Tactics::NEUTRAL, n);
    let slow = exp(&b, tac(0, 0, 0, -2, 0, 0), Tactics::NEUTRAL, n);
    let total = |a: &Agg| a.avg(a.shots[0] + a.shots[1]);
    assert!(total(&fast) > total(&neu) + 1.0 && total(&slow) < total(&neu) - 0.8, "ritmo muda o volume de jogo");
    assert!(fast.avg(fast.fatigue[0]) < neu.avg(neu.fatigue[0]) - 4.0, "ritmo alto cansa");
    assert!(slow.avg(slow.fatigue[0]) > neu.avg(neu.fatigue[0]) + 2.5, "ritmo baixo poupa");
}

#[test]
fn linha_defensiva_alta_protege_e_sobe_o_time_a_baixa_cede_chances() {
    let b = base();
    let n = 8000;
    let neu = exp(&b, Tactics::NEUTRAL, Tactics::NEUTRAL, n);
    let hi = exp(&b, tac(0, 0, 2, 0, 0, 0), Tactics::NEUTRAL, n);
    let lo = exp(&b, tac(0, 0, -2, 0, 0, 0), Tactics::NEUTRAL, n);
    assert!(hi.avg(hi.poss[0]) > neu.avg(neu.poss[0]) + 0.2, "linha alta: mais bola");
    assert!(hi.avg(hi.shots[1]) < neu.avg(neu.shots[1]) - 0.3, "linha alta: adversário finaliza menos");
    assert!(lo.avg(lo.shots[1]) > neu.avg(neu.shots[1]) + 0.4, "linha baixa: cede mais finalizações");
}

#[test]
fn estilo_posse_da_mais_bola_e_contra_ataque_rende_mais_contra_linha_alta() {
    let b = base();
    let n = 20000;
    let cnt = tac(0, 0, 0, 0, 0, -2);
    let pos = tac(0, 0, 0, 0, 0, 2);
    let (hi, lo) = (tac(0, 0, 2, 0, 0, 0), tac(0, 0, -2, 0, 0, 0));
    let (c_hi, p_hi) = (exp(&b, cnt, hi, n), exp(&b, pos, hi, n));
    let (c_lo, p_lo) = (exp(&b, cnt, lo, n), exp(&b, pos, lo, n));
    assert!(p_hi.avg(p_hi.poss[0]) > c_hi.avg(c_hi.poss[0]) + 3.0, "posse: bem mais bola que o contra-ataque");
    // a vantagem do contra-ataque sobre a posse (em gols marcados) é maior contra linha alta
    let gap_hi = c_hi.avg(c_hi.goals[0]) - p_hi.avg(p_hi.goals[0]);
    let gap_lo = c_lo.avg(c_lo.goals[0]) - p_lo.avg(p_lo.goals[0]);
    assert!(gap_hi > gap_lo + 0.05, "vantagem do contra-ataque: {gap_hi:.3} contra linha alta x {gap_lo:.3} contra linha baixa");
}

#[test]
fn jogo_pelos_lados_ou_pelo_meio_depende_de_onde_o_adversario_e_fraco() {
    let n = 8000;
    let sa = squad(46.0, 11);
    let weak = |fb: f64, cb: f64| {
        let mut s = squad(46.0, 22);
        for p in s.iter_mut() {
            match p.natural {
                fm_core::engine::Role::LB | fm_core::engine::Role::RB => p.ability += fb,
                fm_core::engine::Role::CB => p.ability += cb,
                _ => {}
            }
        }
        s
    };
    let (w_fb, w_cb) = (weak(-12.0, 0.0), weak(0.0, -12.0));
    let go = |w: i8, opp: &[fm_core::engine::PlayerCard]| {
        run(&setup("A", &sa, "4-4-2", tac(0, 0, 0, 0, w, 0)), &setup("B", opp, "4-4-2", Tactics::NEUTRAL), n, 5).avg_goals_for()
    };
    // (lados - meio) contra laterais fracos, menos (lados - meio) contra zagueiros fracos
    let diff_fb = go(2, &w_fb) - go(-2, &w_fb);
    let diff_cb = go(2, &w_cb) - go(-2, &w_cb);
    assert!(diff_fb - diff_cb > 0.08, "lados-meio: {diff_fb:.3} contra laterais fracos x {diff_cb:.3} contra zagueiros fracos");
}

trait GoalsFor {
    fn avg_goals_for(&self) -> f64;
}
impl GoalsFor for Agg {
    fn avg_goals_for(&self) -> f64 {
        self.avg(self.goals[0])
    }
}

#[test]
fn formacoes_sao_todas_distintas_e_mudam_o_resultado() {
    let sig: HashSet<Vec<String>> = FORMATIONS.iter().map(|f| {
        let mut v: Vec<String> = f.slots.iter().map(|r| r.as_str().to_string()).collect();
        v.sort();
        v
    }).collect();
    assert_eq!(sig.len(), FORMATIONS.len(), "há formações com o mesmo conjunto de posições (opção decorativa)");
    let profiles: HashSet<String> = FORMATIONS.iter().map(|f| format!("{:?}", f.profile)).collect();
    assert_eq!(profiles.len(), FORMATIONS.len());
    assert!(FORMATIONS.iter().all(|f| f.slots[0] == fm_core::engine::Role::GK));
    let b = base();
    let opp = setup("B", &b.sb, "4-4-2", Tactics::NEUTRAL);
    let saldo: Vec<f64> = FORMATIONS.iter().map(|f| {
        let r = run(&setup("A", &b.sa, f.name, Tactics::NEUTRAL), &opp, 8000, 9);
        r.avg(r.goals[0] - r.goals[1])
    }).collect();
    let (mx, mn) = (saldo.iter().cloned().fold(f64::MIN, f64::max), saldo.iter().cloned().fold(f64::MAX, f64::min));
    assert!(mx - mn > 0.06, "formações deveriam produzir saldos diferentes: {saldo:?}");
    assert!(mx - mn < 0.45, "formação não pode decidir o jogo sozinha: {saldo:?}");
}

#[test]
fn forma_fisica_ruim_derruba_o_desempenho() {
    let b = base();
    let mut tired = b.sa.clone();
    for p in tired.iter_mut() {
        p.fitness = 60.0;
    }
    let opp = setup("B", &b.sb, "4-4-2", Tactics::NEUTRAL);
    let ok = run(&setup("A", &b.sa, "4-4-2", Tactics::NEUTRAL), &opp, 8000, 13);
    let ruim = run(&setup("A", &tired, "4-4-2", Tactics::NEUTRAL), &opp, 8000, 13);
    assert!(ok.pct(ok.wins[0]) > ruim.pct(ruim.wins[0]) + 4.0, "{:.1}% x {:.1}%", ok.pct(ok.wins[0]), ruim.pct(ruim.wins[0]));
}
