//! Testes com processos reais: cada chamada ao fm-cli é um "app" novo que abre, usa e fecha.
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

fn cli(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fm-cli"));
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.output().unwrap()
}

fn ok_json(args: &[&str]) -> Value {
    let o = cli(args, &[]);
    assert!(o.status.success(), "falhou: {args:?}\n{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}

fn criar(root: &Path) -> (String, String) {
    let v = ok_json(&["create", root.to_str().unwrap(), "Processo", "1", "10", "25", "7"]);
    assert_eq!(v["audit_ok"], true);
    (v["career_id"].as_str().unwrap().into(), v["fingerprint"].as_str().unwrap().into())
}

#[test]
fn fechar_e_reabrir_o_app_restaura_exatamente_o_mesmo_estado() {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path().to_str().unwrap();
    let (id, fp) = criar(dir.path());
    let info = ok_json(&["info", r, &id]);
    assert_eq!(info["fingerprint"], fp.as_str());
    assert_eq!(info["audit_ok"], true);

    let jogado = ok_json(&["play", r, &id, "3"]); // 3 temporadas num processo
    let reaberto = ok_json(&["info", r, &id]); // outro processo
    assert_eq!(reaberto["fingerprint"], jogado["fingerprint"]);
    assert_eq!(reaberto["counts"]["players"], 250);
    assert_eq!(reaberto["counts"]["matches"], 90 * 4);
    assert_eq!(reaberto["extra"]["recovered_from_backup"], false);
}

#[test]
fn processo_morto_no_meio_da_gravacao_nunca_corrompe_o_save() {
    for (ponto, estado_novo) in [
        ("after_snapshot", false), ("after_verify", false), ("after_backup_rotate", false),
        ("before_rename", false), ("after_rename", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path().to_str().unwrap();
        let (id, base) = criar(dir.path());

        let o = cli(&["mutate", r, &id, "11"], &[("FM_CRASH_AT", ponto)]);
        assert!(!o.status.success(), "{ponto}: o processo deveria ter morrido");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(o.status.signal(), Some(6), "{ponto}: esperado SIGABRT"); // abort, sem limpeza
        }

        let depois = ok_json(&["info", r, &id]); // reabre o jogo
        assert_eq!(depois["audit_ok"], true, "{ponto}: {depois}");
        assert_eq!(depois["extra"]["recovered_from_backup"], false, "{ponto}");
        if estado_novo {
            assert_ne!(depois["fingerprint"], base.as_str(), "{ponto}: gravação concluída deveria valer");
        } else {
            assert_eq!(depois["fingerprint"], base.as_str(), "{ponto}: save antigo deveria estar intacto");
        }
        // e o jogo continua funcionando
        let seguinte = ok_json(&["mutate", r, &id, "12"]);
        assert_eq!(seguinte["audit_ok"], true);
        assert_eq!(ok_json(&["info", r, &id])["fingerprint"], seguinte["fingerprint"]);
    }
}

#[test]
fn ferramenta_de_auditoria_global_detecta_save_irrecuperavel() {
    let dir = tempfile::tempdir().unwrap();
    let r = dir.path().to_str().unwrap();
    let (id1, _) = criar(dir.path());
    let (id2, _) = criar(dir.path());
    ok_json(&["mutate", r, &id1, "1"]); // garante existir backup
    assert!(cli(&["audit-all", r], &[]).status.success());

    for f in ["career.sqlite", "backups/career.1.sqlite"] {
        std::fs::write(dir.path().join(&id1).join(f), b"destruido").unwrap();
    }
    let o = cli(&["audit-all", r], &[]);
    assert_eq!(o.status.code(), Some(1));
    let saida = String::from_utf8_lossy(&o.stdout);
    assert!(saida.contains(&id1) && saida.contains(&id2));
    assert_eq!(saida.lines().filter(|l| l.contains("\"ok\":true")).count(), 1, "{saida}");
}
