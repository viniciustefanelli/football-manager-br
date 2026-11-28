mod common;
use common::*;
use fm_core::db::migrations::{self, LATEST_VERSION};
use fm_core::save::SaveManager;
use fm_core::FmError;
use std::fs;

const CAREER: &str = "11111111-1111-4111-8111-111111111111";

/// Fabrica um save "antigo" (schema v1) escrito à mão, com dados reais de teste.
fn fabricar_save_v1(root: &std::path::Path) {
    let slot = root.join(CAREER);
    fs::create_dir_all(slot.join("backups")).unwrap();
    let mut c = rusqlite::Connection::open(slot.join("career.sqlite")).unwrap();
    migrations::migrate_to(&mut c, 1).unwrap();
    let u = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let sql = format!(
        "PRAGMA foreign_keys=ON;
         INSERT INTO meta VALUES('career_id','{CAREER}'),('career_name','Save antigo');
         INSERT INTO countries VALUES('{c1}','BRA','Brasil');
         INSERT INTO leagues VALUES('{l1}','{c1}','Liga',1);
         INSERT INTO clubs(id,name,short_name,country_id,league_id,city,stadium,capacity,reputation,primary_color,secondary_color,initial_balance_cents,balance_cents)
           VALUES('{a}','Clube A','A','{c1}','{l1}','X','E',1000,50,'#000','#fff',1000,1000),
                 ('{b}','Clube B','B','{c1}','{l1}','Y','F',1000,50,'#000','#fff',1000,1000);
         INSERT INTO players(id,name,birth_date,nationality_id,club_id,primary_position,current_ability,potential) VALUES
           ('{p1}','Jogador Um','2000-01-01','{c1}','{a}','GK',60,70),
           ('{p2}','Jogador Dois','1999-02-02','{c1}','{a}','ST',65,65),
           ('{p3}','Jogador Três','2001-03-03','{c1}','{b}','CB',55,80),
           ('{p4}','Jogador Quatro','1998-04-04','{c1}',NULL,'CM',50,50);
         INSERT INTO contracts(id,player_id,club_id,kind,status,salary_cents,start_date,end_date) VALUES
           ('{k1}','{p1}','{a}','permanent','active',100,'2026-01-01','2028-12-31'),
           ('{k2}','{p2}','{a}','permanent','active',100,'2026-01-01','2028-12-31'),
           ('{k3}','{p3}','{b}','permanent','active',100,'2026-01-01','2028-12-31');
         INSERT INTO seasons VALUES('{s1}',2026,'active');
         INSERT INTO competitions VALUES('{co}','{s1}','{l1}','Liga 2026','league');
         INSERT INTO competition_entries VALUES('{co}','{a}'),('{co}','{b}');
         INSERT INTO matches VALUES('{m1}','{co}',1,'2026-01-15','{a}','{b}',2,1,'played'),
                                   ('{m2}','{co}',2,'2026-01-22','{b}','{a}',NULL,NULL,'scheduled');
         INSERT INTO game_state VALUES(1,'2026-01-16');",
        c1 = u(1), l1 = u(2), a = u(3), b = u(4), p1 = u(5), p2 = u(6), p3 = u(7), p4 = u(8),
        k1 = u(9), k2 = u(10), k3 = u(11), s1 = u(12), co = u(13), m1 = u(14), m2 = u(15),
    );
    c.execute_batch(&sql).unwrap();
    assert_eq!(migrations::current_version(&c).unwrap(), 1);
}

#[test]
fn save_v1_migra_para_a_versao_atual_sem_perder_nada() {
    let dir = tempfile::tempdir().unwrap();
    fabricar_save_v1(dir.path());
    let antes = {
        let c = rusqlite::Connection::open(dir.path().join(CAREER).join("career.sqlite")).unwrap();
        (ids(&c, "players"), ids(&c, "clubs"), ids(&c, "matches"), ids(&c, "contracts"))
    };

    let mgr = SaveManager::new(dir.path()).unwrap();
    let (s, rep) = mgr.load(CAREER).unwrap();
    assert_eq!(rep.migrated_from, Some(1));
    assert_eq!(migrations::current_version(&s.conn).unwrap(), LATEST_VERSION);
    assert_audit_ok(&s.conn);
    // mesmas entidades, mesmos IDs
    assert_eq!((ids(&s.conn, "players"), ids(&s.conn, "clubs"), ids(&s.conn, "matches"), ids(&s.conn, "contracts")), antes);
    // dados antigos preservados e colunas novas com valor honesto ("unknown"), não inventado
    let (name, ca, q): (String, i64, String) = s.conn
        .query_row("SELECT name,current_ability,data_quality FROM players WHERE name='Jogador Três'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    assert_eq!((name.as_str(), ca, q.as_str()), ("Jogador Três", 55, "unknown"));
    let (hg, ag): (i64, i64) = s.conn.query_row("SELECT home_goals,away_goals FROM matches WHERE status='played'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((hg, ag), (2, 1));
    s.close();

    // cópia de segurança pré-migração existe e continua em v1
    let pre = dir.path().join(CAREER).join("backups/pre-migration-v1.sqlite");
    let c = rusqlite::Connection::open(&pre).unwrap();
    assert_eq!(migrations::current_version(&c).unwrap(), 1);
    // o save principal agora está na versão atual e o próximo load não migra de novo
    let (_, rep2) = mgr.load(CAREER).unwrap();
    assert_eq!(rep2.migrated_from, None);
}

#[test]
fn save_de_versao_mais_nova_e_recusado_sem_tocar_em_nada() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = SaveManager::new(dir.path()).unwrap();
    let mut s = new_career(&mgr, "Futuro", &spec(1, 4, 25));
    s.save().unwrap(); // cria backup
    let id = s.career_id().to_string();
    s.close();
    let p = dir.path().join(&id).join("career.sqlite");
    rusqlite::Connection::open(&p).unwrap().pragma_update(None, "user_version", 99).unwrap();
    let bytes = fs::read(&p).unwrap();

    let err = mgr.load(&id).err().unwrap();
    assert!(matches!(err, FmError::SchemaTooNew { found: 99, .. }), "{err:?}");
    // não houve fallback para backup antigo nem quarentena: o arquivo está intacto
    assert_eq!(fs::read(&p).unwrap(), bytes);
}
