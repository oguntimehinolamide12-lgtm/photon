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
    branch TEXT,
    pid INTEGER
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

const WORKFLOWS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workflows (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    source TEXT NOT NULL,
    schedule TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workflow_id TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    status TEXT NOT NULL,
    output TEXT NOT NULL,
    error TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_runs_workflow ON runs(workflow_id, id);
";

static WORKFLOW_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub source: String,
    pub schedule: String,
    pub enabled: bool,
    pub created_at: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RunRow {
    pub id: i64,
    pub workflow_id: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub status: String,
    pub output: String,
    pub error: String,
}

pub use photon_protocol::EventRow;

/// Full database snapshot for export/import (backup & restore).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Bundle {
    pub sessions: Vec<Session>,
    pub events: Vec<EventRow>,
}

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
        let mut current = version;
        if current == 0 {
            conn.execute_batch(SCHEMA_V1)
                .map_err(|e| format!("schema v1: {}", e))?;
            conn.pragma_update(None, "user_version", 2)
                .map_err(|e| format!("set user_version: {}", e))?;
            current = 2;
        }
        if current == 1 {
            // v1 -> v2: sessions.pid for orphan-process cleanup.
            conn.execute("ALTER TABLE sessions ADD COLUMN pid INTEGER", [])
                .map_err(|e| format!("migrate v1->v2: {}", e))?;
            conn.pragma_update(None, "user_version", 2)
                .map_err(|e| format!("set user_version: {}", e))?;
            current = 2;
        }
        if current == 2 {
            // v2 -> v3: Neon workflows + runs.
            conn.execute_batch(WORKFLOWS_SCHEMA)
                .map_err(|e| format!("migrate v2->v3: {}", e))?;
            conn.pragma_update(None, "user_version", 3)
                .map_err(|e| format!("set user_version: {}", e))?;
            current = 3;
        }
        if current != 3 {
            return Err(format!("unsupported db schema version {}", current));
        }
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    pub fn create_session(&self, session: &Session) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (id, provider, cwd, title, state, created_at, worktree_path, branch, pid) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session.id,
                session.provider,
                session.cwd,
                session.title,
                session.state.as_str(),
                session.created_at as i64,
                session.worktree_path,
                session.branch,
                session.pid,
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
                "SELECT id, provider, cwd, title, state, created_at, worktree_path, branch, pid \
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
                pid: r.get(8)?,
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
                "SELECT id, provider, cwd, title, state, created_at, worktree_path, branch, pid \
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
                    pid: r.get(8)?,
                })
            })
            .map_err(|e| format!("list query: {}", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("session row: {}", e))?);
        }
        Ok(out)
    }

    pub fn set_pid(&self, id: &str, pid: i64) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap();
        let changed = conn
            .execute(
                "UPDATE sessions SET pid = ?1 WHERE id = ?2",
                params![pid, id],
            )
            .map_err(|e| format!("set pid: {}", e))?;
        Ok(changed > 0)
    }

    pub fn export_all(&self) -> Result<Bundle, String> {
        let sessions = self.list_sessions()?;
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, session_id, kind, content, ts FROM events ORDER BY id ASC",
            )
            .map_err(|e| format!("prepare export: {}", e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(EventRow {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    kind: r.get(2)?,
                    content: r.get(3)?,
                    ts: r.get::<_, i64>(4)? as u64,
                })
            })
            .map_err(|e| format!("export query: {}", e))?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row.map_err(|e| format!("export row: {}", e))?);
        }
        Ok(Bundle { sessions, events })
    }

    /// Replace-all import (used for backup restore / moving installs).
    /// Runs in one transaction; returns (session_count, event_count).
    pub fn import_bundle(&self, bundle: &Bundle) -> Result<(usize, usize), String> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin import: {}", e))?;
        tx.execute("DELETE FROM events", [])
            .map_err(|e| format!("clear events: {}", e))?;
        tx.execute("DELETE FROM sessions", [])
            .map_err(|e| format!("clear sessions: {}", e))?;
        for session in &bundle.sessions {
            tx.execute(
                "INSERT INTO sessions (id, provider, cwd, title, state, created_at, worktree_path, branch, pid) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    session.id,
                    session.provider,
                    session.cwd,
                    session.title,
                    session.state.as_str(),
                    session.created_at as i64,
                    session.worktree_path,
                    session.branch,
                    session.pid,
                ],
            )
            .map_err(|e| format!("import session {}: {}", session.id, e))?;
        }
        for event in &bundle.events {
            tx.execute(
                "INSERT INTO events (id, session_id, kind, content, ts) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    event.id,
                    event.session_id,
                    event.kind,
                    event.content,
                    event.ts as i64,
                ],
            )
            .map_err(|e| format!("import event {}: {}", event.id, e))?;
        }
        tx.commit().map_err(|e| format!("commit import: {}", e))?;
        Ok((bundle.sessions.len(), bundle.events.len()))
    }

    pub fn create_workflow(
        &self,
        name: &str,
        source: &str,
        schedule: &str,
        enabled: bool,
    ) -> Result<Workflow, String> {
        let n = WORKFLOW_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let workflow = Workflow {
            id: format!("wf_{:x}_{}", now_ms, n),
            name: name.to_string(),
            source: source.to_string(),
            schedule: schedule.to_string(),
            enabled,
            created_at: now_ms / 1000,
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO workflows (id, name, source, schedule, enabled, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                workflow.id,
                workflow.name,
                workflow.source,
                workflow.schedule,
                enabled as i64,
                workflow.created_at as i64,
            ],
        )
        .map_err(|e| format!("insert workflow: {}", e))?;
        Ok(workflow)
    }

    pub fn list_workflows(&self) -> Result<Vec<Workflow>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, source, schedule, enabled, created_at FROM workflows \
                 ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| format!("prepare workflows: {}", e))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Workflow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    source: r.get(2)?,
                    schedule: r.get(3)?,
                    enabled: r.get::<_, i64>(4)? != 0,
                    created_at: r.get::<_, i64>(5)? as u64,
                })
            })
            .map_err(|e| format!("workflows query: {}", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("workflow row: {}", e))?);
        }
        Ok(out)
    }

    pub fn get_workflow(&self, id: &str) -> Result<Option<Workflow>, String> {
        Ok(self
            .list_workflows()?
            .into_iter()
            .find(|w| w.id == id))
    }

    pub fn delete_workflow(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM runs WHERE workflow_id = ?1", params![id])
            .map_err(|e| format!("delete runs: {}", e))?;
        let changed = conn
            .execute("DELETE FROM workflows WHERE id = ?1", params![id])
            .map_err(|e| format!("delete workflow: {}", e))?;
        Ok(changed > 0)
    }

    pub fn insert_run(&self, workflow_id: &str) -> Result<i64, String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO runs (workflow_id, started_at, finished_at, status, output, error) \
             VALUES (?1, ?2, NULL, 'running', '', '')",
            params![workflow_id, now_secs() as i64],
        )
        .map_err(|e| format!("insert run: {}", e))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn finish_run(
        &self,
        run_id: i64,
        status: &str,
        output: &str,
        error: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE runs SET finished_at = ?1, status = ?2, output = ?3, error = ?4 WHERE id = ?5",
            params![now_secs() as i64, status, output, error, run_id],
        )
        .map_err(|e| format!("finish run: {}", e))?;
        Ok(())
    }

    pub fn list_runs(&self, workflow_id: &str, limit: usize) -> Result<Vec<RunRow>, String> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, workflow_id, started_at, finished_at, status, output, error \
                 FROM runs WHERE workflow_id = ?1 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(|e| format!("prepare runs: {}", e))?;
        let rows = stmt
            .query_map(params![workflow_id, limit as i64], |r| {
                Ok(RunRow {
                    id: r.get(0)?,
                    workflow_id: r.get(1)?,
                    started_at: r.get::<_, i64>(2)? as u64,
                    finished_at: r.get::<_, Option<i64>>(3)?.map(|v| v as u64),
                    status: r.get(4)?,
                    output: r.get(5)?,
                    error: r.get(6)?,
                })
            })
            .map_err(|e| format!("runs query: {}", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("run row: {}", e))?);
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
            store.set_pid(&session.id, 4242).unwrap();
            assert_eq!(store.get_session(&session.id).unwrap().unwrap().pid, Some(4242));
            let bundle = store.export_all().unwrap();
            assert_eq!(bundle.sessions.len(), 1);
            assert_eq!(bundle.events.len(), 2);

            // Import into a fresh database: replace-all roundtrip.
            let db2 = dir.join("imported.db");
            let store2 = Store::open(&db2).unwrap();
            let (sc, ec) = store2.import_bundle(&bundle).unwrap();
            assert_eq!((sc, ec), (1, 2));
            let restored = store2.get_session(&session.id).unwrap().unwrap();
            assert_eq!(restored.pid, Some(4242));
            assert_eq!(restored.title, "persist me");
            assert_eq!(store2.events_since(&session.id, 0, 10).unwrap().len(), 2);

            // Neon workflow + run records.
            let wf = store2
                .create_workflow("morning", "print(1);", "every 60s", true)
                .unwrap();
            assert!(wf.id.starts_with("wf_"));
            let run_id = store2.insert_run(&wf.id).unwrap();
            store2.finish_run(run_id, "ok", "1", "").unwrap();
            let runs = store2.list_runs(&wf.id, 10).unwrap();
            assert_eq!(runs.len(), 1);
            assert_eq!(runs[0].status, "ok");
            assert!(runs[0].finished_at.is_some());
            assert_eq!(store2.list_workflows().unwrap().len(), 1);
            assert!(store2.delete_workflow(&wf.id).unwrap());
            assert!(store2.list_workflows().unwrap().is_empty());
            assert!(store2.list_runs(&wf.id, 10).unwrap().is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
