//! Ferramenta interna: criação, auditoria e simulação de saves, fora da interface gráfica.
//! Usada também pelos testes de "fechar e reabrir o aplicativo" (cada chamada é um processo novo).
use fm_core::audit::audit;
use fm_core::fingerprint::fingerprint;
use fm_core::rng::Rng;
use fm_core::save::{Session, SaveManager};
use fm_core::seed::{self, SyntheticSpec};
use fm_core::{db, season, transfer, FmError, Result};
use serde_json::json;

fn state_json(s: &Session, extra: serde_json::Value) -> Result<serde_json::Value> {
    let rep = audit(&s.conn)?;
    Ok(json!({
        "career_id": s.career_id().as_str(),
        "fingerprint": fingerprint(&s.conn)?,
        "audit_ok": rep.is_ok(),
        "audit_issues": rep.issues.iter().map(|i| format!("{}: {}", i.code, i.detail)).collect::<Vec<_>>(),
        "counts": rep.counts,
        "extra": extra,
    }))
}

fn run(args: &[String]) -> Result<i32> {
    let arg = |i: usize| -> Result<&str> {
        args.get(i).map(|s| s.as_str()).ok_or_else(|| FmError::Rule(format!("argumento {i} ausente")))
    };
    let num = |i: usize, d: u64| -> u64 { args.get(i).and_then(|s| s.parse().ok()).unwrap_or(d) };
    match arg(0)? {
        "create" => {
            let mgr = SaveManager::new(arg(1)?)?;
            let spec = SyntheticSpec {
                leagues: num(3, 1) as usize,
                clubs_per_league: num(4, 20) as usize,
                players_per_club: num(5, 25) as usize,
                seed: num(6, 42),
                ..Default::default()
            };
            let s = mgr.create_career(arg(2)?, |c| seed::build_synthetic_world(c, &spec))?;
            println!("{}", state_json(&s, json!({}))?);
        }
        "info" => {
            let mgr = SaveManager::new(arg(1)?)?;
            let (s, rep) = mgr.load(arg(2)?)?;
            println!("{}", state_json(&s, json!({
                "recovered_from_backup": rep.recovered_from_backup,
                "migrated_from": rep.migrated_from,
                "rejected": rep.rejected,
            }))?);
        }
        // Carrega, faz UMA transferência e salva. Com FM_CRASH_AT o processo morre no meio da gravação.
        "mutate" => {
            let mgr = SaveManager::new(arg(1)?)?;
            let (mut s, _) = mgr.load(arg(2)?)?;
            let mut rng = Rng::new(num(3, 1));
            let req = seed::random_transfer(&s.conn, &mut rng)?;
            let today = db::game_date(&s.conn)?;
            transfer::execute_transfer(&mut s.conn, &req, today)?;
            s.save()?;
            println!("{}", state_json(&s, json!({}))?);
        }
        "play" => {
            let mgr = SaveManager::new(arg(1)?)?;
            let (mut s, _) = mgr.load(arg(2)?)?;
            let mut rng = Rng::new(num(4, 7));
            for _ in 0..num(3, 1) {
                seed::play_all_scheduled_placeholder(&mut s.conn, &mut rng)?;
                season::advance_season(&mut s.conn)?;
                s.autosave()?;
            }
            println!("{}", state_json(&s, json!({}))?);
        }
        // Auditoria de todos os saves de uma pasta. Código de saída 1 se algum estiver inválido.
        "audit-all" => {
            let mgr = SaveManager::new(arg(1)?)?;
            let mut bad = 0;
            for sum in mgr.list_saves()? {
                match mgr.load(&sum.career_id) {
                    Ok((s, rep)) => {
                        let a = audit(&s.conn)?;
                        if !a.is_ok() || rep.recovered_from_backup { bad += 1; }
                        println!("{}", json!({"career_id": sum.career_id, "name": sum.name, "ok": a.is_ok(),
                            "recovered_from_backup": rep.recovered_from_backup, "counts": a.counts}));
                    }
                    Err(e) => {
                        bad += 1;
                        println!("{}", json!({"career_id": sum.career_id, "ok": false, "error": e.to_string()}));
                    }
                }
            }
            return Ok(if bad == 0 { 0 } else { 1 });
        }
        other => return Err(FmError::Rule(format!("comando desconhecido: {other}"))),
    }
    Ok(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("erro: {e}");
            std::process::exit(2);
        }
    }
}
