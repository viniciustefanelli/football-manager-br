//! fm-import: ferramentas de importação e inspeção de dados do Brasfoot.
use fm_core::audit::audit;
use fm_core::fingerprint::fingerprint;
use fm_core::save::SaveManager;
use fm_import::brasfoot::{load_league_configs, load_teams_dir, parse_ban};
use fm_import::import::{import_top_division, BalancePolicy, ImportSpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn usage() -> ! {
    eprintln!(
        "uso:\n  fm-import inspect <arquivo.ban>\n  fm-import dump <pasta_ban> <saida.jsonl>\n  fm-import countries <pasta_cfg>\n  \
         fm-import new-career --teams <pasta_ban> --cfg <pasta_cfg> --saves <pasta_saves> --name <nome> [--country BRA] [--top N] [--year 2026] [--balance-high 15000000] [--balance-low 10000000]"
    );
    std::process::exit(2)
}

fn opts(args: &[String]) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(k) = args[i].strip_prefix("--") {
            m.insert(k.to_string(), args.get(i + 1).cloned().unwrap_or_default());
            i += 2;
        } else {
            i += 1;
        }
    }
    m
}

fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    match args.first().map(String::as_str) {
        Some("inspect") => {
            let t = parse_ban(&std::fs::read(args.get(1).ok_or("falta o arquivo")?)?)?;
            println!("{}", serde_json::to_string_pretty(&t)?);
        }
        Some("dump") => {
            let ds = load_teams_dir(&PathBuf::from(args.get(1).ok_or("falta a pasta")?))?;
            let mut out = String::new();
            for t in &ds.teams {
                out.push_str(&serde_json::to_string(t)?);
                out.push('\n');
            }
            std::fs::write(args.get(2).ok_or("falta o arquivo de saída")?, out)?;
            println!("{}", json!({"times": ds.teams.len(), "falhas": ds.failures}));
        }
        Some("countries") => {
            let (codes, cfgs) = load_league_configs(&PathBuf::from(args.get(1).ok_or("falta a pasta")?))?;
            println!("{}", json!({"paises": codes.len(), "codigos": codes, "divisoes_brasil": cfgs.get("BRA")}));
        }
        Some("new-career") => {
            let o = opts(&args[1..]);
            let get = |k: &str| o.get(k).cloned().ok_or_else(|| format!("falta --{k}"));
            let ds = load_teams_dir(&PathBuf::from(get("teams")?))?;
            let (codes, cfgs) = load_league_configs(&PathBuf::from(get("cfg")?))?;
            let country = o.get("country").cloned().unwrap_or_else(|| "BRA".into());
            let spec = ImportSpec {
                country_code: country.clone(),
                top_n: o.get("top").map(|v| v.parse()).transpose()?,
                season_year: o.get("year").map(|v| v.parse()).transpose()?.unwrap_or(2026),
                balance: {
                    let d = BalancePolicy::default();
                    let reais = |k: &str, dflt: i64| -> Result<i64, Box<dyn std::error::Error>> {
                        Ok(o.get(k).map(|v| v.parse::<i64>()).transpose()?.map(|r| r * 100).unwrap_or(dflt))
                    };
                    BalancePolicy { high_cents: reais("balance-high", d.high_cents)?, low_cents: reais("balance-low", d.low_cents)? }
                },
            };
            let cfg = cfgs.get(&country).cloned().unwrap_or_default();
            let mgr = SaveManager::new(get("saves")?)?;
            let mut report = None;
            let session = mgr.create_career(&get("name")?, |conn| {
                report = Some(import_top_division(conn, &ds.teams, &codes, &cfg, &spec)?);
                Ok(())
            })?;
            let a = audit(&session.conn)?;
            println!("{}", serde_json::to_string_pretty(&json!({
                "career_id": session.career_id().as_str(),
                "audit_ok": a.is_ok(), "counts": a.counts,
                "fingerprint": fingerprint(&session.conn)?,
                "arquivos_ban_com_falha": ds.failures.len(),
                "relatorio": report,
            }))?);
        }
        _ => usage(),
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("erro: {e}");
        std::process::exit(1);
    }
}
