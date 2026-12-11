//! Photon Protocol — versioned wire/domain types shared by every
//! transport (browser HTTP today, Tauri IPC tomorrow) and every app.
//! Zero IO dependencies: this crate is the single source of truth for
//! what a session, provider, and event *are*. Additive-only changes
//! within a protocol version; breaking changes bump `PROTOCOL_VERSION`
//! and old `/api/vN` routes coexist for one release.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

/// How Photon talks to an agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Agent Client Protocol over stdio (OpenCode, Copilot).
    Acp,
    /// Interactive terminal CLI driven through a PTY (Claude Code, Codex).
    Cli,
    /// Headless one-shot CLI invocation (`-p` / `exec` / `run`).
    Headless,
}

/// A coding-agent CLI Photon can drive.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSpec {
    pub id: String,
    pub display_name: String,
    /// Executable name looked up on PATH.
    pub command: String,
    /// Args used to probe that the binary runs.
    pub probe_args: Vec<String>,
    pub kind: ProviderKind,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderStatus {
    #[serde(flatten)]
    pub spec: ProviderSpec,
    pub found: bool,
    pub path: Option<String>,
}

/// Lifecycle of an agent session, mirroring what the user needs to see at
/// a glance: is it working, does it need me, is it done?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Created,
    Running,
    Idle,
    Blocked,
    Done,
    Stopped,
    Error,
}

impl SessionState {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionState::Created => "created",
            SessionState::Running => "running",
            SessionState::Idle => "idle",
            SessionState::Blocked => "blocked",
            SessionState::Done => "done",
            SessionState::Stopped => "stopped",
            SessionState::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub provider: String,
    pub cwd: String,
    pub title: String,
    pub state: SessionState,
    /// Unix seconds.
    pub created_at: u64,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub pid: Option<i64>,
}

/// One persisted transcript/system event belonging to a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRow {
    pub id: i64,
    pub session_id: String,
    /// prompt | output | error | system
    pub kind: String,
    pub content: String,
    pub ts: u64,
}
