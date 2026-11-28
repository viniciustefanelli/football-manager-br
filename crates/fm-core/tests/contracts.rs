mod common;
use common::*;
use fm_core::audit::audit;
use fm_core::contracts::*;
use fm_core::date::Date;
use fm_core::db::game_date;
use fm_core::fingerprint::fingerprint;
use fm_core::ids::{ClubId, PlayerId};
use fm_core::matchday::*;
use fm_core::save::SaveManager;
use fm_core::transfer::{release_player, severance_cents};
use fm_core::valuation::*;
use fm_core::{season, FmError};
use rusqlite::Connection;

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn club(c: &Connection, n: usize) -> ClubId {
    c.query_row("SELECT id FROM clubs ORDER BY id LIMIT 1 OFFSET ?1", [n as i64], |r| r.get(0)).unwrap()
}
fn players_of(c: &Connection, club: &ClubId, pos: Option<&str>) -> Vec<PlayerId> {
    c.prepare("SELECT id FROM players WHERE club_id=?1 AND (?2 IS NULL OR primary_position=?2) ORDER BY id").unwrap()
        .query_map(rusqlite::params![club, pos], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
}
fn play_all(c: &mut Connection) {
    while play_next_round(c, None, None).is_ok() {}
}
fn ok_audit(c: &Connection) {
    let a = audit(c).unwrap();
    assert!(a.is_ok(), "{:?}", a.issues);
}

#[test]
fn renovacao_aceita_contraproposta_e_recusa_seguem_a_exigencia_do_jogador() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Renovação", &spec(1, 6, 25));
    let me = club(&s.conn, 0);
    let p = players_of(&s.conn, &me, Some("CM"))[0].clone();
    let hoje = game_date(&s.conn).unwrap();
    let demanda = renewal_demand(&s.conn, &p).unwrap();
    assert!(demanda > 0);

    let antes = fingerprint(&s.conn).unwrap();
    // sem acordo, nada muda
    assert_eq!(negotiate_renewal(&mut s.conn, &p, demanda * 9 / 10, 2, hoje).unwrap(), Negotiation::Counter { salary_cents: demanda });
    assert!(matches!(negotiate_renewal(&mut s.conn, &p, demanda / 2, 2, hoje).unwrap(), Negotiation::Refused(_)));
    assert_eq!(fingerprint(&s.conn).unwrap(), antes, "contraproposta e recusa não alteram o jogo");
    // entradas inválidas
    for (sal, anos) in [(demanda, 0), (demanda, 6), (0, 2), (-5, 2)] {
        assert!(matches!(negotiate_renewal(&mut s.conn, &p, sal, anos, hoje), Err(FmError::Rule(_))), "{sal} {anos}");
    }
    // aceite
    assert_eq!(negotiate_renewal(&mut s.conn, &p, demanda, 3, hoje).unwrap(), Negotiation::Accepted);
    let (n, sal, fim): (i64, i64, String) = s.conn.query_row(
        "SELECT COUNT(*),MAX(salary_cents),MAX(end_date) FROM contracts WHERE player_id=?1 AND status='active'", [&p], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!((n, sal), (1, demanda), "um único contrato ativo, com o salário combinado");
    assert_eq!(fim, Date::new(hoje.y + 3, 12, 31).to_string());
    ok_audit(&s.conn);
    // quem não tem contrato não renova
    release_player(&mut s.conn, &p, hoje).unwrap();
    assert!(matches!(negotiate_renewal(&mut s.conn, &p, demanda, 2, hoje), Err(FmError::Rule(_))));
}

#[test]
fn rescisao_cobra_multa_exata_conserva_o_dinheiro_e_respeita_o_elenco() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Rescisão", &spec(1, 6, 25));
    let me = club(&s.conn, 0);
    let hoje = game_date(&s.conn).unwrap();
    let p = players_of(&s.conn, &me, Some("CM"))[0].clone();
    // lineup salvo contém o jogador
    let squad = load_squad(&s.conn, &me).unwrap();
    let ids: Vec<PlayerId> = squad.iter().map(|m| m.card.id.clone()).collect();
    let mut xi = vec![p.clone()];
    xi.extend(ids.iter().filter(|i| **i != p).take(10).cloned());
    save_setup(&mut s.conn, &me, &SavedSetup { formation: "4-4-2".into(), tactics: fm_core::engine::Tactics::NEUTRAL, xi, bench: vec![] }).unwrap();

    let (sal, fim): (i64, String) = s.conn.query_row("SELECT salary_cents,end_date FROM contracts WHERE player_id=?1 AND status='active'", [&p], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    let multa = severance_cents(sal, Date::parse(&fim).unwrap(), hoje);
    assert!(multa > 0 && multa <= sal * 2, "multa de meio salário do que resta: {multa}");
    let bal0: i64 = s.conn.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&me], |r| r.get(0)).unwrap();
    let t = release_player(&mut s.conn, &p, hoje).unwrap();
    let bal1: i64 = s.conn.query_row("SELECT balance_cents FROM clubs WHERE id=?1", [&me], |r| r.get(0)).unwrap();
    assert_eq!(bal0 - bal1, multa, "o clube paga exatamente a multa");
    assert_eq!(count(&s.conn, &format!("SELECT -amount_cents FROM ledger WHERE category='release_fee' AND ref_id='{t}'")), multa);
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE id='{p}' AND club_id IS NULL")), 1);
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM contracts WHERE player_id='{p}' AND status='active'")), 0);
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM lineup_slots WHERE player_id='{p}'")), 0, "sai da escalação salva");
    ok_audit(&s.conn);
    assert_eq!(severance_cents(sal, Date::new(2026, 6, 1), Date::new(2026, 6, 1)), 0, "contrato no fim: sem multa");

    // sem caixa para a multa: recusa e nada muda
    let q = players_of(&s.conn, &me, Some("ST"))[0].clone();
    s.conn.execute("UPDATE clubs SET initial_balance_cents=0, balance_cents=0 WHERE id=?1", [&me]).unwrap();
    s.conn.execute("DELETE FROM ledger WHERE club_id=?1", [&me]).unwrap();
    let f = fingerprint(&s.conn).unwrap();
    assert!(matches!(release_player(&mut s.conn, &q, hoje), Err(FmError::Rule(m)) if m.contains("caixa insuficiente")));
    assert_eq!(fingerprint(&s.conn).unwrap(), f);
}

#[test]
fn limites_de_elenco_minimo_maximo_e_goleiros() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Limites", &spec(1, 6, 25));
    let (a, b) = (club(&s.conn, 0), club(&s.conn, 1));
    let hoje = game_date(&s.conn).unwrap();
    // goleiros: o sintético tem 3 por clube; rescindir até sobrar 2 funciona, o terceiro é recusado
    let gks = players_of(&s.conn, &a, Some("GK"));
    release_player(&mut s.conn, &gks[0], hoje).unwrap();
    let r = release_player(&mut s.conn, &gks[1], hoje);
    assert!(matches!(&r, Err(FmError::Rule(m)) if m.contains("goleiros")), "{r:?}");
    // mínimo: do clube A só se pode tirar até restarem 18
    let mut feitos = 1;
    for p in players_of(&s.conn, &a, None) {
        match release_player(&mut s.conn, &p, hoje) {
            Ok(_) => feitos += 1,
            Err(FmError::Rule(_)) => {}
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{a}'")), MIN_SQUAD as i64, "feitos {feitos}");
    // máximo: B recebe agentes livres até 40; o 41º é recusado
    let livres = free_agents(&s.conn, None, 100).unwrap();
    assert_eq!(livres.len(), 25 - MIN_SQUAD + 0);
    let mut signed = 0;
    for l in &livres {
        if let Ok(Negotiation::Accepted) = sign_free_agent(&mut s.conn, &b, &l.player_id, l.demand_cents, 1, hoje) { signed += 1 }
    }
    assert_eq!(signed, livres.len());
    let tam: i64 = count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{b}'"));
    assert_eq!(tam, 25 + livres.len() as i64);
    assert!(tam <= MAX_SQUAD as i64);
    ok_audit(&s.conn);
}

#[test]
fn agentes_livres_negociam_pelo_salario_e_vem_ordenados_por_forca() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Livres", &spec(1, 6, 25));
    let (a, b) = (club(&s.conn, 0), club(&s.conn, 1));
    let hoje = game_date(&s.conn).unwrap();
    // só jogadores de linha: liberar goleiros demais viola (com razão) a regra de 2 goleiros, e os IDs são aleatórios
    let linha: Vec<PlayerId> = s.conn.prepare("SELECT id FROM players WHERE club_id=?1 AND primary_position!='GK' ORDER BY id LIMIT 5").unwrap()
        .query_map([&a], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    for p in linha {
        release_player(&mut s.conn, &p, hoje).unwrap();
    }
    let lista = free_agents(&s.conn, None, 50).unwrap();
    assert_eq!(lista.len(), 5);
    assert!(lista.windows(2).all(|w| w[0].ability >= w[1].ability), "do mais forte para o mais fraco");
    let so_zag = free_agents(&s.conn, Some("CB"), 50).unwrap();
    assert!(so_zag.iter().all(|f| f.position == "CB"));
    let alvo = &lista[0];
    let f = fingerprint(&s.conn).unwrap();
    assert!(matches!(sign_free_agent(&mut s.conn, &b, &alvo.player_id, alvo.demand_cents / 2, 2, hoje).unwrap(), Negotiation::Refused(_)));
    assert_eq!(sign_free_agent(&mut s.conn, &b, &alvo.player_id, alvo.demand_cents * 9 / 10, 2, hoje).unwrap(), Negotiation::Counter { salary_cents: alvo.demand_cents });
    assert_eq!(fingerprint(&s.conn).unwrap(), f, "sem acordo nada muda");
    assert_eq!(sign_free_agent(&mut s.conn, &b, &alvo.player_id, alvo.demand_cents, 2, hoje).unwrap(), Negotiation::Accepted);
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE id='{}' AND club_id='{b}'", alvo.player_id)), 1);
    assert!(matches!(sign_free_agent(&mut s.conn, &b, &alvo.player_id, alvo.demand_cents, 2, hoje), Err(FmError::Rule(_))), "já não é agente livre");
    ok_audit(&s.conn);
}

#[test]
fn virada_de_temporada_usuario_perde_os_vencidos_e_a_ia_renova_os_melhores() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Vencimentos", &spec(1, 10, 25));
    let me = club(&s.conn, 0);
    set_user_club(&s.conn, &me).unwrap();
    play_all(&mut s.conn);
    let vencendo = expiring(&s.conn, &me).unwrap();
    assert!(!vencendo.is_empty(), "o mundo sintético tem contratos acabando em 2026");
    // o usuário renova um dos vencidos antes de virar
    let salvo = vencendo[0].clone();
    let hoje = game_date(&s.conn).unwrap();
    let dem = renewal_demand(&s.conn, &salvo.player_id).unwrap();
    assert_eq!(negotiate_renewal(&mut s.conn, &salvo.player_id, dem, 2, hoje).unwrap(), Negotiation::Accepted);
    let restantes = expiring(&s.conn, &me).unwrap();
    assert_eq!(restantes.len(), vencendo.len() - 1);
    // melhores dos clubes da IA que vencem (para conferir a renovação)
    let melhores: Vec<(ClubId, ContractInfo)> = (1..10).filter_map(|i| {
        let c = club(&s.conn, i);
        expiring(&s.conn, &c).unwrap().into_iter().filter(|x| x.age <= 36).max_by_key(|x| x.ability).map(|x| (c, x))
    }).collect();

    let rep = season::advance_season(&mut s.conn).unwrap().expiry;
    assert_eq!(rep.user_released.len(), restantes.len());
    for r in &restantes {
        assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE id='{}' AND club_id IS NULL", r.player_id)), 1, "{} virou agente livre", r.name);
    }
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE id='{}' AND club_id='{me}'", salvo.player_id)), 1, "o renovado fica");
    // IA: nunca abaixo de 22 jogadores nem de 2 goleiros; os melhores vencidos foram renovados
    for i in 1..10 {
        let c = club(&s.conn, i);
        let (n, gk): (i64, i64) = s.conn.query_row("SELECT COUNT(*),SUM(primary_position='GK') FROM players WHERE club_id=?1", [&c], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(n >= 22 && gk >= 2, "clube {i}: {n} jogadores, {gk} goleiros");
    }
    for (c, melhor) in &melhores {
        let fica: i64 = count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE id='{}' AND club_id='{c}'", melhor.player_id));
        assert_eq!(fica, 1, "o melhor jogador vencido da IA ({}) deveria ser renovado", melhor.name);
        let (sal, fim): (i64, String) = s.conn.query_row("SELECT salary_cents,end_date FROM contracts WHERE player_id=?1 AND status='active'", [&melhor.player_id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(sal >= salary_demand_cents(melhor.ability as i32, melhor.age, Some(melhor.salary_cents)) - 1);
        assert!(fim > "2026-12-31".to_string());
    }
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfers WHERE kind='release' AND to_club_id IS NULL"), (rep.user_released.len() + rep.ai_released) as i64);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM players WHERE club_id IS NULL"), (rep.user_released.len() + rep.ai_released) as i64, "agentes livres = liberados");
    ok_audit(&s.conn);
}

#[test]
fn oito_temporadas_mantem_elencos_validos_e_contratos_sem_vencidos_ativos() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Longa", &spec(1, 10, 25));
    let me = club(&s.conn, 0);
    set_user_club(&s.conn, &me).unwrap();
    for ano in 0..8 {
        // o usuário renova tudo que vence (como um jogador cuidadoso)
        play_all(&mut s.conn);
        let hoje = game_date(&s.conn).unwrap();
        for c in expiring(&s.conn, &me).unwrap() {
            let d = renewal_demand(&s.conn, &c.player_id).unwrap();
            negotiate_renewal(&mut s.conn, &c.player_id, d, 2, hoje).unwrap();
        }
        season::advance_season(&mut s.conn).unwrap();
        ok_audit(&s.conn);
        for i in 0..10 {
            let c = club(&s.conn, i);
            let n = count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{c}'"));
            // o mundo sintético não tem entrada de jovens (Fase 4b): com o pool de agentes livres esgotado, 21 ou 22 é normal
            assert!((MIN_SQUAD as i64..=MAX_SQUAD as i64).contains(&n), "ano {ano} clube {i}: {n} jogadores");
        }
        let hoje = game_date(&s.conn).unwrap();
        assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM contracts WHERE status='active' AND end_date<'{hoje}'")), 0, "contrato vencido ainda ativo");
        assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM players p WHERE club_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM contracts k WHERE k.player_id=p.id AND k.status='active')"), 0);
    }
}
