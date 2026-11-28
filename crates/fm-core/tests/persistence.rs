mod common;
use common::*;
use fm_core::rng::Rng;
use fm_core::save::SaveManager;
use fm_core::{db, seed, transfer};

#[test]
fn criar_salvar_fechar_reabrir_carregar_preserva_tudo() {
    let dir = tempfile::tempdir().unwrap();
    let (id, before) = {
        let mgr = SaveManager::new(dir.path()).unwrap();
        let s = new_career(&mgr, "Minha carreira", &spec(1, 20, 25));
        let snap = snapshot(&s.conn);
        assert_eq!(snap.players.len(), 500);
        assert_eq!(snap.clubs.len(), 20);
        assert_eq!(snap.matches.len(), 20 * 19);
        let id = s.career_id().to_string();
        s.close();
        (id, snap)
    }; // gerenciador e sessão descartados = "app fechado"
    let mgr = SaveManager::new(dir.path()).unwrap(); // "app reaberto"
    let (s, rep) = mgr.load(&id).unwrap();
    assert!(!rep.recovered_from_backup && rep.migrated_from.is_none());
    assert_eq!(snapshot(&s.conn), before);
}

fn ciclos(n: usize) {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let s = new_career(&mgr, "Ciclos", &spec(1, 12, 25));
    let id = s.career_id().to_string();
    let original_players = ids(&s.conn, "players");
    let original_clubs = ids(&s.conn, "clubs");
    let mut expected = snapshot(&s.conn);
    s.close();
    let mut rng = Rng::new(99);

    for i in 0..n {
        let (mut s, rep) = mgr.load(&id).unwrap();
        assert!(!rep.recovered_from_backup, "ciclo {i}: caiu em backup sem motivo");
        let got = snapshot(&s.conn);
        assert_eq!(got, expected, "ciclo {i}: load não restaurou o estado salvo");
        // a cada 5 ciclos muda o estado de verdade, para não testar só "salvar o mesmo"
        if i % 5 == 0 {
            let req = seed::random_transfer(&s.conn, &mut rng).unwrap();
            let today = db::game_date(&s.conn).unwrap();
            // limites de elenco podem recusar uma transferência aleatória; o que não pode é dar erro de outro tipo
            match transfer::execute_transfer(&mut s.conn, &req, today) {
                Ok(_) | Err(fm_core::FmError::Rule(_)) => {}
                Err(e) => panic!("{e}"),
            }
        }
        s.save().unwrap();
        expected = snapshot(&s.conn);
        // identidade das entidades jamais muda
        assert_eq!(expected.players, original_players, "ciclo {i}");
        assert_eq!(expected.clubs, original_clubs, "ciclo {i}");
        s.close();
    }
}

#[test]
fn cem_ciclos_save_load() {
    ciclos(100);
}

#[test]
fn quinhentos_ciclos_save_load() {
    ciclos(500);
}

#[test]
fn salvar_repetidamente_sem_mudar_nada_nao_altera_o_estado() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Idempotência", &spec(1, 8, 25));
    let before = snapshot(&s.conn);
    for _ in 0..30 {
        s.save().unwrap();
    }
    assert_eq!(snapshot(&s.conn), before);
    // o limite de backups é respeitado (nunca acumula lixo)
    let n = std::fs::read_dir(dir.path().join(s.career_id().as_str()).join("backups")).unwrap().count();
    assert!(n <= 3, "backups acumulados: {n}");
}

#[test]
fn nao_permite_salvar_no_meio_de_uma_transacao() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Tx", &spec(1, 4, 25));
    s.conn.execute_batch("BEGIN").unwrap();
    assert!(s.save().is_err());
    s.conn.execute_batch("ROLLBACK").unwrap();
    s.save().unwrap();
}
