//! Photon Store — SQLite persistence behind a small, testable API.
//!
//! WAL mode, numbered migrations via `PRAGMA user_version`, hand-written
//! SQL (no ORM: compile time and binary size stay small). All mutation
//! goes through one `Mutex<Connection>`; transactions are short.

use photon_core::{Session, SessionState};
use rusqlite::{params, Connection};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    cwd TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    worktree_path TEXT,
    branch TEXT
);
CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES sessions(id),
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    ts INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_session ON events(session_id, id);
";

pub use photon_protocol::EventRow;

pub struct Store {
    conn: Mutex<Connection>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_state(text: &str) -> SessionState {
    match text {
        "running" => SessionState::Running,
        "idle" => SessionState::Idle,
        "blocked" => SessionState::Blocked,
        "done" => SessionState::Done,
        "stopped" => SessionState::Stopped,
        "error" => SessionState::Error,
        _ => SessionState::Created,
    }
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create db dir: {}", e))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("open db: {}", e))?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("wal: {}", e))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| format!("synchronous: {}", e))?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| format!("user_version: {}", e))?;
        if version == 0 {
            conn.execute_batch(SCHEMA_V1)
                .map_err(|e| format!("schema v1: {}", e))?;
            conn.pragma_update(None, "user_version", 1)
                .map_err(|e| format!("set user_version: {}", e))?;
        } else if version != 1 {
            return Err(format!("unsupported db schema version {}", version));
        }
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    pub fn create_session(&self, session: &Session) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (id, provider, cwd, title, state, created_at, worktree_path, branch) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                session.id,
                session.provider,
                session.cwd,
                session.title,
                session.state.as_str(),
                session.created_at as i64,
                session.worktree_path,
                session.branch,
            ],
        )
        .map_err(|e| format!("insert session: {}", e))?;
        Ok(())
    }

    pub fn set_state(&self, id: &str, state: SessionState) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap();
        let changed = conn
            .execute(
                "UPDATE sessions SET state = ?1 WHERE id = ?2",
                params![state.as_str(), id],
            )
            .map_err(|e| format!("update state: {}", e))?;
        Ok(changed > 0)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, provider, cwd, title, state, created_at, worktree_path, branch \
                 FROM sessions WHERE id = ?1",
            )
            .map_err(|e| format!("prepare get: {}", e))?;
        let row = stmt.query_row(params![id], |r| {
            Ok(Session {
                id: r.get(0)?,
                provider: r.get(1)?,
                cwd: r.get(2)?,
                title: r.get(3)?,
                state: parse_state(&r.get::<_, String>(4)?),
                created_at: r.get::<_, i64>(5)? as u64,
                worktree_path: r.get(6)?,
                branch: r.get(7)?,
            })
        });
        match row {
            Ok(s) => Ok(Some(s)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(format!("get session: {}", e)),
        }
    }

    pub fn list_sessions(&self) -> Result<Vec<Session>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, provider, cwd, title, state, created_at, worktree_path, branch \
                 FROM sessions ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| format!("prepare list: {}", e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Session {
                    id: r.get(0)?,
                    provider: r.get(1)?,
                    cwd: r.get(2)?,
                    title: r.get(3)?,
                    state: parse_state(&r.get::<_, String>(4)?),
                    created_at: r.get::<_, i64>(5)? as u64,
                    worktree_path: r.get(6)?,
                    branch: r.get(7)?,
                })
            })
            .map_err(|e| format!("list query: {}", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("session row: {}", e))?);
        }
        Ok(out)
    }

    pub fn clear_worktree(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap();
        let changed = conn
            .execute(
                "UPDATE sessions SET worktree_path = NULL, branch = NULL WHERE id = ?1",
                params![id],
            )
            .map_err(|e| format!("clear worktree: {}", e))?;
        Ok(changed > 0)
    }

    pub fn append_event(
        &self,
        session_id: &str,
        kind: &str,
        content: &str,
    ) -> Result<i64, String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO events (session_id, kind, content, ts) VALUES (?1, ?2, ?3, ?4)",
            params![session_id, kind, content, now_secs() as i64],
        )
        .map_err(|e| format!("append event: {}", e))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn events_since(
        &self,
        session_id: &str,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<EventRow>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, session_id, kind, content, ts FROM events \
                 WHERE session_id = ?1 AND id > ?2 ORDER BY id ASC LIMIT ?3",
            )
            .map_err(|e| format!("prepare events: {}", e))?;
        let rows = stmt
            .query_map(params![session_id, after_id, limit as i64], |r| {
                Ok(EventRow {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    kind: r.get(2)?,
                    content: r.get(3)?,
                    ts: r.get::<_, i64>(4)? as u64,
                })
            })
            .map_err(|e| format!("events query: {}", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("event row: {}", e))?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photon_core::SessionStore as CoreStore;

    #[test]
    fn persistence_survives_reopen() {
        let dir = std::env::temp_dir().join(format!("photon-store-test-{}", std::process::id()));
        let db = dir.join("test.db");
        let _ = std::fs::remove_dir_all(&dir);

        let mut core = CoreStore::new();
        let session = core.create("opencode", "/tmp/proj", "persist me");

        {
            let store = Store::open(&db).unwrap();
            store.create_session(&session).unwrap();
            store.set_state(&session.id, SessionState::Running).unwrap();
            store.append_event(&session.id, "output", "hello").unwrap();
            store.append_event(&session.id, "output", "world").unwrap();
        }
        {
            let store = Store::open(&db).unwrap();
            let listed = store.list_sessions().unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].title, "persist me");
            assert_eq!(listed[0].state.as_str(), "running");
            let events = store.events_since(&session.id, 0, 10).unwrap();
            assert_eq!(events.len(), 2);
            assert_eq!(events[1].content, "world");
            let tail = store.events_since(&session.id, events[0].id, 10).unwrap();
            assert_eq!(tail.len(), 1);
            assert_eq!(tail[0].content, "world");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
