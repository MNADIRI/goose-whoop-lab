//! Idle SQLite connections kept between bridge calls (13 Dec). The app calls into Rust several
//! times a second (every batch of strap frames, the sport engine, the widget snapshot); each call
//! opened its own connection and closed it. On the phone a profile of 90 s showed 40 % of the
//! app's CPU in open + close alone: SQLite re-parses the whole schema (170 tables and indexes) on
//! every new connection, and closing the last one checkpoints the WAL. A connection returned here
//! is reused by the next call on the same file; one still inside a transaction is closed instead.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::Connection;

use crate::GooseResult;

static IDLE: Mutex<Vec<(PathBuf, Connection)>> = Mutex::new(Vec::new());
const MAX_IDLE: usize = 6;

#[derive(Debug)]
pub struct PooledConnection {
    conn: Option<Connection>,
    /// None: not returned to the pool (in-memory or read-only stores)
    path: Option<PathBuf>,
}

impl PooledConnection {
    pub fn unpooled(conn: Connection) -> Self {
        Self { conn: Some(conn), path: None }
    }
}

impl Deref for PooledConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("connection taken")
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        let (Some(conn), Some(path)) = (self.conn.take(), self.path.take()) else { return };
        if !conn.is_autocommit() {
            return; // a failed call left a transaction open: close it rather than hand it on
        }
        conn.progress_handler(0, None::<fn() -> bool>);
        if let Ok(mut idle) = IDLE.lock() {
            if idle.len() < MAX_IDLE {
                idle.push((path, conn));
            }
        }
    }
}

/// A read-write connection to `path` in WAL mode with a 5 s busy timeout: an idle one if there is
/// one, else a new one.
pub fn open(path: impl AsRef<Path>) -> GooseResult<PooledConnection> {
    let path = path.as_ref();
    let reused = IDLE.lock().ok().and_then(|mut idle| idle.iter().position(|(p, _)| p == path).map(|i| idle.swap_remove(i).1));
    let conn = match reused {
        Some(c) => c,
        None => {
            let c = Connection::open(path)?;
            c.busy_timeout(std::time::Duration::from_secs(5))?;
            c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
            c
        }
    };
    crate::interrupt::install(&conn);
    Ok(PooledConnection { conn: Some(conn), path: Some(path.to_path_buf()) })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_connection_is_reused_and_an_open_transaction_is_not() {
        let dir = std::env::temp_dir().join(format!("goose-pool-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("p.sqlite");
        {
            let c = super::open(&db).unwrap();
            c.execute_batch("CREATE TABLE IF NOT EXISTS t (x); CREATE TEMP TABLE marker (x);").unwrap();
        }
        // same connection: its temp table is still there
        let c = super::open(&db).unwrap();
        assert!(c.query_row("SELECT COUNT(*) FROM temp.marker", [], |r| r.get::<_, i64>(0)).is_ok());
        c.execute_batch("BEGIN").unwrap();
        drop(c);
        // the one left in a transaction was closed: a fresh connection has no temp table
        let c = super::open(&db).unwrap();
        assert!(c.is_autocommit());
        assert!(c.query_row("SELECT COUNT(*) FROM temp.marker", [], |r| r.get::<_, i64>(0)).is_err());
    }
}
