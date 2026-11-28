//! Economia da Série A real do Brasfoot ao longo de 10 temporadas (só roda com os arquivos do usuário).
use fm_core::audit::audit;
use fm_core::matchday::play_next_round;
use fm_core::save::SaveManager;
use fm_core::{season, FmError};
use fm_import::brasfoot::{load_league_configs, load_teams_dir};
use fm_import::import::{import_top_division, BalancePolicy, ImportSpec};
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn economia_da_serie_a_real_em_dez_temporadas() {
    let (Ok(teams), Ok(cfg)) = (std::env::var("FM_BRASFOOT_TEAMS_DIR"), std::env::var("FM_BRASFOOT_CFG_DIR")) else {
        eprintln!("(ignorado: defina FM_BRASFOOT_TEAMS_DIR e FM_BRASFOOT_CFG_DIR)");
        return;
    };
    let ds = load_teams_dir(Path::new(&teams)).unwrap();
    let (codes, cfgs) = load_league_configs(Path::new(&cfg)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut s = SaveManager::new(dir.path()).unwrap().create_career("Economia real", |c| {
        import_top_division(c, &ds.teams, &codes, &cfgs["BRA"], &ImportSpec { country_code: "BRA".into(), top_n: None, season_year: 2026, balance: BalancePolicy::default() })?;
        Ok(())
    }).unwrap();
    let names: BTreeMap<String, String> = s.conn.prepare("SELECT id,name FROM clubs").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
    let mut por_ano: Vec<BTreeMap<String, (f64, f64)>> = vec![]; // clube -> (receita, despesa) em R$ mi
    let mut caixa: Vec<BTreeMap<String, f64>> = vec![];
    for ano in 0..10 {
        loop {
            match play_next_round(&mut s.conn, None, None) {
                Ok(_) => {}
                Err(FmError::Rule(m)) if m.contains("não há partidas") => break,
                Err(e) => panic!("{e}"),
            }
        }
        season::advance_season(&mut s.conn).unwrap();
        let y = 2026 + ano;
        let mut m = BTreeMap::new();
        for (id, n) in &names {
            let rd: (i64, i64) = s.conn.query_row(
                "SELECT COALESCE(SUM(CASE WHEN amount_cents>0 THEN amount_cents END),0), COALESCE(-SUM(CASE WHEN amount_cents<0 THEN amount_cents END),0)
                 FROM ledger WHERE club_id=?1 AND entry_date>=?2 AND entry_date<=?3 AND category IN ('ticket','tv','sponsor','prize','salary','ops')",
                rusqlite::params![id, format!("{y}-01-01"), format!("{y}-12-31")], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            m.insert(n.clone(), (rd.0 as f64 / 1e8, rd.1 as f64 / 1e8));
        }
        let (n_jog, folha): (i64, i64) = s.conn.query_row("SELECT COUNT(*),COALESCE(SUM(k.salary_cents),0) FROM players p JOIN contracts k ON k.player_id=p.id AND k.status='active' WHERE p.club_id IS NOT NULL", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let (rt, dt) = m.values().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        assert!(n_jog as f64 / 20.0 >= 22.0, "elencos encolheram demais: {:.1} por clube", n_jog as f64 / 20.0);
        eprintln!("ano {y}: receita {rt:.0} mi, despesa {dt:.0} mi, jogadores/clube {:.1}, folha anual contratada {:.0} mi", n_jog as f64 / 20.0, folha as f64 / 1e8);
        por_ano.push(m);
        caixa.push(names.iter().map(|(id, n)| (n.clone(), s.conn.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [id], |r| r.get::<_, i64>(0)).unwrap() as f64 / 1e8)).collect());
    }
    assert!(audit(&s.conn).unwrap().is_ok());
    eprintln!("{:<22}{:>9}{:>9}{:>9}{:>10}{:>10}{:>10}", "clube", "receita", "despesa", "margem", "caixa t1", "caixa t5", "caixa t10");
    let mut margens = vec![];
    for n in names.values() {
        let (r, d): (f64, f64) = por_ano.iter().map(|y| y[n]).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        let (r, d) = (r / 10.0, d / 10.0);
        margens.push((n.clone(), (r - d) / r));
        eprintln!("{:<22}{:>9.1}{:>9.1}{:>8.0}%{:>10.1}{:>10.1}{:>10.1}", n, r, d, 100.0 * (r - d) / r, caixa[0][n], caixa[4][n], caixa[9][n]);
    }
    let liga: Vec<f64> = por_ano.iter().map(|y| { let (r, d) = y.values().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1)); (r - d) / r }).collect();
    eprintln!("margem da liga por temporada: {:?}", liga.iter().map(|m| format!("{:.1}%", m * 100.0)).collect::<Vec<_>>());
    // O mundo ainda não se renova (sem evolução, aposentadoria nem base: Fase 4b), então a partir da 6ª temporada
    // os elencos encolhem, a folha cai e a margem sobe só por isso. A meta de margem vale para as 5 primeiras.
    let media = liga[..5].iter().sum::<f64>() / 5.0;
    assert!((0.0..=0.15).contains(&media), "margem média da liga nas 5 primeiras temporadas {:.1}%", media * 100.0);
    let margens: Vec<(String, f64)> = names.values().map(|n| {
        let (r, d) = por_ano[..5].iter().map(|y| y[n]).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        (n.clone(), (r - d) / r)
    }).collect();
    let (melhor, pior) = (margens.iter().map(|m| m.1).fold(f64::MIN, f64::max), margens.iter().map(|m| m.1).fold(f64::MAX, f64::min));
    assert!(melhor > 0.10 && pior < -0.05, "a liga precisa ser desigual: {pior:.2} .. {melhor:.2}");
    assert!(melhor < 0.50, "nenhum clube deveria lucrar mais de 50% da receita");
}
