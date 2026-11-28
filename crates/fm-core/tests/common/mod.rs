#![allow(dead_code)]
use fm_core::audit::audit;
use fm_core::fingerprint::fingerprint;
use fm_core::save::{SaveManager, Session};
use fm_core::seed::{self, SyntheticSpec};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};

pub fn spec(leagues: usize, clubs: usize, players: usize) -> SyntheticSpec {
    SyntheticSpec { leagues, clubs_per_league: clubs, players_per_club: players, ..Default::default() }
}

pub fn new_career(mgr: &SaveManager, name: &str, spec: &SyntheticSpec) -> Session {
    mgr.create_career(name, |c| seed::build_synthetic_world(c, spec)).expect("criar carreira")
}

pub fn ids(conn: &Connection, table: &str) -> BTreeSet<String> {
    conn.prepare(&format!("SELECT id FROM {table}")).unwrap()
        .query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
}

/// Todo o estado "de identidade" que nunca pode mudar por causa de save/load.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Snapshot {
    pub fingerprint: String,
    pub counts: BTreeMap<String, i64>,
    pub players: BTreeSet<String>,
    pub clubs: BTreeSet<String>,
    pub matches: BTreeSet<String>,
}

pub fn snapshot(conn: &Connection) -> Snapshot {
    let rep = audit(conn).unwrap();
    assert!(rep.is_ok(), "auditoria falhou: {:?}", rep.issues);
    Snapshot {
        fingerprint: fingerprint(conn).unwrap(),
        counts: rep.counts,
        players: ids(conn, "players"),
        clubs: ids(conn, "clubs"),
        matches: ids(conn, "matches"),
    }
}

pub fn assert_audit_ok(conn: &Connection) {
    let r = audit(conn).unwrap();
    assert!(r.is_ok(), "auditoria falhou: {:?}", r.issues);
}
