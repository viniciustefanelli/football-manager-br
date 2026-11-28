mod engine_common;
use engine_common::*;
use fm_core::engine::lineup::{auto_lineup, effective, fit, lineup_value, validate};
use fm_core::engine::*;
use fm_core::ids::PlayerId;
use fm_core::rng::Rng;
use std::collections::{HashMap, HashSet};

fn random_tactics(rng: &mut Rng) -> Tactics {
    let mut r = || rng.range(-2, 2) as i8;
    Tactics { mentality: r(), pressing: r(), def_line: r(), tempo: r(), width: r(), style: r() }
}

fn random_setup(rng: &mut Rng, name: &str, ai: bool) -> TeamSetup {
    let avg = 38.0 + rng.range(0, 20) as f64;
    let mut sq = squad(avg, rng.next_u64());
    for p in sq.iter_mut() {
        p.fitness = 50.0 + rng.range(0, 50) as f64;
    }
    let f = FORMATIONS[rng.range(0, FORMATIONS.len() as i64 - 1) as usize].name;
    let mut s = setup(name, &sq, f, random_tactics(rng));
    s.ai = ai;
    s
}

#[test]
fn invariantes_valem_em_tres_mil_partidas_aleatorias() {
    let mut rng = Rng::new(2024);
    for k in 0..3000u64 {
        let (h, a) = (random_setup(&mut rng, "H", k % 5 != 0), random_setup(&mut rng, "A", k % 7 != 0));
        let ids: Vec<Vec<PlayerId>> = [&h, &a].iter().map(|s| s.lineup.iter().chain(&s.bench).map(|c| c.id.clone()).collect()).collect();
        let o = simulate(h, a, rng.next_u64()).unwrap();
        let total = o.minutes;
        assert!((92..=96).contains(&total), "duração {total}");
        // eventos em ordem cronológica
        assert!(o.events.windows(2).all(|w| w[0].minute <= w[1].minute), "partida {k}: eventos fora de ordem");
        for side in 0..2usize {
            let ev = |kind: EventKind| o.events.iter().filter(|e| e.side == side && e.kind == kind).count() as u32;
            let lines: Vec<&PlayerLine> = o.players.iter().filter(|p| p.side == side).collect();
            assert_eq!(ev(EventKind::Goal), o.goals[side], "partida {k}: eventos de gol x placar");
            assert_eq!(lines.iter().map(|p| p.goals).sum::<u32>(), o.goals[side], "partida {k}: gols dos jogadores x placar");
            let assisted = o.events.iter().filter(|e| e.side == side && e.kind == EventKind::Goal && e.other.is_some()).count() as u32;
            assert_eq!(lines.iter().map(|p| p.assists).sum::<u32>(), assisted);
            let st = &o.stats[side];
            assert_eq!(lines.iter().map(|p| p.shots).sum::<u32>(), st.shots);
            assert_eq!(lines.iter().map(|p| p.shots_on_target).sum::<u32>(), st.shots_on_target);
            assert!(st.shots >= st.shots_on_target && st.shots_on_target >= o.goals[side], "partida {k}: finalizações incoerentes");
            assert_eq!(ev(EventKind::Yellow), st.yellow);
            assert_eq!(ev(EventKind::Red), st.red);
            assert_eq!(ev(EventKind::Injury), st.injuries);
            assert_eq!(ev(EventKind::Sub), st.subs);
            assert!(st.subs <= 5, "mais de 5 substituições");
            assert_eq!(lines.iter().filter(|p| p.started).count(), 11);
            assert!(lines.len() <= 16);
            // todos os jogadores da partida são do próprio elenco, sem repetir
            let mine: HashSet<&PlayerId> = ids[side].iter().collect();
            assert!(lines.iter().all(|p| mine.contains(&p.id)));
            let uniq: HashSet<&PlayerId> = lines.iter().map(|p| &p.id).collect();
            assert_eq!(uniq.len(), lines.len());
            for p in &lines {
                assert!(p.minutes <= total, "minutos {} > duração {total}", p.minutes);
                assert!((30..=100).contains(&p.rating_x10), "nota {}", p.rating_x10);
                assert!((0.0..=100.0).contains(&p.fatigue_end));
                if p.yellow >= 2 {
                    assert!(p.red >= 1, "segundo amarelo sem vermelho");
                }
                let own_red = o.events.iter().filter(|e| e.kind == EventKind::Red && e.player == p.id).count() as u32;
                assert_eq!(own_red, p.red);
                let inj = o.events.iter().any(|e| e.kind == EventKind::Injury && e.player == p.id);
                assert_eq!(inj, p.injured_matches > 0, "lesão registrada só com evento de lesão");
            }
        }
        // ninguém atua depois de expulso, de lesionado ou de substituído; ninguém atua antes de entrar
        let mut gone: HashMap<&PlayerId, u32> = HashMap::new();
        let mut entered: HashMap<&PlayerId, u32> = HashMap::new();
        for e in &o.events {
            match e.kind {
                EventKind::Red => { gone.entry(&e.player).or_insert(e.minute); }
                EventKind::Sub => {
                    gone.entry(&e.player).or_insert(e.minute);
                    entered.insert(e.other.as_ref().unwrap(), e.minute);
                }
                _ => {}
            }
        }
        for e in &o.events {
            if matches!(e.kind, EventKind::Goal | EventKind::Yellow) {
                if let Some(m) = gone.get(&e.player) {
                    assert!(e.minute <= *m, "partida {k}: evento depois da saída do jogador");
                }
                if let Some(m) = entered.get(&e.player) {
                    assert!(e.minute >= *m, "partida {k}: evento antes da entrada do jogador");
                }
            }
        }
        let poss: u32 = o.stats[0].possession_pct + o.stats[1].possession_pct;
        assert!((99..=101).contains(&poss), "posse soma {poss}");
    }
}

#[test]
fn mesma_semente_mesmo_resultado_sementes_diferentes_resultados_diferentes() {
    let mut rng = Rng::new(7);
    let (h, a) = (random_setup(&mut rng, "H", true), random_setup(&mut rng, "A", true));
    let sig = |o: &MatchOutcome| format!("{:?}|{:?}|{:?}", o.goals, o.events.iter().map(|e| (e.minute, e.kind.as_str(), e.side)).collect::<Vec<_>>(), o.stats);
    let (x, y) = (simulate(h.clone(), a.clone(), 42).unwrap(), simulate(h.clone(), a.clone(), 42).unwrap());
    assert_eq!(sig(&x), sig(&y));
    assert_eq!(x.players.iter().map(|p| p.rating_x10).collect::<Vec<_>>(), y.players.iter().map(|p| p.rating_x10).collect::<Vec<_>>());
    let distintos: HashSet<String> = (0..30).map(|s| sig(&simulate(h.clone(), a.clone(), s).unwrap())).collect();
    assert!(distintos.len() >= 25, "sementes diferentes deveriam dar partidas diferentes ({})", distintos.len());
}

#[test]
fn entradas_invalidas_sao_recusadas() {
    let sq = squad(46.0, 1);
    let ok = setup("A", &sq, "4-4-2", Tactics::NEUTRAL);
    let mut tatica_ruim = ok.clone();
    tatica_ruim.tactics.pressing = 3;
    assert!(simulate(tatica_ruim, ok.clone(), 1).is_err());
    let mut dez = ok.clone();
    dez.lineup.pop();
    assert!(simulate(dez, ok.clone(), 1).is_err());
    let mut repetido = ok.clone();
    repetido.lineup[1] = repetido.lineup[0].clone();
    assert!(simulate(repetido, ok.clone(), 1).is_err());
    let mut banco_demais = ok.clone();
    banco_demais.bench = sq.iter().take(8).cloned().collect();
    assert!(simulate(banco_demais, ok.clone(), 1).is_err());
    let mut dentro_e_no_banco = ok.clone();
    dentro_e_no_banco.bench[0] = dentro_e_no_banco.lineup[3].clone();
    assert!(simulate(dentro_e_no_banco, ok, 1).is_err());
}

#[test]
fn intervalo_trocas_e_mudanca_de_tatica_funcionam_pela_api() {
    let (sa, sb) = (squad(46.0, 11), squad(46.0, 22));
    let mut h = setup("A", &sa, "4-4-2", Tactics::NEUTRAL);
    h.ai = false;
    let a = setup("B", &sb, "4-4-2", Tactics::NEUTRAL);
    let mut sim = MatchSim::new(h, a, 99).unwrap();
    sim.play_until(45);
    assert_eq!(sim.minute(), 45);
    assert!(!sim.is_finished());
    // tática inválida é recusada; válida entra em vigor
    assert!(sim.set_tactics(0, Tactics { mentality: 5, ..Tactics::NEUTRAL }).is_err());
    sim.set_tactics(0, Tactics { mentality: 2, ..Tactics::NEUTRAL }).unwrap();
    assert_eq!(sim.tactics(0).mentality, 2);
    // substituições manuais
    let (campo, banco) = (sim.on_pitch(0), sim.bench(0));
    let (out, inn) = (campo.iter().find(|p| p.2 != Role::GK).unwrap().0.clone(), banco[0].0.clone());
    assert!(sim.substitute(0, &PlayerId::new(), &inn).is_err(), "quem sai precisa estar em campo");
    assert!(sim.substitute(0, &out, &PlayerId::new()).is_err(), "quem entra precisa estar no banco");
    assert!(sim.substitute(0, &banco[0].0, &inn).is_err(), "reserva não pode sair");
    sim.substitute(0, &out, &inn).unwrap();
    assert!(sim.on_pitch(0).iter().any(|p| p.0 == inn) && !sim.on_pitch(0).iter().any(|p| p.0 == out));
    assert!(sim.substitute(0, &inn, &out).is_err(), "quem saiu não volta (está fora do banco)");
    let left = sim.subs_left(0);
    assert_eq!(left, 4);
    let o = sim.finish();
    let entrou = o.players.iter().find(|p| p.id == inn).unwrap();
    let saiu = o.players.iter().find(|p| p.id == out).unwrap();
    assert!(!entrou.started && entrou.minutes <= o.minutes - 45 + 1);
    assert!(saiu.started && saiu.minutes <= 46);
    assert!(o.events.iter().any(|e| e.kind == EventKind::Sub && e.player == out && e.other.as_ref() == Some(&inn) && e.minute == 45));
}

#[test]
fn limite_de_cinco_substituicoes() {
    let (sa, sb) = (squad(46.0, 11), squad(46.0, 22));
    let mut h = setup("A", &sa, "4-4-2", Tactics::NEUTRAL);
    h.ai = false;
    let mut sim = MatchSim::new(h, setup("B", &sb, "4-4-2", Tactics::NEUTRAL), 5).unwrap();
    for _ in 0..5 {
        let out = sim.on_pitch(0).iter().find(|p| p.2 != Role::GK).unwrap().0.clone();
        let inn = sim.bench(0).iter().find(|p| p.2 != Role::GK).unwrap().0.clone();
        sim.substitute(0, &out, &inn).unwrap();
    }
    let out = sim.on_pitch(0).iter().find(|p| p.2 != Role::GK).unwrap().0.clone();
    let inn = sim.bench(0)[0].0.clone();
    assert!(sim.substitute(0, &out, &inn).is_err());
}

#[test]
fn mudar_a_mentalidade_no_intervalo_muda_o_segundo_tempo() {
    let (sa, sb) = (squad(46.0, 11), squad(46.0, 22));
    let (mut com, mut sem) = (0.0, 0.0);
    let n = 4000;
    for k in 0..n {
        let mk = || {
            let mut h = setup("A", &sa, "4-4-2", Tactics::NEUTRAL);
            h.ai = false;
            MatchSim::new(h, setup("B", &sb, "4-4-2", Tactics::NEUTRAL), k).unwrap()
        };
        let (mut a, mut b) = (mk(), mk());
        a.play_until(45);
        a.set_tactics(0, Tactics { mentality: 2, ..Tactics::NEUTRAL }).unwrap();
        com += a.finish().stats[0].shots as f64;
        b.play_until(45);
        sem += b.finish().stats[0].shots as f64;
    }
    assert!((com - sem) / n as f64 > 0.25, "ofensiva no intervalo: +{:.2} finalizações", (com - sem) / n as f64);
}

#[test]
fn escalacao_automatica_e_valida_otima_localmente_e_melhor_que_aleatoria() {
    let sq = squad(46.0, 33);
    for f in FORMATIONS {
        let (xi, bench) = auto_lineup(&sq, &f.slots).unwrap();
        validate(&xi, &bench).unwrap();
        assert_eq!(xi.len(), 11);
        assert_eq!(xi[0].natural, Role::GK, "{}: goleiro no gol", f.name);
        assert!(bench.iter().any(|p| p.natural == Role::GK), "{}: goleiro reserva no banco", f.name);
        assert!(bench.len() <= 7);
        let best = lineup_value(&xi, &f.slots);
        // nenhuma troca entre dois espaços melhora, e nenhum reserva melhora um espaço
        for i in 0..11 {
            for j in (i + 1)..11 {
                assert!(effective(&xi[j], f.slots[i]) + effective(&xi[i], f.slots[j]) <= effective(&xi[i], f.slots[i]) + effective(&xi[j], f.slots[j]) + 1e-9);
            }
            for r in &bench {
                assert!(effective(r, f.slots[i]) <= effective(&xi[i], f.slots[i]) + 1e-9, "{}: reserva melhor que titular", f.name);
            }
        }
        // melhor que 3000 escalações aleatórias
        let mut rng = Rng::new(5);
        for _ in 0..3000 {
            let mut idx: Vec<usize> = (0..sq.len()).collect();
            for k in (1..idx.len()).rev() {
                idx.swap(k, rng.range(0, k as i64) as usize);
            }
            let rnd: Vec<PlayerCard> = idx[..11].iter().map(|&k| sq[k].clone()).collect();
            assert!(lineup_value(&rnd, &f.slots) <= best + 1e-9);
        }
    }
    assert!(auto_lineup(&sq[..10], &FORMATIONS[0].slots).is_err(), "menos de 11 jogadores");
}

#[test]
fn adaptacao_de_posicao_e_forma_fisica() {
    for a in Role::ALL_ROLES {
        assert_eq!(fit(a, a), 1.0);
        for b in Role::ALL_ROLES {
            if a != b {
                assert!(fit(a, b) < 1.0 && fit(a, b) > 0.0);
            }
        }
    }
    assert!(fit(Role::ST, Role::GK) < 0.2 && fit(Role::GK, Role::ST) < 0.2);
    let mut c = squad(50.0, 1).remove(5);
    c.fitness = 100.0;
    let cheio = effective(&c, c.natural);
    c.fitness = 50.0;
    assert!(effective(&c, c.natural) < cheio * 0.95);
}

trait AllRoles {
    const ALL_ROLES: [Role; 10];
}
impl AllRoles for Role {
    const ALL_ROLES: [Role; 10] = [Role::GK, Role::CB, Role::LB, Role::RB, Role::DM, Role::CM, Role::AM, Role::LW, Role::RW, Role::ST];
}
