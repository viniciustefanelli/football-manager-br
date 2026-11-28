mod common;
use common::*;
use fm_core::competition::standings;
use fm_core::ids::CompetitionId;
use fm_core::rng::Rng;
use fm_core::save::SaveManager;
use fm_core::{db, season, seed, transfer, FmError};

fn checar_classificacao(c: &rusqlite::Connection) {
    let comps: Vec<CompetitionId> = c.prepare("SELECT id FROM competitions ORDER BY id").unwrap()
        .query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    for comp in comps {
        let t = standings(c, &comp).unwrap();
        let jogos: u32 = t.iter().map(|r| r.played).sum();
        let (gp, gc): (u32, u32) = (t.iter().map(|r| r.goals_for).sum(), t.iter().map(|r| r.goals_against).sum());
        assert_eq!(gp, gc, "gols pró e contra devem fechar");
        assert_eq!(t.iter().map(|r| r.won).sum::<u32>(), t.iter().map(|r| r.lost).sum::<u32>());
        for r in &t {
            assert_eq!(r.points, 3 * r.won + r.drawn);
            assert_eq!(r.played, r.won + r.drawn + r.lost);
        }
        let n = t.len() as u32;
        assert_eq!(jogos, 2 * n * (n - 1), "cada partida conta para os dois clubes");
        assert!(t.windows(2).all(|w| w[0].points >= w[1].points), "tabela desordenada");
    }
}

fn temporadas(n: usize, ligas: usize, clubes: usize) {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let s = new_career(&mgr, "Longa duração", &spec(ligas, clubes, 25));
    let id = s.career_id().to_string();
    let jogadores = ids(&s.conn, "players");
    let clubes_ids = ids(&s.conn, "clubs");
    let por_temporada = ligas * clubes * (clubes - 1);
    s.close();
    let mut rng = Rng::new(31);

    for t in 0..n {
        // cada temporada acontece numa "sessão" nova: app fechado e reaberto entre elas
        let (mut s, rep) = mgr.load(&id).unwrap();
        assert!(!rep.recovered_from_backup, "temporada {t}");
        assert_eq!(ids(&s.conn, "players"), jogadores, "temporada {t}");
        assert_eq!(ids(&s.conn, "clubs"), clubes_ids, "temporada {t}");
        // rodada de transferências antes da temporada
        let today = db::game_date(&s.conn).unwrap();
        for _ in 0..15 {
            let req = seed::random_transfer(&s.conn, &mut rng).unwrap();
            let _ = transfer::execute_transfer(&mut s.conn, &req, today);
        }
        // virar a temporada com jogos pendentes tem de ser recusado e não alterar nada
        let antes = snapshot(&s.conn);
        assert!(matches!(season::advance_season(&mut s.conn), Err(FmError::Rule(_))));
        assert_eq!(snapshot(&s.conn), antes);

        seed::play_all_scheduled_placeholder(&mut s.conn, &mut rng).unwrap();
        checar_classificacao(&s.conn);
        let rollover = season::advance_season(&mut s.conn).unwrap();
        assert_eq!(rollover.new_year, 2026 + t as i32 + 1);
        s.autosave().unwrap();
        let snap = snapshot(&s.conn);
        assert_eq!(snap.counts["matches"] as usize, por_temporada * (t + 2), "calendário duplicado ou perdido");
        assert_eq!(snap.counts["seasons"] as usize, t + 2);
        s.close();
    }
    // nenhum contrato vencido ficou "ativo" e o ledger fecha com os saldos (auditoria cobre)
    let (s, _) = mgr.load(&id).unwrap();
    assert_audit_ok(&s.conn);
    let vencidos: i64 = s.conn.query_row(
        "SELECT COUNT(*) FROM contracts c JOIN game_state g ON 1=1 WHERE c.status='active' AND c.end_date < g.game_date",
        [], |r| r.get(0)).unwrap();
    assert_eq!(vencidos, 0);
}

#[test]
fn dez_temporadas_com_save_load_entre_cada_uma() {
    temporadas(10, 1, 20);
}

#[test]
fn vinte_temporadas_em_duas_ligas() {
    temporadas(20, 2, 10);
}
