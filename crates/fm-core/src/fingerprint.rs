//! Impressão digital lógica do estado do jogo: SHA-256 de todas as linhas de todas as tabelas,
//! em ordem canônica. Se dois bancos têm a mesma impressão, o conteúdo é idêntico.
use crate::error::Result;
use rusqlite::Connection;
use sha2::{Digest, Sha256};

pub fn fingerprint(conn: &Connection) -> Result<String> {
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let mut h = Sha256::new();
    for t in tables {
        let cols: Vec<String> = conn
            .prepare(&format!("PRAGMA table_info(\"{t}\")"))?
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<std::result::Result<_, _>>()?;
        h.update(format!("#{t}\n").as_bytes());
        let expr = cols
            .iter()
            .map(|c| format!("quote(\"{c}\")"))
            .collect::<Vec<_>>()
            .join("||'|'||");
        let mut stmt = conn.prepare(&format!("SELECT {expr} AS r FROM \"{t}\" ORDER BY r"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let s: String = row.get(0)?;
            h.update(s.as_bytes());
            h.update(b"\n");
        }
    }
    Ok(format!("{:x}", h.finalize()))
}
