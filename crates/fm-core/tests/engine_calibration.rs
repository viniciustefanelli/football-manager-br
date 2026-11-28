mod engine_common;
use engine_common::*;
use fm_core::engine::Tactics;

fn show(label: &str, a: &Agg) {
    println!(
        "{label:<34} gols {:.2} ({:.2}x{:.2}) | V {:4.1}% E {:4.1}% D {:4.1}% | chutes {:.1}x{:.1} no alvo {:.1}x{:.1} | posse {:.0}x{:.0} | faltas {:.1} amarelos {:.2} verm {:.2} | escant {:.1} | lesões {:.2} subs {:.1} | 0x0 {:.1}%",
        a.total_goals(), a.avg(a.goals[0]), a.avg(a.goals[1]), a.pct(a.wins[0]), a.pct(a.draws), a.pct(a.wins[1]),
        a.avg(a.shots[0]), a.avg(a.shots[1]), a.avg(a.sot[0]), a.avg(a.sot[1]), a.avg(a.poss[0]), a.avg(a.poss[1]),
        a.avg(a.fouls[0] + a.fouls[1]) / 2.0, a.avg(a.yellow[0] + a.yellow[1]) / 2.0, a.avg(a.red[0] + a.red[1]), a.avg(a.corners[0] + a.corners[1]) / 2.0,
        a.avg(a.injuries), a.avg(a.subs) / 2.0, a.pct(a.zero_zero)
    );
}

#[test]
#[ignore]
fn calibracao_imprime_estatisticas() {
    let n = 6000;
    for (label, ha, aa) in [
        ("iguais 46 x 46", 46.0, 46.0), ("Δ4 (50 x 46)", 50.0, 46.0), ("Δ8 (52 x 44)", 52.0, 44.0),
        ("Δ12 (54 x 42)", 54.0, 42.0), ("Δ14 (55 x 41)", 55.0, 41.0),
    ] {
        let (sh, sa) = (squad(ha, 11), squad(aa, 22));
        let (h, a) = (setup("A", &sh, "4-4-2", Tactics::NEUTRAL), setup("B", &sa, "4-4-2", Tactics::NEUTRAL));
        show(label, &run(&h, &a, n, 1));
    }
}

fn t(m: i8, p: i8, d: i8, tp: i8, w: i8, s: i8) -> Tactics {
    Tactics { mentality: m, pressing: p, def_line: d, tempo: tp, width: w, style: s }
}

fn sq_fb(avg: f64, seed: u64, fb_delta: f64, cb_delta: f64) -> Vec<fm_core::engine::PlayerCard> {
    let mut s = squad(avg, seed);
    for p in s.iter_mut() {
        match p.natural {
            fm_core::engine::Role::LB | fm_core::engine::Role::RB => p.ability += fb_delta,
            fm_core::engine::Role::CB => p.ability += cb_delta,
            _ => {}
        }
    }
    s
}

#[test]
#[ignore]
fn calibracao_efeito_das_taticas() {
    let n = 8000;
    let (sa, sb) = (squad(46.0, 11), squad(46.0, 22));
    let base = setup("B", &sb, "4-4-2", Tactics::NEUTRAL);
    let line = |label: &str, tac: Tactics, opp: &fm_core::engine::TeamSetup| {
        let a = setup("A", &sa, "4-4-2", tac);
        let r = run(&a, opp, n, 5);
        println!(
            "{label:<30} A: gols {:.2} chutes {:.1} no alvo {:.1} posse {:.1} faltas {:.1} amar {:.2} cansaço {:.1} | B: gols {:.2} chutes {:.1} | saldo {:+.2}",
            r.avg(r.goals[0]), r.avg(r.shots[0]), r.avg(r.sot[0]), r.avg(r.poss[0]), r.avg(r.fouls[0]), r.avg(r.yellow[0]), r.avg(r.fatigue[0]),
            r.avg(r.goals[1]), r.avg(r.shots[1]), r.avg(r.goals[0] - r.goals[1])
        );
    };
    println!("--- A varia a tática; B neutro");
    line("neutro", Tactics::NEUTRAL, &base);
    line("mentalidade +2 (ofensivo)", t(2, 0, 0, 0, 0, 0), &base);
    line("mentalidade -2 (defensivo)", t(-2, 0, 0, 0, 0, 0), &base);
    line("pressão +2", t(0, 2, 0, 0, 0, 0), &base);
    line("pressão -2", t(0, -2, 0, 0, 0, 0), &base);
    line("ritmo +2", t(0, 0, 0, 2, 0, 0), &base);
    line("ritmo -2", t(0, 0, 0, -2, 0, 0), &base);
    line("linha alta +2", t(0, 0, 2, 0, 0, 0), &base);
    line("linha baixa -2", t(0, 0, -2, 0, 0, 0), &base);
    line("estilo posse +2", t(0, 0, 0, 0, 0, 2), &base);
    line("estilo contra-ataque -2", t(0, 0, 0, 0, 0, -2), &base);
    println!("--- largura contra laterais fracos (-12) x zagueiros fracos (-12)");
    let weak_fb = setup("B", &sq_fb(46.0, 22, -12.0, 0.0), "4-4-2", Tactics::NEUTRAL);
    let weak_cb = setup("B", &sq_fb(46.0, 22, 0.0, -12.0), "4-4-2", Tactics::NEUTRAL);
    line("pelos lados  vs laterais fracos", t(0, 0, 0, 0, 2, 0), &weak_fb);
    line("pelo meio    vs laterais fracos", t(0, 0, 0, 0, -2, 0), &weak_fb);
    line("pelos lados  vs zagueiros fracos", t(0, 0, 0, 0, 2, 0), &weak_cb);
    line("pelo meio    vs zagueiros fracos", t(0, 0, 0, 0, -2, 0), &weak_cb);
    println!("--- contra-ataque x posse, com o adversário de linha alta (+2) e baixa (-2)");
    let hi = setup("B", &sb, "4-4-2", t(0, 0, 2, 0, 0, 0));
    let lo = setup("B", &sb, "4-4-2", t(0, 0, -2, 0, 0, 0));
    line("contra-ataque vs linha ALTA", t(0, 0, 0, 0, 0, -2), &hi);
    line("posse         vs linha ALTA", t(0, 0, 0, 0, 0, 2), &hi);
    line("contra-ataque vs linha BAIXA", t(0, 0, 0, 0, 0, -2), &lo);
    line("posse         vs linha BAIXA", t(0, 0, 0, 0, 0, 2), &lo);
    println!("--- formações (A) contra 4-4-2 neutro");
    for f in ["4-4-2", "4-3-3", "4-2-3-1", "3-5-2", "4-5-1", "5-3-2", "3-4-3"] {
        let a = setup("A", &sa, f, Tactics::NEUTRAL);
        let r = run(&a, &base, n, 9);
        println!("{f:<10} A: gols {:.2} chutes {:.1} posse {:.1} | B: gols {:.2} chutes {:.1} | saldo {:+.2}", r.avg(r.goals[0]), r.avg(r.shots[0]), r.avg(r.poss[0]), r.avg(r.goals[1]), r.avg(r.shots[1]), r.avg(r.goals[0] - r.goals[1]));
    }
    println!("--- forma física: A com todo o elenco a 60% x 100%");
    let mut tired = sa.clone();
    for p in tired.iter_mut() { p.fitness = 60.0; }
    let r1 = run(&setup("A", &sa, "4-4-2", Tactics::NEUTRAL), &base, n, 13);
    let r2 = run(&setup("A", &tired, "4-4-2", Tactics::NEUTRAL), &base, n, 13);
    println!("100%: saldo {:+.2} vitórias {:.1}% | 60%: saldo {:+.2} vitórias {:.1}%", r1.avg(r1.goals[0] - r1.goals[1]), r1.pct(r1.wins[0]), r2.avg(r2.goals[0] - r2.goals[1]), r2.pct(r2.wins[0]));
}
