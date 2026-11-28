mod common;
use common::*;
use fm_core::save::{ImportMode, SaveManager};
use fm_core::{seed, FmError};
use std::fs;

#[test]
fn multiplos_saves_independentes_listar_e_excluir() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let a = new_career(&mgr, "Carreira A", &spec(1, 6, 25));
    let b = new_career(&mgr, "Carreira B", &spec(1, 8, 25));
    let (ia, ib) = (a.career_id().to_string(), b.career_id().to_string());
    assert_ne!(ia, ib);
    let snap_b = snapshot(&b.conn);
    a.close(); b.close();

    let lista = mgr.list_saves().unwrap();
    let nomes: Vec<_> = lista.iter().filter_map(|s| s.name.clone()).collect();
    assert_eq!(lista.len(), 2);
    assert!(nomes.contains(&"Carreira A".into()) && nomes.contains(&"Carreira B".into()));

    mgr.delete_career(&ia).unwrap();
    assert_eq!(mgr.list_saves().unwrap().len(), 1);
    assert!(mgr.load(&ia).is_err());
    let (b2, _) = mgr.load(&ib).unwrap();
    assert_eq!(snapshot(&b2.conn), snap_b, "excluir A não pode afetar B");
    assert!(mgr.delete_career(&ia).is_err());
    // nada sobrou na pasta raiz além da carreira B
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn ids_maliciosos_nao_escapam_da_pasta_de_saves() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    for ruim in ["../..", "../outra", "", "abc", "/etc"] {
        assert!(mgr.load(ruim).is_err(), "{ruim}");
        assert!(mgr.delete_career(ruim).is_err(), "{ruim}");
    }
}

#[test]
fn criacao_que_falha_nao_deixa_lixo_no_disco() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let r = mgr.create_career("Quebrada", |c| {
        seed::build_synthetic_world(c, &spec(1, 4, 25))?;
        Err(FmError::Rule("falha no meio da criação".into()))
    });
    assert!(r.is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(mgr.list_saves().unwrap().is_empty());
}

#[test]
fn exportar_e_importar_preserva_a_carreira_inteira() {
    let origem = tempfile::tempdir().unwrap();
    let destino = tempfile::tempdir().unwrap();
    let m1 = SaveManager::new(origem.path()).unwrap();
    let s = new_career(&m1, "Exportável", &spec(1, 10, 25));
    let id = s.career_id().to_string();
    let snap = snapshot(&s.conn);
    s.close();
    let arq = destino.path().join("minha.fmcareer");
    m1.export_career(&id, &arq).unwrap();
    assert!(arq.exists() && destino.path().join("minha.fmcareer.sha256").exists());

    // importar numa instalação nova: mesmos IDs, mesmo estado
    let m2 = SaveManager::new(tempfile::tempdir().unwrap().into_path()).unwrap();
    let novo = m2.import_career(&arq, ImportMode::FailIfExists).unwrap();
    assert_eq!(novo.as_str(), id);
    let (s2, _) = m2.load(&id).unwrap();
    assert_eq!(snapshot(&s2.conn), snap);

    // importar de novo no mesmo lugar é recusado; como cópia, ganha novo career_id mas mantém jogadores
    assert!(m2.import_career(&arq, ImportMode::FailIfExists).is_err());
    let copia = m2.import_career(&arq, ImportMode::AsNewCopy).unwrap();
    assert_ne!(copia.as_str(), id);
    let (s3, _) = m2.load(copia.as_str()).unwrap();
    assert_eq!(s3.conn.query_row("SELECT value FROM meta WHERE key='career_name'", [], |r| r.get::<_, String>(0)).unwrap(), "Exportável (cópia)");
    assert_eq!(ids(&s3.conn, "players"), snap.players);
    assert_eq!(m2.list_saves().unwrap().len(), 2);
}

#[test]
fn importacao_rejeita_arquivo_adulterado_ou_invalido() {
    let origem = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(origem.path()).unwrap();
    let s = new_career(&mgr, "Adulterável", &spec(1, 6, 25));
    let id = s.career_id().to_string();
    s.close();
    let arq = origem.path().join("x.fmcareer");
    mgr.export_career(&id, &arq).unwrap();

    // 1) um byte alterado: checksum não confere
    let mut b = fs::read(&arq).unwrap();
    let meio = b.len() / 2;
    b[meio] ^= 0xFF;
    fs::write(&arq, &b).unwrap();
    let alvo = SaveManager::new(tempfile::tempdir().unwrap().into_path()).unwrap();
    assert!(alvo.import_career(&arq, ImportMode::FailIfExists).is_err());
    // 2) sem checksum e com conteúdo lixo: ainda assim é recusado pela validação
    fs::remove_file(origem.path().join("x.fmcareer.sha256")).unwrap();
    fs::write(&arq, b"isto nao e um banco").unwrap();
    assert!(alvo.import_career(&arq, ImportMode::FailIfExists).is_err());
    // importação recusada não deixa carreira nem pasta temporária
    assert!(alvo.list_saves().unwrap().is_empty());
    assert_eq!(fs::read_dir(alvo.root()).unwrap().count(), 0);
}
