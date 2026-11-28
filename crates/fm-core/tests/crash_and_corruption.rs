mod common;
use common::*;
use fm_core::rng::Rng;
use fm_core::save::{FailPoint, SaveManager, SaveOptions};
use fm_core::{db, seed, transfer, FmError};
use std::fs;
use std::path::PathBuf;

fn mutate(s: &mut fm_core::save::Session, seed_n: u64) {
    let mut rng = Rng::new(seed_n);
    let req = seed::random_transfer(&s.conn, &mut rng).unwrap();
    let today = db::game_date(&s.conn).unwrap();
    transfer::execute_transfer(&mut s.conn, &req, today).unwrap();
}

fn primary(root: &std::path::Path, id: &str) -> PathBuf {
    root.join(id).join("career.sqlite")
}

#[test]
fn queda_em_cada_ponto_da_gravacao_nunca_corrompe_nem_mistura_estados() {
    use FailPoint::*;
    for (fp, novo_estado_gravado) in [
        (AfterSnapshot, false), (AfterVerify, false), (AfterBackupRotate, false),
        (BeforeRename, false), (AfterRename, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ok = SaveManager::new(dir.path()).unwrap();
        let mut s = new_career(&ok, "Crash", &spec(1, 10, 25));
        let id = s.career_id().to_string();
        mutate(&mut s, 1);
        s.save().unwrap();
        let estado_antigo = snapshot(&s.conn);
        s.close();

        // reabre com uma falha injetada e tenta salvar o estado novo
        let faulty = SaveManager::with_options(dir.path(), SaveOptions { failpoint: Some(fp), ..Default::default() }).unwrap();
        let (mut s, _) = faulty.load(&id).unwrap();
        assert_eq!(snapshot(&s.conn), estado_antigo, "{fp:?}: load inicial");
        mutate(&mut s, 2);
        let estado_novo = snapshot(&s.conn); // o que esta sessão tentará gravar
        assert_ne!(estado_antigo.fingerprint, estado_novo.fingerprint);
        match s.save() {
            Err(FmError::Simulated(_)) => {}
            other => panic!("{fp:?}: esperava falha simulada, veio {other:?}"),
        }
        drop(s); // processo "morreu"

        // novo start do jogo: deve carregar exatamente um dos dois estados, nunca algo intermediário
        let mgr = SaveManager::new(dir.path()).unwrap();
        let (s, rep) = mgr.load(&id).unwrap();
        assert!(!rep.recovered_from_backup, "{fp:?}: save principal deveria estar intacto: {:?}", rep.rejected);
        let esperado = if novo_estado_gravado { &estado_novo } else { &estado_antigo };
        assert_eq!(&snapshot(&s.conn), esperado, "{fp:?}");
        // rascunhos da gravação interrompida foram limpos
        let tmp = dir.path().join(&id).join("tmp");
        let sobras: Vec<_> = fs::read_dir(&tmp).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(sobras.is_empty(), "{fp:?}: sobras em tmp: {sobras:?}");
        // e dá para continuar jogando e salvando normalmente
        let mut s = s;
        mutate(&mut s, 3);
        s.save().unwrap();
    }
}

#[test]
fn save_invalido_jamais_sobrescreve_save_valido() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Protegido", &spec(1, 6, 25));
    let id = s.career_id().to_string();
    let bom = snapshot(&s.conn);
    let bytes_antes = fs::read(primary(dir.path(), &id)).unwrap();

    // estado semanticamente corrompido: jogador "está" num clube onde não tem contrato
    s.conn.execute_batch(
        "UPDATE players SET club_id=(SELECT id FROM clubs WHERE id != players.club_id LIMIT 1)
         WHERE id=(SELECT id FROM players LIMIT 1)").unwrap();
    let err = s.save().unwrap_err();
    assert!(matches!(err, FmError::Integrity(_)), "{err:?}");
    assert_eq!(fs::read(primary(dir.path(), &id)).unwrap(), bytes_antes, "save válido foi alterado!");
    assert_eq!(fs::read_dir(dir.path().join(&id).join("tmp")).unwrap().count(), 0, "rascunho não limpo");
    s.close();

    let (s2, _) = mgr.load(&id).unwrap();
    assert_eq!(snapshot(&s2.conn), bom);
}

/// Cria carreira com 2 saves (assim existe backup.1) e devolve (dir, id, estado do backup, estado atual).
fn com_backup() -> (tempfile::TempDir, String, Snapshot, Snapshot) {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Backup", &spec(1, 8, 25));
    let id = s.career_id().to_string();
    let antigo = snapshot(&s.conn);
    mutate(&mut s, 5);
    s.save().unwrap();
    let atual = snapshot(&s.conn);
    s.close();
    (dir, id, antigo, atual)
}

#[test]
fn bytes_corrompidos_no_save_principal_recuperam_do_backup() {
    let (dir, id, antigo, atual) = com_backup();
    let p = primary(dir.path(), &id);
    let mut b = fs::read(&p).unwrap();
    let meio = b.len() / 2;
    for x in &mut b[meio..meio + 4096] { *x = 0xFF; }
    fs::write(&p, b).unwrap();

    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, rep) = mgr.load(&id).unwrap();
    assert!(rep.recovered_from_backup);
    assert_eq!(snapshot(&s.conn), antigo, "deve voltar ao último backup válido");
    assert_ne!(antigo.fingerprint, atual.fingerprint);
    // corrompido foi para quarentena, não apagado
    let q = fs::read_dir(dir.path().join(&id).join("backups")).unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("corrupt-")).count();
    assert_eq!(q, 1);
    s.close();
    // o save principal foi restaurado: próximo load não precisa de backup
    let (_, rep2) = mgr.load(&id).unwrap();
    assert!(!rep2.recovered_from_backup);
}

#[test]
fn arquivo_truncado_ou_removido_recupera_do_backup() {
    for modo in ["truncar", "remover"] {
        let (dir, id, antigo, _) = com_backup();
        let p = primary(dir.path(), &id);
        if modo == "truncar" { fs::write(&p, b"").unwrap(); } else { fs::remove_file(&p).unwrap(); }
        let (s, rep) = SaveManager::new(dir.path()).unwrap().load(&id).unwrap();
        assert!(rep.recovered_from_backup, "{modo}");
        assert_eq!(snapshot(&s.conn), antigo, "{modo}");
    }
}

#[test]
fn corrupcao_semantica_com_sqlite_estruturalmente_sao_tambem_e_detectada() {
    let (dir, id, antigo, _) = com_backup();
    {
        let c = rusqlite::Connection::open(primary(dir.path(), &id)).unwrap();
        // jogador sem clube mas com contrato ativo: SQLite aceita, a auditoria não
        c.execute_batch("UPDATE players SET club_id=NULL WHERE id=(SELECT id FROM players LIMIT 1)").unwrap();
    }
    let (s, rep) = SaveManager::new(dir.path()).unwrap().load(&id).unwrap();
    assert!(rep.recovered_from_backup);
    assert!(rep.rejected[0].contains("jogador_sem_clube_com_contrato"), "{:?}", rep.rejected);
    assert_eq!(snapshot(&s.conn), antigo);
}

#[test]
fn se_tudo_estiver_corrompido_falha_sem_apagar_nada() {
    let (dir, id, _, _) = com_backup();
    let slot = dir.path().join(&id);
    for f in [slot.join("career.sqlite"), slot.join("backups/career.1.sqlite")] {
        fs::write(&f, b"lixo lixo lixo").unwrap();
    }
    let err = SaveManager::new(dir.path()).unwrap().load(&id).err().expect("deveria falhar");
    assert!(matches!(err, FmError::InvalidSave(_)), "{err:?}");
    // nada foi deletado: o usuário (ou suporte) ainda pode inspecionar os arquivos
    assert!(slot.join("career.sqlite").exists() && slot.join("backups/career.1.sqlite").exists());
}

#[test]
fn rotacao_nao_promove_save_corrompido_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Rotação", &spec(1, 6, 25));
    let id = s.career_id().to_string();
    s.save().unwrap(); // backup.1 = bom
    let bom1 = fs::read(dir.path().join(&id).join("backups/career.1.sqlite")).unwrap();
    fs::write(primary(dir.path(), &id), b"corrompido").unwrap();
    mutate(&mut s, 9);
    s.save().unwrap(); // o primário corrompido NÃO pode virar backup.1
    assert_eq!(fs::read(dir.path().join(&id).join("backups/career.1.sqlite")).unwrap(), bom1);
    let (s2, rep) = mgr.load(&id).unwrap();
    assert!(!rep.recovered_from_backup);
    assert_eq!(snapshot(&s2.conn).fingerprint, snapshot(&s.conn).fingerprint);
}
