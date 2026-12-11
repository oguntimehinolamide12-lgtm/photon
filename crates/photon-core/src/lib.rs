//! Photon Core — the thick-server heart of the Photon framework.
//!
//! Photon is a desktop application framework built on the "Braid" pattern:
//! a lightweight Rust daemon (thick server) + a thin web UI client.
//! Electron ships a fat client (Chromium + Node per app); Photon keeps the
//! core in one small Rust process and lends it to any number of thin UIs
//! (browser tab today, Tauri window tomorrow — Tauri being the Rust-native
//! equivalent of Electron as the shell layer).
//!
//! This crate owns the domain model: providers (agent CLIs), sessions,
//! and workspace state. It knows nothing about HTTP or windows.

use serde::Serialize;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const FRAMEWORK_NAME: &str = "Photon";
pub const FRAMEWORK_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Wire/domain types live in `photon-protocol` (single source of truth for
/// every transport). Re-exported here so existing `photon_core::` paths
/// keep working while the crate boundary is established.
pub use photon_protocol::{
    EventRow, ProviderKind, ProviderSpec, ProviderStatus, Session, SessionState,
    PROTOCOL_VERSION,
};

/// The default fleet: every agent the user already runs today.
pub fn default_providers() -> Vec<ProviderSpec> {
    let spec = |id: &str, display: &str, cmd: &str, kind: ProviderKind, notes: &str| ProviderSpec {
        id: id.to_string(),
        display_name: display.to_string(),
        command: cmd.to_string(),
        probe_args: vec!["--version".to_string()],
        kind,
        notes: notes.to_string(),
    };
    vec![
        spec(
            "opencode",
            "OpenCode",
            "opencode",
            ProviderKind::Acp,
            "Driven over ACP / HTTP API. Primary provider.",
        ),
        spec(
            "copilot",
            "GitHub Copilot",
            "copilot",
            ProviderKind::Acp,
            "Driven over ACP (`copilot --acp`).",
        ),
        spec(
            "claude",
            "Claude Code",
            "claude",
            ProviderKind::Cli,
            "Interactive CLI in a PTY; state via hooks/status reporting.",
        ),
        spec(
            "codex",
            "Codex",
            "codex",
            ProviderKind::Cli,
            "Interactive CLI in a PTY; state via hooks/status reporting.",
        ),
    ]
}

/// Locate an executable on PATH without spawning it (fast, side-effect free).
pub fn find_on_path(command: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn detect_provider(spec: &ProviderSpec) -> ProviderStatus {
    let path = find_on_path(&spec.command);
    ProviderStatus {
        found: path.is_some(),
        path: path.map(|p| p.to_string_lossy().into_owned()),
        spec: spec.clone(),
    }
}

pub fn detect_all() -> Vec<ProviderStatus> {
    default_providers().iter().map(detect_provider).collect()
}

/// Pure session state machine: `(state, event) -> next_state`, no IO.
/// Every driver and transport funnels through this table so status
/// semantics are identical no matter which agent or shell is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    PromptSent,
    OutputReceived,
    PermissionRequested,
    TurnComplete,
    ChildExitedOk,
    ChildExitedError,
    StopRequested,
    Restarted,
}

pub fn transition(state: SessionState, event: SessionEvent) -> SessionState {
    use SessionEvent as E;
    use SessionState as S;
    match (state, event) {
        (_, E::StopRequested) => S::Stopped,
        (S::Stopped, _) => S::Stopped,
        (_, E::PromptSent) => S::Running,
        (_, E::PermissionRequested) => S::Blocked,
        (S::Running, E::OutputReceived) => S::Running,
        (S::Blocked, E::OutputReceived) => S::Blocked,
        (_, E::TurnComplete) => S::Done,
        (_, E::ChildExitedOk) => S::Done,
        (_, E::ChildExitedError) => S::Error,
        (S::Running, E::Restarted) => S::Error,
        (S::Blocked, E::Restarted) => S::Error,
        (current, _) => current,
    }
}

/// In-memory session store (v0). SQLite persistence lands in v1; the store
/// API is shaped so swapping the backend does not change callers.
#[derive(Debug, Default)]
pub struct SessionStore {
    sessions: Vec<Session>,
    counter: u64,
}

impl SessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create(&mut self, provider: &str, cwd: &str, title: &str) -> Session {
        self.counter += 1;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let session = Session {
            id: format!("ses_{:x}_{}", now_ms, self.counter),
            provider: provider.to_string(),
            cwd: cwd.to_string(),
            title: if title.is_empty() {
                format!("{} session", provider)
            } else {
                title.to_string()
            },
            state: SessionState::Created,
            created_at: now_ms / 1000,
            worktree_path: None,
            branch: None,
            pid: None,
        };
        self.sessions.push(session.clone());
        session
    }

    pub fn list(&self) -> &[Session] {
        &self.sessions
    }

    pub fn set_state(&mut self, id: &str, state: SessionState) -> bool {
        match self.sessions.iter_mut().find(|s| s.id == id) {
            Some(s) => {
                s.state = state;
                true
            }
            None => false,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PhotonStatus {
    pub framework: String,
    pub version: String,
    pub providers: Vec<ProviderStatus>,
    pub session_count: usize,
}

pub fn status(store: &SessionStore) -> PhotonStatus {
    PhotonStatus {
        framework: FRAMEWORK_NAME.to_string(),
        version: FRAMEWORK_VERSION.to_string(),
        providers: detect_all(),
        session_count: store.list().len(),
    }
}

/// Git worktree management via the `git` CLI (the user's own git config
/// and credentials are already correct; libgit2 would fight them).
pub mod worktree {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// Create `<base_dir>/<session_id>` as a new worktree of `repo` on a
    /// fresh `photon/<short>` branch. Returns (path, branch).
    pub fn create(repo: &Path, base_dir: &Path, session_id: &str) -> Result<(PathBuf, String), String> {
        std::fs::create_dir_all(base_dir).map_err(|e| format!("create worktrees dir: {}", e))?;
        let short: String = session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(7)
            .collect();
        let branch = format!("photon/{}", if short.is_empty() { "session" } else { &short });
        let path = base_dir.join(session_id);
        let output = Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "worktree", "add", "-b", &branch])
            .arg(&path)
            .arg("HEAD")
            .output()
            .map_err(|e| format!("spawn git: {}", e))?;
        if !output.status.success() {
            return Err(format!(
                "git worktree add failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok((path, branch))
    }

    /// Remove a worktree. Refuses when the tree is dirty unless `force`
    /// (uncommitted agent work must never vanish silently). Always prunes
    /// stale `git worktree` registrations afterwards.
    pub fn remove(repo: &Path, path: &Path, force: bool) -> Result<(), String> {
        if !force {
            let status = Command::new("git")
                .args(["-C", &path.to_string_lossy(), "status", "--porcelain"])
                .output()
                .map_err(|e| format!("spawn git status: {}", e))?;
            if status.status.success() && !status.stdout.is_empty() {
                return Err(
                    "worktree has uncommitted changes; remove with force=true to discard"
                        .to_string(),
                );
            }
        }
        let mut args = vec![
            "-C".to_string(),
            repo.to_string_lossy().into_owned(),
            "worktree".to_string(),
            "remove".to_string(),
        ];
        if force {
            args.push("--force".to_string());
        }
        args.push(path.to_string_lossy().into_owned());
        let out = Command::new("git")
            .args(&args)
            .output()
            .map_err(|e| format!("spawn git worktree remove: {}", e))?;
        if !out.status.success() {
            return Err(format!(
                "git worktree remove failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let _ = Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "worktree", "prune"])
            .output();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_fleet_covers_four_agents() {
        let providers = default_providers();
        let ids: Vec<&str> = providers.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["opencode", "copilot", "claude", "codex"]);
    }

    #[test]
    fn session_store_creates_unique_ids() {
        let mut store = SessionStore::new();
        let a = store.create("opencode", "/tmp", "one");
        let b = store.create("codex", "/tmp", "two");
        assert_ne!(a.id, b.id);
        assert_eq!(store.list().len(), 2);
        assert!(store.set_state(&a.id, SessionState::Running));
        assert_eq!(store.list()[0].state.as_str(), "running");
        assert!(!store.set_state("ses_missing", SessionState::Done));
    }

    #[test]
    fn session_state_machine_table() {
        use SessionEvent as E;
        use SessionState as S;
        // Happy path
        assert_eq!(transition(S::Created, E::PromptSent), S::Running);
        assert_eq!(transition(S::Running, E::OutputReceived), S::Running);
        assert_eq!(transition(S::Running, E::TurnComplete), S::Done);
        assert_eq!(transition(S::Running, E::ChildExitedOk), S::Done);
        assert_eq!(transition(S::Done, E::PromptSent), S::Running);
        // Needs attention
        assert_eq!(transition(S::Running, E::PermissionRequested), S::Blocked);
        assert_eq!(transition(S::Blocked, E::OutputReceived), S::Blocked);
        // Failure
        assert_eq!(transition(S::Running, E::ChildExitedError), S::Error);
        assert_eq!(transition(S::Running, E::Restarted), S::Error);
        // Stop is terminal and sticky
        assert_eq!(transition(S::Running, E::StopRequested), S::Stopped);
        assert_eq!(transition(S::Stopped, E::ChildExitedError), S::Stopped);
        assert_eq!(transition(S::Stopped, E::PromptSent), S::Stopped);
        // No-op events preserve state
        assert_eq!(transition(S::Idle, E::OutputReceived), S::Idle);
    }

    #[test]
    fn find_on_path_locates_ls() {
        // `ls` exists on any sane PATH; this exercises the lookup itself.
        assert!(find_on_path("ls").is_some());
    }
}
