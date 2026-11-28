use fm_core::audit::audit;
use fm_core::db::migrations;
use fm_core::fingerprint::fingerprint;
use fm_core::save::SaveManager;
use fm_core::FmError;
use fm_import::brasfoot::{parse_ban, parse_cfg, BanTeam, DivisionConfig};
use fm_import::import::*;
use fm_import::testutil::*;
use std::collections::BTreeMap;

fn jogadores(n: usize, base: &'static str) -> Vec<TestPlayer> {
    let nomes: [&'static str; 6] = ["Alfa", "Beta", "Gama", "Delta", "Épsilon", "Zeta"];
    (0..n)
        .map(|i| {
            let mut p = tp(nomes[i % 6], 18 + (i as i32 * 3) % 20, (i % 5) as i32);
            p.tier_f = i % 4 == 0;
            p.star_local = i % 9 == 0;
            p.left = i % 2 == 0;
            p.nationality = if i % 7 == 0 { 11 } else { 29 };
            let _ = base;
            p
        })
        .collect()
}

fn mundo() -> (Vec<BanTeam>, BTreeMap<i32, String>, Vec<DivisionConfig>) {
    let defs = [
        ("flamengo", "Flamengo", 21), ("cruzeiro", "Cruzeiro", 20), ("mirassol", "Mirassol", 19), ("bahia", "Bahia", 18),
        ("ituano", "Ituano", 11), ("estadual", "Time Estadual", 6),
    ];
    let mut teams: Vec<BanTeam> = defs
        .iter()
        .map(|(s, n, lvl)| {
            parse_ban(&ban_bytes(&TestTeam { slug: s, name: n, country: 29, level: *lvl, reputation: 2, players: jogadores(12, s) })).unwrap()
        })
        .collect();
    // time estrangeiro com nível alto: não pode entrar na liga brasileira
    teams.push(parse_ban(&ban_bytes(&TestTeam { slug: "bayern", name: "Bayern", country: 7, level: 24, reputation: 5, players: jogadores(12, "b") })).unwrap());
    let codes = BTreeMap::from([(29, "BRA".to_string()), (7, "ALE".to_string()), (11, "ARG".to_string())]);
    let cfg = parse_cfg(&cfg_bytes(29, &[("Brasileirão", "Série A", 4), ("Brasileirão", "Série B", 20)])).unwrap();
    (teams, codes, cfg)
}

fn spec(top: Option<usize>) -> ImportSpec {
    ImportSpec { country_code: "BRA".into(), top_n: top, season_year: 2026, balance: BalancePolicy::default() }
}

fn nova_carreira(mgr: &SaveManager, top: Option<usize>) -> (fm_core::save::Session, ImportReport) {
    let (teams, codes, cfg) = mundo();
    let mut rep = None;
    let s = mgr
        .create_career("Importada", |c| {
            rep = Some(import_top_division(c, &teams, &codes, &cfg, &spec(top))?);
            Ok(())
        })
        .unwrap();
    (s, rep.unwrap())
}

fn count(c: &rusqlite::Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn importa_os_maiores_niveis_do_pais_e_gera_a_temporada() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, rep) = nova_carreira(&mgr, None); // top_n vem do .cfg: 4
    assert!(audit(&s.conn).unwrap().is_ok());
    let nomes: Vec<&str> = rep.clubs.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(nomes, ["Flamengo", "Cruzeiro", "Mirassol", "Bahia"], "só os 4 maiores níveis do BRASIL (Bayern fica de fora)");
    assert_eq!(rep.league, "Brasileirão - Série A");
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM clubs"), 4);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM players"), 48);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches"), 4 * 3, "calendário de pontos corridos");
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM contracts WHERE status='active'"), 48);
    assert!(rep.players_skipped.is_empty());
    // níveis 18 a 21 estão dentro da faixa calibrada (16..=24)
    assert_eq!(rep.extrapolated_levels, Vec::<i32>::new());
}

#[test]
fn caixa_inicial_segue_a_regra_do_usuario_e_o_corte_e_configuravel() {
    let dir = tempfile::tempdir().unwrap();
    let (s, rep) = nova_carreira(&SaveManager::new(dir.path()).unwrap(), Some(4)); // níveis 21, 20, 19, 18 -> mediana 19,5
    let caixa = |nome: &str| -> (i64, i64) {
        s.conn.query_row("SELECT initial_balance_cents, balance_cents FROM clubs WHERE name=?1", [nome], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
    };
    assert_eq!(caixa("Flamengo"), (15_000_000_00, 15_000_000_00));
    assert_eq!(caixa("Cruzeiro"), (15_000_000_00, 15_000_000_00));
    assert_eq!(caixa("Mirassol"), (10_000_000_00, 10_000_000_00));
    assert_eq!(caixa("Bahia"), (10_000_000_00, 10_000_000_00));
    assert!(rep.balance_rule.contains("15000000") && rep.balance_rule.contains("19.5"), "{}", rep.balance_rule);
    assert!(audit(&s.conn).unwrap().is_ok(), "saldo precisa fechar com o livro-caixa");

    // valores configuráveis
    let (teams, codes, cfg) = mundo();
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    migrations::migrate(&mut conn).unwrap();
    let mut sp = spec(Some(4));
    sp.balance = BalancePolicy { high_cents: 30_000_000_00, low_cents: 5_000_000_00 };
    import_top_division(&mut conn, &teams, &codes, &cfg, &sp).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM clubs WHERE initial_balance_cents=30000000*100"), 2);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM clubs WHERE initial_balance_cents=5000000*100"), 2);
}

#[test]
fn salarios_importados_respeitam_estrela_goleiro_e_a_calibracao_brasileira() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = nova_carreira(&SaveManager::new(dir.path()).unwrap(), Some(4));
    // salário anual = 12 x mensal estimado; nenhum abaixo do piso; estrelas ganham mais que a média do clube
    let (minimo, maximo): (i64, i64) = s.conn.query_row("SELECT MIN(salary_cents), MAX(salary_cents) FROM contracts", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert!(minimo >= 20_000 * 12 * 100, "{minimo}");
    let estrela: f64 = s.conn.query_row("SELECT AVG(k.salary_cents) FROM contracts k JOIN external_refs r ON r.entity_id=k.player_id AND r.entity_type='player'
        WHERE json_extract(r.raw_json,'$.star_local')=1", [], |r| r.get(0)).unwrap();
    let comum: f64 = s.conn.query_row("SELECT AVG(k.salary_cents) FROM contracts k JOIN external_refs r ON r.entity_id=k.player_id AND r.entity_type='player'
        WHERE json_extract(r.raw_json,'$.star_local')=0", [], |r| r.get(0)).unwrap();
    assert!(estrela > comum * 1.3, "estrela {estrela} vs comum {comum}");
    assert!(maximo as f64 > comum);
}

#[test]
fn toda_entidade_tem_origem_estimativas_marcadas_e_registro_bruto() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, _) = nova_carreira(&mgr, Some(3));
    let c = &s.conn;
    for (tabela, tipo) in [("clubs", "club"), ("players", "player"), ("countries", "country"), ("leagues", "league")] {
        let sem_ref = count(c, &format!("SELECT COUNT(*) FROM {tabela} t WHERE NOT EXISTS
            (SELECT 1 FROM external_refs r WHERE r.entity_type='{tipo}' AND r.entity_id=t.id AND r.source='brasfoot-local')"));
        assert_eq!(sem_ref, 0, "{tabela} sem referência de origem");
    }
    assert_eq!(count(c, &format!("SELECT COUNT(*) FROM players WHERE data_quality!='estimated' OR data_source!='brasfoot-local' OR ability_method!='{}'", fm_import::estimate::METHOD)), 0);
    assert_eq!(count(c, "SELECT COUNT(*) FROM contracts WHERE data_quality!='estimated'"), 0);
    assert_eq!(count(c, "SELECT COUNT(*) FROM clubs WHERE data_quality!='estimated'"), 0);
    assert_eq!(count(c, "SELECT COUNT(*) FROM players WHERE field_side IS NULL"), 0);
    // o Brasfoot NÃO informa o pé dominante: tem de ficar desconhecido, nunca chutado a partir do "lado"
    assert_eq!(count(c, "SELECT COUNT(*) FROM players WHERE foot IS NOT NULL"), 0);
    assert_eq!(count(c, "SELECT COUNT(*) FROM players WHERE potential < current_ability"), 0);
    assert_eq!(count(c, "SELECT COUNT(*) FROM contracts WHERE end_date < start_date"), 0);
    // o registro bruto é JSON válido e permite recalcular a estimativa
    let raw: String = c.query_row(
        "SELECT raw_json FROM external_refs WHERE entity_type='player' ORDER BY external_id LIMIT 1", [], |r| r.get(0)).unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert!(v["potential"].is_number() && v["tier_f"].is_boolean() && v["team_level"].is_number());
    // nome de país sem fonte comprovada é rotulado, nunca inventado
    let nome: String = c.query_row("SELECT name FROM countries WHERE code='ARG'", [], |r| r.get(0)).unwrap();
    assert_eq!(nome, "Argentina");
}

#[test]
fn importacao_e_deterministica_e_sobrevive_ao_save_load() {
    let ability_por_chave = |c: &rusqlite::Connection| -> Vec<(String, i64, i64)> {
        c.prepare("SELECT r.external_id, p.current_ability, p.potential FROM players p JOIN external_refs r
                   ON r.entity_id=p.id AND r.entity_type='player' ORDER BY r.external_id").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
    };
    let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (s1, _) = nova_carreira(&SaveManager::new(d1.path()).unwrap(), Some(4));
    let (s2, _) = nova_carreira(&SaveManager::new(d2.path()).unwrap(), Some(4));
    assert_eq!(ability_por_chave(&s1.conn), ability_por_chave(&s2.conn), "mesma entrada, mesmas estimativas");

    // fechar e reabrir
    let id = s1.career_id().to_string();
    let fp = fingerprint(&s1.conn).unwrap();
    s1.close();
    let (reaberta, rep) = SaveManager::new(d1.path()).unwrap().load(&id).unwrap();
    assert!(!rep.recovered_from_backup);
    assert_eq!(fingerprint(&reaberta.conn).unwrap(), fp);
    assert!(audit(&reaberta.conn).unwrap().is_ok());
    assert_eq!(migrations::current_version(&reaberta.conn).unwrap(), migrations::LATEST_VERSION);
}

#[test]
fn jogadores_suspeitos_sao_pulados_e_listados_homonimos_ficam() {
    let mut ps = vec![tp("Normal", 25, 3), tp("Normal", 26, 3), tp("Zerado", 0, 3), tp("Idoso", 50, 3), tp("   ", 25, 3), tp("PosRuim", 25, 3)];
    ps[5].pos = 9;
    let t = parse_ban(&ban_bytes(&TestTeam { slug: "sus", name: "Suspeitos", country: 29, level: 20, reputation: 1, players: ps })).unwrap();
    let outro = parse_ban(&ban_bytes(&TestTeam { slug: "ok", name: "Ok", country: 29, level: 19, reputation: 1, players: jogadores(12, "o") })).unwrap();
    let codes = BTreeMap::from([(29, "BRA".to_string())]);
    let dir = tempfile::tempdir().unwrap();
    let mut rep = None;
    let s = SaveManager::new(dir.path()).unwrap()
        .create_career("Sus", |c| { rep = Some(import_top_division(c, &[t, outro], &codes, &[], &spec(Some(2)))?); Ok(()) }).unwrap();
    let rep = rep.unwrap();
    assert_eq!(rep.players_skipped.len(), 4, "{:?}", rep.players_skipped);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM players WHERE club_id=(SELECT id FROM clubs WHERE name='Suspeitos')"), 2);
    // os dois "Normal" têm chaves externas distintas
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM external_refs WHERE external_id LIKE 'sus|Normal%'"), 2);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn empate_de_nivel_na_fronteira_gera_aviso() {
    let mk = |slug: &'static str, n: &'static str, l| parse_ban(&ban_bytes(&TestTeam { slug, name: n, country: 29, level: l, reputation: 1, players: jogadores(12, slug) })).unwrap();
    let times = [mk("a", "A", 20), mk("b", "B", 18), mk("c", "C", 18)];
    let codes = BTreeMap::from([(29, "BRA".to_string())]);
    let dir = tempfile::tempdir().unwrap();
    let mut rep = None;
    SaveManager::new(dir.path()).unwrap()
        .create_career("E", |c| { rep = Some(import_top_division(c, &times, &codes, &[], &spec(Some(2)))?); Ok(()) }).unwrap();
    let rep = rep.unwrap();
    assert!(rep.warnings.iter().any(|w| w.contains("empate")), "{:?}", rep.warnings);
    assert_eq!(rep.clubs[1].name, "B", "desempate determinístico por nome");
}

#[test]
fn niveis_fora_da_calibracao_sao_sinalizados_como_extrapolados() {
    let dir = tempfile::tempdir().unwrap();
    let (s, rep) = nova_carreira(&SaveManager::new(dir.path()).unwrap(), Some(6));
    assert_eq!(rep.extrapolated_levels, vec![6, 11]);
    assert!(rep.warnings.iter().any(|w| w.contains("EXTRAPOLADA")));
    let extra: i64 = count(&s.conn, "SELECT COUNT(*) FROM external_refs WHERE entity_type='player' AND raw_json LIKE '%\"ability_extrapolated\":true%'");
    assert!(extra > 0);
}

#[test]
fn potencial_fora_de_0_a_10_nao_e_escondido_nem_inflado() {
    // espelha o defeito real do arquivo do Corinthians: potenciais de 67 a 89
    let mut ps = jogadores(12, "x");
    for p in ps.iter_mut().take(5) {
        p.potential = 75;
    }
    let ruim = parse_ban(&ban_bytes(&TestTeam { slug: "defeituoso", name: "Defeituoso", country: 29, level: 20, reputation: 3, players: ps.clone() })).unwrap();
    let mut ref_ps = ps.clone();
    for p in ref_ps.iter_mut().take(5) {
        p.potential = 5; // o neutro
    }
    let neutro = parse_ban(&ban_bytes(&TestTeam { slug: "defeituoso", name: "Defeituoso", country: 29, level: 20, reputation: 3, players: ref_ps })).unwrap();
    let outro = parse_ban(&ban_bytes(&TestTeam { slug: "ok", name: "Ok", country: 29, level: 19, reputation: 1, players: jogadores(12, "o") })).unwrap();
    let codes = BTreeMap::from([(29, "BRA".to_string()), (11, "ARG".to_string())]);
    let rodar = |t: &BanTeam| {
        let dir = tempfile::tempdir().unwrap();
        let mut rep = None;
        let s = SaveManager::new(dir.path()).unwrap()
            .create_career("P", |c| { rep = Some(import_top_division(c, &[t.clone(), outro.clone()], &codes, &[], &spec(Some(2)))?); Ok(()) }).unwrap();
        let pots: Vec<(String, i64)> = s.conn.prepare("SELECT r.external_id, p.potential FROM players p JOIN external_refs r
            ON r.entity_id=p.id AND r.entity_type='player' WHERE r.external_id LIKE 'defeituoso|%' ORDER BY 1").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect();
        let marcados = count(&s.conn, "SELECT COUNT(*) FROM external_refs WHERE entity_type='player' AND json_extract(raw_json,'$.potential_invalid')=1");
        (rep.unwrap(), pots, marcados)
    };
    let (rep, pots, marcados) = rodar(&ruim);
    let (_, pots_neutro, marcados_neutro) = rodar(&neutro);
    assert_eq!(pots, pots_neutro, "potencial 75 deve virar o neutro, não 10 nem 100");
    assert_eq!((marcados, marcados_neutro), (5, 0));
    assert_eq!(rep.invalid_potential, vec!["defeituoso: 5 jogadores".to_string()]);
    assert!(rep.warnings.iter().any(|w| w.contains("Potencial fora de 0..=10")));
}

#[test]
fn falha_no_meio_desfaz_tudo_e_nao_deixa_carreira() {
    let (teams, codes, cfg) = mundo();
    // 1) direto numa conexão: gatilho explode no 20º jogador, depois de várias inserções
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    migrations::migrate(&mut conn).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER boom BEFORE INSERT ON players WHEN (SELECT COUNT(*) FROM players) >= 19
         BEGIN SELECT RAISE(ABORT,'queda no meio da importação'); END;").unwrap();
    assert!(import_top_division(&mut conn, &teams, &codes, &cfg, &spec(Some(4))).is_err());
    for t in ["countries", "leagues", "clubs", "players", "contracts", "external_refs", "seasons", "matches"] {
        assert_eq!(count(&conn, &format!("SELECT COUNT(*) FROM {t}")), 0, "{t} ficou com resíduo");
    }
    // 2) via create_career: nenhuma pasta de save sobra
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let r = mgr.create_career("Falha", |c| {
        c.execute_batch("CREATE TRIGGER boom BEFORE INSERT ON clubs BEGIN SELECT RAISE(ABORT,'x'); END;")?;
        import_top_division(c, &teams, &codes, &cfg, &spec(Some(4)))?;
        Ok(())
    });
    assert!(r.is_err());
    assert!(mgr.list_saves().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn entradas_invalidas_sao_recusadas_com_regra_clara() {
    let (teams, codes, cfg) = mundo();
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    migrations::migrate(&mut conn).unwrap();
    let mut s = spec(Some(4));
    s.country_code = "XXX".into();
    assert!(matches!(import_top_division(&mut conn, &teams, &codes, &cfg, &s), Err(FmError::Rule(_))));
    assert!(matches!(import_top_division(&mut conn, &teams, &codes, &cfg, &spec(Some(50))), Err(FmError::Rule(_))));
    assert!(matches!(import_top_division(&mut conn, &teams, &codes, &[], &spec(None)), Err(FmError::Rule(_))));
    // segunda importação na mesma carreira (já tem temporada) é recusada e não altera nada
    import_top_division(&mut conn, &teams, &codes, &cfg, &spec(Some(4))).unwrap();
    let antes = fingerprint(&conn).unwrap();
    assert!(matches!(import_top_division(&mut conn, &teams, &codes, &cfg, &spec(Some(4))), Err(FmError::Rule(_))));
    assert_eq!(fingerprint(&conn).unwrap(), antes);
}

/// Teste com os arquivos REAIS do usuário. Só roda se as variáveis apontarem para eles
/// (nada do Brasfoot é versionado no repositório).
#[test]
fn dados_reais_do_brasfoot_quando_disponiveis() {
    let (Ok(teams_dir), Ok(cfg_dir)) = (std::env::var("FM_BRASFOOT_TEAMS_DIR"), std::env::var("FM_BRASFOOT_CFG_DIR")) else {
        eprintln!("(ignorado: defina FM_BRASFOOT_TEAMS_DIR e FM_BRASFOOT_CFG_DIR)");
        return;
    };
    let ds = fm_import::brasfoot::load_teams_dir(std::path::Path::new(&teams_dir)).unwrap();
    assert!(ds.failures.is_empty(), "{:?}", ds.failures);
    assert!(ds.teams.len() > 4000, "{}", ds.teams.len());
    let (codes, cfgs) = fm_import::brasfoot::load_league_configs(std::path::Path::new(&cfg_dir)).unwrap();
    assert!(codes.len() >= 200);
    let dir = tempfile::tempdir().unwrap();
    let mut rep = None;
    let s = SaveManager::new(dir.path()).unwrap()
        .create_career("Brasileirão real", |c| {
            rep = Some(import_top_division(c, &ds.teams, &codes, &cfgs["BRA"],
                &ImportSpec { country_code: "BRA".into(), top_n: None, season_year: 2026, balance: BalancePolicy::default() })?);
            Ok(())
        }).unwrap();
    let rep = rep.unwrap();
    assert_eq!(rep.clubs.len(), 20);
    // defeito conhecido do arquivo do Corinthians (potencial 67 a 89) tem de ser detectado e avisado
    assert!(rep.invalid_potential.iter().any(|x| x.starts_with("corinthians_bra")), "{:?}", rep.invalid_potential);
    assert!(rep.extrapolated_levels.is_empty(), "{:?}", rep.extrapolated_levels);
    // regra de caixa do usuário na Série A real: 8 clubes de nível 18 ou mais com 15 mi, 12 com 10 mi
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM clubs WHERE initial_balance_cents=15000000*100"), 8);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM clubs WHERE initial_balance_cents=10000000*100"), 12);
    assert!(audit(&s.conn).unwrap().is_ok());
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches"), 20 * 19);
    let nomes: Vec<&str> = rep.clubs.iter().map(|c| c.name.as_str()).collect();
    for esperado in ["Flamengo", "Palmeiras", "Cruzeiro", "Corinthians", "Fluminense", "Mirassol", "Remo", "Chapecoense"] {
        assert!(nomes.contains(&esperado), "{esperado} ausente de {nomes:?}");
    }
    eprintln!("{} clubes, {} jogadores; avisos: {:?}", rep.clubs.len(), rep.players_imported, rep.warnings);
}
