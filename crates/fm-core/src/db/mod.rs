//! Acesso ao SQLite: abertura configurada e migrations versionadas.
pub mod migrations;

use crate::error::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

/// Abre (ou cria) um banco de trabalho com as configurações de segurança do projeto.
pub fn open_connection(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;",
    )?;
    Ok(conn)
}

/// Abre somente leitura (usado para verificar snapshots sem risco de alterá-los).
pub fn open_read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(conn)
}

pub fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [key, value],
    )?;
    Ok(())
}

pub fn game_date(conn: &Connection) -> Result<crate::date::Date> {
    let s: String = conn.query_row("SELECT game_date FROM game_state WHERE id=1", [], |r| r.get(0))?;
    crate::date::Date::parse(&s)
}
