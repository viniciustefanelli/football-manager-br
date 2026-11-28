mod common;
use common::*;
use fm_core::audit::audit;
use fm_core::competition::standings;
use fm_core::db::game_date;
use fm_core::engine::{formation_by_name, Tactics};
use fm_core::fingerprint::fingerprint;
use fm_core::ids::{ClubId, CompetitionId, PlayerId};
use fm_core::matchday::*;
use fm_core::save::SaveManager;
use fm_core::{season, transfer, FmError};
use rusqlite::Connection;
use std::collections::HashSet;

fn one_competition(c: &Connection) -> CompetitionId {
    c.query_row("SELECT id FROM competitions LIMIT 1", [], |r| r.get(0)).unwrap()
}

fn first_club(c: &Connection) -> ClubId {
    c.query_row("SELECT id FROM clubs ORDER BY id LIMIT 1", [], |r| r.get(0)).unwrap()
}

fn unavailable(c: &Connection) -> HashSet<PlayerId> {
    c.prepare("SELECT player_id FROM player_status WHERE injured_matches>0 OR suspended_matches>0").unwrap()
        .query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn temporada_inteira_com_o_motor_mantem_tudo_consistente_e_aplica_lesoes_e_suspensoes() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Motor", &spec(1, 10, 25));
    let comp = one_competition(&s.conn);
    let me = first_club(&s.conn);
    set_user_club(&s.conn, &me).unwrap();
    let (mut rounds, mut total_goals, mut ausentes_total, mut vermelhos, mut lesoes) = (0, 0i64, 0, 0, 0);
    let mut last_date = game_date(&s.conn).unwrap();
    loop {
        let fora_antes = unavailable(&s.conn);
        let rep = match play_next_round(&mut s.conn, Some(&me), None) {
            Ok(r) => r,
            Err(FmError::Rule(m)) if m.contains("não há partidas") => break,
            Err(e) => panic!("{e}"),
        };
        rounds += 1;
        assert_eq!(rep.matches.len(), 5, "10 clubes => 5 jogos por rodada");
        assert!(rep.date >= last_date, "datas não podem andar para trás");
        last_date = rep.date;
        assert_eq!(game_date(&s.conn).unwrap(), rep.date);
        assert!(audit(&s.conn).unwrap().is_ok(), "rodada {rounds}: {:?}", audit(&s.conn).unwrap().issues);
        // ninguém indisponível jogou
        let jogaram: HashSet<PlayerId> = s.conn.prepare("SELECT DISTINCT s.player_id FROM match_player_stats s JOIN matches m ON m.id=s.match_id WHERE m.match_date=?1").unwrap()
            .query_map([rep.date.to_string()], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
        assert!(fora_antes.is_disjoint(&jogaram), "rodada {rounds}: jogador lesionado ou suspenso entrou em campo");
        // quem levou vermelho ou se lesionou está indisponível a seguir
        let agora = unavailable(&s.conn);
        let reds: Vec<PlayerId> = s.conn.prepare("SELECT s.player_id FROM match_player_stats s JOIN matches m ON m.id=s.match_id WHERE m.match_date=?1 AND s.red>0").unwrap()
            .query_map([rep.date.to_string()], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
        for p in &reds { assert!(agora.contains(p), "expulso sem suspensão"); }
        vermelhos += reds.len();
        let inj: Vec<PlayerId> = s.conn.prepare("SELECT e.player_id FROM match_events e JOIN matches m ON m.id=e.match_id WHERE m.match_date=?1 AND e.kind='injury'").unwrap()
            .query_map([rep.date.to_string()], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
        for p in &inj { assert!(agora.contains(p), "lesionado sem afastamento"); }
        lesoes += inj.len();
        ausentes_total += agora.len();
        total_goals += rep.matches.iter().map(|m| (m.goals[0] + m.goals[1]) as i64).sum::<i64>();
    }
    assert_eq!(rounds, 18);
    assert!(vermelhos > 0 && lesoes > 0 && ausentes_total > 0, "a temporada deveria ter expulsões ({vermelhos}) e lesões ({lesoes})");
    // classificação x partidas x artilharia
    let tab = standings(&s.conn, &comp).unwrap();
    assert_eq!(tab.iter().map(|r| r.goals_for as i64).sum::<i64>(), total_goals);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played'"), 90);
    let art = top_scorers(&s.conn, &comp, 1000).unwrap();
    assert_eq!(art.iter().map(|a| a.goals).sum::<i64>(), total_goals, "artilharia deve somar os gols da liga");
    assert!(art.windows(2).all(|w| w[0].goals >= w[1].goals));
    let media = total_goals as f64 / 90.0;
    assert!((1.8..=3.6).contains(&media), "média de gols da liga: {media:.2}");
    // virada de temporada: pré-temporada recupera forma e cura lesões
    season::advance_season(&mut s.conn).unwrap();
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM player_status WHERE fitness<100 OR injured_matches>0 OR yellow_cards>0"), 0);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn reabrir_o_save_no_meio_da_temporada_e_continuar_da_exatamente_o_mesmo_resultado() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Reprodutível", &spec(1, 8, 25));
    let id = s.career_id().to_string();
    let me = first_club(&s.conn);
    for _ in 0..5 {
        play_next_round(&mut s.conn, Some(&me), None).unwrap();
    }
    s.save().unwrap();
    let f5 = fingerprint(&s.conn).unwrap();
    for _ in 0..5 {
        play_next_round(&mut s.conn, Some(&me), None).unwrap();
    }
    let f10 = fingerprint(&s.conn).unwrap();
    assert_ne!(f5, f10);
    s.close();

    let (mut s2, rep) = mgr.load(&id).unwrap();
    assert!(!rep.recovered_from_backup);
    assert_eq!(fingerprint(&s2.conn).unwrap(), f5, "o save restaura o estado da rodada 5 (forma, lesões, cartões e eventos incluídos)");
    for _ in 0..5 {
        play_next_round(&mut s2.conn, Some(&me), None).unwrap();
    }
    assert_eq!(fingerprint(&s2.conn).unwrap(), f10, "refazer as rodadas 6 a 10 dá EXATAMENTE o mesmo resultado");
}

#[test]
fn falha_no_meio_da_gravacao_desfaz_a_rodada_inteira() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Atômica", &spec(1, 8, 25));
    let me = first_club(&s.conn);
    let antes = fingerprint(&s.conn).unwrap();
    // explode depois de várias partidas já terem sido gravadas na transação
    s.conn.execute_batch(
        "CREATE TRIGGER boom BEFORE INSERT ON match_player_stats WHEN (SELECT COUNT(*) FROM match_player_stats) >= 70
         BEGIN SELECT RAISE(ABORT,'queda no meio da rodada'); END;").unwrap();
    assert!(play_next_round(&mut s.conn, Some(&me), None).is_err());
    assert_eq!(fingerprint(&s.conn).unwrap(), antes, "rodada falha não pode deixar rastro");
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played'"), 0);
    s.conn.execute_batch("DROP TRIGGER boom").unwrap();
    // e a mesma rodada funciona depois, com o resultado que sairia sem a falha
    let rep = play_next_round(&mut s.conn, Some(&me), None).unwrap();
    assert_eq!(rep.matches.len(), 4);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn escalacao_e_tatica_do_usuario_sao_validadas_usadas_e_reparadas() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Escalação", &spec(1, 8, 25));
    let me = first_club(&s.conn);
    let outro: ClubId = s.conn.query_row("SELECT id FROM clubs WHERE id!=?1 LIMIT 1", [&me], |r| r.get(0)).unwrap();
    let ids = |club: &ClubId| -> Vec<PlayerId> { load_squad(&s.conn, club).unwrap().into_iter().map(|m| m.card.id).collect() };
    let meus = ids(&me);
    let dele = ids(&outro);
    let ok = SavedSetup { formation: "3-4-3".into(), tactics: Tactics { mentality: 1, pressing: 1, def_line: 0, tempo: 0, width: 1, style: 0 },
                          xi: meus[..11].to_vec(), bench: meus[11..16].to_vec() };

    // validações
    let mut ruim = ok.clone();
    ruim.formation = "9-9-9".into();
    assert!(matches!(save_setup(&mut s.conn, &me, &ruim), Err(FmError::Rule(_))));
    let mut ruim = ok.clone();
    ruim.xi.pop();
    assert!(save_setup(&mut s.conn, &me, &ruim).is_err());
    let mut ruim = ok.clone();
    ruim.xi[3] = ruim.xi[2].clone();
    assert!(save_setup(&mut s.conn, &me, &ruim).is_err(), "repetido");
    let mut ruim = ok.clone();
    ruim.xi[0] = dele[0].clone();
    assert!(save_setup(&mut s.conn, &me, &ruim).is_err(), "jogador de outro clube");
    let mut ruim = ok.clone();
    ruim.tactics.tempo = 4;
    assert!(save_setup(&mut s.conn, &me, &ruim).is_err());
    let mut ruim = ok.clone();
    ruim.bench = meus[11..20].to_vec();
    assert!(save_setup(&mut s.conn, &me, &ruim).is_err(), "banco com mais de 7");
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM club_setup"), 0, "recusa não grava nada");

    save_setup(&mut s.conn, &me, &ok).unwrap();
    assert_eq!(get_setup(&s.conn, &me).unwrap().unwrap(), ok, "ida e volta idêntica");
    assert!(audit(&s.conn).unwrap().is_ok());

    // a formação e os titulares escolhidos são os usados
    let rep = play_next_round(&mut s.conn, Some(&me), None).unwrap();
    assert!(rep.matches.iter().any(|m| m.involves_user));
    let f: String = s.conn.query_row("SELECT formation FROM match_team_stats WHERE club_id=?1", [&me], |r| r.get(0)).unwrap();
    assert_eq!(f, "3-4-3");
    let started: HashSet<PlayerId> = s.conn.prepare("SELECT player_id FROM match_player_stats WHERE club_id=?1 AND started=1").unwrap()
        .query_map([&me], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    assert_eq!(started, ok.xi.iter().cloned().collect::<HashSet<_>>(), "os 11 escolhidos começaram jogando");

    // um titular fica indisponível: a escalação é reparada e o usuário é avisado
    s.conn.execute("INSERT INTO player_status(player_id,injured_matches) VALUES(?1,3) ON CONFLICT(player_id) DO UPDATE SET injured_matches=3", [&ok.xi[4]]).unwrap();
    let rep = play_next_round(&mut s.conn, Some(&me), None).unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("escalação ajustada")), "{:?}", rep.warnings);
    let dia = rep.date.to_string();
    let jogou: i64 = s.conn.query_row("SELECT COUNT(*) FROM match_player_stats s JOIN matches m ON m.id=s.match_id
        WHERE s.player_id=?1 AND m.status='played' AND m.match_date=?2", rusqlite::params![&ok.xi[4], &dia], |r| r.get(0)).unwrap();
    assert_eq!(jogou, 0, "lesionado não pode jogar");
    assert!(audit(&s.conn).unwrap().is_ok());

    // vender um jogador o tira da escalação salva (e a auditoria continua limpa)
    let vendido = ok.xi[7].clone();
    let hoje = game_date(&s.conn).unwrap();
    transfer::execute_transfer(&mut s.conn, &transfer::TransferRequest { player_id: vendido.clone(), to_club_id: outro.clone(), fee_cents: 0, salary_cents: 100, contract_years: 1 }, hoje).unwrap();
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM lineup_slots WHERE player_id='{vendido}'")), 0);
    assert!(audit(&s.conn).unwrap().is_ok());
    play_next_round(&mut s.conn, Some(&me), None).unwrap(); // continua jogável: a vaga é completada
}

#[test]
fn intervalo_do_usuario_faz_troca_e_muda_tatica_e_tudo_e_persistido() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Intervalo", &spec(1, 8, 25));
    let me = first_club(&s.conn);
    let mut chamado = false;
    let mut hook = |sim: &mut fm_core::engine::MatchSim, side: usize| {
        chamado = true;
        assert_eq!(sim.minute(), 45);
        sim.set_tactics(side, Tactics { mentality: 2, ..Tactics::NEUTRAL }).unwrap();
        let out = sim.on_pitch(side).iter().find(|p| p.2 != fm_core::engine::Role::GK).unwrap().0.clone();
        let inn = sim.bench(side).iter().find(|p| p.2 != fm_core::engine::Role::GK).unwrap().0.clone();
        sim.substitute(side, &out, &inn).unwrap();
    };
    let rep = play_next_round(&mut s.conn, Some(&me), Some(&mut hook)).unwrap();
    assert!(chamado);
    assert!(rep.matches.iter().filter(|m| m.involves_user).count() == 1);
    let subs_45: i64 = s.conn.query_row("SELECT COUNT(*) FROM match_events WHERE kind='sub' AND minute=45 AND club_id=?1", [&me], |r| r.get(0)).unwrap();
    assert!(subs_45 >= 1, "a troca do intervalo foi gravada");
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn auditoria_detecta_adulteracao_de_resultados_e_eventos() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Adulteração", &spec(1, 6, 25));
    let me = first_club(&s.conn);
    for _ in 0..4 { play_next_round(&mut s.conn, Some(&me), None).unwrap(); }
    assert!(audit(&s.conn).unwrap().is_ok());
    let codes = |c: &Connection| -> Vec<String> { audit(c).unwrap().issues.into_iter().map(|i| i.code).collect() };

    // 1) placar alterado sem mexer nos eventos
    s.conn.execute("UPDATE matches SET home_goals=home_goals+1 WHERE id=(SELECT match_id FROM match_team_stats LIMIT 1)", []).unwrap();
    let c1 = codes(&s.conn);
    assert!(c1.contains(&"gols_da_partida_x_eventos".to_string()) && c1.contains(&"gols_da_partida_x_jogadores".to_string()), "{c1:?}");
    s.conn.execute("UPDATE matches SET home_goals=home_goals-1 WHERE id=(SELECT match_id FROM match_team_stats LIMIT 1)", []).unwrap();
    assert!(audit(&s.conn).unwrap().is_ok());
    // 2) evento de gol apagado
    let gol: Option<String> = s.conn.query_row("SELECT id FROM match_events WHERE kind='goal' LIMIT 1", [], |r| r.get(0)).ok();
    s.conn.execute("DELETE FROM match_events WHERE id=?1", [gol.unwrap()]).unwrap();
    assert!(codes(&s.conn).contains(&"gols_da_partida_x_eventos".to_string()));
}

#[test]
fn partida_sem_pendentes_e_recusada_e_nao_altera_nada() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Fim", &spec(1, 4, 25));
    while play_next_round(&mut s.conn, None, None).is_ok() {}
    let f = fingerprint(&s.conn).unwrap();
    assert!(matches!(play_next_round(&mut s.conn, None, None), Err(FmError::Rule(_))));
    assert_eq!(fingerprint(&s.conn).unwrap(), f);
    let _ = formation_by_name("4-4-2");
}
