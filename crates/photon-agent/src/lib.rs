//! Photon Agent — provider execution engine.
//!
//! One normalized surface over every coding-agent CLI: spawn with an argv
//! array (never a shell string), stream output as `AgentEvent`s, kill by
//! process group. Drivers, in priority order per the architecture:
//! ACP (streaming JSON-RPC) → headless one-shot → PTY fallback.
//! v1 ships the headless driver for all four real providers plus the
//! FakeAgent fixture driver; ACP drivers slot into the same trait.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputParser {
    RawLines,
    OpenCodeJson,
}

/// Declarative description of how to run one provider headlessly.
/// `{prompt}` in any arg is replaced with the user's prompt text.
#[derive(Debug, Clone)]
pub struct AgentSpec {
    pub provider_id: String,
    pub display_name: String,
    pub command: String,
    pub args: Vec<String>,
    pub parser: OutputParser,
    /// "headless" | "acp" | "pty" | "fake"
    pub kind: String,
    pub notes: String,
}

pub fn fake_acp_script() -> String {
    let raw = std::env::var("PHOTON_FAKE_ACP")
        .unwrap_or_else(|_| "tests/fake_acp_agent.py".to_string());
    let path = Path::new(&raw);
    if path.is_absolute() {
        raw
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path).to_string_lossy().into_owned())
            .unwrap_or(raw)
    }
}

pub fn fake_agent_script() -> String {
    let raw = std::env::var("PHOTON_FAKE_AGENT")
        .unwrap_or_else(|_| "tests/fake_agent.py".to_string());
    let path = Path::new(&raw);
    if path.is_absolute() {
        raw
    } else {
        // Resolve against the daemon's cwd, NOT the session cwd: agent
        // processes spawn inside worktrees where relative paths break.
        std::env::current_dir()
            .map(|cwd| cwd.join(path).to_string_lossy().into_owned())
            .unwrap_or(raw)
    }
}

/// The v1 fleet. Command templates are data (overridable later via
/// provider manifests); detection degrades gracefully when a CLI is absent.
pub fn agent_specs() -> Vec<AgentSpec> {
    let spec = |id: &str, display: &str, command: &str, args: &[&str], parser: OutputParser, notes: &str| AgentSpec {
        provider_id: id.to_string(),
        display_name: display.to_string(),
        command: command.to_string(),
        args: args.iter().map(|s| s.to_string()).collect(),
        parser,
        kind: if id == "fake" {
            "fake".to_string()
        } else if matches!(parser, OutputParser::OpenCodeJson) {
            "headless".to_string()
        } else {
            "headless".to_string()
        },
        notes: notes.to_string(),
    };
    vec![
        spec(
            "opencode",
            "OpenCode",
            "opencode",
            &["run", "--format", "json", "--auto", "{prompt}"],
            OutputParser::OpenCodeJson,
            "Headless `opencode run` with auto-approved permissions; JSON event stream parsed for text parts.",
        ),
        spec(
            "copilot",
            "GitHub Copilot",
            "copilot",
            &["-p", "{prompt}"],
            OutputParser::RawLines,
            "Headless print mode. ACP driver lands behind the same trait in v1.1.",
        ),
        spec(
            "claude",
            "Claude Code",
            "claude",
            &["-p", "{prompt}"],
            OutputParser::RawLines,
            "Headless print mode (`claude -p`).",
        ),
        spec(
            "codex",
            "Codex",
            "codex",
            &["exec", "{prompt}"],
            OutputParser::RawLines,
            "Headless exec mode (`codex exec`).",
        ),
        spec(
            "fake",
            "FakeAgent (fixture)",
            "python3",
            &["{fake_script}", "{prompt}"],
            OutputParser::RawLines,
            "Deterministic test fixture (tests/fake_agent.py). FAKE_AGENT_MODE=echo|blocked|error.",
        ),
    ]
}

pub fn spec_for(provider_id: &str) -> Option<AgentSpec> {
    agent_specs().into_iter().find(|s| s.provider_id == provider_id)
}

#[derive(Debug, Clone)]
pub enum AgentEvent {
    Output(String),
    ErrorLine(String),
    Exit(i32),
}

fn substitute(args: &[String], prompt: &str) -> Vec<String> {
    let fake = fake_agent_script();
    args.iter()
        .map(|a| a.replace("{prompt}", prompt).replace("{fake_script}", &fake))
        .collect()
}

/// Parse one OpenCode `--format json` line. Returns the assistant text
/// when the line carries any; `None` for step bookkeeping lines.
pub fn parse_opencode_line(line: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let ty = value.get("type")?.as_str()?;
    match ty {
        "text" => value
            .get("part")
            .and_then(|p| p.get("text"))
            .and_then(|t| t.as_str())
            .map(|s| s.to_string()),
        "error" => Some(format!("error: {}", line)),
        _ => None,
    }
}

fn parse_line(parser: OutputParser, line: &str) -> Option<AgentEvent> {
    match parser {
        OutputParser::RawLines => Some(AgentEvent::Output(line.to_string())),
        OutputParser::OpenCodeJson => parse_opencode_line(line).map(AgentEvent::Output),
    }
}

/// Spawn an agent for one prompt. Returns (pid, event receiver).
/// The child runs in its own session/process group (unix setsid) so the
/// daemon can kill the whole tree via `kill_process_group`.
fn start_headless(
    spec: &AgentSpec,
    cwd: &Path,
    prompt: &str,
    extra_env: &[(String, String)],
) -> Result<(u32, Receiver<AgentEvent>), String> {
    let args = substitute(&spec.args, prompt);
    let mut cmd = Command::new(&spec.command);
    cmd.args(&args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child: Child = cmd.spawn().map_err(|e| {
        format!("spawn {} ({}): {}", spec.provider_id, spec.command, e)
    })?;
    let pid = child.id();
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");
    let (tx, rx) = channel::<AgentEvent>();

    let parser = spec.parser;
    let tx_out = tx.clone();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(text) => {
                    if let Some(event) = parse_line(parser, &text) {
                        if tx_out.send(event).is_err() {
                            break;
                        }
                    }
                }
                Err(_) => break,
            }
        }
    });

    let tx_err = tx.clone();
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            if let Ok(text) = line {
                if tx_err.send(AgentEvent::ErrorLine(text)).is_err() {
                    break;
                }
            }
        }
    });

    thread::spawn(move || {
        let code = match child.wait() {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        };
        let _ = tx.send(AgentEvent::Exit(code));
    });

    Ok((pid, rx))
}

/// Terminate the process group rooted at `pid` (the agent child was made
/// a session leader at spawn, so pgid == pid).
pub fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        // Direct syscall on the negative pid (process group). Shelling out
        // to procps `kill -TERM -<pid>` proved unreliable in testing
        // (exit 0, no signal delivered), so go straight to libc.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
    }
}

// ───────────────────────── Driver trait ─────────────────────────
//
// The foundation contract every provider plugs into. HeadlessDriver is
// proven against all four real CLIs (templates are data). AcpDriver is
// proven against the FakeACP fixture; wiring it into the daemon for
// OpenCode/Copilot is the next slice, behind this same trait.

pub trait AgentDriver {
    fn spec(&self) -> AgentSpec;
    fn start(
        &self,
        cwd: &Path,
        prompt: &str,
        envs: &[(String, String)],
    ) -> Result<(u32, Receiver<AgentEvent>), String>;
}

pub struct HeadlessDriver {
    spec: AgentSpec,
}

impl HeadlessDriver {
    pub fn new(spec: AgentSpec) -> Self {
        HeadlessDriver { spec }
    }
}

impl AgentDriver for HeadlessDriver {
    fn spec(&self) -> AgentSpec {
        self.spec.clone()
    }

    fn start(
        &self,
        cwd: &Path,
        prompt: &str,
        envs: &[(String, String)],
    ) -> Result<(u32, Receiver<AgentEvent>), String> {
        start_headless(&self.spec, cwd, prompt, envs)
    }
}

/// Backward-compatible free function used by the daemon.
pub fn start(
    spec: &AgentSpec,
    cwd: &Path,
    prompt: &str,
    envs: &[(String, String)],
) -> Result<(u32, Receiver<AgentEvent>), String> {
    HeadlessDriver::new(spec.clone()).start(cwd, prompt, envs)
}

pub struct AcpDriver {
    pub command: String,
    pub args: Vec<String>,
}

impl AcpDriver {
    pub fn new(command: &str, args: Vec<String>) -> Self {
        AcpDriver {
            command: command.to_string(),
            args,
        }
    }
}

impl AgentDriver for AcpDriver {
    fn spec(&self) -> AgentSpec {
        AgentSpec {
            provider_id: "acp".to_string(),
            display_name: format!("ACP ({})", self.command),
            command: self.command.clone(),
            args: self.args.clone(),
            parser: OutputParser::RawLines,
            kind: "acp".to_string(),
            notes: "Agent Client Protocol over stdio (JSON-RPC 2.0).".to_string(),
        }
    }

    fn start(
        &self,
        cwd: &Path,
        prompt: &str,
        envs: &[(String, String)],
    ) -> Result<(u32, Receiver<AgentEvent>), String> {
        start_acp(&self.command, &self.args, cwd, prompt, envs)
    }
}

/// Minimal hand-rolled ACP client: initialize → session/new →
/// session/prompt, streaming `session/update` text chunks as Output
/// events. One-shot semantics for v1: prompt completion ends the read
/// loop, stdin closes, and the waiter's Exit carries the agent's code.
pub fn start_acp(
    command: &str,
    args: &[String],
    cwd: &Path,
    prompt: &str,
    extra_env: &[(String, String)],
) -> Result<(u32, Receiver<AgentEvent>), String> {
    let mut cmd = Command::new(command);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child: Child = cmd
        .spawn()
        .map_err(|e| format!("spawn ACP agent {}: {}", command, e))?;
    let pid = child.id();
    let mut stdin = child.stdin.take().expect("stdin piped");
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");
    let (tx, rx) = channel::<AgentEvent>();

    let tx_err = tx.clone();
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            if let Ok(text) = line {
                if tx_err.send(AgentEvent::ErrorLine(text)).is_err() {
                    break;
                }
            }
        }
    });

    let thread_tx = tx.clone();
    thread::spawn(move || {
        let code = match child.wait() {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        };
        let _ = thread_tx.send(AgentEvent::Exit(code));
    });

    let prompt = prompt.to_string();
    let cwd_string = cwd.to_string_lossy().into_owned();
    thread::spawn(move || {
        let _ = acp_conversation(&mut stdin, stdout, &cwd_string, &prompt, &tx);
    });

    Ok((pid, rx))
}

fn acp_send(stdin: &mut std::process::ChildStdin, value: &serde_json::Value) -> Result<(), String> {
    use std::io::Write;
    let line = serde_json::to_string(value).map_err(|e| e.to_string())?;
    stdin
        .write_all(line.as_bytes())
        .and_then(|_| stdin.write_all(b"\n"))
        .and_then(|_| stdin.flush())
        .map_err(|e| format!("write ACP stdin: {}", e))
}

fn acp_conversation(
    stdin: &mut std::process::ChildStdin,
    stdout: std::process::ChildStdout,
    cwd: &str,
    prompt: &str,
    tx: &Sender<AgentEvent>,
) -> Result<(), String> {
    let reader = BufReader::new(stdout);
    let mut sent_new = false;
    let mut sent_prompt = false;

    acp_send(
        stdin,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "1",
                "clientCapabilities": {},
                "clientInfo": { "name": "photon", "version": env!("CARGO_PKG_VERSION") }
            }
        }),
    )?;

    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        let value: serde_json::Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                let _ = tx.send(AgentEvent::ErrorLine(format!("bad ACP line: {}", line)));
                continue;
            }
        };
        let id = value.get("id").and_then(|v| v.as_i64());
        if let Some(error) = value.get("error") {
            let _ = tx.send(AgentEvent::ErrorLine(format!("acp error: {}", error)));
            if id == Some(3) {
                break;
            }
            continue;
        }
        match id {
            Some(1) => {
                if !sent_new {
                    sent_new = true;
                    acp_send(
                        stdin,
                        &serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "session/new",
                            "params": { "cwd": cwd, "mcpServers": [] }
                        }),
                    )?;
                }
            }
            Some(2) => {
                if !sent_prompt {
                    sent_prompt = true;
                    let sid = value
                        .get("result")
                        .and_then(|r| r.get("sessionId"))
                        .and_then(|s| s.as_str())
                        .unwrap_or_default();
                    acp_send(
                        stdin,
                        &serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "session/prompt",
                            "params": {
                                "sessionId": sid,
                                "prompt": [{ "type": "text", "text": prompt }]
                            }
                        }),
                    )?;
                }
            }
            Some(3) => break, // prompt complete; waiter thread reports Exit
            _ => {}
        }
        if value.get("method").and_then(|m| m.as_str()) == Some("session/update") {
            if let Some(update) = value.get("params").and_then(|p| p.get("update")) {
                let kind = update.get("sessionUpdate").and_then(|k| k.as_str()).unwrap_or("");
                if kind == "agent_message_chunk" || kind == "agent_message" {
                    if let Some(text) = update
                        .get("content")
                        .and_then(|c| c.get("text"))
                        .and_then(|t| t.as_str())
                    {
                        let _ = tx.send(AgentEvent::Output(text.to_string()));
                    }
                }
            }
        }
    }
    Ok(())
}

// ───────────────────────── PTY driver ─────────────────────────
//
// Interactive fallback for agents that only make sense in a terminal
// (Claude Code, Codex interactive modes, login flows). Spawns the CLI
// in a real PTY, writes the prompt after a short startup grace period,
// streams raw output chunks as Output events.

pub struct PtyDriver {
    pub provider_id: String,
    pub program: String,
    pub args: Vec<String>,
}

impl PtyDriver {
    pub fn new(provider_id: &str, program: &str, args: Vec<String>) -> Self {
        PtyDriver {
            provider_id: provider_id.to_string(),
            program: program.to_string(),
            args,
        }
    }

    /// Start interactively, returning an input channel: every string
    /// sent is written to the PTY followed by Enter.
    pub fn start_with_input(
        &self,
        cwd: &Path,
        envs: &[(String, String)],
    ) -> Result<(u32, Receiver<AgentEvent>, Sender<String>), String> {
        start_pty_with_input(&self.program, &self.args, cwd, envs)
    }
}

impl AgentDriver for PtyDriver {
    fn spec(&self) -> AgentSpec {
        AgentSpec {
            provider_id: self.provider_id.clone(),
            display_name: format!("{} (PTY)", self.program),
            command: self.program.clone(),
            args: self.args.clone(),
            parser: OutputParser::RawLines,
            kind: "pty".to_string(),
            notes: "Interactive CLI in a PTY. Prompt is typed after startup.".to_string(),
        }
    }

    fn start(
        &self,
        cwd: &Path,
        prompt: &str,
        envs: &[(String, String)],
    ) -> Result<(u32, Receiver<AgentEvent>), String> {
        start_pty(&self.program, &self.args, cwd, prompt, envs)
    }
}

pub fn start_pty(
    program: &str,
    args: &[String],
    cwd: &Path,
    prompt: &str,
    extra_env: &[(String, String)],
) -> Result<(u32, Receiver<AgentEvent>), String> {
    let (pid, rx, input_tx) =
        start_pty_with_input(program, args, cwd, extra_env)?;
    if !prompt.is_empty() {
        let prompt_owned = prompt.to_string();
        thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let _ = input_tx.send(prompt_owned);
        });
    }
    Ok((pid, rx))
}

pub fn start_pty_with_input(
    program: &str,
    args: &[String],
    cwd: &Path,
    extra_env: &[(String, String)],
) -> Result<(u32, Receiver<AgentEvent>, Sender<String>), String> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    use std::io::{Read, Write};

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("openpty: {}", e))?;
    let mut cmd = CommandBuilder::new(program);
    cmd.args(args);
    cmd.cwd(cwd);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("spawn PTY {}: {}", program, e))?;
    drop(pair.slave);
    let pid = child.process_id().unwrap_or(0);
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("pty reader: {}", e))?;
    let mut writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("pty writer: {}", e))?;

    let (tx, rx) = channel::<AgentEvent>();

    let tx_reader = tx.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if tx_reader.send(AgentEvent::Output(text)).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let (input_tx, input_rx) = channel::<String>();
    thread::spawn(move || {
        for message in input_rx {
            if writer.write_all(message.as_bytes()).is_err() {
                break;
            }
            if writer.write_all(b"\r").is_err() {
                break;
            }
            let _ = writer.flush();
        }
    });

    thread::spawn(move || {
        let code = match child.wait() {
            Ok(status) => status.exit_code() as i32,
            Err(_) => -1,
        };
        let _ = tx.send(AgentEvent::Exit(code));
    });

    Ok((pid, rx, input_tx))
}
