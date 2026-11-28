mod common;
use common::*;
use fm_core::audit::audit;
use fm_core::finance::*;
use fm_core::fingerprint::fingerprint;
use fm_core::ids::ClubId;
use fm_core::matchday::*;
use fm_core::{season, FmError};
use rusqlite::Connection;

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn first_club(c: &Connection) -> ClubId {
    c.query_row("SELECT id FROM clubs ORDER BY id LIMIT 1", [], |r| r.get(0)).unwrap()
}
fn play_all(c: &mut Connection) -> usize {
    let mut n = 0;
    loop {
        match play_next_round(c, None, None) {
            Ok(_) => n += 1,
            Err(FmError::Rule(m)) if m.contains("não há partidas") => return n,
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn receitas_e_despesas_batem_com_o_livro_caixa() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = fm_core::save::SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Livro-caixa", &spec(1, 10, 25));
    let me = first_club(&s.conn);
    // clube do usuário: a IA do mercado não mexe no elenco dele, então a folha fica fixa no período
    fm_core::matchday::set_user_club(&s.conn, &me).unwrap();
    let p = profile(&s.conn, &me).unwrap();
    for _ in 0..6 {
        play_next_round(&mut s.conn, Some(&me), None).unwrap();
    }
    assert!(audit(&s.conn).unwrap().is_ok(), "{:?}", audit(&s.conn).unwrap().issues);
    let cat = |c: &str| -> i64 { s.conn.query_row("SELECT COALESCE(SUM(amount_cents),0) FROM ledger WHERE club_id=?1 AND category=?2", rusqlite::params![&me, c], |r| r.get(0)).unwrap() };
    let share = |annual: i64| (annual as f64 / p.rounds as f64).round() as i64;
    assert_eq!(cat("salary"), -6 * share(p.payroll_annual), "folha paga por rodada (sem transferências no período)");
    assert_eq!(cat("ops"), -6 * share(p.ops_annual));
    assert_eq!(cat("tv"), 6 * share(p.tv_annual));
    assert_eq!(cat("sponsor"), 6 * share(p.sponsor_annual));
    let home_games = count(&s.conn, &format!("SELECT COUNT(*) FROM matches WHERE status='played' AND home_club_id='{me}'"));
    assert_eq!(count(&s.conn, &format!("SELECT COUNT(*) FROM ledger WHERE club_id='{me}' AND category='ticket'")), home_games);
    assert!(cat("ticket") > 0);
    // todo jogo jogado tem público dentro da capacidade
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played' AND (attendance IS NULL OR attendance>(SELECT capacity FROM clubs WHERE id=home_club_id))"), 0);
    // conservação: o dinheiro de um clube só muda por lançamentos
    let (ini, bal): (i64, i64) = s.conn.query_row("SELECT initial_balance_cents,balance_cents FROM clubs WHERE id=?1", [&me], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    let soma: i64 = s.conn.query_row("SELECT SUM(amount_cents) FROM ledger WHERE club_id=?1", [&me], |r| r.get(0)).unwrap();
    assert_eq!(bal, ini + soma);
}

#[test]
fn preco_do_ingresso_tem_efeito_real_e_um_preco_otimo() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = fm_core::save::SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Preço", &spec(1, 10, 25));
    let me = first_club(&s.conn);
    let outro: ClubId = s.conn.query_row("SELECT id FROM clubs WHERE id!=?1 LIMIT 1", [&me], |r| r.get(0)).unwrap();
    let p = profile(&s.conn, &me).unwrap();
    let ref_price = p.ref_ticket_price;
    let att = |price: i64| expected_attendance(&s.conn, &me, &outro, price).unwrap();
    let rev = |price: i64| att(price) * price;
    // mais caro, menos gente; mais barato, mais gente (até lotar)
    let mults = [0.5, 0.7, 1.0, 1.5, 2.0, 3.0];
    let a: Vec<i64> = mults.iter().map(|m| att((ref_price as f64 * m) as i64)).collect();
    assert!(a.windows(2).all(|w| w[0] >= w[1]), "público deve cair com o preço: {a:?}");
    assert!(a.iter().all(|&x| x <= p.capacity));
    assert!(rev(ref_price * 2) < rev(ref_price), "dobrar o preço reduz a receita (demanda elástica)");
    // existe um preço que lota o estádio e rende mais que o de referência (se ele não lota no de referência)
    if att(ref_price) < p.capacity {
        let lotado = (ref_price / 2..=ref_price).filter(|&pr| att(pr) >= p.capacity).max(); // o MAIOR preço que ainda lota
        let pr = lotado.expect("estádio deveria lotar com ingresso mais barato");
        assert!(rev(pr) > rev(ref_price), "preço que lota ({pr}) rende mais que o de referência ({ref_price})");
        assert!(rev(pr) > rev(pr / 2), "e baixar além do que lota só perde receita");
    }
    // validações do preço
    assert!(set_ticket_price(&s.conn, &me, ref_price / 3).is_err());
    assert!(set_ticket_price(&s.conn, &me, ref_price * 4).is_err());
    set_ticket_price(&s.conn, &me, ref_price * 12 / 10).unwrap();
    assert!(!profile(&s.conn, &me).unwrap().auto_price);
    // o preço escolhido é o cobrado nos jogos em casa
    for _ in 0..4 { play_next_round(&mut s.conn, None, None).unwrap(); }
    let precos: Vec<i64> = s.conn.prepare("SELECT ticket_price_cents FROM matches WHERE status='played' AND home_club_id=?1").unwrap()
        .query_map([&me], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    assert!(!precos.is_empty() && precos.iter().all(|&x| x == ref_price * 12 / 10), "{precos:?}");
    set_ticket_price(&s.conn, &me, 0).unwrap();
    assert!(profile(&s.conn, &me).unwrap().auto_price);
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn premiacao_e_paga_no_fim_da_temporada_por_posicao() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = fm_core::save::SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Prêmios", &spec(1, 10, 25));
    play_all(&mut s.conn);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM ledger WHERE category='prize'"), 0, "nada de prêmio antes do fim");
    let comp: fm_core::ids::CompetitionId = s.conn.query_row("SELECT id FROM competitions LIMIT 1", [], |r| r.get(0)).unwrap();
    let tabela = fm_core::competition::standings(&s.conn, &comp).unwrap();
    season::advance_season(&mut s.conn).unwrap();
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM ledger WHERE category='prize'"), 10);
    for (i, r) in tabela.iter().enumerate() {
        let got: i64 = s.conn.query_row("SELECT amount_cents FROM ledger WHERE category='prize' AND club_id=?1", [&r.club_id], |q| q.get(0)).unwrap();
        assert_eq!(got, prize_cents(1, i + 1, 10), "{}º lugar", i + 1);
    }
    assert!(audit(&s.conn).unwrap().is_ok());
    // a folha NÃO é mais cobrada de uma vez na virada: só entram prêmios
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM ledger WHERE category='salary' AND description LIKE 'folha salarial 2%'"), 0);
}

#[test]
fn resultado_e_financeiro_sao_gravados_juntos_ou_nenhum() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = fm_core::save::SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Atômico", &spec(1, 8, 25));
    let antes = fingerprint(&s.conn).unwrap();
    s.conn.execute_batch("CREATE TRIGGER boom BEFORE INSERT ON ledger WHEN (SELECT COUNT(*) FROM ledger WHERE category='tv') >= 5
        BEGIN SELECT RAISE(ABORT,'queda no meio do financeiro'); END;").unwrap();
    assert!(play_next_round(&mut s.conn, None, None).is_err());
    assert_eq!(fingerprint(&s.conn).unwrap(), antes, "rodada com falha financeira não deixa rastro");
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM matches WHERE status='played'"), 0);
    assert_eq!(count(&s.conn, "SELECT COUNT(*) FROM ledger"), 0);
    s.conn.execute_batch("DROP TRIGGER boom").unwrap();
    play_next_round(&mut s.conn, None, None).unwrap();
    assert!(audit(&s.conn).unwrap().is_ok());
}

#[test]
fn auditoria_detecta_adulteracao_financeira() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = fm_core::save::SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Fraude", &spec(1, 6, 25));
    for _ in 0..3 { play_next_round(&mut s.conn, None, None).unwrap(); }
    let codes = |c: &Connection| -> Vec<String> { audit(c).unwrap().issues.into_iter().map(|i| i.code).collect() };
    assert!(codes(&s.conn).is_empty());
    s.conn.execute("UPDATE matches SET attendance=attendance+1 WHERE id=(SELECT id FROM matches WHERE attendance IS NOT NULL LIMIT 1)", []).unwrap();
    assert!(codes(&s.conn).contains(&"bilheteria_x_livro_caixa".to_string()));
    s.conn.execute("UPDATE matches SET attendance=attendance-1 WHERE attendance IS NOT NULL AND id=(SELECT id FROM matches WHERE attendance IS NOT NULL LIMIT 1)", []).unwrap();
    assert!(codes(&s.conn).is_empty());
    s.conn.execute("UPDATE clubs SET capacity=10 WHERE id=(SELECT home_club_id FROM matches WHERE attendance IS NOT NULL LIMIT 1)", []).unwrap();
    assert!(codes(&s.conn).contains(&"publico_acima_da_capacidade".to_string()));
    let me = first_club(&s.conn);
    s.conn.execute("INSERT INTO ledger(id,club_id,entry_date,category,amount_cents,ref_id,description) VALUES('00000000-0000-4000-8000-000000000001',?1,'2026-01-01','dinheiro_magico',999,NULL,'x')", [&me]).unwrap();
    assert!(codes(&s.conn).contains(&"categoria_invalida_no_livro_caixa".to_string()));
    s.conn.execute("UPDATE clubs SET balance_cents=balance_cents+5 WHERE id=?1", [&me]).unwrap();
    assert!(codes(&s.conn).contains(&"saldo_do_clube_diverge_do_livro_caixa".to_string()));
}

#[test]
fn liga_sintetica_tem_economia_equilibrada_e_desigual_em_dez_temporadas() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = fm_core::save::SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Economia", &spec(1, 20, 25));
    let mut margens = vec![];
    for _ in 0..10 {
        play_all(&mut s.conn);
        let (rec, desp): (i64, i64) = s.conn.query_row(
            "SELECT COALESCE(SUM(CASE WHEN amount_cents>0 THEN amount_cents END),0), COALESCE(-SUM(CASE WHEN amount_cents<0 THEN amount_cents END),0)
             FROM ledger WHERE category IN ('ticket','tv','sponsor','prize','salary','ops')
               AND entry_date>=(SELECT MIN(match_date) FROM matches m JOIN competitions c ON c.id=m.competition_id JOIN seasons s ON s.id=c.season_id WHERE s.status='active')",
            [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        season::advance_season(&mut s.conn).unwrap();
        margens.push((rec - desp) as f64 / rec as f64);
    }
    assert!(audit(&s.conn).unwrap().is_ok());
    let media = margens.iter().sum::<f64>() / margens.len() as f64;
    assert!((-0.25..=0.30).contains(&media), "margem média da liga {:.1}% fora do equilíbrio: {margens:?}", media * 100.0);
    // desigualdade: o saldo final dos clubes se espalha (ricos e pobres)
    let saldos: Vec<i64> = s.conn.prepare("SELECT balance_cents FROM clubs").unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    let (mx, mn) = (saldos.iter().max().unwrap(), saldos.iter().min().unwrap());
    assert!(mx - mn > 20_000_000_00, "saldos muito parecidos: {mn} .. {mx}");
}
