mod common;
use common::*;
use fm_core::audit::audit;
use fm_core::date::Date;
use fm_core::db::game_date;
use fm_core::fingerprint::fingerprint;
use fm_core::ids::{ClubId, PlayerId};
use fm_core::market::*;
use fm_core::matchday::*;
use fm_core::save::SaveManager;
use fm_core::valuation::*;
use fm_core::{season, FmError};
use rusqlite::Connection;

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn club(c: &Connection, n: usize) -> ClubId {
    c.query_row("SELECT id FROM clubs ORDER BY id LIMIT 1 OFFSET ?1", [n as i64], |r| r.get(0)).unwrap()
}
fn ok_audit(c: &Connection) {
    let a = audit(c).unwrap();
    assert!(a.is_ok(), "{:?}", a.issues);
}
fn total_cash(c: &Connection) -> i64 {
    count(c, "SELECT SUM(balance_cents) FROM clubs")
}
/// Jogador de rotação (fora dos 18 melhores) do clube: o vendedor não o trata como peça importante.
fn spare(c: &Connection, club: &ClubId) -> PlayerId {
    c.query_row("SELECT id FROM players WHERE club_id=?1 ORDER BY current_ability DESC, id LIMIT 1 OFFSET MIN(20, (SELECT COUNT(*) FROM players WHERE club_id=?1)-1)", [club], |r| r.get(0)).unwrap()
}

#[test]
fn janelas_abrem_de_janeiro_a_marco_e_de_julho_a_agosto() {
    for (m, aberta) in [(1, true), (2, true), (3, true), (4, false), (5, false), (6, false), (7, true), (8, true), (9, false), (12, false)] {
        assert_eq!(window_open(Date::new(2026, m, 10)), aberta, "mês {m}");
    }
}

#[test]
fn proposta_segue_os_limiares_do_vendedor_e_do_jogador_e_conserva_o_dinheiro() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Compra", &spec(1, 6, 25));
    let (me, other) = (club(&s.conn, 0), club(&s.conn, 1));
    let p = spare(&s.conn, &other);
    let hoje = game_date(&s.conn).unwrap();
    assert!(window_open(hoje));
    let ask = ask_price_cents(&s.conn, &p).unwrap();
    assert!(ask > 0);
    let (ability, birth): (i64, String) = s.conn.query_row("SELECT current_ability,birth_date FROM players WHERE id=?1", [&p], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    let demanda = salary_demand_cents(ability as i32, Date::parse(&birth).unwrap().age_on(hoje), None);

    let antes = fingerprint(&s.conn).unwrap();
    // taxa muito baixa: recusa; um pouco abaixo: contraproposta; salário baixo: contraproposta do jogador
    assert!(matches!(make_offer(&mut s.conn, &me, &p, ask / 2, demanda, 2, hoje).unwrap(), OfferResult::Refused(_)));
    assert_eq!(make_offer(&mut s.conn, &me, &p, ask * 9 / 10, demanda, 2, hoje).unwrap(), OfferResult::CounterFee(ask));
    assert_eq!(make_offer(&mut s.conn, &me, &p, ask, demanda * 9 / 10, 2, hoje).unwrap(), OfferResult::CounterSalary(demanda));
    assert!(matches!(make_offer(&mut s.conn, &me, &p, ask, demanda / 2, 2, hoje).unwrap(), OfferResult::Refused(_)));
    assert_eq!(fingerprint(&s.conn).unwrap(), antes, "recusas e contrapropostas não alteram o jogo");
    for (taxa, sal, anos) in [(-1, demanda, 2), (ask, 0, 2), (ask, demanda, 0), (ask, demanda, 6)] {
        assert!(matches!(make_offer(&mut s.conn, &me, &p, taxa, sal, anos, hoje), Err(FmError::Rule(_))), "{taxa} {sal} {anos}");
    }
    assert!(matches!(make_offer(&mut s.conn, &other, &p, ask, demanda, 2, hoje), Err(FmError::Rule(_))), "não compra o próprio jogador");

    let caixa = total_cash(&s.conn);
    let (saldo_me, saldo_other): (i64, i64) = (
        count(&s.conn, &format!("SELECT balance_cents FROM clubs WHERE id='{me}'")),
        count(&s.conn, &format!("SELECT balance_cents FROM clubs WHERE id='{other}'")),
    );
    assert_eq!(make_offer(&mut s.conn, &me, &p, ask, demanda, 2, hoje).unwrap(), OfferResult::Accepted);
    assert_eq!(total_cash(&s.conn), caixa, "o dinheiro só muda de mãos");
    assert_eq!(count(&s.conn, &format!("SELECT balance_cents FROM clubs WHERE id='{me}'")), saldo_me - ask);
    assert_eq!(count(&s.conn, &format!("SELECT balance_cents FROM clubs WHERE id='{other}'")), saldo_other + ask);
    let dono: ClubId = s.conn.query_row("SELECT club_id FROM players WHERE id=?1", [&p], |r| r.get(0)).unwrap();
    assert_eq!(dono, me);
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM contracts WHERE player_id='{p}' AND status='active'")), 1);
    ok_audit(&s.conn);
}

#[test]
fn fora_da_janela_nao_ha_transferencia_e_o_vendedor_nao_deixa_o_elenco_incompleto() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Janela", &spec(1, 10, 25));
    let (me, other) = (club(&s.conn, 0), club(&s.conn, 1));
    let p = spare(&s.conn, &other);
    let ask = ask_price_cents(&s.conn, &p).unwrap();
    // chega a abril (rodada 11 em diante)
    while !matches!(game_date(&s.conn).unwrap().m, 4..=6) {
        play_next_round(&mut s.conn, None, None).unwrap();
    }
    let hoje = game_date(&s.conn).unwrap();
    assert!(!window_open(hoje));
    assert!(matches!(make_offer(&mut s.conn, &me, &p, ask * 2, 10_000_000, 2, hoje), Err(FmError::Rule(m)) if m.contains("janela")));

    // na janela seguinte (julho), um vendedor com 18 jogadores não vende (a IA pode ter reposto o elenco até 26 antes disso)
    let n = count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{other}'"));
    s.conn.execute("UPDATE contracts SET status='ended' WHERE player_id IN (SELECT id FROM players WHERE club_id=?1 ORDER BY id LIMIT ?2)", rusqlite::params![&other, n - 18]).unwrap();
    s.conn.execute("UPDATE players SET club_id=NULL WHERE id IN (SELECT player_id FROM contracts WHERE club_id=?1 AND status='ended')", [&other]).unwrap();
    s.conn.execute("DELETE FROM lineup_slots WHERE player_id IN (SELECT id FROM players WHERE club_id IS NULL)", []).unwrap();
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{other}'")), 18);
    let jul = Date::new(hoje.y, 7, 10);
    let p2 = spare(&s.conn, &other);
    let r = make_offer(&mut s.conn, &me, &p2, ask * 3, 10_000_000, 2, jul);
    assert!(matches!(r, Ok(OfferResult::Refused(_))), "{r:?}");
}

#[test]
fn propostas_recebidas_podem_ser_aceitas_ou_recusadas_e_a_transferencia_retira_as_outras() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Recebidas", &spec(1, 6, 25));
    let (me, b1, b2) = (club(&s.conn, 0), club(&s.conn, 1), club(&s.conn, 2));
    let hoje = game_date(&s.conn).unwrap();
    let (p, q) = (spare(&s.conn, &me), s.conn.query_row::<PlayerId, _, _>("SELECT id FROM players WHERE club_id=?1 ORDER BY current_ability DESC, id LIMIT 1 OFFSET 22", [&me], |r| r.get(0)).unwrap());
    let ins = |c: &Connection, id: &str, player: &PlayerId, buyer: &ClubId, fee: i64| {
        c.execute("INSERT INTO transfer_offers(id,player_id,buyer_club_id,seller_club_id,fee_cents,salary_cents,years,status,created_date,expires_date)
                   VALUES(?1,?2,?3,?4,?5,60000000,2,'pending',?6,?7)", rusqlite::params![id, player, buyer, me, fee, hoje.to_string(), hoje.add_days(14).to_string()]).unwrap();
    };
    ins(&s.conn, "o1", &p, &b1, 30_000_000_00);
    ins(&s.conn, "o2", &p, &b2, 28_000_000_00);
    ins(&s.conn, "o3", &q, &b1, 10_000_000_00);
    ok_audit(&s.conn);
    assert_eq!(pending_offers(&s.conn, &me).unwrap().len(), 3);

    respond_to_offer(&mut s.conn, "o3", false, hoje).unwrap();
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfer_offers WHERE id='o3' AND status='rejected'"), 1);
    assert!(matches!(respond_to_offer(&mut s.conn, "o3", true, hoje), Err(FmError::Rule(_))), "proposta já resolvida");

    let caixa = total_cash(&s.conn);
    respond_to_offer(&mut s.conn, "o1", true, hoje).unwrap();
    assert_eq!(total_cash(&s.conn), caixa);
    let dono: ClubId = s.conn.query_row("SELECT club_id FROM players WHERE id=?1", [&p], |r| r.get(0)).unwrap();
    assert_eq!(dono, b1);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfer_offers WHERE id='o1' AND status='accepted'"), 1);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfer_offers WHERE id='o2' AND status='withdrawn'"), 1, "a outra proposta pelo mesmo jogador cai");
    assert!(pending_offers(&s.conn, &me).unwrap().is_empty());
    assert!(matches!(respond_to_offer(&mut s.conn, "nao-existe", true, hoje), Err(FmError::Rule(_))));
    ok_audit(&s.conn);
}

#[test]
fn aceitar_proposta_que_deixa_o_elenco_incompleto_falha_sem_mudar_nada() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Incompleto", &spec(1, 6, 25));
    let (me, b1) = (club(&s.conn, 0), club(&s.conn, 1));
    let hoje = game_date(&s.conn).unwrap();
    s.conn.execute("UPDATE contracts SET status='ended' WHERE player_id IN (SELECT id FROM players WHERE club_id=?1 ORDER BY id LIMIT 7)", [&me]).unwrap();
    s.conn.execute("UPDATE players SET club_id=NULL WHERE id IN (SELECT player_id FROM contracts WHERE club_id=?1 AND status='ended')", [&me]).unwrap();
    s.conn.execute("DELETE FROM lineup_slots WHERE player_id IN (SELECT id FROM players WHERE club_id IS NULL)", []).unwrap();
    let p = spare(&s.conn, &me);
    s.conn.execute("INSERT INTO transfer_offers(id,player_id,buyer_club_id,seller_club_id,fee_cents,salary_cents,years,status,created_date,expires_date)
                    VALUES('o',?1,?2,?3,1000000,60000000,2,'pending',?4,?5)", rusqlite::params![p, b1, me, hoje.to_string(), hoje.add_days(14).to_string()]).unwrap();
    let antes = fingerprint(&s.conn).unwrap();
    assert!(matches!(respond_to_offer(&mut s.conn, "o", true, hoje), Err(FmError::Rule(_))));
    assert_eq!(fingerprint(&s.conn).unwrap(), antes);
}

#[test]
fn ia_repoe_elenco_curto_com_agentes_livres_e_so_gasta_o_que_cabe() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Reposição", &spec(1, 6, 25));
    let (me, ia) = (club(&s.conn, 0), club(&s.conn, 1));
    set_user_club(&s.conn, &me).unwrap();
    // o clube da IA perde 5 jogadores (agentes livres) e fica com 20
    s.conn.execute("UPDATE contracts SET status='ended' WHERE player_id IN (SELECT id FROM players WHERE club_id=?1 ORDER BY id LIMIT 5)", [&ia]).unwrap();
    s.conn.execute("UPDATE players SET club_id=NULL WHERE id IN (SELECT player_id FROM contracts WHERE club_id=?1 AND status='ended')", [&ia]).unwrap();
    s.conn.execute("DELETE FROM lineup_slots WHERE player_id IN (SELECT id FROM players WHERE club_id IS NULL)", []).unwrap();
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{ia}'")), 20);
    let livres_antes = count(&s.conn, "SELECT COUNT(*) FROM players WHERE club_id IS NULL");
    let mut total = 0;
    for _ in 0..4 {
        let r = play_next_round(&mut s.conn, Some(&me), None).unwrap();
        total += r.market.free_agent_signings;
        if total == r.market.free_agent_signings {
            let n1 = count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{ia}'"));
            assert!(n1 >= 22, "o clube mais necessitado é atendido primeiro: {n1}");
        }
    }
    let n = count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{ia}'"));
    let vendidos = count(&s.conn, &format!("SELECT COUNT(*) FROM transfers WHERE from_club_id='{ia}' AND kind='permanent'"));
    assert!(n + vendidos >= 22, "elenco reposto: {n} (+{vendidos} vendidos em trocas da IA)");
    assert_eq!(total, 5, "o pool de 5 agentes livres foi todo aproveitado");
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM players WHERE club_id IS NULL"), livres_antes - 5);
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM players WHERE club_id='{ia}' AND primary_position='GK'")) >= 2, true);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfers WHERE kind='free' AND fee_cents!=0"), 0);
    ok_audit(&s.conn);
}

#[test]
fn mercado_roda_na_transacao_da_rodada_ou_a_rodada_inteira_some() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Atômico", &spec(1, 6, 25));
    let (me, ia) = (club(&s.conn, 0), club(&s.conn, 1));
    set_user_club(&s.conn, &me).unwrap();
    s.conn.execute("UPDATE contracts SET status='ended' WHERE player_id IN (SELECT id FROM players WHERE club_id=?1 ORDER BY id LIMIT 4)", [&ia]).unwrap();
    s.conn.execute("UPDATE players SET club_id=NULL WHERE id IN (SELECT player_id FROM contracts WHERE club_id=?1 AND status='ended')", [&ia]).unwrap();
    s.conn.execute("DELETE FROM lineup_slots WHERE player_id IN (SELECT id FROM players WHERE club_id IS NULL)", []).unwrap();
    let antes = fingerprint(&s.conn).unwrap();
    // o mercado roda ANTES do avanço da data: se esse passo final falhar, tudo (partidas, finanças, contratações) volta
    s.conn.execute_batch("CREATE TRIGGER boom BEFORE UPDATE ON game_state BEGIN SELECT RAISE(ABORT,'queda no fim da rodada'); END;").unwrap();
    assert!(play_next_round(&mut s.conn, Some(&me), None).is_err());
    assert_eq!(fingerprint(&s.conn).unwrap(), antes);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM transfers WHERE kind='free'"), 0);
    s.conn.execute_batch("DROP TRIGGER boom").unwrap();
    let r = play_next_round(&mut s.conn, Some(&me), None).unwrap();
    assert!(r.market.free_agent_signings >= 1, "sem a falha, a contratação acontece");
}

#[test]
fn recarregar_o_save_e_continuar_reproduz_o_mercado_exatamente() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Mercado reprodutível", &spec(1, 8, 25));
    let id = s.career_id().to_string();
    let me = club(&s.conn, 0);
    set_user_club(&s.conn, &me).unwrap();
    // força movimento: alguns clubes ficam curtos, com agentes livres disponíveis
    for n in 1..4 {
        let c = club(&s.conn, n);
        s.conn.execute("UPDATE contracts SET status='ended' WHERE player_id IN (SELECT id FROM players WHERE club_id=?1 ORDER BY id LIMIT 3)", [&c]).unwrap();
    }
    s.conn.execute("UPDATE players SET club_id=NULL WHERE id IN (SELECT player_id FROM contracts WHERE status='ended')", []).unwrap();
    s.conn.execute("DELETE FROM lineup_slots WHERE player_id IN (SELECT id FROM players WHERE club_id IS NULL)", []).unwrap();
    for _ in 0..4 {
        play_next_round(&mut s.conn, Some(&me), None).unwrap();
    }
    s.save().unwrap();
    for _ in 0..6 {
        play_next_round(&mut s.conn, Some(&me), None).unwrap();
    }
    let f = fingerprint(&s.conn).unwrap();
    let transfers = count(&s.conn, "SELECT COUNT(*) FROM transfers");
    assert!(transfers > 0, "o teste só vale se houve movimento");
    s.close();
    let (mut s2, _) = mgr.load(&id).unwrap();
    for _ in 0..6 {
        play_next_round(&mut s2.conn, Some(&me), None).unwrap();
    }
    assert_eq!(fingerprint(&s2.conn).unwrap(), f, "mesmas contratações, mesmas propostas, mesmos valores");
    assert_eq!(count(&s2.conn, "SELECT COUNT(*) FROM transfers"), transfers);
}

#[test]
fn ia_faz_propostas_pelos_jogadores_do_usuario_dentro_das_regras() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut vistas = 0;
    // 12% por rodada de janela: em uma temporada a chance de nenhuma proposta é ~25%; 6 carreiras tornam a falha desprezível
    for k in 0..6 {
        let mut s = new_career(&mgr, &format!("Cobiçado {k}"), &spec(1, 10, 25));
        let me = club(&s.conn, 0);
        set_user_club(&s.conn, &me).unwrap();
        loop {
            match play_next_round(&mut s.conn, Some(&me), None) {
                Ok(_) => {}
                Err(FmError::Rule(m)) if m.contains("não há partidas") => break,
                Err(e) => panic!("a rodada falhou: {e}"),
            }
            for o in pending_offers(&s.conn, &me).unwrap() {
                vistas += 1;
                assert_ne!(o.buyer_id, me);
                let dono: ClubId = s.conn.query_row("SELECT club_id FROM players WHERE id=?1", [&o.player_id], |r| r.get(0)).unwrap();
                assert_eq!(dono, me, "só há proposta por jogador do usuário");
                assert!(o.fee_cents > 0 && o.salary_cents > 0 && (1..=5).contains(&o.years));
                let hoje = game_date(&s.conn).unwrap();
                respond_to_offer(&mut s.conn, &o.id, false, hoje).unwrap();
            }
        }
        ok_audit(&s.conn);
        if vistas > 0 {
            break;
        }
    }
    assert!(vistas > 0, "em 6 temporadas a IA deveria ter feito pelo menos uma proposta");
}
