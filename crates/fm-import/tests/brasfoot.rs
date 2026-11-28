use fm_import::brasfoot::*;
use fm_import::testutil::*;

fn time() -> TestTeam {
    let mut jan = tp("Jânio", 21, 0);
    jan.left = true;
    jan.potential = 7;
    let mut estrela = tp("Zé 😀 Ünico", 30, 4);
    estrela.tier_f = true;
    estrela.star_local = true;
    estrela.nationality = 5;
    TestTeam { slug: "teste_bra", name: "Time Teste", country: 29, level: 17, reputation: 3, players: vec![jan, estrela, tp("Dedé", 25, 2)] }
}

#[test]
fn decodifica_time_e_jogadores_com_todos_os_campos() {
    let t = parse_ban(&ban_bytes(&time())).unwrap();
    assert_eq!((t.slug.as_str(), t.name.as_str(), t.country_id, t.level, t.reputation), ("teste_bra", "Time Teste", 29, 17, 3));
    assert_eq!((t.capacity, t.color1.as_str(), t.format_version, t.valid), (40_000, "#0000ff", 185, true));
    assert_eq!(t.stadium, "Estádio Time Teste");
    assert_eq!(t.players.len(), 3);
    let (a, b) = (&t.players[0], &t.players[1]);
    assert_eq!((a.name.as_str(), a.age, a.position, a.left_sided, a.potential, a.tier_f, a.star_local), ("Jânio", 21, 0, true, 7, false, false));
    assert_eq!((b.name.as_str(), b.nationality_id, b.tier_f, b.star_local, b.trait1, b.trait2), ("Zé 😀 Ünico", 5, true, true, 3, 5));
}

#[test]
fn recusa_arquivos_de_outro_tipo_ou_incompletos() {
    // um .cfg não é um .ban
    assert!(parse_ban(&cfg_bytes(29, &[("Liga", "A", 20)])).is_err());
    // .ban sem o campo 'n' (reputação)
    let sem_n = serialize(&V::Obj(O { class: "e.t", fields: vec![("a", V::Int(1)), ("l", V::List(vec![]))] }));
    assert!(matches!(parse_ban(&sem_n), Err(BrasfootError::Field(_))));
    // lixo
    assert!(parse_ban(b"nao e um ban").is_err());
    // jogador de classe errada
    let t = serialize(&V::Obj(O {
        class: "e.t",
        fields: vec![("l", V::List(vec![V::Obj(O { class: "x.Y", fields: vec![] })]))],
    }));
    assert!(parse_ban(&t).is_err());
}

#[test]
fn recusa_elenco_absurdo() {
    let jogadores: Vec<TestPlayer> = (0..250).map(|_| tp("Fulano", 20, 3)).collect();
    let t = TestTeam { slug: "gigante", name: "Gigante", country: 29, level: 5, reputation: 0, players: jogadores };
    assert!(parse_ban(&ban_bytes(&t)).is_err());
}

#[test]
fn decodifica_configuracao_de_liga() {
    let divs = parse_cfg(&cfg_bytes(29, &[("Brasileirão", "Série A", 20), ("Brasileirão", "Série B", 20)])).unwrap();
    assert_eq!(divs.len(), 2);
    assert_eq!((divs[0].division, divs[0].n_teams, divs[0].country_id, divs[0].two_legs), (1, 20, 29, false));
    assert_eq!((divs[1].division_name.as_str(), divs[1].two_legs, divs[1].n_relegated), ("Série B", true, 4));
}

#[test]
fn pasta_ignora_lixo_do_macos_e_lista_arquivos_quebrados() {
    let dir = tempfile::tempdir().unwrap();
    let w = |n: &str, b: &[u8]| std::fs::write(dir.path().join(n), b).unwrap();
    w("bom_bra.ban", &ban_bytes(&time()));
    w("._bom_bra.ban", b"resource fork do macOS"); // lixo de zip feito no Mac
    w(".DS_Store", b"x");
    w("leiame.txt", b"x");
    w("quebrado.ban", b"nao e java");
    let ds = load_teams_dir(dir.path()).unwrap();
    assert_eq!(ds.teams.len(), 1);
    assert_eq!(ds.failures.len(), 1);
    assert_eq!(ds.failures[0].0, "quebrado.ban");
}

#[test]
fn mapeia_codigo_dos_paises_a_partir_dos_cfg() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("BRA.cfg"), cfg_bytes(29, &[("Brasileirão", "Série A", 20)])).unwrap();
    std::fs::write(dir.path().join("ESP.cfg"), cfg_bytes(65, &[("La Liga", "Primera", 20)])).unwrap();
    std::fs::write(dir.path().join("._BRA.cfg"), b"lixo").unwrap();
    let (codes, cfgs) = load_league_configs(dir.path()).unwrap();
    assert_eq!(codes.get(&29).map(String::as_str), Some("BRA"));
    assert_eq!(codes.get(&65).map(String::as_str), Some("ESP"));
    assert_eq!(codes.len(), 2);
    assert_eq!(cfgs["BRA"][0].league_name, "Brasileirão");
}
