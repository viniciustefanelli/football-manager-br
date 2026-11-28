mod common;
use common::*;
use fm_core::date::Date;
use fm_core::ids::{ClubId, PlayerId};
use fm_core::rng::Rng;
use fm_core::save::SaveManager;
use fm_core::transfer::*;
use fm_core::{db, seed, FmError};

fn total_balance(c: &rusqlite::Connection) -> i64 {
    c.query_row("SELECT SUM(balance_cents) FROM clubs", [], |r| r.get(0)).unwrap()
}

#[test]
fn trezentas_transferencias_em_sequencia_mantem_tudo_consistente() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Mercado", &spec(1, 12, 25));
    let id = s.career_id().to_string();
    let jogadores = ids(&s.conn, "players");
    let dinheiro = total_balance(&s.conn);
    let today = db::game_date(&s.conn).unwrap();
    let mut rng = Rng::new(2024);
    let (mut feitas, mut recusadas) = (0, 0);

    for i in 0..300 {
        let req = seed::random_transfer(&s.conn, &mut rng).unwrap();
        match execute_transfer(&mut s.conn, &req, today) {
            Ok(_) => feitas += 1,
            Err(FmError::Rule(_)) => recusadas += 1, // ex.: saldo insuficiente é recusa legítima
            Err(e) => panic!("erro inesperado: {e}"),
        }
        if i % 25 == 0 {
            assert_audit_ok(&s.conn);
        }
    }
    assert!(feitas > 200, "feitas={feitas} recusadas={recusadas}");
    assert_audit_ok(&s.conn);
    assert_eq!(ids(&s.conn, "players"), jogadores, "jogador apareceu ou sumiu");
    assert_eq!(total_balance(&s.conn), dinheiro, "dinheiro foi criado ou destruído");
    // exatamente um clube por jogador e um contrato ativo por jogador
    let (sem_clube, contratos_ativos): (i64, i64) = s.conn.query_row(
        "SELECT (SELECT COUNT(*) FROM players WHERE club_id IS NULL),
                (SELECT COUNT(*) FROM contracts WHERE status='active')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(sem_clube, 0);
    assert_eq!(contratos_ativos, 300);
    // folha salarial de cada clube = soma dos contratos ativos de quem está no elenco
    let divergentes: i64 = s.conn.query_row(
        "SELECT COUNT(*) FROM clubs c WHERE
           (SELECT COALESCE(SUM(k.salary_cents),0) FROM contracts k WHERE k.club_id=c.id AND k.status='active') !=
           (SELECT COALESCE(SUM(k.salary_cents),0) FROM contracts k JOIN players p ON p.id=k.player_id
             WHERE p.club_id=c.id AND k.status='active')", [], |r| r.get(0)).unwrap();
    assert_eq!(divergentes, 0);

    let antes = snapshot(&s.conn);
    s.save().unwrap();
    s.close();
    let (s2, _) = mgr.load(&id).unwrap();
    assert_eq!(snapshot(&s2.conn), antes);
}

#[test]
fn transferencia_falhando_no_meio_nao_deixa_nenhum_rastro() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Atomicidade", &spec(1, 6, 25));
    let today = db::game_date(&s.conn).unwrap();
    let mut rng = Rng::new(5);
    let mut req = seed::random_transfer(&s.conn, &mut rng).unwrap();
    req.fee_cents = 1_000_000_00; // com taxa => mexe em contrato, jogador, ledger e saldo antes do ponto de falha
    let antes = snapshot(&s.conn);
    // sabota o ÚLTIMO passo financeiro: contrato e jogador já foram alterados quando isto explode
    s.conn.execute_batch(
        "CREATE TRIGGER sabotagem BEFORE INSERT ON ledger BEGIN SELECT RAISE(ABORT,'queda no meio'); END;").unwrap();
    assert!(execute_transfer(&mut s.conn, &req, today).is_err());
    s.conn.execute_batch("DROP TRIGGER sabotagem").unwrap();
    assert_eq!(snapshot(&s.conn), antes, "transferência falha deixou rastro");
    // e a mesma transferência funciona depois
    execute_transfer(&mut s.conn, &req, today).unwrap();
    assert_audit_ok(&s.conn);
}

#[test]
fn regras_de_negocio_sao_recusadas() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Regras", &spec(1, 4, 25));
    let today = db::game_date(&s.conn).unwrap();
    let (pid, club): (PlayerId, ClubId) = s.conn.query_row("SELECT id,club_id FROM players LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    let outro: ClubId = s.conn.query_row("SELECT id FROM clubs WHERE id!=?1 LIMIT 1", [&club], |r| r.get(0)).unwrap();
    let base = TransferRequest { player_id: pid.clone(), to_club_id: outro.clone(), fee_cents: 0, salary_cents: 100, contract_years: 2 };
    let antes = snapshot(&s.conn);

    let casos = [
        ("mesmo clube", TransferRequest { to_club_id: club.clone(), ..base.clone() }),
        ("sem saldo", TransferRequest { fee_cents: i64::MAX / 2, ..base.clone() }),
        ("taxa negativa", TransferRequest { fee_cents: -1, ..base.clone() }),
        ("salário zero", TransferRequest { salary_cents: 0, ..base.clone() }),
        ("contrato de 9 anos", TransferRequest { contract_years: 9, ..base.clone() }),
        ("jogador inexistente", TransferRequest { player_id: PlayerId::new(), ..base.clone() }),
        ("clube inexistente", TransferRequest { to_club_id: ClubId::new(), ..base.clone() }),
    ];
    for (nome, req) in casos {
        assert!(matches!(execute_transfer(&mut s.conn, &req, today), Err(FmError::Rule(_))), "{nome}");
    }
    assert_eq!(snapshot(&s.conn), antes, "recusas não podem alterar nada");
}

#[test]
fn rescindir_contratar_agente_livre_e_renovar() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Livres", &spec(1, 4, 25));
    let today = db::game_date(&s.conn).unwrap();
    let (pid, club): (PlayerId, ClubId) = s.conn.query_row("SELECT id,club_id FROM players LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    let outro: ClubId = s.conn.query_row("SELECT id FROM clubs WHERE id!=?1 LIMIT 1", [&club], |r| r.get(0)).unwrap();

    release_player(&mut s.conn, &pid, today).unwrap();
    assert_audit_ok(&s.conn);
    assert!(release_player(&mut s.conn, &pid, today).is_err(), "já é agente livre");
    // agente livre não tem taxa
    let com_taxa = TransferRequest { player_id: pid.clone(), to_club_id: outro.clone(), fee_cents: 5, salary_cents: 100, contract_years: 1 };
    assert!(execute_transfer(&mut s.conn, &com_taxa, today).is_err());
    execute_transfer(&mut s.conn, &TransferRequest { fee_cents: 0, ..com_taxa }, today).unwrap();
    renew_contract(&mut s.conn, &pid, 777_00, 3, today.add_days(10)).unwrap();
    assert_audit_ok(&s.conn);
    let (ativos, salario): (i64, i64) = s.conn.query_row(
        "SELECT COUNT(*), MAX(salary_cents) FROM contracts WHERE player_id=?1 AND status='active'", [&pid], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((ativos, salario), (1, 777_00));
    let _ = Date::new(2026, 1, 1);
}
