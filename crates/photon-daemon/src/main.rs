//! Photon daemon — the thick server of the Braid architecture.
//!
//! A Rust binary serving the thin Alloy web UI (browser first; the same
//! UI is wrapped by a Tauri shell later — Tauri is the Rust-native
//! counterpart of Electron) and driving coding-agent CLIs through the
//! photon-agent execution engine. State persists in SQLite (photon-store).
//! Loopback only, token-authenticated: the token lives in
//! `<data>/daemon.json` (0600) and is handed to the UI via the URL
//! fragment, then moved to sessionStorage by the page itself.
//!
//! Usage:
//!   photon                start the daemon (default)
//!   photon serve          start the daemon
//!   photon eval '<code>'  run AlloyScript and print its output

use photon_agent::{
    fake_acp_script, kill_process_group, parse_opencode_line, spec_for, start as agent_start,
    AcpDriver, AgentDriver, AgentEvent, OutputParser, PtyDriver,
};
use std::sync::mpsc::{Receiver, Sender};
use photon_core::{SessionState, SessionStore as CoreSessionStore};
use photon_store::Store;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const DEFAULT_PORT: u16 = 7420;

fn port() -> u16 {
    std::env::var("PHOTON_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

#[derive(Clone)]
struct SessionHandle {
    pid: u32,
    /// PTY sessions accept interactive input; headless/ACP are one-shot.
    input: Option<Sender<String>>,
}

type Handles = Arc<Mutex<HashMap<String, SessionHandle>>>;

const INDEX_HTML: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Photon Console — reference client</title>
<style>
  :root { color-scheme: dark; }
  body { margin:0; font-family: ui-monospace, Menlo, monospace; background:#0b0e14; color:#d6deeb; }
  header { padding:16px 20px; border-bottom:1px solid #1c2433; display:flex; gap:12px; align-items:baseline; }
  h1 { font-size:18px; margin:0; } .sub { color:#7f8ba3; font-size:12px; }
  main { display:grid; grid-template-columns: 1fr 1.2fr; gap:16px; padding:16px 20px; align-items:start; }
  section { background:#11161f; border:1px solid #1c2433; border-radius:8px; padding:14px; }
  h2 { font-size:13px; text-transform:uppercase; letter-spacing:.08em; color:#7f8ba3; margin:0 0 10px; }
  .row { display:flex; justify-content:space-between; gap:8px; padding:6px 8px; border-bottom:1px solid #18202e; font-size:13px; border-radius:4px; }
  .row.clickable { cursor:pointer; } .row.clickable:hover { background:#161e2b; }
  .row.selected { background:#1a2740; }
  .ok { color:#7ee787; } .missing { color:#ff7b72; }
  .state { color:#79c0ff; white-space:nowrap; } .state-error { color:#ff7b72; } .state-blocked { color:#e3b341; }
  input, select, textarea { background:#0b0e14; color:#d6deeb; border:1px solid #2b3648; border-radius:6px; padding:7px 9px; font:inherit; font-size:13px; width:100%; box-sizing:border-box; margin-bottom:8px; }
  button { background:#1f6feb; color:#fff; border:0; border-radius:6px; padding:8px 14px; font:inherit; font-size:13px; cursor:pointer; }
  button:hover { background:#2b7fff; } button:disabled { background:#24344d; cursor:not-allowed; }
  button.danger { background:#8e2a24; } button.danger:hover { background:#b03a32; }
  pre { background:#0b0e14; border:1px solid #1c2433; border-radius:6px; padding:10px; font-size:12px; overflow:auto; min-height:64px; white-space:pre-wrap; }
  #events { max-height:320px; }
  .ev-output { color:#d6deeb; } .ev-error { color:#ff7b72; } .ev-system { color:#7f8ba3; } .ev-prompt { color:#79c0ff; }
  label { font-size:12px; color:#7f8ba3; display:block; margin-bottom:4px; }
  .inline { display:flex; gap:8px; align-items:center; } .inline label { margin:0; }
</style>
</head>
<body>
<header><h1>Photon Console</h1><span class="sub">reference client · proves Photon transport — not the Alloy app</span></header>
<main>
  <section>
    <h2>Providers</h2>
    <div id="providers">loading…</div>
    <h2 style="margin-top:18px">Sessions</h2>
    <div id="sessions">loading…</div>
    <h2 style="margin-top:18px">Apps</h2>
    <div id="apps">loading…</div>
    <h2 style="margin-top:18px">Neon workflows</h2>
    <div id="workflows">loading…</div>
    <input id="wf-name" placeholder="workflow name">
    <input id="wf-schedule" value="manual" placeholder="schedule: manual or every 60s">
    <textarea id="wf-source" rows="3" placeholder="print(photon.sys.info())"></textarea>
    <button id="wf-create">create workflow</button>
  </section>
  <section>
    <h2>New session</h2>
    <label for="provider">provider</label>
    <select id="provider">
      <option value="opencode">OpenCode</option>
      <option value="copilot">GitHub Copilot</option>
      <option value="claude">Claude Code</option>
      <option value="codex">Codex</option>
      <option value="fake">FakeAgent (fixture)</option>
      <option value="fake-acp">FakeACP (fixture)</option>
      <option value="opencode-acp">OpenCode (ACP)</option>
    </select>
    <label for="cwd">working directory (git repo root for worktrees)</label>
    <input id="cwd" value="/">
    <label for="title">title</label>
    <input id="title" placeholder="what is this session about?">
    <div class="inline"><input type="checkbox" id="worktree" style="width:auto"><label for="worktree">isolated git worktree per session</label></div>
    <p></p><button id="create">create session</button>
    <h2 style="margin-top:18px" id="detail-title">Session detail</h2>
    <pre id="events">select a session</pre>
    <div class="inline">
      <input id="prompt" placeholder="prompt the selected agent…" disabled>
      <button id="send" disabled>send</button>
      <button id="stop" class="danger" disabled>stop</button>
    </div>
    <h2 style="margin-top:18px">AlloyScript playground</h2>
    <textarea id="script" rows="3">let fib = fn(x) { if (x &lt; 2) { x } else { fib(x - 1) + fib(x - 2) } };
print(fib(10));</textarea>
    <button id="run">run AlloyScript</button>
    <pre id="evalout">output appears here</pre>
  </section>
</main>
<script>
(function () {
  var hashToken = (location.hash.match(/token=([0-9a-f]+)/) || [])[1];
  if (hashToken) { sessionStorage.setItem('photon_token', hashToken); history.replaceState(null, '', location.pathname); }
  var token = sessionStorage.getItem('photon_token') || '';
  function api(path, opts) {
    opts = opts || {};
    opts.headers = Object.assign({ 'Authorization': 'Bearer ' + token }, opts.headers || {});
    return fetch(path, opts);
  }
  var selected = null, lastEventId = 0;
  function esc(s) { return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;'); }
  async function refreshApps() {
    var apps = await (await api('/api/apps')).json();
    document.getElementById('apps').innerHTML = apps.map(function (a) {
      return '<div class="row"><span><a href="' + a.path + '/" target="_blank" style="color:#79c0ff">' + esc(a.name) + '</a> <span style="color:#7f8ba3">(' + esc(a.folder) + ')</span></span><button data-run="' + esc(a.folder) + '">run</button></div>';
    }).join('') || '<div class="row">no apps yet — try: photon new myapp</div>';
    document.querySelectorAll('[data-run]').forEach(function (el) {
      el.onclick = async function () {
        var res = await api('/api/apps/' + el.dataset.run + '/run', { method: 'POST' });
        var data = await res.json();
        document.getElementById('evalout').textContent = data.error ? ('error: ' + data.error) : ([].concat(data.output, ['= ' + data.result]).join('\n'));
      };
    });
  }
  async function refreshWorkflows() {
    var workflows = await (await api('/api/workflows')).json();
    document.getElementById('workflows').innerHTML = workflows.map(function (w) {
      return '<div class="row"><span>' + esc(w.name) + ' <span style="color:#7f8ba3">(' + esc(w.schedule) + ')</span></span><button data-wfrun="' + esc(w.id) + '">run</button></div>';
    }).join('') || '<div class="row">no workflows yet — create one below</div>';
    document.querySelectorAll('[data-wfrun]').forEach(function (el) {
      el.onclick = async function () {
        var res = await api('/api/workflows/' + el.dataset.wfrun + '/run', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: '{}' });
        var data = await res.json();
        document.getElementById('evalout').textContent = data.error ? ('error: ' + data.error) : (data.output || data.status || '');
      };
    });
  }
  async function refreshProviders() {
    var status = await (await api('/api/status')).json();
    document.getElementById('providers').innerHTML = status.providers.map(function (p) {
      return '<div class="row"><span>' + esc(p.display_name) + '</span><span class="' + (p.found ? 'ok' : 'missing') + '">' + (p.found ? 'found' : 'not on PATH') + '</span></div>';
    }).join('') || '<div class="row">none</div>';
  }
  async function refreshSessions() {
    var sessions = await (await api('/api/sessions')).json();
    document.getElementById('sessions').innerHTML = sessions.map(function (s) {
      var cls = 'state' + (s.state === 'error' ? ' state-error' : s.state === 'blocked' ? ' state-blocked' : '');
      return '<div class="row clickable' + (selected === s.id ? ' selected' : '') + '" data-id="' + s.id + '"><span>' + esc(s.title) + ' <span style="color:#7f8ba3">(' + esc(s.provider) + ')</span></span><span class="' + cls + '">' + esc(s.state) + '</span></div>';
    }).join('') || '<div class="row">no sessions yet</div>';
    document.querySelectorAll('#sessions .clickable').forEach(function (el) {
      el.onclick = function () { selectSession(el.dataset.id); };
    });
  }
  async function refreshEvents() {
    if (!selected) return;
    var events = await (await api('/api/sessions/' + selected + '/events?after=' + lastEventId)).json();
    if (events.length) {
      var pre = document.getElementById('events');
      if (lastEventId === 0) pre.textContent = '';
      events.forEach(function (e) {
        var span = document.createElement('span');
        span.className = 'ev-' + e.kind;
        span.textContent = (e.kind === 'prompt' ? '> ' : '') + e.content + '\n';
        pre.appendChild(span);
        lastEventId = e.id;
      });
      pre.scrollTop = pre.scrollHeight;
    }
  }
  function selectSession(id) {
    selected = id; lastEventId = 0;
    var pre = document.getElementById('events');
    pre.textContent = '';
    document.getElementById('prompt').disabled = false;
    document.getElementById('send').disabled = false;
    document.getElementById('stop').disabled = false;
    if (window.__es) { window.__es.close(); }
    var es = new EventSource('/api/sessions/' + id + '/events/stream?token=' + token);
    window.__es = es;
    es.onopen = function () { pre.textContent = ''; lastEventId = 0; };
    es.onmessage = function (ev) {
      var e = JSON.parse(ev.data);
      var span = document.createElement('span');
      span.className = 'ev-' + e.kind;
      span.textContent = (e.kind === 'prompt' ? '> ' : '') + e.content + '\n';
      pre.appendChild(span);
      lastEventId = e.id;
      pre.scrollTop = pre.scrollHeight;
    };
    refreshSessions();
  }
  document.getElementById('create').onclick = async function () {
    var res = await api('/api/sessions', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({
      provider: document.getElementById('provider').value,
      cwd: document.getElementById('cwd').value,
      title: document.getElementById('title').value,
      worktree: document.getElementById('worktree').checked
    })});
    var data = await res.json();
    if (!res.ok) { alert('create failed: ' + (data.error || res.status)); return; }
    selectSession(data.id);
  };
  document.getElementById('send').onclick = async function () {
    var text = document.getElementById('prompt').value;
    if (!selected || !text.trim()) return;
    await api('/api/sessions/' + selected + '/prompts', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text: text }) });
    document.getElementById('prompt').value = '';
    refreshSessions();
  };
  document.getElementById('stop').onclick = async function () {
    if (!selected) return;
    await api('/api/sessions/' + selected + '/stop', { method: 'POST' });
    refreshSessions();
  };
  document.getElementById('run').onclick = async function () {
    var res = await api('/api/eval', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ source: document.getElementById('script').value }) });
    var data = await res.json();
    document.getElementById('evalout').textContent = data.error ? ('error: ' + data.error) : ([].concat(data.output, ['= ' + data.result]).join('\n'));
  };
  document.getElementById('wf-create').onclick = async function () {
    await api('/api/workflows', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({
      name: document.getElementById('wf-name').value,
      source: document.getElementById('wf-source').value,
      schedule: document.getElementById('wf-schedule').value || 'manual'
    })});
    refreshWorkflows();
  };
  refreshProviders(); refreshSessions(); refreshApps(); refreshWorkflows();
  setInterval(function () { refreshSessions(); refreshApps(); refreshWorkflows(); }, 1000);
})();
</script>
</body>
</html>"##;

struct TerminalInner {
    agent_id: String,
    cwd: String,
    stdin: Mutex<std::process::ChildStdin>,
    child: Mutex<Option<std::process::Child>>,
    buffer: Mutex<String>,
    seq: Mutex<i64>,
    running: Mutex<bool>,
    total_bytes: Mutex<u64>,
    dropped_bytes: Mutex<u64>,
    exit_code: Mutex<Option<i32>>,
}

fn lock_poison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
struct BrowserTab {
    id: String,
    title: String,
    url: String,
    owner_thread: Option<String>,
    owner_agent: Option<String>,
}

struct Ctx {
    store: Arc<Store>,
    handles: Handles,
    token: String,
    data_dir: PathBuf,
    apps_dir: PathBuf,
    custom_providers: Vec<photon_agent::AgentSpec>,
    schedules: Arc<Mutex<HashMap<String, std::time::Instant>>>,
    browser_tabs: Mutex<Vec<BrowserTab>>,
    browser_active: Mutex<Option<String>>,
    terminals: Mutex<HashMap<String, Arc<TerminalInner>>>,
    render_session: Mutex<Option<RenderSession>>,
    browser_live: Mutex<Option<String>>,
}

struct RenderSession {
    #[allow(dead_code)]
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    reader: std::io::BufReader<std::process::ChildStdout>,
    loaded_url: String,
}

fn apps_dir() -> PathBuf {
    std::env::var("PHOTON_APPS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("apps"))
}

fn data_dir() -> PathBuf {
    std::env::var("PHOTON_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("data"))
}

fn write_daemon_json(dir: &PathBuf, value: &Value) -> Result<(), String> {
    let path = dir.join("daemon.json");
    let payload = value.to_string();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("write daemon.json: {}", e))?;
        file.write_all(payload.as_bytes())
            .map_err(|e| format!("write daemon.json: {}", e))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, &payload).map_err(|e| format!("write daemon.json: {}", e))?;
    }
    Ok(())
}

/// Existing daemon.json pid, if that process is still alive.
fn live_instance_pid(dir: &PathBuf) -> Option<u32> {
    #[cfg(unix)]
    {
        let text = std::fs::read_to_string(dir.join("daemon.json")).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let pid = value.get("pid")?.as_u64()? as u32;
        if pid != std::process::id() && PathBuf::from(format!("/proc/{}", pid)).exists() {
            return Some(pid);
        }
        None
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

fn load_or_create_token(dir: &PathBuf) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create data dir: {}", e))?;
    let path = dir.join("daemon.json");
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if let Some(token) = value.get("token").and_then(|v| v.as_str()) {
                return Ok(token.to_string());
            }
        }
    }
    let mut buf = [0u8; 32];
    {
        let mut f = std::fs::File::open("/dev/urandom").map_err(|e| format!("urandom: {}", e))?;
        f.read_exact(&mut buf).map_err(|e| format!("urandom read: {}", e))?;
    }
    let token: String = buf.iter().map(|b| format!("{:02x}", b)).collect();
    write_daemon_json(dir, &json!({ "token": token, "port": port() }))?;
    let _ = &path;
    Ok(token)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--version") | Some("version") => {
            println!(
                "photon {} (protocol v{})",
                photon_core::FRAMEWORK_VERSION,
                photon_core::PROTOCOL_VERSION
            );
        }
        Some("doctor") => doctor(),
        Some("new") => scaffold_app(args.get(2)),
        Some("eval") => {
            let source = args[2..].join(" ");
            if source.trim().is_empty() {
                eprintln!("usage: photon eval '<alloyscript code>'");
                std::process::exit(2);
            }
            match alloyscript::eval_source(&source) {
                Ok((result, output)) => {
                    for line in &output {
                        println!("{}", line);
                    }
                    println!("=> {}", result);
                }
                Err(e) => {
                    eprintln!("error: {}", e);
                    std::process::exit(1);
                }
            }
        }
        _ => serve(),
    }
}

fn scaffold_app(name: Option<&String>) {
    let Some(name) = name else {
        eprintln!("usage: photon new <app-name>");
        std::process::exit(2);
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        eprintln!("invalid app name {:?}: use letters, digits, '-' and '_'", name);
        std::process::exit(2);
    }
    let dir = apps_dir().join(name);
    if dir.exists() {
        eprintln!("app already exists: {}", dir.display());
        std::process::exit(1);
    }
    let write = |rel: &str, content: &str| {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create app dir");
        }
        std::fs::write(&path, content).unwrap_or_else(|e| panic!("write {}: {}", path.display(), e));
    };
    write(
        "app.toml",
        &format!("name = \"{}\"\nentry = \"main.as\"\n", name),
    );
    write(
        "main.as",
        &format!(
            "// {} — AlloyScript entrypoint, runs inside the Photon daemon.\nphoton.log(\"hello from {}\");\nprint(photon.providers());\n",
            name, name
        ),
    );
    write(
        "index.html",
        &format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title></head><body style=\"font-family:monospace;background:#0b0e14;color:#d6deeb;padding:24px\"><h1>{}</h1><pre id=\"out\">loading…</pre><script>var t=sessionStorage.getItem('photon_token')||'';fetch('/api/health').then(function(r){{return r.json()}}).then(function(d){{document.getElementById('out').textContent=JSON.stringify(d,null,2)}}).catch(function(e){{document.getElementById('out').textContent=String(e)}});</script></body></html>",
            name, name
        ),
    );
    write(
        "README.md",
        &format!(
            "# {}\n\nA Photon app. From the photon root: `photon serve`, open `/apps/{}/`, run its logic with `POST /api/apps/{}/run`.\n",
            name, name, name
        ),
    );
    println!("created app scaffold: {}", dir.display());
    println!("next: photon serve  (from the photon root), then open http://127.0.0.1:{}/apps/{}/", port(), name);
}

fn doctor() {
    // writeln! ignoring errors: piping to `head` must never panic.
    let mut out = std::io::stdout().lock();
    let dir = data_dir();
    let _ = writeln!(out, "{} {}", photon_core::FRAMEWORK_NAME, photon_core::FRAMEWORK_VERSION);
    let _ = writeln!(out, "protocol: v{}", photon_core::PROTOCOL_VERSION);
    let _ = writeln!(out, "port: {} (PHOTON_PORT)", port());
    let _ = writeln!(out, "data dir: {}", dir.display());
    let db = dir.join("photon.db");
    if db.exists() {
        match Store::open(&db) {
            Ok(store) => match store.list_sessions() {
                Ok(sessions) => {
                    let _ = writeln!(out, "database: {} session(s) persisted", sessions.len());
                }
                Err(e) => {
                    let _ = writeln!(out, "database: error reading sessions: {}", e);
                }
            },
            Err(e) => {
                let _ = writeln!(out, "database: error opening: {}", e);
            }
        }
    } else {
        let _ = writeln!(out, "database: not created yet (first serve creates it)");
    }
    match live_instance_pid(&dir) {
        Some(pid) => {
            let _ = writeln!(out, "daemon: another instance is live (pid {})", pid);
        }
        None => {
            let _ = writeln!(out, "daemon: not running");
        }
    }
    let _ = writeln!(out, "providers:");
    for p in photon_core::detect_all() {
        let _ = writeln!(
            out,
            "  {:<10} {:<18} {}",
            p.spec.id,
            p.spec.display_name,
            if p.found {
                format!("found at {}", p.path.as_deref().unwrap_or("?"))
            } else {
                "NOT on PATH".to_string()
            }
        );
    }
}

#[derive(serde::Deserialize)]
struct ProvidersFile {
    providers: Vec<CustomProvider>,
}

#[derive(serde::Deserialize)]
struct CustomProvider {
    id: String,
    display_name: String,
    command: String,
    /// headless | acp | pty
    kind: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    parser: Option<String>,
}

/// User-defined providers from `<data>/providers.toml`: any CLI becomes
/// a Photon provider without recompiling. Parse failures warn and
/// degrade to the built-in fleet instead of refusing to start.
fn load_custom_providers(dir: &PathBuf) -> Vec<photon_agent::AgentSpec> {
    let path = dir.join("providers.toml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    match toml::from_str::<ProvidersFile>(&text) {
        Ok(file) => file
            .providers
            .into_iter()
            .map(|p| photon_agent::AgentSpec {
                provider_id: p.id,
                display_name: p.display_name,
                command: p.command,
                args: p.args,
                parser: if p.parser.as_deref() == Some("opencode-json") {
                    photon_agent::OutputParser::OpenCodeJson
                } else {
                    photon_agent::OutputParser::RawLines
                },
                kind: p.kind,
                notes: "custom provider (providers.toml)".to_string(),
            })
            .collect(),
        Err(e) => {
            eprintln!("warning: ignoring {}: {}", path.display(), e);
            Vec::new()
        }
    }
}

fn serve() {
    let dir = data_dir();
    if let Some(pid) = live_instance_pid(&dir) {
        eprintln!(
            "photon daemon already running (pid {}). Stop it first, or use PHOTON_PORT/PHOTON_DATA_DIR for a second instance.",
            pid
        );
        std::process::exit(1);
    }
    let port = port();
    let token = load_or_create_token(&dir).expect("daemon token");
    let _ = write_daemon_json(
        &dir,
        &json!({ "token": token, "port": port, "pid": std::process::id() }),
    );
    let store = Arc::new(Store::open(&dir.join("photon.db")).expect("open store"));
    // Orphan sweep: sessions left Running/Blocked by a previous daemon
    // lifetime can never resume (their processes are gone). Transition
    // them through the state machine to Error and say so in the transcript.
    if let Ok(sessions) = store.list_sessions() {
        for session in &sessions {
            if matches!(session.state, SessionState::Running | SessionState::Blocked) {
                if let Some(pid) = session.pid {
                    if pid > 0 {
                        kill_process_group(pid as u32);
                    }
                }
                let next = photon_core::transition(session.state, photon_core::SessionEvent::Restarted);
                let _ = store.set_state(&session.id, next);
                let _ = store.append_event(
                    &session.id,
                    "system",
                    "orphaned by daemon restart; marked error (agent process is gone)",
                );
            }
        }
    }
    let ctx = Arc::new(Ctx {
        store,
        handles: Arc::new(Mutex::new(HashMap::new())),
        token: token.clone(),
        custom_providers: load_custom_providers(&dir),
        data_dir: dir,
        apps_dir: apps_dir(),
        schedules: Arc::new(Mutex::new(HashMap::new())),
        browser_tabs: Mutex::new(Vec::new()),
        browser_active: Mutex::new(None),
        terminals: Mutex::new(HashMap::new()),
        render_session: Mutex::new(None),
        browser_live: Mutex::new(None),
    });
    spawn_scheduler(Arc::clone(&ctx));
    spawn_openbot_turn_engine(Arc::clone(&ctx));
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind photon daemon");
    println!(
        "{} {} (protocol v{}) listening on http://127.0.0.1:{} (token in data dir daemon.json)",
        photon_core::FRAMEWORK_NAME,
        photon_core::FRAMEWORK_VERSION,
        photon_core::PROTOCOL_VERSION,
        port
    );
    // Never print the token (terminal scrollback/logs are not a secret store).
    println!("open: http://127.0.0.1:{}/  (console token: data/daemon.json)", port);
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let ctx = Arc::clone(&ctx);
                std::thread::spawn(move || handle(stream, ctx));
            }
            Err(_) => continue,
        }
    }
}

/// Decode a chunked transfer-encoded request body (cap 1 MiB).
fn read_chunked(reader: &mut impl BufRead) -> Result<Vec<u8>, String> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("read chunk size: {}", e))?;
        let size_str = line.trim().split(';').next().unwrap_or("");
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| format!("bad chunk size: {}", line.trim()))?;
        if size == 0 {
            loop {
                let mut trailer = String::new();
                let n = reader
                    .read_line(&mut trailer)
                    .map_err(|e| format!("read trailers: {}", e))?;
                if n == 0 || trailer == "\r\n" || trailer == "\n" {
                    break;
                }
            }
            break;
        }
        if buf.len() + size > 1_048_576 {
            return Err("request body too large (max 1 MiB)".to_string());
        }
        let mut chunk = vec![0u8; size];
        reader
            .read_exact(&mut chunk)
            .map_err(|e| format!("read chunk: {}", e))?;
        buf.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|e| format!("read chunk terminator: {}", e))?;
    }
    Ok(buf)
}

fn handle(mut stream: TcpStream, ctx: Arc<Ctx>) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let raw_path = parts.next().unwrap_or("/").to_string();
    let (path, query) = match raw_path.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_path.clone(), String::new()),
    };

    // Reject dot-segments outright (no normalization surprises,
    // defeats /apps/../ traversal before routing).
    if path.split('/').any(|seg| seg == "." || seg == "..") {
        let _ = write!(
            stream,
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return;
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    let key = name.trim().to_lowercase();
                    let val = value.trim().to_string();
                    if key == "content-length" {
                        content_length = val.parse().unwrap_or(0);
                    }
                    headers.insert(key, val);
                }
            }
        }
    }
    // Host validation (DNS-rebinding defense): only loopback hosts.
    let host_ok = match headers.get("host") {
        Some(host) => {
            let h = host.trim().to_lowercase();
            let bare = h
                .rsplit_once(':')
                .filter(|(name, port)| {
                    port.chars().all(|c| c.is_ascii_digit())
                        && !(name.contains(':') && !name.starts_with('['))
                })
                .map(|(name, _)| name)
                .unwrap_or(&h);
            matches!(bare, "127.0.0.1" | "localhost" | "[::1]" | "::1")
        }
        None => false,
    };
    if !host_ok {
        let _ = write!(
            stream,
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return;
    }

    let body_text = if headers
        .get("transfer-encoding")
        .map(|v| v.to_lowercase().contains("chunked"))
        .unwrap_or(false)
    {
        match read_chunked(&mut reader) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                let payload = json!({ "error": e }).to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 413 Payload Too Large\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                return;
            }
        }
    } else if content_length > 1_048_576 {
        let payload = json!({ "error": "request body too large (max 1 MiB)" }).to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 413 Payload Too Large\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        return;
    } else {
        let mut body = vec![0u8; content_length];
        let _ = reader.read_exact(&mut body);
        String::from_utf8_lossy(&body).into_owned()
    };

    if method == "GET" && path.starts_with("/api/apps/openbot/attachment/") {
        handle_openbot_attachment(&mut stream, &path, &query, &headers, &ctx);
        return;
    }

    if method == "GET" && normalize(&path).ends_with("/events/stream") {
        if path.contains("/api/apps/") {
            handle_bridge_sse(&mut stream, &path, &query, &ctx);
        } else {
            handle_sse(stream, &ctx, &path, &query, &headers);
        }
        return;
    }

    // App statics go through the byte-safe path (CSP + immutable cache
    // for hashed assets); route()'s text pipeline would corrupt
    // binary assets via from_utf8_lossy.
    if method == "GET" && path.starts_with("/apps/") {
        serve_app_static_bytes(&mut stream, &path, &ctx);
        return;
    }

    let (status, content_type, payload) = route(&method, &path, &query, &body_text, &headers, &ctx);
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        http_reason(status),
        content_type,
        payload.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(payload.as_bytes());
}

fn openbot_db_path() -> String {
    std::env::var("PHOTON_OPENBOT_DB").unwrap_or_else(|_| {
        format!(
            "{}/.config/OpenBot/openbot.db",
            std::env::var("HOME").unwrap_or_default()
        )
    })
}

fn openbot_config_dir() -> String {
    std::env::var("PHOTON_OPENBOT_CONFIG").unwrap_or_else(|_| {
        format!(
            "{}/.config/OpenBot",
            std::env::var("HOME").unwrap_or_default()
        )
    })
}

fn openbot_home_dir() -> String {
    std::env::var("PHOTON_OPENBOT_HOME").unwrap_or_else(|_| {
        format!("{}/OpenBot", std::env::var("HOME").unwrap_or_default())
    })
}

/// Config discovery + schema pin for the OpenBot bridge backend.
/// schemaVersion = max(schema_migrations.version), or -1 when the DB
/// is unreachable. The port is pinned to OpenBot 0.84.0 / schema 73;
/// main.as refuses to serve other versions.
fn openbot_paths_record() -> alloyscript::Object {
    let db = openbot_db_path();
    let schema_version: i64 = match sqlite_query(
        &db,
        "SELECT COALESCE(MAX(version), -1) AS v FROM schema_migrations",
    ) {
        Ok(alloyscript::Object::Array(items)) => items
            .first()
            .cloned()
            .and_then(|r| r.into_records_get("v"))
            .and_then(|v| match v {
                alloyscript::Object::Int(n) => Some(n),
                _ => None,
            })
            .unwrap_or(-1),
        _ => -1,
    };
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert("db".into(), alloyscript::Object::Str(db));
    rec.insert(
        "configDir".into(),
        alloyscript::Object::Str(openbot_config_dir()),
    );
    rec.insert(
        "homeDir".into(),
        alloyscript::Object::Str(openbot_home_dir()),
    );
    rec.insert(
        "schemaVersion".into(),
        alloyscript::Object::Int(schema_version),
    );
    alloyscript::Object::Record(rec)
}

/// Attachment bytes for the rehosted OpenBot UI:
/// GET /api/apps/openbot/attachment/<attachment_id>?token=<scoped>
/// (media elements cannot send Authorization headers, hence the
/// query token — scoped to this app only, like the SSE endpoint).
/// Files are confined to the OpenBot home tree.
fn handle_openbot_attachment(
    stream: &mut TcpStream,
    path: &str,
    query: &str,
    headers: &HashMap<String, String>,
    ctx: &Arc<Ctx>,
) {
    let deny = |stream: &mut TcpStream, code: u16, reason: &str, body: &str| {
        let _ = write!(
            stream,
            "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            code,
            reason,
            body.len(),
            body
        );
    };
    let qtoken = query_param(query, "token").unwrap_or_default();
    let header_ok = headers.get("authorization").map(|s| s.as_str())
        == Some(format!("Bearer {}", ctx.token).as_str())
        || scoped_app_allowed(
            headers.get("authorization").map(|s| s.as_str()),
            "GET",
            "/api/apps/openbot/attachment/x",
            &ctx.token,
        );
    let query_ok = qtoken == ctx.token || qtoken == scoped_token(&ctx.token, "openbot");
    if !header_ok && !query_ok {
        deny(stream, 401, "Unauthorized", "{\"error\":\"unauthorized\"}");
        return;
    }
    let id = path
        .strip_prefix("/api/apps/openbot/attachment/")
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    // Attachment ids are UUIDs or composite thread keys; reject any
    // path separators / traversal up front (parameterized SQL below
    // handles the rest).
    if id.is_empty()
        || id.len() > 200
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == ':')
    {
        deny(stream, 400, "Bad Request", "{\"error\":\"bad attachment id\"}");
        return;
    }
    let db = openbot_db_path();
    let conn = match rusqlite::Connection::open_with_flags(
        &db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) {
        Ok(c) => c,
        Err(e) => {
            deny(stream, 500, "Internal Server Error", &format!("{{\"error\":\"db: {}\"}}", e));
            return;
        }
    };
    let row = conn.query_row(
        "SELECT path, name, metadata_json FROM projection_attachments WHERE attachment_id = ?1",
        rusqlite::params![id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
    );
    let (file_path, _name, metadata) = match row {
        Ok(r) => r,
        Err(_) => {
            deny(stream, 404, "Not Found", "{\"error\":\"attachment not found\"}");
            return;
        }
    };
    let canon_file = match std::fs::canonicalize(&file_path) {
        Ok(p) => p,
        Err(_) => {
            deny(stream, 404, "Not Found", "{\"error\":\"attachment file missing\"}");
            return;
        }
    };
    let home = match std::fs::canonicalize(openbot_home_dir()) {
        Ok(p) => p,
        Err(_) => {
            deny(stream, 500, "Internal Server Error", "{\"error\":\"openbot home missing\"}");
            return;
        }
    };
    if !canon_file.starts_with(&home) {
        deny(stream, 403, "Forbidden", "{\"error\":\"attachment outside openbot home\"}");
        return;
    }
    let file_len = std::fs::metadata(&canon_file).map(|m| m.len()).unwrap_or(0);
    if file_len > 100 * 1024 * 1024 {
        deny(stream, 413, "Payload Too Large", "{\"error\":\"attachment too large\"}");
        return;
    }
    let bytes = match std::fs::read(&canon_file) {
        Ok(b) => b,
        Err(_) => {
            deny(stream, 404, "Not Found", "{\"error\":\"attachment unreadable\"}");
            return;
        }
    };
    // Content-Type: mimeType from stored metadata, strictly allowlisted
    // (token/token shape, no CRLF or parameter injection).
    let mime_ok = |m: &str| {
        m.len() <= 100
            && m.contains('/')
            && m.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-./+".contains(c))
    };
    let mime = serde_json::from_str::<Value>(&metadata)
        .ok()
        .and_then(|v| v.get("mimeType").and_then(|m| m.as_str()).map(|s| s.to_string()))
        .filter(|m| mime_ok(m));
    let ct = mime.unwrap_or_else(|| {
        app_content_type(canon_file.extension().and_then(|e| e.to_str())).to_string()
    });
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: private, max-age=300\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: sandbox\r\nConnection: close\r\n\r\n",
        ct,
        bytes.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&bytes);
}

/// Bridge event stream for hosted apps (the Electron ipcRenderer.on
/// counterpart). Emits `data: {"channel": ..., "value": ...}` lines.
/// App-specific event production is intentionally minimal here: the
/// openbot app polls its DB sequence; other apps get heartbeats and
/// can extend via their own endpoints later.
fn handle_bridge_sse(stream: &mut TcpStream, path: &str, query: &str, ctx: &Arc<Ctx>) {
    let seg: Vec<&str> = path.split('/').collect();
    let app = seg.get(3).copied().unwrap_or("");
    let token = query_param(query, "token").unwrap_or_default();
    if token != ctx.token && token != scoped_token(&ctx.token, app) {
        let payload = "{\"error\":\"unauthorized\"}";
        let _ = write!(
            stream,
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        return;
    }
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: bridge connected\n\n"
    );
    let _ = stream.flush();
    let presence_line = "data: {\"channel\":\"servers:presence\",\"value\":{\"serverId\":\"local\",\"snapshot\":{\"serverId\":\"local\",\"members\":[{\"id\":\"local-user\",\"username\":\"you\",\"name\":null,\"email\":null,\"role\":\"owner\",\"createdAt\":\"2026-01-01T00:00:00.000Z\",\"disabled\":false,\"online\":true,\"typingAgentId\":null}],\"updatedAt\":\"2026-12-13T00:00:00.000Z\"}}}\n\n";
    let status_line = "data: {\"channel\":\"agent:event\",\"value\":{\"serverId\":\"local\",\"event\":{\"type\":\"status\",\"status\":{\"phase\":\"ready\",\"cliVersion\":null,\"message\":null,\"auth\":{\"kind\":\"photon\"},\"capabilities\":{\"chat\":\"ready\",\"browser\":\"ready\",\"computerUse\":\"unavailable\"},\"providers\":[],\"fullAccess\":true}}}}\n\n";
    if app == "openbot" {
        // Presence snapshot (shape per preload
        // decodeScopedTeamPresence). Emitted every cycle below, not
        // just on connect: the renderer subscribes after connecting,
        // and a one-shot snapshot races the subscription.
        if stream.write_all(presence_line.as_bytes()).is_err() {
            return;
        }
        if stream.write_all(status_line.as_bytes()).is_err() {
            return;
        }
        let _ = stream.flush();
    }
    // OpenBot bridge: notify on DB sequence advance (heartbeat-typed
    // event the shim may use to refresh). Other apps: heartbeat only.
    let db_path = std::env::var("PHOTON_OPENBOT_DB").unwrap_or_else(|_| {
        format!(
            "{}/.config/OpenBot/openbot.db",
            std::env::var("HOME").unwrap_or_default()
        )
    });
    let mut last_seq: i64 = -1;
    let mut live_frame_seq: u64 = 0;
    let mut term_offsets: HashMap<String, usize> = HashMap::new();
    let mut term_exited: std::collections::HashSet<String> = std::collections::HashSet::new();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(2));
        if app == "openbot" {
            // Terminal output deltas + exit notices for open panes.
            let terms: Vec<(String, Arc<TerminalInner>)> = ctx
                .terminals
                .lock()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect();
            for (agent_id, inner) in terms {
                let buf = lock_poison(&inner.buffer).clone();
                let total = *lock_poison(&inner.total_bytes) as usize;
                let dropped = *lock_poison(&inner.dropped_bytes) as usize;
                // New subscribers start at the live end (no scrollback replay).
                let offset = term_offsets.entry(agent_id.clone()).or_insert(total);
                let start = if *offset < dropped {
                    0usize
                } else {
                    (*offset - dropped).min(buf.len())
                };
                if buf.len() > start {
                    let delta = buf[start..].to_string();
                    let seq = *lock_poison(&inner.seq);
                    *offset = total;
                    let line = format!(
                        "data: {{\"channel\":\"terminal:output\",\"value\":{{\"agentId\":{},\"data\":{},\"seq\":{}}}}}\n\n",
                        serde_json::json!(agent_id).to_string(),
                        serde_json::json!(delta).to_string(),
                        seq
                    );
                    if stream.write_all(line.as_bytes()).is_err() {
                        return;
                    }
                }
                if !*inner.running.lock().unwrap() && !term_exited.contains(&agent_id) {
                    term_exited.insert(agent_id.clone());
                    let exit_code = lock_poison(&inner.exit_code).unwrap_or(-1);
                    let line = format!(
                        "data: {{\"channel\":\"terminal:exit\",\"value\":{{\"agentId\":{},\"exitCode\":{}}}}}\n\n",
                        serde_json::json!(agent_id).to_string(),
                        exit_code
                    );
                    if stream.write_all(line.as_bytes()).is_err() {
                        return;
                    }
                }
            }
            // Live browser view frames for the active tab (the
            // Chromium-era BrowserView surface, now WebKit-rendered
            // and streamed as frame events into the same panel).
            if let Some(tab_id) = ctx.browser_live.lock().unwrap().clone() {
                let tab_url = {
                    let tabs = ctx.browser_tabs.lock().unwrap();
                    tabs.iter().find(|t| t.id == tab_id).map(|t| t.url.clone())
                };
                if let Some(tab_url) = tab_url {
                    if let Ok((bytes, width, height)) =
                        render_session_shot(&ctx, &tab_url, "png")
                    {
                        live_frame_seq += 1;
                        let line = format!(
                            "data: {{\"channel\":\"browser:live-view-event\",\"value\":{{\"type\":\"frame\",\"tabId\":{},\"sequence\":{},\"width\":{},\"height\":{},\"image\":\"{}\"}}}}\n\n",
                            serde_json::json!(tab_id).to_string(),
                            live_frame_seq,
                            width,
                            height,
                            base64_encode_bytes(&bytes)
                        );
                        if stream.write_all(line.as_bytes()).is_err() {
                            return;
                        }
                        let _ = stream.flush();
                    }
                }
            }
            if stream.write_all(presence_line.as_bytes()).is_err() {
                return;
            }
        }
        if app == "openbot" {
            if let Ok(alloyscript::Object::Array(items)) = sqlite_query(
                &db_path,
                "SELECT COALESCE(MAX(sequence), 0) AS seq FROM orchestration_events",
            ) {
                if let Some(first) = items.first() {
                    if let Some(alloyscript::Object::Int(seq)) = first
                        .clone()
                        .into_records_get("seq")
                    {
                        if seq != last_seq {
                            let prev_seq = last_seq;
                            last_seq = seq;
                            // DB advanced: invalidate affected threads
                            // so the renderer refetches conversation
                            // pages, then nudge with a full status event.
                            if prev_seq >= 0 {
                                if let Ok(alloyscript::Object::Array(items)) = sqlite_query(
                                    &db_path,
                                    &format!(
                                        "SELECT t.agent_id AS agent_id, MAX(e.sequence) AS max_seq FROM orchestration_events e JOIN projection_threads t ON t.thread_id = e.aggregate_id WHERE e.aggregate_type = 'thread' AND e.sequence > {} GROUP BY t.agent_id",
                                        prev_seq
                                    ),
                                ) {
                                    for item in items {
                                        if let (Some(agent_id), Some(max_seq)) = (
                                            item.clone().into_records_get("agent_id"),
                                            item.into_records_get("max_seq"),
                                        ) {
                                            if let (
                                                alloyscript::Object::Str(agent_id),
                                                alloyscript::Object::Int(revision),
                                            ) = (agent_id, max_seq)
                                            {
                                                let line = format!(
                                                    "data: {{\"channel\":\"agent:event\",\"value\":{{\"serverId\":\"local\",\"event\":{{\"type\":\"conversation-invalidated\",\"agentId\":{},\"revision\":{}}}}}}}\n\n",
                                                    serde_json::json!(agent_id).to_string(),
                                                    revision
                                                );
                                                if stream.write_all(line.as_bytes()).is_err() {
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if stream.write_all(status_line.as_bytes()).is_err() {
                                return;
                            }
                            let _ = stream.flush();
                            continue;
                        }
                    }
                }
            }
        }
        if stream.write_all(b": heartbeat\n\n").is_err() {
            return;
        }
        let _ = stream.flush();
    }
}

trait RecordGet {
    fn into_records_get(self, key: &str) -> Option<alloyscript::Object>;
}

impl RecordGet for alloyscript::Object {
    fn into_records_get(self, key: &str) -> Option<alloyscript::Object> {
        match self {
            alloyscript::Object::Record(map) => map.get(key).cloned(),
            _ => None,
        }
    }
}

fn http_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

fn normalize(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/api/v1/") {
        format!("/api/{}", rest)
    } else {
        path.to_string()
    }
}

fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == name {
            Some(v.to_string())
        } else {
            None
        }
    })
}

/// Server-Sent Events stream of session events (polling fallback remains
/// at GET /api/sessions/{id}/events). Token via Authorization header or
/// `?token=` query (EventSource cannot set headers; loopback-only).
fn handle_sse(
    mut stream: TcpStream,
    ctx: &Arc<Ctx>,
    raw_path: &str,
    query: &str,
    headers: &HashMap<String, String>,
) {
    let path = normalize(raw_path);
    let seg: Vec<&str> = path.split('/').collect();
    let session_id = match seg.get(3) {
        Some(id) => id.to_string(),
        None => return,
    };
    let authed = headers.get("authorization").map(|s| s.as_str()) == Some(format!("Bearer {}", ctx.token).as_str())
        || query_param(query, "token").map(|t| t == ctx.token).unwrap_or(false);
    if !authed {
        let payload = json!({ "error": "unauthorized" }).to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        return;
    }
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n: connected\n\n"
    );
    let _ = stream.flush();
    let mut last_id: i64 = 0;
    let mut ticks: u32 = 0;
    loop {
        match ctx.store.events_since(&session_id, last_id, 500) {
            Ok(events) => {
                for event in &events {
                    let line = format!("data: {}\n\n", serde_json::to_string(event).unwrap());
                    if stream.write_all(line.as_bytes()).is_err() {
                        return;
                    }
                    last_id = event.id;
                }
            }
            Err(_) => {
                let _ = stream.write_all(b": store error\n\n");
                return;
            }
        }
        let _ = stream.flush();
        ticks += 1;
        if ticks % 40 == 0 {
            if stream.write_all(b": heartbeat\n\n").is_err() {
                return;
            }
            let _ = stream.flush();
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

fn route(
    method: &str,
    raw_path: &str,
    query: &str,
    body: &str,
    headers: &HashMap<String, String>,
    ctx: &Arc<Ctx>,
) -> (u16, &'static str, String) {
    let path = normalize(raw_path);
    let json = |v: Value| (200u16, "application/json", v.to_string());

    if method == "GET" && path == "/" {
        return (200, "text/html; charset=utf-8", INDEX_HTML.to_string());
    }
    if method == "GET" && path == "/api/health" {
        return json(json!({
            "ok": true,
            "framework": photon_core::FRAMEWORK_NAME,
            "version": photon_core::FRAMEWORK_VERSION,
            "protocol_version": photon_core::PROTOCOL_VERSION
        }));
    }
    if method == "GET" && path.starts_with("/apps/") {
        return serve_app_static(&path, ctx);
    }
    if !path.starts_with("/api/") {
        return (404, "text/plain", "not found".to_string());
    }
    // Master token: full API. Scoped app tokens (injected into hosted
    // app HTML in place of the master token): only that app's own
    // run/attachment endpoints — never /api/eval or generic host APIs,
    // so third-party renderer JS never holds shell-equivalent power.
    let authorization = headers.get("authorization").map(|s| s.as_str());
    let master_ok = authorization == Some(format!("Bearer {}", ctx.token).as_str());
    let scoped_ok = !master_ok && scoped_app_allowed(authorization, method, &path, &ctx.token);
    if !master_ok && !scoped_ok {
        return (
            401,
            "application/json",
            json!({ "error": "unauthorized" }).to_string(),
        );
    }

    let seg: Vec<&str> = path.split('/').collect();
    // ["", "api", "sessions", ...]
    match (method, seg.get(2).copied()) {
        ("GET", Some("status")) => {
            let providers = photon_core::detect_all();
            let mut all: Vec<Value> = providers
                .iter()
                .map(|p| serde_json::to_value(p).unwrap())
                .collect();
            all.push(json!({
                "id": "fake",
                "display_name": "FakeAgent (fixture)",
                "command": "python3",
                "found": photon_core::find_on_path("python3").is_some(),
                "kind": "headless"
            }));
            for (id, display, cmd) in [
                ("fake-acp", "FakeACP (fixture)", "python3"),
                ("opencode-acp", "OpenCode (ACP)", "opencode"),
                ("copilot-acp", "Copilot (ACP)", "copilot"),
                ("claude-pty", "Claude Code (PTY)", "claude"),
                ("codex-pty", "Codex (PTY)", "codex"),
                ("opencode-pty", "OpenCode (PTY)", "opencode"),
            ] {
                all.push(json!({
                    "id": id,
                    "display_name": display,
                    "command": cmd,
                    "found": photon_core::find_on_path(cmd).is_some(),
                    "kind": "acp"
                }));
            }
            for spec in &ctx.custom_providers {
                all.push(json!({
                    "id": spec.provider_id,
                    "display_name": spec.display_name,
                    "command": spec.command,
                    "found": photon_core::find_on_path(&spec.command).is_some(),
                    "kind": spec.kind
                }));
            }
            let sessions = ctx.store.list_sessions().unwrap_or_default();
            json(json!({
                "framework": photon_core::FRAMEWORK_NAME,
                "version": photon_core::FRAMEWORK_VERSION,
                "providers": all,
                "session_count": sessions.len()
            }))
        }
        ("GET", Some("apps")) if seg.len() == 3 => list_apps(ctx),
        ("POST", Some("apps")) if seg.len() == 5 && seg[4] == "run" => {
            run_app(seg[3], body, headers, ctx)
        }
        ("GET", Some("sessions")) if seg.len() == 3 => {
            match ctx.store.list_sessions() {
                Ok(sessions) => json(serde_json::to_value(sessions).unwrap()),
                Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("POST", Some("sessions")) if seg.len() == 3 => create_session(body, ctx),
        ("POST", Some("sessions")) if seg.len() == 6 && seg[4] == "worktree" && seg[5] == "remove" => {
            remove_worktree(seg[3], body, ctx)
        }
        ("POST", Some("sessions")) if seg.len() == 5 && seg[4] == "input" => {
            send_input(seg[3], body, ctx)
        }
        ("POST", Some("sessions")) if seg.len() == 5 && seg[4] == "prompts" => {
            send_prompt(seg[3], body, ctx)
        }
        ("POST", Some("sessions")) if seg.len() == 5 && seg[4] == "stop" => stop_session(seg[3], ctx),
        ("GET", Some("sessions")) if seg.len() == 5 && seg[4] == "events" => {
            let after: i64 = query_param(query, "after")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            match ctx.store.events_since(seg[3], after, 500) {
                Ok(events) => json(serde_json::to_value(events).unwrap()),
                Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("GET", Some("export")) => match ctx.store.export_all() {
            Ok(bundle) => json(serde_json::to_value(bundle).unwrap()),
            Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
        },
        ("POST", Some("import")) => {
            match serde_json::from_str::<photon_store::Bundle>(body) {
                Ok(bundle) => match ctx.store.import_bundle(&bundle) {
                    Ok((sc, ec)) => json(json!({ "sessions": sc, "events": ec })),
                    Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
                },
                Err(e) => (
                    400,
                    "application/json",
                    json!({ "error": format!("invalid bundle: {}", e) }).to_string(),
                ),
            }
        }
        ("GET", Some("workflows")) if seg.len() == 3 => {
            match ctx.store.list_workflows() {
                Ok(w) => json(serde_json::to_value(w).unwrap()),
                Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("POST", Some("workflows")) if seg.len() == 3 => create_workflow_route(body, ctx),
        ("GET", Some("workflows")) if seg.len() == 4 => match ctx.store.get_workflow(seg[3]) {
            Ok(Some(w)) => (
                200,
                "application/json",
                serde_json::to_string(&w).unwrap(),
            ),
            Ok(None) => (
                404,
                "application/json",
                json!({ "error": "workflow not found" }).to_string(),
            ),
            Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
        },
        ("DELETE", Some("workflows")) if seg.len() == 4 => delete_workflow_route(seg[3], ctx),
        ("POST", Some("workflows")) if seg.len() == 5 && seg[4] == "run" => {
            run_workflow_route(seg[3], body, ctx)
        }
        ("GET", Some("workflows")) if seg.len() == 5 && seg[4] == "runs" => {
            let limit: usize = query_param(query, "limit")
                .and_then(|v| v.parse().ok())
                .unwrap_or(20);
            match ctx.store.list_runs(seg[3], limit) {
                Ok(runs) => json(serde_json::to_value(runs).unwrap()),
                Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("POST", Some("hooks")) if seg.len() == 4 => match ctx.store.get_workflow(seg[3]) {
            Ok(Some(wf)) => match run_workflow(ctx, &wf, body) {
                Ok(row) => (
                    200,
                    "application/json",
                    serde_json::to_string(&row).unwrap(),
                ),
                Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
            },
            Ok(None) => (
                404,
                "application/json",
                json!({ "error": "workflow not found" }).to_string(),
            ),
            Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
        },
        ("POST", Some("eval")) => {
            let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let source = value.get("source").and_then(|v| v.as_str()).unwrap_or("");
            match alloyscript::eval_source_with_host(
                source,
                make_host(Arc::clone(ctx), None, true, None),
            ) {
                Ok((result, output)) => {
                    json(json!({ "result": result.to_string(), "output": output }))
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }
        _ => (404, "application/json", json!({ "error": "not found" }).to_string()),
    }
}

/// Per-app scoped token: derived from the master token, accepted only
/// for that app's own run/attachment endpoints. Hosted (third-party)
/// app HTML gets this token injected instead of the master token, so
/// bundle JS can never reach /api/eval or generic host functions.
fn scoped_token(master: &str, app: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(master.as_bytes());
    hasher.update(b":photon-app:");
    hasher.update(app.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..24].iter().map(|b| format!("{:02x}", b)).collect();
    format!("app-{}", hex)
}

fn scoped_app_allowed(authorization: Option<&str>, method: &str, path: &str, master: &str) -> bool {
    let Some(token) = authorization.and_then(|a| a.strip_prefix("Bearer ")) else {
        return false;
    };
    let seg: Vec<&str> = path.split('/').collect();
    // ["", "api", "apps", name, "run"] (POST) or ["", "api", "apps", name, "attachment", ...] (GET)
    if seg.len() < 5 || seg[1] != "api" || seg[2] != "apps" {
        return false;
    }
    let app = seg[3];
    if app.is_empty() || token != scoped_token(master, app) {
        return false;
    }
    (method == "POST" && seg.len() == 5 && seg[4] == "run")
        || (method == "GET" && seg[4] == "attachment")
        || (method == "GET" && seg.len() == 6 && seg[4] == "events" && seg[5] == "stream")
}

const APP_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-src 'self' blob: data:";
/// First-party trusted apps may use inline scripts (their own code);
/// rehosted third-party bundles stay on the strict policy above.
const APP_CSP_TRUSTED: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-src 'self' blob: data:";

fn app_content_type(ext: Option<&str>) -> &'static str {
    match ext {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("wasm") => "application/wasm",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("txt") | Some("md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Byte-safe static serving for hosted apps, with CSP + cache headers.
/// Writes directly to the stream (route()'s String pipeline corrupts
/// binary assets).
fn valid_app_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn serve_app_static_bytes(stream: &mut TcpStream, path: &str, ctx: &Arc<Ctx>) {
    let seg: Vec<&str> = path.split('/').collect();
    let app_name = seg.get(2).copied().unwrap_or("");
    if !valid_app_name(app_name) {
        let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    // "/apps/<name>" without trailing slash: relative ./assets/ refs
    // would resolve against /apps/ — redirect to the canonical slash.
    if seg.len() == 3 || (seg.len() == 4 && seg[3].is_empty() && false) {
        let location = format!("{}/", path);
        let _ = write!(
            stream,
            "HTTP/1.1 301 Moved Permanently\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            location
        );
        return;
    }
    let rel = if seg.len() > 3 {
        seg[3..].join("/")
    } else {
        String::new()
    };
    let rel = if rel.is_empty() { "index.html".to_string() } else { rel };
    let root = ctx.apps_dir.join(app_name);
    let root_canon = match std::fs::canonicalize(&root) {
        Ok(p) => p,
        Err(_) => {
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
    };
    // Confinement: app root must be a direct child of the apps dir.
    match std::fs::canonicalize(&ctx.apps_dir) {
        Ok(apps_canon) => {
            if root_canon.parent() != Some(apps_canon.as_path()) {
                let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                return;
            }
        }
        Err(_) => {
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
    }
    let canon = match std::fs::canonicalize(root.join(&rel)) {
        Ok(p) => p,
        Err(_) => {
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
    };
    if !canon.starts_with(&root_canon) {
        let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    let mut bytes = match std::fs::read(&canon) {
        Ok(b) => b,
        Err(_) => {
            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
    };
    let ct = app_content_type(canon.extension().and_then(|e| e.to_str()));
    if ct.starts_with("text/html") || ct.starts_with("text/javascript") {
        // Inject the SCOPED token (never the master token) — unless
        // the app declares `trusted = true` in app.toml (first-party
        // Photon apps that legitimately drive the full daemon API).
        let injected = if app_is_trusted(&ctx.apps_dir.join(app_name)) {
            ctx.token.clone()
        } else {
            scoped_token(&ctx.token, app_name)
        };
        let text = String::from_utf8_lossy(&bytes).replace("__PHOTON_TOKEN__", &injected);
        bytes = text.into_bytes();
    }
    let cache = if rel.contains("/assets/") || rel.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
        ct,
        bytes.len(),
        cache,
        if app_is_trusted(&ctx.apps_dir.join(app_name)) {
            APP_CSP_TRUSTED
        } else {
            APP_CSP
        }
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&bytes);
}

/// First-party apps may declare `trusted = true` in app.toml to
/// receive the master token (full daemon API). Everything else —
/// notably rehosted third-party bundles — gets the scoped token.
fn app_is_trusted(app_dir: &std::path::Path) -> bool {
    match std::fs::read_to_string(app_dir.join("app.toml")) {
        Ok(text) => text.lines().any(|line| {
            let line = line.trim();
            line.replace(' ', "") == "trusted=true"
        }),
        Err(_) => false,
    }
}

fn serve_app_static(path: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let seg: Vec<&str> = path.split('/').collect();
    let app_name = seg.get(2).copied().unwrap_or("");
    if !valid_app_name(app_name) {
        return (404, "text/plain", "app not found".to_string());
    }
    let rel = if seg.len() > 3 {
        seg[3..].join("/")
    } else {
        String::new()
    };
    let rel = if rel.is_empty() { "index.html".to_string() } else { rel };
    let root = ctx.apps_dir.join(app_name);
    let root_canon = match std::fs::canonicalize(&root) {
        Ok(p) => p,
        Err(_) => return (404, "text/plain", "app not found".to_string()),
    };
    let candidate = root.join(&rel);
    let canon = match std::fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(_) => return (404, "text/plain", "not found".to_string()),
    };
    if !canon.starts_with(&root_canon) {
        return (404, "text/plain", "not found".to_string());
    }
    match std::fs::read(&canon) {
        Ok(bytes) => {
            let ct = match canon.extension().and_then(|e| e.to_str()) {
                Some("html") => "text/html; charset=utf-8",
                Some("css") => "text/css; charset=utf-8",
                Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
                Some("json") => "application/json",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                Some("jpg") | Some("jpeg") => "image/jpeg",
                Some("gif") => "image/gif",
                Some("webp") => "image/webp",
                Some("ico") => "image/x-icon",
                Some("woff2") => "font/woff2",
                Some("woff") => "font/woff",
                Some("ttf") => "font/ttf",
                Some("otf") => "font/otf",
                Some("wasm") => "application/wasm",
                Some("mp3") => "audio/mpeg",
                Some("mp4") => "video/mp4",
                Some("webm") => "video/webm",
                Some("txt") | Some("md") => "text/plain; charset=utf-8",
                _ => "application/octet-stream",
            };
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            if matches!(ct, "text/html; charset=utf-8") {
                // Hosted apps get the loopback token injected so their
                // API calls work without URL fragments (localhost dev
                // tradeoff, documented in the app-hosting notes).
                text = text.replace("__PHOTON_TOKEN__", &ctx.token);
            }
            (200, ct, text)
        }
        Err(_) => (404, "text/plain", "not found".to_string()),
    }
}

fn app_display_name(dir: &PathBuf, fallback: &str) -> String {
    if let Ok(text) = std::fs::read_to_string(dir.join("app.toml")) {
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("name") {
                if let Some((_, value)) = rest.trim().split_once('=') {
                    let value = value.trim().trim_matches('"').trim();
                    if !value.is_empty() {
                        return value.to_string();
                    }
                }
            }
        }
    }
    fallback.to_string()
}

fn list_apps(ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let mut apps: Vec<Value> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&ctx.apps_dir) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let folder = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            apps.push(json!({
                "name": app_display_name(&dir, &folder),
                "folder": folder,
                "path": format!("/apps/{}", folder)
            }));
        }
    }
    (200, "application/json", json!(apps).to_string())
}

fn run_app(
    name: &str,
    body: &str,
    headers: &HashMap<String, String>,
    ctx: &Arc<Ctx>,
) -> (u16, &'static str, String) {
    let entry = ctx.apps_dir.join(name).join("main.as");
    let source = match std::fs::read_to_string(&entry) {
        Ok(s) => s,
        Err(_) => {
            return (
                404,
                "application/json",
                json!({ "error": format!("app entrypoint not found: {}", entry.display()) }).to_string(),
            )
        }
    };
    // The request body (JSON) becomes the app's payload, readable in
    // AlloyScript via photon.neon.payload() — apps are interactive
    // programs, not just one-shot reports.
    let payload_opt = if body.trim().is_empty() {
        None
    } else {
        Some(body.to_string())
    };
    // Privilege: master-token callers and trusted first-party apps
    // run privileged; scoped-token app runs do not (sys.exec and
    // arbitrary fs are denied; see make_host gates).
    let privileged = headers.get("authorization").map(|s| s.as_str())
        == Some(format!("Bearer {}", ctx.token).as_str())
        || app_is_trusted(&ctx.apps_dir.join(name));
    match alloyscript::eval_source_with_host(
        &source,
        make_host(Arc::clone(ctx), payload_opt, privileged, Some(name.to_string())),
    ) {
        Ok((result, output)) => (
            200,
            "application/json",
            json!({ "result": result, "output": output }).to_string(),
        ),
        Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
    }
}

/// Execute one Neon workflow run and record it. Synchronous in the
/// caller (HTTP thread or scheduler thread); scripts are bounded by
/// AlloyScript fuel/timeout and the host concurrency cap.
fn run_workflow(
    ctx: &Arc<Ctx>,
    wf: &photon_store::Workflow,
    payload: &str,
) -> Result<photon_store::RunRow, String> {
    let run_id = ctx.store.insert_run(&wf.id)?;
    let payload_opt = if payload.is_empty() {
        None
    } else {
        Some(payload.to_string())
    };
    match alloyscript::eval_source_with_host(
        &wf.source,
        make_host(Arc::clone(ctx), payload_opt, true, None),
    ) {
        Ok((result, output)) => {
            let mut lines = output;
            if result != "null" {
                lines.push(format!("=> {}", result));
            }
            ctx.store.finish_run(run_id, "ok", &lines.join("\n"), "")?;
        }
        Err(e) => {
            ctx.store.finish_run(run_id, "error", "", &e)?;
        }
    }
    ctx.store
        .list_runs(&wf.id, 5)?
        .into_iter()
        .find(|r| r.id == run_id)
        .ok_or_else(|| "run vanished after finish".to_string())
}

fn parse_every_secs(schedule: &str) -> Option<u64> {
    let rest = schedule.strip_prefix("every ")?;
    let secs: u64 = rest.strip_suffix('s')?.parse().ok()?;
    if secs == 0 {
        None
    } else {
        Some(secs)
    }
}

fn spawn_scheduler(ctx: Arc<Ctx>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let workflows = ctx.store.list_workflows().unwrap_or_default();
        let now = std::time::Instant::now();
        for wf in workflows.iter().filter(|w| w.enabled) {
            let Some(secs) = parse_every_secs(&wf.schedule) else {
                continue;
            };
            let due = {
                let mut map = ctx.schedules.lock().unwrap();
                let next = map
                    .entry(wf.id.clone())
                    .or_insert(now + std::time::Duration::from_secs(secs));
                if now >= *next {
                    *next = now + std::time::Duration::from_secs(secs);
                    true
                } else {
                    false
                }
            };
            if due {
                let c = Arc::clone(&ctx);
                let w = wf.clone();
                std::thread::spawn(move || {
                    let _ = run_workflow(&c, &w, "");
                });
            }
        }
    });
}

fn create_workflow_route(body: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let name = value.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let source = value.get("source").and_then(|v| v.as_str()).unwrap_or("");
    let schedule = value
        .get("schedule")
        .and_then(|v| v.as_str())
        .unwrap_or("manual");
    if name.is_empty() || source.trim().is_empty() {
        return (
            400,
            "application/json",
            json!({ "error": "name and source are required" }).to_string(),
        );
    }
    match ctx
        .store
        .create_workflow(name, source, schedule, schedule != "manual")
    {
        Ok(wf) => (
            201,
            "application/json",
            serde_json::to_string(&wf).unwrap(),
        ),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

fn run_workflow_route(id: &str, body: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let wf = match ctx.store.get_workflow(id) {
        Ok(Some(w)) => w,
        Ok(None) => {
            return (
                404,
                "application/json",
                json!({ "error": "workflow not found" }).to_string(),
            )
        }
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let payload = value
        .get("payload")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    match run_workflow(ctx, &wf, payload) {
        Ok(row) => (
            200,
            "application/json",
            serde_json::to_string(&row).unwrap(),
        ),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

fn delete_workflow_route(id: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    match ctx.store.delete_workflow(id) {
        Ok(deleted) => (
            200,
            "application/json",
            json!({ "deleted": deleted }).to_string(),
        ),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

fn create_session(body: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let provider = value
        .get("provider")
        .and_then(|v| v.as_str())
        .unwrap_or("opencode")
        .to_string();
    let cwd = value
        .get("cwd")
        .and_then(|v| v.as_str())
        .unwrap_or("/")
        .to_string();
    let title = value.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let want_worktree = value
        .get("worktree")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut core = CoreSessionStore::new();
    let mut session = core.create(&provider, &cwd, title);
    if want_worktree {
        let repo = PathBuf::from(&cwd);
        let base = ctx.data_dir.join("worktrees");
        match photon_core::worktree::create(&repo, &base, &session.id) {
            Ok((path, branch)) => {
                session.worktree_path = Some(path.to_string_lossy().into_owned());
                session.branch = Some(branch);
            }
            Err(e) => return (400, "application/json", json!({ "error": e }).to_string()),
        }
    }
    match ctx.store.create_session(&session) {
        Ok(()) => (
            201,
            "application/json",
            serde_json::to_string(&session).unwrap(),
        ),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

/// Provider dispatch by id suffix: `<base>` headless, `<base>-acp` ACP,
/// `<base>-pty` interactive PTY, plus the fake fixtures.
fn start_provider(
    provider: &str,
    cwd: &str,
    prompt: &str,
    envs: &[(String, String)],
    custom: &[photon_agent::AgentSpec],
) -> Result<(u32, Receiver<AgentEvent>, Option<Sender<String>>), String> {
    let cwd_path = PathBuf::from(cwd);
    // User-defined providers (providers.toml) win by exact id.
    if let Some(spec) = custom.iter().find(|s| s.provider_id == provider) {
        return match spec.kind.as_str() {
            "acp" => {
                let (pid, rx) =
                    AcpDriver::new(&spec.command, spec.args.clone()).start(cwd_path.as_path(), prompt, envs)?;
                Ok((pid, rx, None))
            }
            "pty" => {
                let driver = PtyDriver::new(&spec.provider_id, &spec.command, spec.args.clone());
                let (pid, rx, tx) = driver.start_with_input(cwd_path.as_path(), envs)?;
                if !prompt.is_empty() {
                    let prompt_owned = prompt.to_string();
                    let tx2 = tx.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        let _ = tx2.send(prompt_owned);
                    });
                }
                Ok((pid, rx, Some(tx)))
            }
            _ => {
                let (pid, rx) = agent_start(spec, cwd_path.as_path(), prompt, envs)?;
                Ok((pid, rx, None))
            }
        };
    }
    if provider == "fake-acp" {
        let driver = AcpDriver::new("python3", vec![fake_acp_script()]);
        let (pid, rx) = driver.start(cwd_path.as_path(), prompt, envs)?;
        return Ok((pid, rx, None));
    }
    if let Some(base) = provider.strip_suffix("-acp") {
        let driver = match base {
            "opencode" => AcpDriver::new("opencode", vec!["acp".to_string()]),
            "copilot" => AcpDriver::new("copilot", vec!["--acp".to_string()]),
            _ => return Err(format!("unknown ACP provider: {}", provider)),
        };
        let (pid, rx) = driver.start(cwd_path.as_path(), prompt, envs)?;
        return Ok((pid, rx, None));
    }
    if let Some(base) = provider.strip_suffix("-pty") {
        return match base {
            "claude" | "codex" | "opencode" => {
                let driver = PtyDriver::new(provider, base, vec![]);
                let (pid, rx, tx) = driver.start_with_input(cwd_path.as_path(), envs)?;
                if !prompt.is_empty() {
                    let prompt_owned = prompt.to_string();
                    let tx2 = tx.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        let _ = tx2.send(prompt_owned);
                    });
                }
                Ok((pid, rx, Some(tx)))
            }
            _ => Err(format!("unknown PTY provider: {}", provider)),
        };
    }
    match spec_for(provider) {
        Some(spec) => {
            let (pid, rx) = agent_start(&spec, cwd_path.as_path(), prompt, envs)?;
            Ok((pid, rx, None))
        }
        None => Err(format!("unknown provider: {}", provider)),
    }
}

/// Spawn one prompt turn for a session: start the provider, record the
/// prompt, and supervise the event stream into the store (shared by the
/// HTTP prompt endpoint and the AlloyScript host API).
fn spawn_prompt(
    ctx: &Arc<Ctx>,
    session: &photon_core::Session,
    text: &str,
    envs: &[(String, String)],
) -> Result<u32, String> {
    let exec_cwd = session
        .worktree_path
        .clone()
        .unwrap_or_else(|| session.cwd.clone());
    let (pid, rx, input) = start_provider(&session.provider, &exec_cwd, text, envs, &ctx.custom_providers)?;
    let session_id = session.id.clone();
    ctx.handles.lock().unwrap().insert(
        session_id.clone(),
        SessionHandle { pid, input },
    );
    let _ = ctx.store.set_state(&session_id, SessionState::Running);
    let _ = ctx.store.set_pid(&session_id, pid as i64);
    let _ = ctx.store.append_event(&session_id, "prompt", text);

    let store2 = Arc::clone(&ctx.store);
    let handles2 = Arc::clone(&ctx.handles);
    let sid = session_id.clone();
    std::thread::spawn(move || {
        for event in rx {
            match event {
                AgentEvent::Output(line) => {
                    let _ = store2.append_event(&sid, "output", &line);
                }
                AgentEvent::ErrorLine(line) => {
                    let _ = store2.append_event(&sid, "error", &line);
                }
                AgentEvent::Exit(code) => {
                    let current_state = store2
                        .get_session(&sid)
                        .ok()
                        .flatten()
                        .map(|s| s.state)
                        .unwrap_or(SessionState::Running);
                    let event = if code == 0 {
                        photon_core::SessionEvent::ChildExitedOk
                    } else {
                        photon_core::SessionEvent::ChildExitedError
                    };
                    let next = photon_core::transition(current_state, event);
                    let _ = store2.set_state(&sid, next);
                    let _ = store2.append_event(&sid, "system", &format!("exit code {}", code));
                    handles2.lock().unwrap().remove(&sid);
                    break;
                }
            }
        }
    });
    Ok(pid)
}

/// The `photon.*` host surface exposed to AlloyScript programs.
/// Capability-scoped by construction: scripts can only reach what is
/// listed here, and only inside the workspace roots they are given.
fn sys_info() -> String {
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let uptime = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|v| v as u64)
        .unwrap_or(0);
    format!(
        "{} · {} · uptime {}s",
        hostname,
        std::env::consts::OS,
        uptime
    )
}

fn sys_exec(command: &str) -> String {
    // `timeout 30` bounds every script-driven shell command.
    let output = std::process::Command::new("timeout")
        .args(["30", "sh", "-c", command])
        .output()
        .or_else(|_| std::process::Command::new("sh").args(["-c", command]).output());
    match output {
        Ok(out) => {
            let mut text = String::new();
            text.push_str(&String::from_utf8_lossy(&out.stdout));
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            let trimmed = text.trim_end().to_string();
            match out.status.code() {
                Some(0) | None => trimmed,
                Some(code) => format!("{}\n[exit {}]", trimmed, code),
            }
        }
        Err(e) => format!("exec failed: {}", e),
    }
}

fn make_host(
    ctx: Arc<Ctx>,
    payload: Option<String>,
    privileged: bool,
    app_name: Option<String>,
) -> alloyscript::HostFn {
    Box::new(move |name: &str, args: Vec<alloyscript::Object>| -> Result<alloyscript::Object, String> {
        use alloyscript::Object as O;
        // Terminal shells are the one deliberately exposed capability
        // for the scoped OpenBot bridge (Electron parity: its renderer
        // had terminal IPC too, contained by CSP). Everything else
        // powerful stays privileged-only (see sys.exec/fs gates).
        if !privileged
            && app_name.as_deref() != Some("openbot")
            && (name.starts_with("photon.terminal.")
                || name == "photon.openbot.read_instructions"
                || name == "photon.openbot.write_instructions"
                || name == "photon.openbot.db_write")
        {
            return Err(
                "photon.terminal.* requires a privileged context or the openbot app bridge"
                    .to_string(),
            );
        }
        match name {
            "photon.providers" => Ok(O::Array(
                photon_agent::agent_specs()
                    .iter()
                    .map(|s| O::Str(s.provider_id.clone()))
                    .collect(),
            )),
            "photon.sessions.list" => {
                let sessions = ctx.store.list_sessions()?;
                Ok(O::Array(
                    sessions
                        .iter()
                        .map(|s| O::Str(format!("{}|{}|{}", s.id, s.provider, s.state.as_str())))
                        .collect(),
                ))
            }
            "photon.sessions.create" => match args.as_slice() {
                [O::Str(provider), O::Str(cwd)] => {
                    let mut core = CoreSessionStore::new();
                    let session = core.create(provider, cwd, "");
                    ctx.store.create_session(&session)?;
                    Ok(O::Str(session.id))
                }
                _ => Err("photon.sessions.create(provider, cwd)".to_string()),
            },
            "photon.sessions.prompt" => match args.as_slice() {
                [O::Str(id), O::Str(text)] => {
                    let running = ctx
                        .store
                        .list_sessions()?
                        .iter()
                        .filter(|s| s.state == SessionState::Running)
                        .count();
                    if running >= max_working() {
                        return Err(format!("too many working sessions (max {})", max_working()));
                    }
                    let session = ctx
                        .store
                        .get_session(id)?
                        .ok_or_else(|| format!("session not found: {}", id))?;
                    spawn_prompt(&ctx, &session, text, &[]).map(|_| O::Bool(true))
                }
                _ => Err("photon.sessions.prompt(id, text)".to_string()),
            },
            "photon.sessions.state" => match args.as_slice() {
                [O::Str(id)] => {
                    let session = ctx
                        .store
                        .get_session(id)?
                        .ok_or_else(|| format!("session not found: {}", id))?;
                    Ok(O::Str(session.state.as_str().to_string()))
                }
                _ => Err("photon.sessions.state(id)".to_string()),
            },
            "photon.sessions.events" => match args.as_slice() {
                [O::Str(id)] => {
                    let events = ctx.store.events_since(id, 0, 500)?;
                    Ok(O::Array(
                        events
                            .iter()
                            .map(|e| O::Str(format!("{}: {}", e.kind, e.content)))
                            .collect(),
                    ))
                }
                _ => Err("photon.sessions.events(id)".to_string()),
            },
            "photon.sleep" => match args.as_slice() {
                [O::Int(ms)] => {
                    let ms = (*ms).clamp(0, 5_000) as u64;
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    Ok(O::Null)
                }
                _ => Err("photon.sleep(ms)".to_string()),
            },
            "photon.sys.info" => Ok(O::Str(sys_info())),
            "photon.sys.exec" => {
                if !privileged {
                    return Err(
                        "photon.sys.exec requires a privileged (master/trusted) context".to_string(),
                    );
                }
                match args.as_slice() {
                    [O::Str(cmd)] => Ok(O::Str(sys_exec(cmd))),
                    _ => Err("photon.sys.exec(command)".to_string()),
                }
            }
            "photon.fs.read" => match args.as_slice() {
                [O::Str(path)] => {
                    // Read-only widening (Phase 1): workspace/shared
                    // previews live under the OpenBot home tree, same
                    // confinement fs.list already allows. Writes stay
                    // config-dir-only below.
                    if !privileged
                        && !canonical_path_under(path, &openbot_config_dir())
                        && !canonical_path_under(path, &openbot_home_dir())
                    {
                        return Err(format!(
                            "photon.fs.read denied outside OpenBot config/home dirs in unprivileged context: {}",
                            path
                        ));
                    }
                    std::fs::read_to_string(path)
                        .map(O::Str)
                        .map_err(|e| format!("read {}: {}", path, e))
                }
                _ => Err("photon.fs.read(path)".to_string()),
            },
            "photon.fs.write" => match args.as_slice() {
                [O::Str(path), O::Str(content)] => {
                    if !privileged
                        && !(path_under_openbot_config(path)
                            && canonical_path_under(path, &openbot_config_dir()))
                    {
                        return Err(format!(
                            "photon.fs.write denied outside OpenBot config dir in unprivileged context: {}",
                            path
                        ));
                    }
                    std::fs::write(path, content)
                        .map(|_| O::Bool(true))
                        .map_err(|e| format!("write {}: {}", path, e))
                }
                _ => Err("photon.fs.write(path, content)".to_string()),
            },
            "photon.opencode.catalog" => match args.as_slice() {
                [] => opencode_catalog(),
                _ => Err("photon.opencode.catalog() takes no arguments".to_string()),
            },
            "photon.notify" => match args.as_slice() {
                [O::Str(title), O::Str(msg)] => {
                    match std::process::Command::new("notify-send")
                        .args([title, msg])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(_) => Ok(O::Bool(true)),
                        Err(e) => Err(format!("notify-send: {}", e)),
                    }
                }
                _ => Err("photon.notify(title, message)".to_string()),
            },
            "photon.window.open_url" => match args.as_slice() {
                [O::Str(url)] => {
                    match std::process::Command::new("xdg-open")
                        .arg(url)
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(_) => Ok(O::Bool(true)),
                        Err(e) => Err(format!("xdg-open: {}", e)),
                    }
                }
                _ => Err("photon.window.open_url(url)".to_string()),
            },
            "photon.window.widget" => {
                let root = ctx
                    .data_dir
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."));
                let script = root.join("tools/widget_window.py");
                match std::process::Command::new("python3")
                    .args([script.as_os_str().to_owned(), "--root".into(), root.as_os_str().to_owned()])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                {
                    Ok(_) => Ok(O::Bool(true)),
                    Err(e) => Err(format!("spawn widget: {}", e)),
                }
            }
            "photon.sessions.stop" => match args.as_slice() {
                [O::Str(id)] => {
                    if ctx.store.get_session(id)?.is_none() {
                        return Err(format!("session not found: {}", id));
                    }
                    if let Some(handle) = ctx.handles.lock().unwrap().remove(id) {
                        kill_process_group(handle.pid);
                    }
                    let _ = ctx.store.set_state(id, SessionState::Stopped);
                    let _ = ctx.store.append_event(id, "system", "stopped by script");
                    Ok(O::Bool(true))
                }
                _ => Err("photon.sessions.stop(id)".to_string()),
            },
            "photon.sqlite.query" => match args.as_slice() {
                [O::Str(path), O::Str(sql)] => {
                    if !privileged && path != &openbot_db_path() {
                        return Err(
                            "photon.sqlite.query denied for arbitrary paths in unprivileged context (OpenBot DB only)"
                                .to_string(),
                        );
                    }
                    sqlite_query(path, sql)
                }
                _ => Err("photon.sqlite.query(path, sql)".to_string()),
            },
            "photon.sqlite.write" => match args.as_slice() {
                [O::Str(path), O::Str(sql), O::Array(params)] => {
                    if !privileged && app_name.as_deref() != Some("openbot") {
                        return Err(
                            "photon.sqlite.write requires a privileged context or the openbot app bridge"
                                .to_string(),
                        );
                    }
                    if !privileged && path != &openbot_db_path() {
                        return Err(
                            "photon.sqlite.write denied for arbitrary paths in unprivileged context (OpenBot DB only)"
                                .to_string(),
                        );
                    }
                    sqlite_write(path, sql, params)
                }
                _ => Err("photon.sqlite.write(path, sql, paramsArray)".to_string()),
            },
            "photon.openbot.db_write" => match args.as_slice() {
                [O::Str(sql), O::Array(params)] => openbot_db_write(sql, params),
                _ => Err("photon.openbot.db_write(sql, paramsArray)".to_string()),
            },
            "photon.browser.search" => match args.as_slice() {
                [O::Str(query)] => browser_search(query, &ctx),
                _ => Err("photon.browser.search(query)".to_string()),
            },
            "photon.browser.fetch" | "photon.browser.read" => match args.as_slice() {
                [O::Str(url)] => browser_fetch(url).map(O::Str),
                _ => Err("photon.browser.fetch(url)".to_string()),
            },
            "photon.browser.links" => match args.as_slice() {
                [O::Str(url)] => browser_links(url),
                _ => Err("photon.browser.links(url)".to_string()),
            },
            "photon.browser.render" => match args.as_slice() {
                [O::Str(url)] => browser_render(url, false),
                _ => Err("photon.browser.render(url)".to_string()),
            },
            "photon.browser.screenshot" => match args.as_slice() {
                [O::Str(url)] => browser_render(url, true).map(|rec| {
                    rec.into_records_get("screenshotB64")
                        .unwrap_or(alloyscript::Object::Null)
                }),
                _ => Err("photon.browser.screenshot(url)".to_string()),
            },
            "photon.openbot.mark_read" => match args.as_slice() {
                [O::Str(agent_id), O::Str(through_id)] => {
                    openbot_mark_read(agent_id, Some(through_id), false)
                }
                [O::Str(agent_id), O::Null] => openbot_mark_read(agent_id, None, false),
                _ => Err("photon.openbot.mark_read(agentId, throughMessageId|null)".to_string()),
            },
            "photon.openbot.mark_unread" => match args.as_slice() {
                [O::Str(agent_id), O::Str(from_id)] => {
                    openbot_mark_read(agent_id, Some(from_id), true)
                }
                _ => Err("photon.openbot.mark_unread(agentId, fromMessageId)".to_string()),
            },
            "photon.openbot.read_states" => match args.as_slice() {
                [] => openbot_read_states(),
                _ => Err("photon.openbot.read_states() takes no arguments".to_string()),
            },
            "photon.openbot.react" => match args.as_slice() {
                [O::Str(agent_id), O::Str(message_id), O::Str(emoji)] => {
                    openbot_react(agent_id, message_id, Some(emoji))
                }
                [O::Str(agent_id), O::Str(message_id), O::Null] => {
                    openbot_react(agent_id, message_id, None)
                }
                _ => Err("photon.openbot.react(agentId, messageId, emoji|null)".to_string()),
            },
            "photon.openbot.delete_message" => match args.as_slice() {
                [O::Str(agent_id), O::Str(message_id)] => {
                    openbot_delete_message(agent_id, message_id)
                }
                _ => Err("photon.openbot.delete_message(agentId, messageId)".to_string()),
            },
            "photon.openbot.set_pinned" => match args.as_slice() {
                [O::Str(agent_id), O::Str(message_id), O::Bool(pinned)] => {
                    openbot_set_pinned(agent_id, message_id, *pinned)
                }
                _ => Err("photon.openbot.set_pinned(agentId, messageId, pinned)".to_string()),
            },
            "photon.openbot.pinned" => match args.as_slice() {
                [O::Str(agent_id)] => openbot_pinned(agent_id),
                _ => Err("photon.openbot.pinned(agentId)".to_string()),
            },
            "photon.openbot.send" => match args.as_slice() {
                [O::Str(agent_id), O::Str(text)] => openbot_send(agent_id, text, None),
                [O::Str(agent_id), O::Str(text), O::Str(client_id)] => {
                    openbot_send(agent_id, text, Some(client_id))
                }
                [O::Str(agent_id), O::Str(text), O::Null] => openbot_send(agent_id, text, None),
                _ => Err("photon.openbot.send(agentId, text[, clientMessageId])".to_string()),
            },
            "photon.browser.tab_open" => match args.as_slice() {
                [O::Str(url)] => browser_tab_open(&ctx, url, None, None),
                [O::Str(url), O::Str(owner_thread), O::Str(owner_agent)] => {
                    browser_tab_open(&ctx, url, Some(owner_thread), Some(owner_agent))
                }
                [O::Str(url), O::Null, O::Null] => browser_tab_open(&ctx, url, None, None),
                [O::Str(url), O::Str(owner_thread), O::Null] => {
                    browser_tab_open(&ctx, url, Some(owner_thread), None)
                }
                [O::Str(url), O::Null, O::Str(owner_agent)] => {
                    browser_tab_open(&ctx, url, None, Some(owner_agent))
                }
                _ => Err("photon.browser.tab_open(url[, ownerThreadId, ownerAgentId])".to_string()),
            },
            "photon.browser.tab_list" => match args.as_slice() {
                [] => Ok(alloyscript::Object::Array(
                    ctx.browser_tabs
                        .lock()
                        .unwrap()
                        .iter()
                        .map(browser_tab_record)
                        .collect(),
                )),
                _ => Err("photon.browser.tab_list() takes no arguments".to_string()),
            },
            "photon.browser.tab_close" => match args.as_slice() {
                [O::Str(id)] => Ok(alloyscript::Object::Bool(browser_tab_close(&ctx, id))),
                _ => Err("photon.browser.tab_close(tabId)".to_string()),
            },
            "photon.browser.tab_activate" => match args.as_slice() {
                [O::Str(id)] => Ok(alloyscript::Object::Bool(browser_tab_activate(&ctx, id))),
                _ => Err("photon.browser.tab_activate(tabId)".to_string()),
            },
            "photon.browser.tab_navigate" => match args.as_slice() {
                [O::Str(id), O::Str(url)] => {
                    browser_tab_navigate(&ctx, id, url).map(alloyscript::Object::Bool)
                }
                _ => Err("photon.browser.tab_navigate(tabId, url)".to_string()),
            },
            "photon.browser.tab_active" => match args.as_slice() {
                [] => Ok(match &*ctx.browser_active.lock().unwrap() {
                    Some(id) => alloyscript::Object::Str(id.clone()),
                    None => alloyscript::Object::Null,
                }),
                _ => Err("photon.browser.tab_active() takes no arguments".to_string()),
            },
            "photon.browser.live_start" => match args.as_slice() {
                [O::Str(tab_id)] => {
                    *ctx.browser_live.lock().unwrap() = Some(tab_id.clone());
                    Ok(alloyscript::Object::Bool(true))
                }
                _ => Err("photon.browser.live_start(tabId)".to_string()),
            },
            "photon.browser.live_stop" => match args.as_slice() {
                [] => {
                    *ctx.browser_live.lock().unwrap() = None;
                    Ok(alloyscript::Object::Bool(true))
                }
                _ => Err("photon.browser.live_stop()".to_string()),
            },
            "photon.browser.live_input" => match args.as_slice() {
                [O::Str(input_json)] => browser_live_input(&ctx, input_json),
                _ => Err("photon.browser.live_input(inputJson)".to_string()),
            },
            "photon.browser.capture_preview" => match args.as_slice() {
                [O::Str(id)] => browser_capture_preview(&ctx, id),
                _ => Err("photon.browser.capture_preview(tabId)".to_string()),
            },
            "photon.terminal.open" => match args.as_slice() {
                [O::Str(agent_id), O::Str(cwd)] => terminal_open(&ctx, agent_id, cwd),
                [O::Str(agent_id)] => terminal_open(&ctx, agent_id, ""),
                _ => Err("photon.terminal.open(agentId[, cwd])".to_string()),
            },
            "photon.terminal.write" => match args.as_slice() {
                [O::Str(agent_id), O::Str(data)] => {
                    Ok(alloyscript::Object::Bool(terminal_write(&ctx, agent_id, data)))
                }
                _ => Err("photon.terminal.write(agentId, data)".to_string()),
            },
            "photon.terminal.resize" => match args.as_slice() {
                [O::Str(agent_id), _, _] => {
                    Ok(alloyscript::Object::Bool(terminal_exists(&ctx, agent_id)))
                }
                _ => Err("photon.terminal.resize(agentId, cols, rows)".to_string()),
            },
            "photon.terminal.close" => match args.as_slice() {
                [O::Str(agent_id)] => {
                    Ok(alloyscript::Object::Bool(terminal_close(&ctx, agent_id)))
                }
                _ => Err("photon.terminal.close(agentId)".to_string()),
            },
            "photon.terminal.snapshot" => match args.as_slice() {
                [O::Str(agent_id)] => Ok(terminal_snapshot(&ctx, agent_id)),
                _ => Err("photon.terminal.snapshot(agentId)".to_string()),
            },
            "photon.fs.list" => match args.as_slice() {
                [O::Str(path)] => {
                    if !privileged && !path_under_openbot_home(path) {
                        return Err(format!(
                            "photon.fs.list denied outside OpenBot home in unprivileged context: {}",
                            path
                        ));
                    }
                    fs_list(path, privileged)
                }
                _ => Err("photon.fs.list(path)".to_string()),
            },
            "photon.fs.read_bytes" => match args.as_slice() {
                [O::Str(path)] => fs_read_bytes(path, None, privileged),
                [O::Str(path), O::Int(max)] => {
                    fs_read_bytes(path, Some(*max), privileged)
                }
                _ => Err("photon.fs.read_bytes(path[, maxBytes])".to_string()),
            },
            "photon.openbot.read_instructions" => match args.as_slice() {
                [O::Str(agent_id)] => openbot_read_instructions(agent_id),
                _ => Err("photon.openbot.read_instructions(agentId)".to_string()),
            },
            "photon.openbot.write_instructions" => match args.as_slice() {
                [O::Str(agent_id), O::Str(text)] => {
                    openbot_write_instructions(agent_id, text)
                }
                _ => Err("photon.openbot.write_instructions(agentId, text)".to_string()),
            },
            "photon.openbot.paths" => match args.as_slice() {
                [] => Ok(openbot_paths_record()),
                _ => Err("photon.openbot.paths() takes no arguments".to_string()),
            },
            "photon.neon.payload" => Ok(match &payload {
                Some(text) => O::Str(text.clone()),
                None => O::Null,
            }),
            other => Err(format!("unknown host function: {}", other)),
        }
    })
}

/// Read-only SQLite query for app backends (e.g. an OpenBot port
/// reading its own DB without an Electron shell). Returns an array of
/// records; row-capped. The connection is opened read-only, so writes
/// are impossible at the SQLite level, not just by convention.
fn sqlite_query(path: &str, sql: &str) -> Result<alloyscript::Object, String> {
    use rusqlite::types::Value as SqlValue;
    use rusqlite::{Connection, OpenFlags};
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("sqlite open {}: {}", path, e))?;
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| format!("sqlite prepare: {}", e))?;
    if stmt.column_count() == 0 {
        return Err("sqlite query returned no columns (expected a SELECT)".to_string());
    }
    let cols: Vec<String> = stmt
        .column_names()
        .iter()
        .map(|name| name.to_string())
        .collect();
    let mut rows = stmt
        .query([])
        .map_err(|e| format!("sqlite query: {}", e))?;
    let mut out: Vec<alloyscript::Object> = Vec::new();
    while let Some(row) = rows.next().map_err(|e| format!("sqlite row: {}", e))? {
        if out.len() >= 2000 {
            break;
        }
        let mut record: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
        for (i, col) in cols.iter().enumerate() {
            let value: SqlValue = row
                .get(i)
                .map_err(|e| format!("sqlite value: {}", e))?;
            record.insert(
                col.clone(),
                match value {
                    SqlValue::Null => alloyscript::Object::Null,
                    SqlValue::Integer(n) => alloyscript::Object::Int(n),
                    SqlValue::Real(f) => alloyscript::Object::Float(f),
                    SqlValue::Text(s) => alloyscript::Object::Str(s),
                    SqlValue::Blob(b) => alloyscript::Object::Str(String::from_utf8_lossy(&b).into_owned()),
                },
            );
        }
        out.push(alloyscript::Object::Record(record));
    }
    Ok(alloyscript::Object::Array(out))
}

// ───────────────────────── Agent browser (WS-7) ─────────────────────────
// Lightweight, non-Chromium browsing for agents: search (Brave API
// when a key is configured, else Mojeek/Bing/DuckDuckGo scraping) +
// fetch/read with HTML stripping. Live JS rendering escalates to a
// WebKitGTK helper (separate spike). SSRF-guarded by default.

const BROWSER_UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36 PhotonBrowser/0.1";

fn url_query_escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", byte)),
        }
    }
    out
}

fn html_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut entity = String::new();
        let mut terminated = false;
        for next in chars.by_ref() {
            if next == ';' {
                terminated = true;
                break;
            }
            if next == '&' || next == '<' || next.is_whitespace() || entity.len() > 12 {
                entity.push(next);
                break;
            }
            entity.push(next);
        }
        if !terminated {
            out.push('&');
            out.push_str(&entity);
            continue;
        }
        let decoded = match entity.as_str() {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse::<u32>().ok().and_then(char::from_u32)
                } else {
                    None
                }
            }
        };
        match decoded {
            Some(ch) => out.push(ch),
            None => {
                out.push('&');
                out.push_str(&entity);
                out.push(';');
            }
        }
    }
    out
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut in_script = false;
    let mut in_style = false;
    let mut tag_buf = String::new();
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        if in_script || in_style {
            if c == '<' {
                in_tag = true;
                tag_buf.clear();
                tag_buf.push(c);
            } else if in_tag {
                tag_buf.push(c);
                if c == '>' {
                    // Reconstruct "</script" check on the buffered tag.
                    let lower = tag_buf.to_lowercase();
                    let closes = (in_script && lower.starts_with("</script"))
                        || (in_style && lower.starts_with("</style"));
                    in_tag = false;
                    if closes {
                        in_script = false;
                        in_style = false;
                    }
                }
            }
            continue;
        }
        if c == '<' {
            in_tag = true;
            tag_buf.clear();
            tag_buf.push(c);
        } else if in_tag {
            tag_buf.push(c);
            if c == '>' {
                let lower = tag_buf.to_lowercase();
                if lower.starts_with("<script") {
                    in_script = true;
                } else if lower.starts_with("<style") {
                    in_style = true;
                } else if lower.starts_with("<br") || lower.starts_with("</p")
                    || lower.starts_with("</div") || lower.starts_with("</li")
                    || lower.starts_with("</tr") || lower.starts_with("</h")
                {
                    out.push('\n');
                }
                in_tag = false;
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_ws = true;
    for c in text.chars() {
        if c.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            out.push(c);
            last_ws = false;
        }
    }
    out.trim().to_string()
}

/// Manual blocked-range predicate (std's is_private/is_global miss
/// CGNAT 100.64/10, documentation ranges, and v4-mapped IPv6).
/// Covers: loopback, private, link-local, CGNAT, doc/benchmark
/// ranges, multicast, unspecified, NAT64 well-known prefix, and
/// IPv4-mapped/6to4 IPv6 (unwrapped and rechecked).
fn ip_is_blocked(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 0 // 0.0.0.0/8
                || o[0] == 10
                || (o[0] == 100 && (o[1] & 0xc0) == 0x40) // 100.64.0.0/10 CGNAT
                || o[0] == 127
                || (o[0] == 169 && o[1] == 254)
                || (o[0] == 172 && (o[1] & 0xf0) == 16)
                || (o[0] == 192 && o[1] == 168)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // 192.0.0.0/24
                || (o[0] == 192 && o[1] == 0 && o[2] == 2) // TEST-NET-1
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // 198.18.0.0/15 benchmark
                || (o[0] == 198 && o[1] == 51 && o[2] == 100) // TEST-NET-2
                || (o[0] == 203 && o[1] == 0 && o[2] == 113) // TEST-NET-3
                || o[0] >= 240 // 240.0.0.0/4 incl. 255.255.255.255
                || o[0] == 224 // multicast (224/4 partly covered above)
        }
        std::net::IpAddr::V6(v6) => {
            let segs = v6.segments();
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return true;
            }
            // IPv4-mapped ::ffff:a.b.c.d — unwrap and recheck.
            if segs[..5] == [0, 0, 0, 0, 0] && segs[5] == 0xffff {
                let v4 = std::net::Ipv4Addr::new(
                    (segs[6] >> 8) as u8,
                    segs[6] as u8,
                    (segs[7] >> 8) as u8,
                    segs[7] as u8,
                );
                return ip_is_blocked(std::net::IpAddr::V4(v4));
            }
            (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 unique-local
                || (segs[0] == 0x2001 && segs[1] == 0x0db8) // documentation
                || (segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0) // NAT64 64:ff9b::/96
                || (segs[0] == 0x2002) // 6to4 embeds IPv4 — block wholesale
        }
    }
}

/// Resolve a URL's host and reject private/loopback targets (SSRF
/// guard) unless PHOTON_BROWSER_ALLOW_PRIVATE=1.
fn browser_guard_url(url: &str) -> Result<String, String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| format!("browser only supports http/https URLs: {}", url))?;
    let authority = rest.split('/').next().unwrap_or("");
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let host = hostport
        .strip_prefix('[')
        .map(|h| h.split(']').next().unwrap_or(h).to_string())
        .unwrap_or_else(|| hostport.split(':').next().unwrap_or(hostport).to_string());
    let allow_private = std::env::var("PHOTON_BROWSER_ALLOW_PRIVATE").as_deref() == Ok("1");
    if !allow_private {
        use std::net::ToSocketAddrs;
        let port = if url.starts_with("https://") { 443 } else { 80 };
        // Literal IPs fast-path; names resolve below.
        let addrs: Vec<std::net::SocketAddr> = if let Ok(ip) = host.parse::<std::net::IpAddr>() {
            vec![std::net::SocketAddr::new(ip, port)]
        } else {
            format!("{}:{}", host, port)
                .to_socket_addrs()
                .map(|it| it.collect())
                .unwrap_or_default()
        };
        for addr in addrs {
            let ip = addr.ip();
            if ip_is_blocked(ip) {
                return Err(format!(
                    "browser: blocked private/loopback address {} (set PHOTON_BROWSER_ALLOW_PRIVATE=1 to allow)",
                    ip
                ));
            }
        }
    }
    Ok(url.to_string())
}

fn http_get(url: &str, extra_headers: &[(&str, &str)], cap: usize) -> Result<String, String> {
    // Pinned-IP Python fetch is primary: it re-validates the resolved
    // IP on every redirect hop and connects to the validated address
    // (SNI/cert against the hostname), eliminating DNS-rebinding
    // TOCTOU. It also survives networks that tarpit rustls
    // fingerprints (observed locally). ureq is the fallback.
    match http_get_python(url, extra_headers, cap) {
        Ok(body) => Ok(body),
        Err(primary) => match http_get_ureq(url, extra_headers, cap) {
            Ok(body) => Ok(body),
            Err(fallback) => Err(format!(
                "GET {} failed (python-pinned: {}; ureq: {})",
                url, primary, fallback
            )),
        },
    }
}

fn http_get_ureq(url: &str, extra_headers: &[(&str, &str)], cap: usize) -> Result<String, String> {
    use std::io::Read;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(std::time::Duration::from_secs(25))
        .build();
    let mut current = browser_guard_url(url)?;
    for _hop in 0..6 {
        let mut req = agent
            .get(&current)
            .set("User-Agent", BROWSER_UA)
            .set("Accept", "text/html,application/xhtml+xml,*/*")
            .set("Accept-Language", "en-US,en;q=0.9");
        for (name, value) in extra_headers {
            req = req.set(name, value);
        }
        let resp = req.call().map_err(|e| format!("GET {}: {}", current, e))?;
        let status = resp.status();
        if [301u16, 302, 303, 307, 308].contains(&status) {
            let location = resp
                .header("Location")
                .map(|s| s.to_string())
                .ok_or_else(|| format!("GET {}: redirect without Location", current))?;
            // Resolve relative Location against current, re-guard.
            let next = if location.starts_with("http://") || location.starts_with("https://") {
                location
            } else if let Some(stripped) = location.strip_prefix('/') {
                let after = current.find("://").map(|i| i + 3).unwrap_or(0);
                let origin_end = current[after..]
                    .find('/')
                    .map(|i| after + i)
                    .unwrap_or(current.len());
                format!("{}/{}", &current[..origin_end], stripped)
            } else {
                let dir = current.rsplit_once('/').map(|(d, _)| d).unwrap_or(&current);
                format!("{}/{}", dir, location)
            };
            current = browser_guard_url(&next)?;
            continue;
        }
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(cap as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("read {}: {}", current, e))?;
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    Err(format!("GET {}: too many redirects", url))
}

/// Pinned-IP fetch via python3 stdlib (socket + ssl + http.client):
/// resolves, rejects blocked ranges (incl. v4-mapped/CGNAT/doc via
/// `is_global`), connects to the validated IP with SNI for the
/// hostname, re-pins on every redirect, streams with a hard cap.
/// Extra headers travel via environment — never argv (ps-visible).
fn http_get_python(url: &str, extra_headers: &[(&str, &str)], cap: usize) -> Result<String, String> {
    let script = r#"
import sys, os, socket, ssl, urllib.parse, ipaddress, http.client
url, ua, cap = sys.argv[1], sys.argv[2], int(sys.argv[3])
allow = os.environ.get("PHOTON_BROWSER_ALLOW_PRIVATE") == "1"
def blocked(ip):
    if allow: return False
    if isinstance(ip, ipaddress.IPv6Address):
        m = ip.ipv4_mapped
        if m is not None: return blocked(m)
        if ip.sixtofour is not None: return blocked(ip.sixtofour)
        return (not ip.is_global) or ip.is_multicast
    return (not ip.is_global) or ip.is_multicast
def fetch_once(u):
    p = urllib.parse.urlparse(u)
    if p.scheme not in ("http", "https") or not p.hostname:
        raise ValueError("unsupported URL: " + u)
    host = p.hostname
    port = p.port or (443 if p.scheme == "https" else 80)
    infos = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    chosen = None
    for fam, _t, _pr, _cn, sa in infos:
        ip = ipaddress.ip_address(sa[0])
        if not blocked(ip):
            chosen = sa[0]
            break
    if chosen is None:
        raise ValueError("blocked address for " + host)
    path = p.path or "/"
    if p.query: path += "?" + p.query
    headers = {"User-Agent": ua, "Accept": "text/html,*/*",
               "Accept-Language": "en-US,en;q=0.9", "Connection": "close"}
    hn = os.environ.get("PHOTON_BROWSER_HDR_NAME")
    hv = os.environ.get("PHOTON_BROWSER_HDR_VALUE")
    if hn and hv: headers[hn] = hv
    headers["Host"] = host if port in (80, 443) else "%s:%d" % (host, port)
    if p.scheme == "https":
        ctx = ssl.create_default_context()
        raw = socket.create_connection((chosen, port), timeout=20)
        conn = http.client.HTTPSConnection(chosen, port, context=ctx, timeout=20)
        conn.sock = ctx.wrap_socket(raw, server_hostname=host)
    else:
        conn = http.client.HTTPConnection(chosen, port, timeout=20)
    conn.putrequest("GET", path, skip_host=True, skip_accept_encoding=True)
    for k, v in headers.items(): conn.putheader(k, v)
    conn.endheaders()
    return conn.getresponse()
cur = url
body = b""
for hop in range(6):
    r = fetch_once(cur)
    if r.status in (301, 302, 303, 307, 308):
        loc = r.getheader("Location")
        r.read()
        if not loc: raise ValueError("redirect without Location")
        cur = urllib.parse.urljoin(cur, loc)
        continue
    chunks = []
    remaining = cap
    while remaining > 0:
        chunk = r.read(min(65536, remaining))
        if not chunk: break
        chunks.append(chunk)
        remaining -= len(chunk)
    body = b"".join(chunks)
    break
else:
    raise ValueError("too many redirects")
sys.stdout.buffer.write(body)
"#;
    let mut cmd = std::process::Command::new("python3");
    cmd.arg("-c").arg(script).arg(url).arg(BROWSER_UA).arg(cap.to_string());
    if let Some((name, value)) = extra_headers.first() {
        cmd.env("PHOTON_BROWSER_HDR_NAME", name);
        cmd.env("PHOTON_BROWSER_HDR_VALUE", value);
    }
    let output = cmd.output().map_err(|e| format!("spawn python3: {}", e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let last_line = err.lines().last().unwrap_or("").to_string();
        return Err(format!("python pinned fetch failed: {}", last_line));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn result_record(title: &str, url: &str, snippet: &str, source: &str) -> alloyscript::Object {
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert("title".into(), alloyscript::Object::Str(title.to_string()));
    rec.insert("url".into(), alloyscript::Object::Str(url.to_string()));
    rec.insert("snippet".into(), alloyscript::Object::Str(snippet.to_string()));
    rec.insert("source".into(), alloyscript::Object::Str(source.to_string()));
    alloyscript::Object::Record(rec)
}

fn brave_api_key(ctx: &Arc<Ctx>) -> Option<String> {
    if let Ok(key) = std::env::var("PHOTON_BRAVE_API_KEY") {
        if !key.trim().is_empty() {
            return Some(key.trim().to_string());
        }
    }
    let file = ctx.data_dir.join("brave.key");
    std::fs::read_to_string(file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn search_brave(query: &str, key: &str) -> Result<Vec<alloyscript::Object>, String> {
    let url = format!(
        "https://api.search.brave.com/res/v1/web/search?q={}&count=10",
        url_query_escape(query)
    );
    let raw = http_get(&url, &[("X-Subscription-Token", key)], 512 * 1024)?;
    let value: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("brave response not JSON: {}", e))?;
    let results = value
        .get("web")
        .and_then(|w| w.get("results"))
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(results
        .iter()
        .take(10)
        .map(|item| {
            result_record(
                item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                item.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                item.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                "brave",
            )
        })
        .collect())
}

/// Text content of the first anchor in a segment (tags stripped),
/// tolerant of `<strong>`-wrapped titles and mid-tag segment starts.
fn anchor_text(segment: &str) -> String {
    let from = segment.find("<a").unwrap_or(0);
    let Some(gt_rel) = segment[from..].find('>') else {
        return String::new();
    };
    let start = from + gt_rel + 1;
    let end = segment[start..]
        .find("</a>")
        .map(|i| start + i)
        .unwrap_or(segment.len());
    collapse_ws(&html_unescape(&strip_tags(&segment[start..end])))
}

fn extract_attr(segment: &str, attr: &str) -> Option<String> {
    let needle = format!("{}=\"", attr);
    let start = segment.find(&needle)? + needle.len();
    let end = segment[start..].find('"')? + start;
    Some(segment[start..end].to_string())
}

fn search_mojeek(query: &str) -> Result<Vec<alloyscript::Object>, String> {
    let url = format!("https://www.mojeek.com/search?q={}", url_query_escape(query));
    let html = http_get(&url, &[], 512 * 1024)?;
    let mut out = Vec::new();
    // Mojeek marks results with <a class="title" href="...">Title</a>
    // followed by <p class="s">snippet</p> (attribute order varies).
    let mut rest = html.as_str();
    while out.len() < 10 {
        let Some(tpos) = rest.find("class=\"title\"") else { break };
        let seg = &rest[tpos..];
        let Some(href) = extract_attr(seg, "href") else {
            rest = &rest[tpos + 10..];
            continue;
        };
        let title = anchor_text(seg);
        let snippet = seg
            .split("<p class=\"s\">")
            .nth(1)
            .and_then(|s| s.split('<').next())
            .unwrap_or("");
        out.push(result_record(
            &title,
            &html_unescape(&href),
            &collapse_ws(&html_unescape(snippet)),
            "mojeek",
        ));
        rest = &seg[href.len() + title.len() + 16..];
    }
    Ok(out)
}

fn search_bing(query: &str) -> Result<Vec<alloyscript::Object>, String> {
    let url = format!("https://www.bing.com/search?q={}", url_query_escape(query));
    let html = http_get(&url, &[], 1024 * 1024)?;
    let mut out = Vec::new();
    for chunk in html.split("b_algo").skip(1).take(10) {
        let Some(h2pos) = chunk.find("<h2") else { continue };
        let seg = &chunk[h2pos..];
        let Some(href) = extract_attr(seg, "href") else { continue };
        // Bing wraps results in /ck/a redirects; keep the redirect when
        // no direct wrapper param is trivially decodable (fetch layer
        // follows redirects once and reports the final URL).
        let title = anchor_text(seg);
        let snippet = seg
            .split("<p")
            .nth(1)
            .and_then(|s| s.split('>').nth(1))
            .and_then(|s| s.split('<').next())
            .unwrap_or("");
        let decoded_href = html_unescape(&href).replace("&amp;", "&");
        let target = bing_redirect_decode(&decoded_href).unwrap_or(decoded_href);
        out.push(result_record(
            &title,
            &target,
            &collapse_ws(&html_unescape(snippet)),
            "bing",
        ));
    }
    Ok(out)
}

/// Bing /ck/a redirects carry the real URL base64-encoded in the
/// `u` parameter behind a 2-char "a1" prefix. Decode when present.
fn bing_redirect_decode(url: &str) -> Option<String> {
    let marker = url.find("&u=")?;
    let value = &url[marker + 3..];
    let encoded = value.split('&').next()?;
    let encoded = encoded.strip_prefix("a1")?;
    let decoded = base64_decode_bytes(encoded)?;
    let text = String::from_utf8(decoded).ok()?;
    if text.starts_with("http://") || text.starts_with("https://") {
        Some(text)
    } else {
        None
    }
}

fn base64_decode_bytes(text: &str) -> Option<Vec<u8>> {
    let mut values: Vec<u32> = Vec::new();
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        values.push(v as u32);
    }
    let mut out = Vec::new();
    for chunk in values.chunks(4) {
        let mut n: u32 = 0;
        for (i, v) in chunk.iter().enumerate() {
            n |= v << (18 - 6 * i);
        }
        match chunk.len() {
            4 => {
                out.push((n >> 16) as u8);
                out.push((n >> 8) as u8);
                out.push(n as u8);
            }
            3 => {
                out.push((n >> 16) as u8);
                out.push((n >> 8) as u8);
            }
            2 => out.push((n >> 16) as u8),
            _ => return None,
        }
    }
    Some(out)
}

fn search_ddg(query: &str) -> Result<Vec<alloyscript::Object>, String> {
    let url = format!(
        "https://html.duckduckgo.com/html/?q={}",
        url_query_escape(query)
    );
    let html = http_get(&url, &[], 512 * 1024)?;
    let mut out = Vec::new();
    let mut rest = html.as_str();
    while out.len() < 10 {
        let Some(p) = rest.find("result__a") else { break };
        let seg = &rest[p..];
        let Some(href) = extract_attr(seg, "href") else {
            rest = &rest[p + 9..];
            continue;
        };
        let decoded = html_unescape(&href).replace("&amp;", "&");
        let target = decoded
            .split("uddg=")
            .nth(1)
            .map(|u| {
                let enc = u.split('&').next().unwrap_or(u);
                // Minimal percent-decode.
                let mut bytes: Vec<u8> = Vec::new();
                let b = enc.as_bytes();
                let mut i = 0;
                while i < b.len() {
                    if b[i] == b'%' && i + 2 < b.len() {
                        if let Ok(v) = u8::from_str_radix(&enc[i + 1..i + 3], 16) {
                            bytes.push(v);
                            i += 3;
                            continue;
                        }
                    }
                    bytes.push(b[i]);
                    i += 1;
                }
                String::from_utf8_lossy(&bytes).into_owned()
            })
            .unwrap_or(decoded);
        let title = anchor_text(seg);
        out.push(result_record(&title, &target, "", "duckduckgo"));
        rest = &seg[href.len() + 24..];
    }
    Ok(out)
}

fn browser_search(query: &str, ctx: &Arc<Ctx>) -> Result<alloyscript::Object, String> {
    let mut errors: Vec<String> = Vec::new();
    if let Some(key) = brave_api_key(ctx) {
        match search_brave(query, &key) {
            Ok(results) if !results.is_empty() => {
                return Ok(alloyscript::Object::Array(results));
            }
            Ok(_) => errors.push("brave: no results".to_string()),
            Err(e) => errors.push(format!("brave: {}", e)),
        }
    }
    for (name, attempt) in [
        ("mojeek", search_mojeek as fn(&str) -> Result<Vec<alloyscript::Object>, String>),
        ("bing", search_bing as fn(&str) -> Result<Vec<alloyscript::Object>, String>),
        ("duckduckgo", search_ddg as fn(&str) -> Result<Vec<alloyscript::Object>, String>),
    ] {
        match attempt(query) {
            Ok(results) if !results.is_empty() => {
                return Ok(alloyscript::Object::Array(results));
            }
            Ok(_) => errors.push(format!("{}: no results", name)),
            Err(e) => errors.push(format!("{}: {}", name, e)),
        }
    }
    Err(format!(
        "browser.search: all backends failed for {:?}: {}",
        query,
        errors.join("; ")
    ))
}

fn browser_fetch(url: &str) -> Result<String, String> {
    let url = browser_guard_url(url)?;
    let html = http_get(&url, &[], 512 * 1024)?;
    let text = collapse_ws(&html_unescape(&strip_tags(&html)));
    Ok(text.chars().take(20_000).collect())
}

fn browser_links(url: &str) -> Result<alloyscript::Object, String> {
    let url = browser_guard_url(url)?;
    let html = http_get(&url, &[], 512 * 1024)?;
    let mut out = Vec::new();
    let mut rest = html.as_str();
    while out.len() < 100 {
        let Some(p) = rest.find("<a ") else { break };
        let seg = &rest[p..];
        let Some(gt) = seg.find('>') else { break };
        let tag = &seg[..gt];
        let Some(href) = extract_attr(tag, "href") else {
            rest = &seg[gt..];
            continue;
        };
        let text_raw = seg[gt + 1..].split('<').next().unwrap_or("");
        let text = collapse_ws(&html_unescape(text_raw));
        let href = html_unescape(&href);
        let absolute = if href.starts_with("http://") || href.starts_with("https://") {
            href.clone()
        } else if let Some(stripped) = href.strip_prefix('/') {
            let after_scheme = url.find("://").map(|i| i + 3).unwrap_or(0);
            let origin_end = url[after_scheme..]
                .find('/')
                .map(|i| after_scheme + i)
                .unwrap_or(url.len());
            format!("{}/{}", &url[..origin_end], stripped)
        } else if !href.is_empty() && !href.starts_with('#') && !href.starts_with("javascript:") {
            let dir = url.rsplit_once('/').map(|(d, _)| d).unwrap_or(&url);
            format!("{}/{}", dir, href)
        } else {
            String::new()
        };
        if !absolute.is_empty() {
            out.push(result_record(&text, &absolute, "", "link"));
        }
        rest = &seg[gt + 1..];
    }
    Ok(alloyscript::Object::Array(out))
}

fn base64_encode_bytes(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Private 0700 temp dir for screenshot artifacts (never shared /tmp).
fn private_shot_dir() -> std::path::PathBuf {
    let dir = data_dir().join("tmp-shot");
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir);
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::create_dir_all(&dir);
    }
    dir
}

fn webkit_helper_path() -> Option<String> {
    if let Ok(p) = std::env::var("PHOTON_WEBKIT_HELPER") {
        if !p.is_empty() {
            return Some(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    for cand in [
        format!("{}/.local/share/photon/webkit-render.py", home),
        "scripts/webkit-render.py".to_string(),
        format!("{}/share/photon/webkit-render.py", home).replace("/share/photon/", "/.local/share/photon/"),
    ] {
        if std::path::Path::new(&cand).exists() {
            return Some(cand);
        }
    }
    None
}

/// Live-render escalation for the agent browser: runs the page in a
/// transient WebKitGTK webview (real JS, non-Chromium) via the
/// python helper, returning extracted text/links or a PNG screenshot
/// (base64). The helper process exits after the call — no standing
/// browser process. SSRF guard runs before spawn; the webview itself
/// follows redirects inside WebKit (residual risk noted: final-URL
/// is reported back in the result for auditing).
fn browser_render(url: &str, screenshot: bool) -> Result<alloyscript::Object, String> {
    let url = browser_guard_url(url)?;
    let helper = webkit_helper_path()
        .ok_or_else(|| "webkit-render.py not found (set PHOTON_WEBKIT_HELPER)".to_string())?;
    let tmp_png = private_shot_dir().join(format!(
        "photon-shot-{}-{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let mut cmd = std::process::Command::new("xvfb-run");
    cmd.arg("-a").arg("python3").arg(&helper).arg(&url);
    if screenshot {
        cmd.arg("screenshot").arg(tmp_png.to_string_lossy().to_string());
    } else {
        cmd.arg("text");
    }
    cmd.arg("30");
    let output = cmd.output().map_err(|e| format!("spawn webkit helper: {}", e))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let last_line = stdout
        .lines()
        .filter(|l| l.trim_start().starts_with('{'))
        .last()
        .ok_or_else(|| {
            format!(
                "webkit helper produced no JSON (stderr: {})",
                String::from_utf8_lossy(&output.stderr).trim().chars().take(300).collect::<String>()
            )
        })?
        .to_string();
    let value: Value =
        serde_json::from_str(&last_line).map_err(|e| format!("webkit helper JSON: {}", e))?;
    if value.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(format!(
            "webkit render failed: {}",
            value.get("error").and_then(|v| v.as_str()).unwrap_or("unknown")
        ));
    }
    let get_str = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert("title".into(), alloyscript::Object::Str(get_str("title")));
    rec.insert(
        "url".into(),
        alloyscript::Object::Str(value.get("url").and_then(|v| v.as_str()).unwrap_or(&url).to_string()),
    );
    rec.insert(
        "text".into(),
        alloyscript::Object::Str(get_str("text").chars().take(60_000).collect()),
    );
    let links: Vec<alloyscript::Object> = value
        .get("links")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|item| {
                    let mut lr: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
                    lr.insert(
                        "text".into(),
                        alloyscript::Object::Str(
                            item.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        ),
                    );
                    lr.insert(
                        "href".into(),
                        alloyscript::Object::Str(
                            item.get("href").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        ),
                    );
                    alloyscript::Object::Record(lr)
                })
                .collect()
        })
        .unwrap_or_default();
    rec.insert("links".into(), alloyscript::Object::Array(links));
    if screenshot {
        let bytes = std::fs::read(&tmp_png).map_err(|e| format!("read screenshot: {}", e))?;
        let _ = std::fs::remove_file(&tmp_png);
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("screenshot too large".to_string());
        }
        rec.insert(
            "screenshotB64".into(),
            alloyscript::Object::Str(base64_encode_bytes(&bytes)),
        );
    }
    Ok(alloyscript::Object::Record(rec))
}

// ─────────────────────── OpenBot write-back (stopped-app dispatch) ───────────────────────
// Replicates OpenBot 0.84.0 DatabaseCore.dispatch for a text-only user
// send (spec: /tmp/opencode/openbot-dispatch-spec.md, extracted from
// main-process code + live rows). Single-writer gate: refuses while
// the Electron app runs against the live DB. Lab copies via
// PHOTON_OPENBOT_DB are always allowed.

fn iso_format_ms(ms_since_epoch: i64) -> String {
    // Civil-from-days algorithm (Howard Hinnant), UTC.
    let secs = ms_since_epoch.div_euclid(1000);
    let millis = ms_since_epoch.rem_euclid(1000);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (hour, minute, second) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, month, day, hour, minute, second, millis
    )
}

fn now_iso_ms() -> (i64, String) {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    (ms, iso_format_ms(ms))
}

fn uuid4_string() -> Result<String, String> {
    use std::io::Read;
    let mut buf = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .map_err(|e| format!("uuid: {}", e))?;
    buf[6] = (buf[6] & 0x0f) | 0x40;
    buf[8] = (buf[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7], buf[8], buf[9], buf[10],
        buf[11], buf[12], buf[13], buf[14], buf[15]
    ))
}

fn openbot_process_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) {
            let text = String::from_utf8_lossy(&cmdline).to_lowercase();
            if text.contains(".mount_openbo") || text.contains("openbot-0.84.0") {
                return true;
            }
        }
    }
    false
}

const GROUP_REFRESH_SQL: &str = "
WITH ranked AS (
  SELECT message_id, created_at, ordinal, NULLIF(turn_id,'') AS turn,
    CASE WHEN author='user' THEN 0
         WHEN author='assistant' THEN CASE WHEN item_type IN ('commentary','plan') THEN 1 ELSE 3 END
         WHEN json_extract(message_json,'$.exchange.direction')='incoming' THEN 0
         ELSE 2 END AS role_rank,
    json_extract(message_json,'$.steered') IS 1 AS steered,
    item_type='question_prompt' AS question
  FROM projection_thread_messages WHERE thread_id=?1 AND message_id=?2
), steers AS (
  SELECT *, role_rank=0 AND created_at > CASE WHEN steered
      THEN MIN(created_at) OVER (PARTITION BY turn)
      ELSE MIN(CASE WHEN question THEN created_at END) OVER (PARTITION BY turn) END AS late_steer
  FROM ranked
), keyed AS (
  SELECT message_id,
    CASE WHEN turn IS NULL THEN created_at ELSE MIN(created_at) OVER turn_by_time END AS group_start,
    CASE WHEN turn IS NULL THEN ordinal ELSE FIRST_VALUE(ordinal) OVER turn_by_time END AS group_first,
    CASE WHEN turn IS NULL THEN 'message:'||message_id ELSE 'turn:'||turn END AS group_id,
    CASE WHEN turn IS NULL THEN 0
         WHEN SUM(role_rank=0) OVER turn_by_time >= 2 OR SUM(late_steer) OVER turn_by_time >= 1 THEN 4
         ELSE role_rank END AS turn_rank
  FROM steers WINDOW turn_by_time AS (PARTITION BY turn ORDER BY created_at, ordinal)
)
UPDATE projection_thread_messages AS message
SET group_start=keyed.group_start, group_first=keyed.group_first,
    group_id=keyed.group_id, turn_rank=keyed.turn_rank
FROM keyed
WHERE message.thread_id=?3 AND message.message_id=keyed.message_id
  AND (message.group_start,message.group_first,message.group_id,message.turn_rank)
      IS NOT (keyed.group_start,keyed.group_first,keyed.group_id,keyed.turn_rank)";

fn openbot_send(
    agent_id_in: &str,
    text_in: &str,
    client_message_id: Option<&str>,
) -> Result<alloyscript::Object, String> {
    let db_path = openbot_db_path();
    openbot_write_gate()?;
    let agent_id = agent_id_in.trim().to_string();
    let text = text_in.trim().to_string();
    if agent_id.is_empty() || agent_id.len() > 128 {
        return Err("openbot.send: invalid agentId".to_string());
    }
    if text.is_empty() {
        return Err("openbot.send: text is required (empty after trim)".to_string());
    }
    if text.chars().count() > 100_000 {
        return Err("openbot.send: text too long (>100000)".to_string());
    }
    if let Some(cid) = client_message_id {
        if cid.is_empty() || cid.len() > 128 {
            return Err("openbot.send: invalid clientMessageId".to_string());
        }
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let created_at = iso_format_ms(now_ms);
    let cutoff = iso_format_ms(now_ms - 86_400_000);

    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| e.to_string())?;

    let result = (|| -> Result<alloyscript::Object, String> {
        conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
        match openbot_send_inner(
            &conn,
            &agent_id,
            &text,
            client_message_id,
            &created_at,
            &cutoff,
            now_ms,
        ) {
            Ok(v) => {
                conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
                Ok(v)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    })();
    result
}

fn openbot_send_inner(
    conn: &rusqlite::Connection,
    agent_id: &str,
    text: &str,
    client_message_id: Option<&str>,
    created_at: &str,
    cutoff: &str,
    now_ms: i64,
) -> Result<alloyscript::Object, String> {
    use rusqlite::params;
    #[allow(unused_imports)]
    use rusqlite::Error as _;
    // 1. Schema pin.
    let schema_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), -1) FROM schema_migrations",
        [],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    if schema_version != 73 {
        return Err(format!(
            "unsupported OpenBot schema version {} (port pinned to 73)",
            schema_version
        ));
    }
    // 2. Agent + thread precondition.
    let (agent_json, provider, model): (String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT agent_json, json_extract(agent_json,'$.provider'), json_extract(agent_json,'$.model') FROM projection_agents WHERE agent_id = ?1",
            params![agent_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| format!("agent not found: {}", agent_id)).map_err(|e| e.to_string())?;
    let agent_obj: Value = serde_json::from_str(&agent_json).unwrap_or(Value::Null);
    let thread_id = agent_obj
        .get("threadId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("openbot-thread-{}", agent_id));
    let (active_turn, thread_les): (Option<String>, i64) = conn.query_row(
        "SELECT active_turn_id, last_event_sequence FROM projection_threads WHERE thread_id = ?1",
        params![thread_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).map_err(|e| e.to_string())?;
    let _ = thread_les;
    if active_turn.is_some() {
        return Err(
            "agent has an active turn — steering sends are not supported by photon.openbot.send"
                .to_string(),
        );
    }
    let max_created: Option<String> = conn.query_row(
        "SELECT MAX(created_at) FROM projection_thread_messages WHERE thread_id = ?1",
        params![thread_id],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    if let Some(maxc) = &max_created {
        if created_at <= maxc.as_str() {
            return Err("clock is behind newest stored message; refusing send".to_string());
        }
    }
    // Sender derivation (spec §7.3 option b): latest user message's
    // senderMember in this thread; stable across retries. Fallback:
    // omit senderMember (Automation-Server style, sender id null).
    let (sender_id, sender_member): (Option<String>, Option<Value>) = {
        let mut found = (None, None);
        if let Ok(mut stmt) = conn.prepare(
            "SELECT message_json FROM projection_thread_messages WHERE thread_id = ?1 AND author = 'user' ORDER BY ordinal DESC LIMIT 20",
        ) {
            let rows = stmt.query_map(params![thread_id], |r| r.get::<_, String>(0));
            if let Ok(rows) = rows {
                for row in rows.flatten() {
                    if let Ok(v) = serde_json::from_str::<Value>(&row) {
                        if let Some(sm) = v.get("senderMember").filter(|s| s.is_object()) {
                            let id = sm.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            let name = sm
                                .get("name")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            if !id.is_empty() && !name.is_empty() && id.len() <= 128 && name.len() <= 120 {
                                let mut m = serde_json::Map::new();
                                m.insert("id".into(), Value::String(id.clone()));
                                m.insert("name".into(), Value::String(name));
                                found = (Some(id), Some(Value::Object(m)));
                            }
                            break;
                        }
                    }
                }
            }
        }
        found
    };
    // 3. Idempotency expiry + replay.
    let idem_key: Option<String> = client_message_id.map(|cid| {
        let preimage = serde_json::json!([sender_id.clone(), agent_id, cid]).to_string();
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(preimage.as_bytes());
        format!(
            "user-send:{}",
            digest.iter().map(|b| format!("{:02x}", b)).collect::<String>()
        )
    });
    if let Some(key) = &idem_key {
        conn.execute(
            "DELETE FROM projection_mailbox_idempotency WHERE idempotency_key LIKE 'user-send:%' AND message_id IN (SELECT message_id FROM projection_mailbox_messages WHERE created_at < ?1)",
            params![cutoff],
        ).map_err(|e| e.to_string())?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT message_id FROM projection_mailbox_idempotency WHERE idempotency_key = ?1",
                params![key],
                |r| r.get(0),
            )
            .ok();
        if let Some(existing_a) = existing {
            // Reconstruct receipt from current delivery rows.
            let mut deliveries: Vec<alloyscript::Object> = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT delivery_id, recipient_agent_id, status, delivery_json FROM projection_deliveries WHERE message_id = ?1 ORDER BY CAST(json_extract(delivery_json,'$.queueOrder') AS INTEGER)",
            ).map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![existing_a], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }).map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                let (did, recip, status, djson) = row;
                let queue_order: i64 = serde_json::from_str::<Value>(&djson)
                    .ok()
                    .and_then(|v| v.get("queueOrder").and_then(|q| q.as_i64()))
                    .unwrap_or(0);
                let position: Option<i64> = if status == "queued" {
                    let ahead: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM projection_deliveries WHERE recipient_agent_id = ?1 AND status = 'queued' AND CAST(json_extract(delivery_json,'$.queueOrder') AS INTEGER) < ?2",
                        params![recip, queue_order],
                        |r| r.get(0),
                    ).map_err(|e| e.to_string())?;
                    Some(ahead + 1)
                } else {
                    None
                };
                let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
                rec.insert("id".into(), alloyscript::Object::Str(did));
                rec.insert("recipientAgentId".into(), alloyscript::Object::Str(recip));
                rec.insert("status".into(), alloyscript::Object::Str(status));
                rec.insert(
                    "position".into(),
                    position.map(alloyscript::Object::Int).unwrap_or(alloyscript::Object::Null),
                );
                deliveries.push(alloyscript::Object::Record(rec));
            }
            let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
            rec.insert("messageId".into(), alloyscript::Object::Str(existing_a));
            rec.insert("deliveries".into(), alloyscript::Object::Array(deliveries));
            rec.insert("replayed".into(), alloyscript::Object::Bool(true));
            return Ok(alloyscript::Object::Record(rec));
        }
    }
    // 4. Pre-insert derivations.
    let msg_count_before: i64 = conn.query_row(
        "SELECT COUNT(*) FROM projection_mailbox_messages",
        [],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    let del_count_before: i64 =
        conn.query_row("SELECT COUNT(*) FROM projection_deliveries", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let queue_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(CAST(json_extract(delivery_json,'$.queueOrder') AS INTEGER)),-1)+1 FROM projection_deliveries WHERE recipient_agent_id = ?1",
        params![agent_id],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    let queued_before: i64 = conn.query_row(
        "SELECT COUNT(*) FROM projection_deliveries WHERE recipient_agent_id = ?1 AND status = 'queued' AND json_extract(delivery_json,'$.planContinuation.queued') IS NOT 1",
        params![agent_id],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    let position = queued_before + 1;
    let ordinal: i64 = conn.query_row(
        "SELECT COALESCE(MAX(ordinal),-1)+1 FROM projection_thread_messages WHERE thread_id = ?1",
        params![thread_id],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    let thread_count_before: i64 = conn.query_row(
        "SELECT COUNT(*) FROM projection_thread_messages WHERE thread_id = ?1",
        params![thread_id],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    let message_count_c = std::cmp::min(100, thread_count_before + 1);
    let paused_agents: Vec<String> = {
        let mut stmt = conn.prepare("SELECT agent_id FROM projection_queue_state WHERE paused = 1").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        rows.flatten().collect()
    };
    // 5. Identities + JSON payloads (key orders per spec §3).
    let a_id = uuid4_string().map_err(|e| e.to_string())?;
    let b_id = uuid4_string().map_err(|e| e.to_string())?;
    let mailbox_cmd = format!("mailbox:mailbox.updated:{}", uuid4_string()?);
    let mailbox_event_id = uuid4_string().map_err(|e| e.to_string())?;
    let conv_cmd = format!(
        "conversation:conversation.snapshot-updated:{}",
        uuid4_string()?
    );
    let conv_event_id = uuid4_string().map_err(|e| e.to_string())?;
    let (_, now_m) = now_iso_ms();
    let (_, now_t) = now_iso_ms();
    let mut mailbox_map = serde_json::Map::new();
    mailbox_map.insert("id".into(), Value::String(a_id.clone()));
    mailbox_map.insert(
        "sender".into(),
        serde_json::json!({"kind": "user"}),
    );
    mailbox_map.insert("text".into(), Value::String(text.to_string()));
    mailbox_map.insert("attachments".into(), Value::Array(vec![]));
    mailbox_map.insert("replyToMessageId".into(), Value::Null);
    mailbox_map.insert("createdAt".into(), Value::String(created_at.to_string()));
    if let Some(sm) = &sender_member {
        mailbox_map.insert("senderMember".into(), sm.clone());
    }
    let mailbox_json = Value::Object(mailbox_map).to_string();
    let delivery_json = serde_json::json!({
        "id": b_id,
        "messageId": a_id,
        "recipientAgentId": agent_id,
        "queueOrder": queue_order,
        "status": "queued",
        "turnId": null,
        "error": null,
        "createdAt": created_at
    })
    .to_string();
    let mut thread_map = serde_json::Map::new();
    thread_map.insert("id".into(), Value::String(b_id.clone()));
    thread_map.insert("author".into(), Value::String("user".into()));
    thread_map.insert("source".into(), Value::String("user".into()));
    thread_map.insert("text".into(), Value::String(text.to_string()));
    if let Some(sm) = &sender_member {
        thread_map.insert("senderMember".into(), sm.clone());
    }
    thread_map.insert("attachments".into(), Value::Array(vec![]));
    thread_map.insert("replyToMessageId".into(), Value::Null);
    thread_map.insert(
        "delivery".into(),
        serde_json::json!({"id": b_id, "status": "queued", "position": position}),
    );
    thread_map.insert("createdAt".into(), Value::String(created_at.to_string()));
    thread_map.insert("status".into(), Value::String("completed".into()));
    thread_map.insert("reactions".into(), Value::Array(vec![]));
    thread_map.insert("reaction".into(), Value::Null);
    let thread_value = Value::Object(thread_map);
    let thread_json = thread_value.to_string();
    let mailbox_payload = serde_json::json!({
        "messages": msg_count_before + 1,
        "deliveries": del_count_before + 1
    })
    .to_string();
    let detail_json = serde_json::json!({
        "activeTurnId": null,
        "messageCount": message_count_c
    })
    .to_string();
    let conv_payload = serde_json::json!({
        "detail": {"activeTurnId": null, "messageCount": message_count_c},
        "changedMessages": [thread_value.clone()],
        "removedMessageIds": [],
        "activeTurnId": null
    })
    .to_string();
    // Dispatch 1: mailbox event + prune + projections + receipt.
    conn.execute(
        "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES (?1, ?2, 'mailbox', 'mailbox', 'mailbox.updated', ?3, ?4)",
        params![mailbox_event_id, mailbox_cmd, now_m, mailbox_payload],
    ).map_err(|e| e.to_string())?;
    let m_seq = conn.last_insert_rowid();
    {
        let mut stmt = conn.prepare(
            "DELETE FROM orchestration_events WHERE aggregate_type = 'mailbox' AND aggregate_id = 'mailbox' AND sequence < ?1 RETURNING command_id",
        ).map_err(|e| e.to_string())?;
        let old_cmds: Vec<String> = stmt
            .query_map(params![m_seq], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?
            .flatten()
            .collect();
        drop(stmt);
        for old in old_cmds {
            conn.execute(
                "DELETE FROM orchestration_command_receipts WHERE command_id = ?1 AND NOT EXISTS (SELECT 1 FROM orchestration_events WHERE command_id = ?1)",
                params![old],
            ).map_err(|e| e.to_string())?;
        }
    }
    conn.execute(
        "INSERT INTO projection_mailbox_messages (message_id, sender_kind, sender_agent_id, text, reply_to_message_id, created_at, message_json, last_event_sequence) VALUES (?1,'user',NULL,?2,NULL,?3,?4,?5) ON CONFLICT(message_id) DO UPDATE SET sender_kind=excluded.sender_kind, sender_agent_id=excluded.sender_agent_id, text=excluded.text, reply_to_message_id=excluded.reply_to_message_id, created_at=excluded.created_at, message_json=excluded.message_json, last_event_sequence=excluded.last_event_sequence WHERE projection_mailbox_messages.message_json IS NOT excluded.message_json",
        params![a_id, text, created_at, mailbox_json, m_seq],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO projection_deliveries (delivery_id, message_id, recipient_agent_id, status, turn_id, error, created_at, delivery_json, last_event_sequence) VALUES (?1,?2,?3,'queued',NULL,NULL,?4,?5,?6) ON CONFLICT(delivery_id) DO UPDATE SET message_id=excluded.message_id, recipient_agent_id=excluded.recipient_agent_id, status=excluded.status, turn_id=excluded.turn_id, error=excluded.error, created_at=excluded.created_at, delivery_json=excluded.delivery_json, last_event_sequence=excluded.last_event_sequence WHERE projection_deliveries.delivery_json IS NOT excluded.delivery_json",
        params![b_id, a_id, agent_id, created_at, delivery_json, m_seq],
    ).map_err(|e| e.to_string())?;
    {
        let mut paused_list = vec![Value::String("__mailbox__".to_string())];
        for p in &paused_agents {
            paused_list.push(Value::String(p.clone()));
        }
        let paused_json = Value::Array(paused_list).to_string();
        conn.execute(
            "DELETE FROM projection_queue_state WHERE agent_id NOT IN (SELECT value FROM json_each(?1))",
            params![paused_json],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO projection_queue_state (agent_id, paused, metadata_json, last_event_sequence) VALUES ('__mailbox__',0,'{}',?1) ON CONFLICT(agent_id) DO UPDATE SET paused=excluded.paused, metadata_json=excluded.metadata_json, last_event_sequence=excluded.last_event_sequence WHERE projection_queue_state.paused IS NOT excluded.paused OR projection_queue_state.metadata_json IS NOT excluded.metadata_json",
            params![m_seq],
        ).map_err(|e| e.to_string())?;
        for p in &paused_agents {
            conn.execute(
                "INSERT INTO projection_queue_state (agent_id, paused, metadata_json, last_event_sequence) VALUES (?1,1,'{}',?2) ON CONFLICT(agent_id) DO UPDATE SET paused=excluded.paused, metadata_json=excluded.metadata_json, last_event_sequence=excluded.last_event_sequence WHERE projection_queue_state.paused IS NOT excluded.paused OR projection_queue_state.metadata_json IS NOT excluded.metadata_json",
                params![p, m_seq],
            ).map_err(|e| e.to_string())?;
        }
    }
    if let Some(key) = &idem_key {
        conn.execute(
            "INSERT INTO projection_mailbox_idempotency (idempotency_key, message_id) VALUES (?1, ?2) ON CONFLICT(idempotency_key) DO UPDATE SET message_id=excluded.message_id WHERE projection_mailbox_idempotency.message_id IS NOT excluded.message_id",
            params![key, a_id],
        ).map_err(|e| e.to_string())?;
    }
    conn.execute(
        "INSERT INTO orchestration_command_receipts (command_id, accepted_at, first_sequence, last_sequence, result_json) VALUES (?1, ?2, ?3, ?3, 'null')",
        params![mailbox_cmd, now_m, m_seq],
    ).map_err(|e| e.to_string())?;
    // Dispatch 2: conversation snapshot-updated.
    conn.execute(
        "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES (?1, ?2, 'thread', ?3, 'conversation.snapshot-updated', ?4, ?5)",
        params![conv_event_id, conv_cmd, thread_id, now_t, conv_payload],
    ).map_err(|e| e.to_string())?;
    let t_seq = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence) VALUES (?1, ?2, NULL, 'user', 'completed', NULL, ?3, ?4, ?5, ?6) ON CONFLICT(thread_id, message_id) DO UPDATE SET turn_id=excluded.turn_id, author=excluded.author, status=excluded.status, item_type=excluded.item_type, created_at=excluded.created_at, ordinal=excluded.ordinal, message_json=excluded.message_json, last_event_sequence=excluded.last_event_sequence",
        params![thread_id, b_id, created_at, ordinal, thread_json, t_seq],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT OR IGNORE INTO agent_usage_activity SELECT ?1, 'message:' || ?2, '', '', ?3, ?4, 'user', ?5 WHERE ?5 >= (SELECT applied_at FROM schema_migrations WHERE version = 15)",
        params![agent_id, b_id, provider, model, created_at],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM projection_attachments WHERE owner_kind = 'thread-message' AND owner_id = ?1 || ':' || ?2",
        params![thread_id, b_id],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        GROUP_REFRESH_SQL,
        params![thread_id, b_id, thread_id],
    ).map_err(|e| e.to_string())?;
    let (_, now_thread) = now_iso_ms();
    conn.execute(
        "UPDATE projection_threads SET active_turn_id = NULL, updated_at = ?1, last_event_sequence = ?2 WHERE thread_id = ?3",
        params![now_thread, t_seq, thread_id],
    ).map_err(|e| e.to_string())?;
    let (_, now_activity) = now_iso_ms();
    conn.execute(
        "INSERT INTO projection_thread_activities (activity_id, thread_id, turn_id, activity_type, payload_json, created_at, last_event_sequence) VALUES ('conversation.snapshot-updated:' || ?1, ?2, NULL, 'conversation.snapshot-updated', ?3, ?4, ?1)",
        params![t_seq, thread_id, detail_json, now_activity],
    ).map_err(|e| e.to_string())?;
    // Supersede-previous check (provably no-op for fresh B; evaluated
    // anyway per spec step 19).
    {
        let prev: Option<(i64, String, String, String)> = conn
            .query_row(
                "SELECT sequence, command_id, event_type, payload_json FROM orchestration_events WHERE aggregate_type = 'thread' AND aggregate_id = ?1 AND sequence < ?2 ORDER BY sequence DESC LIMIT 1",
                params![thread_id, t_seq],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        if let Some((prev_seq, prev_cmd, prev_type, prev_payload)) = prev {
            if prev_type == "conversation.snapshot-updated"
                && prev_cmd.starts_with("conversation:conversation.snapshot-updated:")
            {
                if let Ok(pv) = serde_json::from_str::<Value>(&prev_payload) {
                    let prev_msgs = pv
                        .get("changedMessages")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let prev_removed_empty = pv
                        .get("removedMessageIds")
                        .and_then(|v| v.as_array())
                        .map(|a| a.is_empty())
                        .unwrap_or(false);
                    let subset = prev_msgs.iter().all(|pm| {
                        pm.as_object().map_or(false, |po| {
                            po.iter().all(|(k, v)| {
                                thread_value.get(k) == Some(v)
                            })
                        })
                    });
                    let replaced = pv.get("activeTurnId").map(|a| a.is_null()).unwrap_or(false)
                        && prev_removed_empty
                        && prev_msgs.len() <= 1
                        && subset;
                    if replaced {
                        conn.execute(
                            "DELETE FROM projection_thread_activities WHERE activity_id = 'conversation.snapshot-updated:' || ?1",
                            params![prev_seq],
                        ).map_err(|e| e.to_string())?;
                        conn.execute(
                            "DELETE FROM orchestration_events WHERE sequence = ?1",
                            params![prev_seq],
                        ).map_err(|e| e.to_string())?;
                        conn.execute(
                            "DELETE FROM orchestration_command_receipts WHERE command_id = ?1 AND NOT EXISTS (SELECT 1 FROM orchestration_events WHERE command_id = ?1)",
                            params![prev_cmd],
                        ).map_err(|e| e.to_string())?;
                    }
                }
            }
        }
    }
    conn.execute(
        "INSERT INTO orchestration_command_receipts (command_id, accepted_at, first_sequence, last_sequence, result_json) VALUES (?1, ?2, ?3, ?3, ?4)",
        params![conv_cmd, now_t, t_seq, format!("{{\"revision\":{}}}", t_seq)],
    ).map_err(|e| e.to_string())?;
    let mut delivery_rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    delivery_rec.insert("id".into(), alloyscript::Object::Str(b_id.clone()));
    delivery_rec.insert(
        "recipientAgentId".into(),
        alloyscript::Object::Str(agent_id.to_string()),
    );
    delivery_rec.insert(
        "status".into(),
        alloyscript::Object::Str("queued".to_string()),
    );
    delivery_rec.insert("position".into(), alloyscript::Object::Int(position));
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert("messageId".into(), alloyscript::Object::Str(a_id.clone()));
    rec.insert(
        "deliveries".into(),
        alloyscript::Object::Array(vec![alloyscript::Object::Record(delivery_rec)]),
    );
    rec.insert("threadMessageId".into(), alloyscript::Object::Str(b_id));
    rec.insert("mailboxSequence".into(), alloyscript::Object::Int(m_seq));
    rec.insert("threadSequence".into(), alloyscript::Object::Int(t_seq));
    rec.insert("replayed".into(), alloyscript::Object::Bool(false));
    let _ = now_ms;
    Ok(alloyscript::Object::Record(rec))
}

// ─────────────────────── OpenBot turn engine (Phase 2) ───────────────────────
// When the Electron app is stopped, drain queued deliveries headlessly:
// claim (atomic queued→running) → turn row + early streaming assistant
// row → provider run → completed/failed delivery+turn. Every assistant
// insert/update also writes a conversation.snapshot-updated orchestration
// event (mirroring openbot_send_inner) inside the same tx; its real global
// sequence advances both orchestration_events (daemon SSE baseline) and
// projection_threads.last_event_sequence (page revision).

fn turn_engine_enabled() -> bool {
    match std::env::var("PHOTON_OPENBOT_TURN_ENGINE") {
        Ok(v) => !v.trim().eq_ignore_ascii_case("off"),
        Err(_) => true,
    }
}

fn turn_engine_force() -> bool {
    std::env::var("PHOTON_OPENBOT_TURN_ENGINE_FORCE").as_deref() == Ok("1")
}

fn spawn_openbot_turn_engine(ctx: Arc<Ctx>) {
    if !turn_engine_enabled() {
        eprintln!("[turn-engine] disabled (PHOTON_OPENBOT_TURN_ENGINE=off)");
        return;
    }
    eprintln!(
        "[turn-engine] polling started (1s, one turn at a time, timeout 600s, force={})",
        turn_engine_force()
    );
    std::thread::spawn(move || openbot_turn_engine_loop(ctx));
}

fn openbot_turn_engine_loop(ctx: Arc<Ctx>) {
    let mut gate_logged = false;
    let mut last_err = String::new();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if openbot_process_running() && !turn_engine_force() {
            continue;
        }
        if let Err(e) = openbot_write_gate() {
            if !gate_logged {
                eprintln!("[turn-engine] write gate: {}", e);
                gate_logged = true;
            }
            continue;
        }
        gate_logged = false;
        match openbot_turn_engine_once(&ctx) {
            Ok(_) => last_err.clear(),
            Err(e) => {
                if e != last_err {
                    eprintln!("[turn-engine] error: {}", e);
                    last_err = e;
                }
            }
        }
    }
}

fn cap_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn open_openbot_conn(db_path: &str) -> Result<rusqlite::Connection, String> {
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

struct TurnClaim {
    delivery_id: String,
    agent_id: String,
    agent_obj: Value,
    provider: String,
    model: String,
    thread_id: String,
    thread_title: String,
    thread_les: i64,
    turn_id: String,
    user_message_id: String,
    user_text: String,
    user_ordinal: i64,
    user_created_at: String,
    user_group_start: Option<String>,
    user_group_first: Option<i64>,
    history: Vec<(bool, String)>,
}

enum ClaimOutcome {
    None,
    Claimed(Box<TurnClaim>),
    Failed,
}

fn claim_next_delivery(conn: &rusqlite::Connection) -> Result<ClaimOutcome, String> {
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    match claim_next_delivery_inner(conn) {
        Ok(outcome) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok(outcome)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn claim_next_delivery_inner(conn: &rusqlite::Connection) -> Result<ClaimOutcome, String> {
    use rusqlite::params;
    let schema_version: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), -1) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if schema_version != 73 {
        return Err(format!(
            "unsupported OpenBot schema version {} (port pinned to 73)",
            schema_version
        ));
    }
    let candidate: Option<String> = match conn.query_row(
        "SELECT delivery_id FROM projection_deliveries \
         WHERE status = 'queued' AND json_extract(delivery_json,'$.planContinuation.queued') IS NOT 1 \
         ORDER BY created_at ASC, delivery_id ASC LIMIT 1",
        [],
        |r| r.get::<_, String>(0),
    ) {
        Ok(v) => Some(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(e.to_string()),
    };
    let delivery_id = match candidate {
        Some(id) => id,
        None => return Ok(ClaimOutcome::None),
    };
    let turn_id = uuid4_string()?;
    let rows = conn
        .execute(
            "UPDATE projection_deliveries SET status = 'running', turn_id = ?1, \
             delivery_json = json_set(delivery_json,'$.status','running','$.turnId',?1,'$.error',NULL) \
             WHERE delivery_id = ?2 AND status = 'queued'",
            params![turn_id, delivery_id],
        )
        .map_err(|e| e.to_string())?;
    if rows != 1 {
        return Ok(ClaimOutcome::None);
    }
    match load_turn_claim(conn, &delivery_id, &turn_id) {
        Ok(claim) => Ok(ClaimOutcome::Claimed(Box::new(claim))),
        Err(e) => {
            let err = cap_chars(&e, 2000);
            conn.execute(
                "UPDATE projection_deliveries SET status = 'failed', error = ?1, \
                 delivery_json = json_set(delivery_json,'$.status','failed','$.turnId',?2,'$.error',?1) \
                 WHERE delivery_id = ?3",
                params![err, turn_id, delivery_id],
            )
            .map_err(|e| e.to_string())?;
            eprintln!(
                "[turn-engine] fail delivery={} (claim load): {}",
                delivery_id, err
            );
            Ok(ClaimOutcome::Failed)
        }
    }
}

fn load_turn_claim(
    conn: &rusqlite::Connection,
    delivery_id: &str,
    turn_id: &str,
) -> Result<TurnClaim, String> {
    use rusqlite::params;
    let (mailbox_id, agent_id): (String, String) = conn
        .query_row(
            "SELECT message_id, recipient_agent_id FROM projection_deliveries WHERE delivery_id = ?1",
            params![delivery_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| format!("delivery {} load: {}", delivery_id, e))?;
    let (agent_json, model_col, thread_col): (String, String, Option<String>) = conn
        .query_row(
            "SELECT agent_json, model, thread_id FROM projection_agents WHERE agent_id = ?1",
            params![agent_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| format!("agent not found: {}", agent_id))?;
    let agent_obj: Value = serde_json::from_str(&agent_json).unwrap_or(Value::Null);
    let model = agent_obj
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or(model_col);
    let provider_raw = agent_obj
        .get("provider")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            model
                .split('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("opencode")
                .to_string()
        });
    let provider = provider_raw.trim().to_lowercase();
    let thread_id = thread_col
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            agent_obj
                .get("threadId")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| format!("openbot-thread-{}", agent_id));
    let (thread_title, thread_les): (String, i64) = conn
        .query_row(
            "SELECT title, last_event_sequence FROM projection_threads WHERE thread_id = ?1",
            params![thread_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| format!("thread not found: {}", thread_id))?;
    type UserRow = (String, i64, String, Option<String>, Option<i64>, String);
    let user_row: UserRow = match conn.query_row(
        "SELECT message_id, ordinal, created_at, group_start, group_first, message_json \
         FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
        params![thread_id, delivery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    ) {
        Ok(row) => row,
        Err(rusqlite::Error::QueryReturnedNoRows) => match conn.query_row(
            "SELECT message_id, ordinal, created_at, group_start, group_first, message_json \
             FROM projection_thread_messages \
             WHERE thread_id = ?1 AND json_extract(message_json,'$.delivery.id') = ?2 \
             ORDER BY ordinal DESC LIMIT 1",
            params![thread_id, delivery_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        ) {
            Ok(row) => row,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                return Err(format!(
                    "user thread message not found for delivery {}",
                    delivery_id
                ))
            }
            Err(e) => return Err(e.to_string()),
        },
        Err(e) => return Err(e.to_string()),
    };
    let (user_message_id, user_ordinal, user_created_at, user_group_start, user_group_first, user_json) =
        user_row;
    let mut user_text = serde_json::from_str::<Value>(&user_json)
        .ok()
        .and_then(|v| {
            v.get("text")
                .and_then(|t| t.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    if user_text.trim().is_empty() {
        user_text = match conn.query_row(
            "SELECT text FROM projection_mailbox_messages WHERE message_id = ?1",
            params![mailbox_id],
            |r| r.get::<_, String>(0),
        ) {
            Ok(t) => t,
            Err(rusqlite::Error::QueryReturnedNoRows) => String::new(),
            Err(e) => return Err(e.to_string()),
        };
    }
    if user_text.trim().is_empty() {
        return Err(format!(
            "empty user text for delivery {}",
            delivery_id
        ));
    }
    let mut history_desc: Vec<(bool, String)> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT author, message_json FROM projection_thread_messages \
                 WHERE thread_id = ?1 AND ordinal < ?2 \
                 AND (author = 'user' OR (author = 'assistant' AND item_type IN ('final_answer','commentary'))) \
                 ORDER BY ordinal DESC LIMIT 40",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![thread_id, user_ordinal], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            let (author, mj) = row;
            let text = serde_json::from_str::<Value>(&mj)
                .ok()
                .and_then(|v| {
                    v.get("text")
                        .and_then(|t| t.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            if text.trim().is_empty() {
                continue;
            }
            history_desc.push((author == "user", text));
        }
    }
    let mut total = 0usize;
    let mut kept: Vec<(bool, String)> = Vec::new();
    for item in history_desc {
        if kept.len() >= 20 {
            break;
        }
        let n = item.1.chars().count();
        if total + n > 60_000 {
            break;
        }
        total += n;
        kept.push(item);
    }
    kept.reverse();
    Ok(TurnClaim {
        delivery_id: delivery_id.to_string(),
        agent_id,
        agent_obj,
        provider,
        model,
        thread_id,
        thread_title,
        thread_les,
        turn_id: turn_id.to_string(),
        user_message_id,
        user_text,
        user_ordinal,
        user_created_at,
        user_group_start,
        user_group_first,
        history: kept,
    })
}

fn build_turn_prompt(claim: &TurnClaim, agents_md: &str) -> String {
    let text_field = |key: &str| -> String {
        claim
            .agent_obj
            .get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let mut name = text_field("name");
    if name.is_empty() {
        name = claim.thread_title.trim().to_string();
    }
    if name.is_empty() {
        name = claim.agent_id.clone();
    }
    let title = text_field("title");
    let description = text_field("description");
    let mut identity = format!("You are {}", name);
    if !title.is_empty() {
        identity.push_str(&format!(" ({})", title));
    }
    identity.push('.');
    if !description.is_empty() {
        identity.push(' ');
        identity.push_str(&description);
    }
    identity.push_str("\nRespond helpfully.");
    let mut parts: Vec<String> = Vec::new();
    if !agents_md.trim().is_empty() {
        parts.push(agents_md.trim_end().to_string());
    }
    parts.push(identity);
    let mut lines: Vec<String> = claim
        .history
        .iter()
        .map(|(is_user, t)| {
            format!(
                "{}: {}",
                if *is_user { "User" } else { "Assistant" },
                t.trim()
            )
        })
        .collect();
    let final_line = format!("User: {}", claim.user_text.trim());
    loop {
        let mut assembled = parts.join("\n\n");
        if !lines.is_empty() {
            assembled.push_str("\n\nConversation so far:\n");
            assembled.push_str(&lines.join("\n"));
        }
        assembled.push_str("\n\n");
        assembled.push_str(&final_line);
        if assembled.len() <= 110_000 || lines.is_empty() {
            return assembled;
        }
        lines.remove(0);
    }
}

fn turn_model_value(provider: &str, model: &str) -> Option<String> {
    let m = model.trim();
    if m.is_empty() || m == "auto" || m.chars().count() > 200 {
        return None;
    }
    if provider == "opencode" {
        // `opencode run --model` expects the full provider/model format.
        return Some(if m.contains('/') {
            m.to_string()
        } else {
            format!("opencode/{}", m)
        });
    }
    if provider == "fake" {
        return None;
    }
    let prefix = format!("{}/", provider);
    Some(m.strip_prefix(&prefix).unwrap_or(m).to_string())
}

fn start_turn_provider(
    ctx: &Ctx,
    claim: &TurnClaim,
    cwd: &std::path::Path,
    prompt: &str,
) -> Result<(u32, Receiver<AgentEvent>, bool), String> {
    let provider = claim.provider.clone();
    if ctx
        .custom_providers
        .iter()
        .any(|s| s.provider_id == provider)
    {
        let is_json = ctx
            .custom_providers
            .iter()
            .find(|s| s.provider_id == provider)
            .map(|s| s.parser == OutputParser::OpenCodeJson)
            .unwrap_or(false);
        let (pid, rx, _input) = start_provider(
            &provider,
            &cwd.to_string_lossy(),
            prompt,
            &[],
            &ctx.custom_providers,
        )?;
        return Ok((pid, rx, is_json));
    }
    let mut spec = spec_for(&provider).ok_or_else(|| format!("unknown provider: {}", provider))?;
    let is_json = spec.parser == OutputParser::OpenCodeJson;
    if is_json {
        // Parse raw JSON lines ourselves via parse_opencode_line so error
        // events can be separated from answer text.
        spec.parser = OutputParser::RawLines;
    }
    if let Some(m) = turn_model_value(&provider, &claim.model) {
        let at = spec
            .args
            .iter()
            .rposition(|a| a.contains("{prompt}"))
            .unwrap_or(spec.args.len());
        spec.args.insert(at, "--model".to_string());
        spec.args.insert(at + 1, m);
    }
    let (pid, rx) = agent_start(&spec, cwd, prompt, &[])?;
    Ok((pid, rx, is_json))
}

fn assistant_message_value(
    id: &str,
    turn_id: &str,
    text: &str,
    created_at: &str,
    status: &str,
    started_at: &str,
    ended_at: Option<&str>,
) -> Value {
    let mut trace = serde_json::Map::new();
    trace.insert(
        "startedAt".into(),
        Value::String(started_at.to_string()),
    );
    if let Some(e) = ended_at {
        trace.insert("endedAt".into(), Value::String(e.to_string()));
    }
    let mut m = serde_json::Map::new();
    m.insert("id".into(), Value::String(id.to_string()));
    m.insert("turnId".into(), Value::String(turn_id.to_string()));
    m.insert("author".into(), Value::String("assistant".into()));
    m.insert("text".into(), Value::String(text.to_string()));
    m.insert(
        "createdAt".into(),
        Value::String(created_at.to_string()),
    );
    m.insert("status".into(), Value::String(status.to_string()));
    m.insert(
        "itemType".into(),
        Value::String("final_answer".into()),
    );
    m.insert("reactions".into(), Value::Array(vec![]));
    m.insert("reaction".into(), Value::Null);
    m.insert("trace".into(), Value::Object(trace));
    Value::Object(m)
}

/// Insert one `conversation.snapshot-updated` orchestration event for the
/// thread aggregate, mirroring openbot_send_inner's conversation dispatch
/// (event + command receipt + thread activity, same columns/shapes).
/// Returns the real global sequence; callers must already hold a write tx
/// and apply it to every projection row they touch in that tx. This is the
/// sequence the daemon SSE loop polls to emit `conversation-invalidated`,
/// and the value stored in `projection_threads.last_event_sequence` (the
/// conversation-page revision), so both advance together per write.
fn insert_thread_snapshot_event(
    conn: &rusqlite::Connection,
    thread_id: &str,
    active_turn_id: Option<&str>,
    message_count: i64,
    changed: Vec<Value>,
    removed: Vec<String>,
    occurred_at: &str,
) -> Result<i64, String> {
    use rusqlite::params;
    let cmd = format!(
        "conversation:conversation.snapshot-updated:{}",
        uuid4_string()?
    );
    let event_id = uuid4_string()?;
    let active = match active_turn_id {
        Some(s) => Value::String(s.to_string()),
        None => Value::Null,
    };
    let detail = json!({"activeTurnId": active.clone(), "messageCount": message_count});
    let payload = json!({
        "detail": detail.clone(),
        "changedMessages": changed,
        "removedMessageIds": removed,
        "activeTurnId": active
    })
    .to_string();
    conn.execute(
        "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) \
         VALUES (?1, ?2, 'thread', ?3, 'conversation.snapshot-updated', ?4, ?5)",
        params![event_id, cmd, thread_id, occurred_at, payload],
    )
    .map_err(|e| e.to_string())?;
    let seq = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO orchestration_command_receipts (command_id, accepted_at, first_sequence, last_sequence, result_json) \
         VALUES (?1, ?2, ?3, ?3, ?4)",
        params![cmd, occurred_at, seq, format!("{{\"revision\":{}}}", seq)],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO projection_thread_activities (activity_id, thread_id, turn_id, activity_type, payload_json, created_at, last_event_sequence) \
         VALUES ('conversation.snapshot-updated:' || ?1, ?2, NULL, 'conversation.snapshot-updated', ?3, ?4, ?1)",
        params![seq, thread_id, detail.to_string(), occurred_at],
    )
    .map_err(|e| e.to_string())?;
    Ok(seq)
}

fn thread_message_count_capped(
    conn: &rusqlite::Connection,
    thread_id: &str,
) -> Result<i64, String> {
    use rusqlite::params;
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM projection_thread_messages WHERE thread_id = ?1",
            params![thread_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(std::cmp::min(100, count))
}

fn accumulate_turn_text(
    buffer: &mut String,
    line: &str,
    is_json: bool,
    errors: &mut Vec<String>,
) {
    if is_json {
        if let Some(text) = parse_opencode_line(line) {
            if let Some(err) = text.strip_prefix("error: ") {
                let total: usize = errors.iter().map(|e| e.len()).sum();
                if total < 4000 {
                    errors.push(err.to_string());
                }
            } else if buffer.is_empty() || !text.starts_with(buffer.as_str()) {
                buffer.push_str(&text);
            } else {
                // Cumulative snapshot rather than a delta chunk.
                *buffer = text;
            }
        }
    } else {
        let line = line.trim_end_matches(&['\n', '\r'][..]);
        if !buffer.is_empty() && !buffer.ends_with('\n') {
            buffer.push('\n');
        }
        buffer.push_str(line);
    }
}

fn push_error_tail(tail: &mut String, line: &str) {
    if !tail.is_empty() {
        tail.push('\n');
    }
    tail.push_str(line);
    let max = 4000usize;
    if tail.len() > max {
        let mut idx = tail.len() - max;
        while !tail.is_char_boundary(idx) {
            idx += 1;
        }
        tail.drain(..idx);
    }
}

fn mark_user_delivery_status(
    conn: &rusqlite::Connection,
    thread_id: &str,
    message_id: &str,
    status: &str,
) -> Result<(), String> {
    use rusqlite::params;
    let json: String = match conn.query_row(
        "SELECT message_json FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
        params![thread_id, message_id],
        |r| r.get(0),
    ) {
        Ok(j) => j,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let mut v: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
    if let Some(d) = v.get_mut("delivery").and_then(|d| d.as_object_mut()) {
        d.insert("status".into(), Value::String(status.to_string()));
        d.insert("position".into(), Value::Null);
        conn.execute(
            "UPDATE projection_thread_messages SET message_json = ?1 WHERE thread_id = ?2 AND message_id = ?3",
            params![v.to_string(), thread_id, message_id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn finish_turn_success(
    conn: &rusqlite::Connection,
    claim: &TurnClaim,
    seq: &mut i64,
    assistant_id: &str,
    started_at: &str,
    ended_at: &str,
    text: &str,
) -> Result<(), String> {
    use rusqlite::params;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let body = (|| -> Result<(), String> {
        let value = assistant_message_value(
            assistant_id,
            &claim.turn_id,
            text,
            started_at,
            "completed",
            started_at,
            Some(ended_at),
        );
        let json = value.to_string();
        let message_count = thread_message_count_capped(conn, &claim.thread_id)?;
        *seq = insert_thread_snapshot_event(
            conn,
            &claim.thread_id,
            None,
            message_count,
            vec![value],
            vec![],
            ended_at,
        )?;
        conn.execute(
            "UPDATE projection_thread_messages SET status = 'completed', message_json = ?1, last_event_sequence = ?2 \
             WHERE thread_id = ?3 AND message_id = ?4",
            params![json, *seq, claim.thread_id, assistant_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE projection_turns SET status = 'completed', completed_at = ?1, last_event_sequence = ?2 WHERE turn_id = ?3",
            params![ended_at, *seq, claim.turn_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE projection_deliveries SET status = 'completed', turn_id = ?1, error = NULL, last_event_sequence = ?2, \
             delivery_json = json_set(delivery_json,'$.status','completed','$.turnId',?1,'$.error',NULL) \
             WHERE delivery_id = ?3",
            params![claim.turn_id, *seq, claim.delivery_id],
        )
        .map_err(|e| e.to_string())?;
        mark_user_delivery_status(conn, &claim.thread_id, &claim.user_message_id, "completed")?;
        conn.execute(
            "UPDATE projection_threads SET active_turn_id = CASE WHEN active_turn_id = ?1 THEN NULL ELSE active_turn_id END, \
             updated_at = ?2, last_event_sequence = ?3 WHERE thread_id = ?4",
            params![claim.turn_id, ended_at, *seq, claim.thread_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })();
    match body {
        Ok(()) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn finish_turn_failure(
    conn: &rusqlite::Connection,
    claim: &TurnClaim,
    seq: &mut i64,
    error: &str,
) -> Result<(), String> {
    use rusqlite::params;
    let err = cap_chars(error, 2000);
    let ended_at = now_iso_ms().1;
    let assistant_id = format!("{}:assistant", claim.turn_id);
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let body = (|| -> Result<(), String> {
        // Electron samples carry no failed final_answer row (0/112); the
        // only failed assistant rows are plan items. Delete the
        // streaming placeholder instead of marking it failed.
        conn.execute(
            "DELETE FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2 AND author = 'assistant'",
            params![claim.thread_id, assistant_id],
        )
        .map_err(|e| e.to_string())?;
        mark_user_delivery_status(conn, &claim.thread_id, &claim.user_message_id, "failed")?;
        let message_count = thread_message_count_capped(conn, &claim.thread_id)?;
        *seq = insert_thread_snapshot_event(
            conn,
            &claim.thread_id,
            None,
            message_count,
            vec![],
            vec![assistant_id.clone()],
            &ended_at,
        )?;
        conn.execute(
            "UPDATE projection_turns SET status = 'failed', completed_at = ?1, last_event_sequence = ?2 WHERE turn_id = ?3",
            params![ended_at, *seq, claim.turn_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE projection_deliveries SET status = 'failed', turn_id = ?1, error = ?2, last_event_sequence = ?3, \
             delivery_json = json_set(delivery_json,'$.status','failed','$.turnId',?1,'$.error',?2) \
             WHERE delivery_id = ?4",
            params![claim.turn_id, err, *seq, claim.delivery_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE projection_threads SET active_turn_id = CASE WHEN active_turn_id = ?1 THEN NULL ELSE active_turn_id END, \
             updated_at = ?2, last_event_sequence = ?3 WHERE thread_id = ?4",
            params![claim.turn_id, ended_at, *seq, claim.thread_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })();
    match body {
        Ok(()) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn run_claimed_turn_inner(
    ctx: &Arc<Ctx>,
    conn: &rusqlite::Connection,
    claim: &TurnClaim,
    seq: &mut i64,
) -> Result<(), String> {
    use rusqlite::params;
    let workspace = openbot_workspace_for_agent(conn, &claim.agent_id)?;
    let agents_md = std::fs::read_to_string(workspace.join("AGENTS.md"))
        .map(|t| cap_chars(&t, 32000))
        .unwrap_or_default();
    let prompt = build_turn_prompt(claim, &agents_md);
    let started_at = now_iso_ms().1;
    let assistant_id = format!("{}:assistant", claim.turn_id);
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let setup = (|| -> Result<(), String> {
        let ordinal: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(ordinal),-1)+1 FROM projection_thread_messages WHERE thread_id = ?1",
                params![claim.thread_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let group_start = claim
            .user_group_start
            .clone()
            .unwrap_or_else(|| claim.user_created_at.clone());
        let group_first = claim.user_group_first.unwrap_or(claim.user_ordinal);
        let value = assistant_message_value(
            &assistant_id,
            &claim.turn_id,
            "",
            &started_at,
            "streaming",
            &started_at,
            None,
        );
        let json = value.to_string();
        let count_before: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM projection_thread_messages WHERE thread_id = ?1",
                params![claim.thread_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let message_count_c = std::cmp::min(100, count_before + 1);
        *seq = insert_thread_snapshot_event(
            conn,
            &claim.thread_id,
            Some(&claim.turn_id),
            message_count_c,
            vec![value],
            vec![],
            &started_at,
        )?;
        conn.execute(
            "INSERT INTO projection_turns (turn_id, thread_id, provider_session_id, status, started_at, completed_at, last_event_sequence) \
             VALUES (?1, ?2, NULL, 'running', ?3, NULL, ?4)",
            params![claim.turn_id, claim.thread_id, started_at, *seq],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence, group_start, group_first, group_id, turn_rank) \
             VALUES (?1, ?2, ?3, 'assistant', 'streaming', 'final_answer', ?4, ?5, ?6, ?7, ?8, ?9, ?10, 3)",
            params![
                claim.thread_id,
                assistant_id,
                claim.turn_id,
                started_at,
                ordinal,
                json,
                *seq,
                group_start,
                group_first,
                format!("turn:{}", claim.turn_id)
            ],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE projection_thread_messages SET turn_id = ?1, group_id = ?2 \
             WHERE thread_id = ?3 AND message_id = ?4 AND turn_id IS NULL",
            params![
                claim.turn_id,
                format!("turn:{}", claim.turn_id),
                claim.thread_id,
                claim.user_message_id
            ],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE projection_threads SET active_turn_id = ?1, updated_at = ?2, last_event_sequence = ?3 WHERE thread_id = ?4",
            params![claim.turn_id, started_at, *seq, claim.thread_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })();
    match setup {
        Ok(()) => conn.execute_batch("COMMIT").map_err(|e| e.to_string())?,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
    }
    eprintln!(
        "[turn-engine] run delivery={} agent={} turn={} provider={} model={}",
        claim.delivery_id, claim.agent_id, claim.turn_id, claim.provider, claim.model
    );
    let (pid, rx, is_json) = start_turn_provider(ctx, claim, &workspace, &prompt)?;
    let mut buffer = String::new();
    let mut err_tail = String::new();
    let mut provider_errors: Vec<String> = Vec::new();
    let mut exit_code: Option<i32> = None;
    let mut timed_out = false;
    let mut kill_at: Option<std::time::Instant> = None;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
    let mut last_write = std::time::Instant::now();
    let mut dirty = false;
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(AgentEvent::Output(line)) => {
                accumulate_turn_text(&mut buffer, &line, is_json, &mut provider_errors);
                dirty = true;
            }
            Ok(AgentEvent::ErrorLine(line)) => push_error_tail(&mut err_tail, &line),
            Ok(AgentEvent::Exit(code)) => {
                exit_code = Some(code);
                break;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        let now = std::time::Instant::now();
        if kill_at.is_none() && now >= deadline {
            timed_out = true;
            kill_at = Some(now);
            kill_process_group(pid);
        }
        if let Some(k) = kill_at {
            if now.duration_since(k) >= std::time::Duration::from_secs(2) {
                break;
            }
        }
        if dirty && last_write.elapsed() >= std::time::Duration::from_secs(1) {
            let ts = now_iso_ms().1;
            let value = assistant_message_value(
                &assistant_id,
                &claim.turn_id,
                &buffer,
                &started_at,
                "streaming",
                &started_at,
                None,
            );
            let json = value.to_string();
            conn.execute_batch("BEGIN IMMEDIATE")
                .map_err(|e| e.to_string())?;
            let write = (|| -> Result<i64, String> {
                let message_count = thread_message_count_capped(conn, &claim.thread_id)?;
                let event_seq = insert_thread_snapshot_event(
                    conn,
                    &claim.thread_id,
                    Some(&claim.turn_id),
                    message_count,
                    vec![value.clone()],
                    vec![],
                    &ts,
                )?;
                conn.execute(
                    "UPDATE projection_thread_messages SET message_json = ?1, status = 'streaming', last_event_sequence = ?2 \
                     WHERE thread_id = ?3 AND message_id = ?4",
                    params![&json, event_seq, &claim.thread_id, &assistant_id],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "UPDATE projection_threads SET updated_at = ?1, last_event_sequence = ?2 WHERE thread_id = ?3",
                    params![&ts, event_seq, &claim.thread_id],
                )
                .map_err(|e| e.to_string())?;
                Ok(event_seq)
            })();
            match write {
                Ok(event_seq) => {
                    conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
                    *seq = event_seq;
                    last_write = std::time::Instant::now();
                    dirty = false;
                }
                Err(e) => {
                    let _ = conn.execute_batch("ROLLBACK");
                    return Err(e);
                }
            }
        }
    }
    if exit_code.is_some() && !timed_out {
        // The driver's waiter can report Exit before the stdout reader
        // has flushed trailing lines; drain briefly.
        let drain_end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while std::time::Instant::now() < drain_end {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(AgentEvent::Output(line)) => {
                    accumulate_turn_text(&mut buffer, &line, is_json, &mut provider_errors)
                }
                Ok(AgentEvent::ErrorLine(line)) => push_error_tail(&mut err_tail, &line),
                Ok(AgentEvent::Exit(_)) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    let ended_at = now_iso_ms().1;
    let failure: Option<String> = if timed_out {
        Some("provider timed out after 600s".to_string())
    } else if !provider_errors.is_empty() {
        Some(provider_errors.join("\n"))
    } else if exit_code != Some(0) {
        let tail = err_tail.trim();
        if tail.is_empty() {
            Some(format!("provider exited with code {:?}", exit_code))
        } else {
            Some(format!("provider exited with code {:?}: {}", exit_code, tail))
        }
    } else if buffer.trim().is_empty() {
        Some("provider returned empty reply".to_string())
    } else {
        None
    };
    if let Some(f) = failure {
        return Err(cap_chars(&f, 2000));
    }
    finish_turn_success(
        conn,
        claim,
        seq,
        &assistant_id,
        &started_at,
        &ended_at,
        &buffer,
    )?;
    eprintln!(
        "[turn-engine] finish delivery={} agent={} turn={} chars={}",
        claim.delivery_id,
        claim.agent_id,
        claim.turn_id,
        buffer.chars().count()
    );
    Ok(())
}

fn run_claimed_turn(ctx: &Arc<Ctx>, conn: &rusqlite::Connection, claim: TurnClaim) {
    let mut seq = claim.thread_les;
    eprintln!(
        "[turn-engine] claim delivery={} agent={} provider={} model={} thread={} turn={}",
        claim.delivery_id,
        claim.agent_id,
        claim.provider,
        claim.model,
        claim.thread_id,
        claim.turn_id
    );
    if let Err(e) = run_claimed_turn_inner(ctx, conn, &claim, &mut seq) {
        let err = cap_chars(&e, 2000);
        eprintln!(
            "[turn-engine] fail delivery={} agent={} turn={}: {}",
            claim.delivery_id, claim.agent_id, claim.turn_id, err
        );
        if let Err(fe) = finish_turn_failure(conn, &claim, &mut seq, &err) {
            eprintln!(
                "[turn-engine] fail-finalize delivery={} turn={}: {}",
                claim.delivery_id, claim.turn_id, fe
            );
        }
    }
}

fn openbot_turn_engine_once(ctx: &Arc<Ctx>) -> Result<bool, String> {
    let db_path = openbot_db_path();
    if !std::path::Path::new(&db_path).exists() {
        return Err(format!("openbot db not found: {}", db_path));
    }
    let conn = open_openbot_conn(&db_path)?;
    match claim_next_delivery(&conn)? {
        ClaimOutcome::None => Ok(false),
        ClaimOutcome::Failed => Ok(true),
        ClaimOutcome::Claimed(claim) => {
            run_claimed_turn(ctx, &conn, *claim);
            Ok(true)
        }
    }
}

fn browser_tab_record(tab: &BrowserTab) -> alloyscript::Object {
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert("id".into(), alloyscript::Object::Str(tab.id.clone()));
    rec.insert("title".into(), alloyscript::Object::Str(tab.title.clone()));
    rec.insert("url".into(), alloyscript::Object::Str(tab.url.clone()));
    rec.insert("loading".into(), alloyscript::Object::Bool(false));
    rec.insert(
        "ownerThreadId".into(),
        tab.owner_thread
            .clone()
            .map(alloyscript::Object::Str)
            .unwrap_or(alloyscript::Object::Null),
    );
    rec.insert(
        "ownerAgentId".into(),
        tab.owner_agent
            .clone()
            .map(alloyscript::Object::Str)
            .unwrap_or(alloyscript::Object::Null),
    );
    rec.insert("canGoBack".into(), alloyscript::Object::Bool(false));
    rec.insert("canGoForward".into(), alloyscript::Object::Bool(false));
    alloyscript::Object::Record(rec)
}

fn browser_tab_title(url: &str) -> String {
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url);
    if host.is_empty() {
        "New Tab".to_string()
    } else {
        host.chars().take(80).collect()
    }
}

const BROWSER_TABS_MAX: usize = 25;

fn browser_tab_open(
    ctx: &Arc<Ctx>,
    url: &str,
    owner_thread: Option<&str>,
    owner_agent: Option<&str>,
) -> Result<alloyscript::Object, String> {
    if url != "about:blank" {
        browser_guard_url(url)?;
    }
    if url.len() > 8192 {
        return Err("browser tab url too long".to_string());
    }
    let owner_thread_s = owner_thread.map(|s| s.to_string()).filter(|s| !s.is_empty());
    let owner_agent_s = owner_agent.map(|s| s.to_string()).filter(|s| !s.is_empty());
    // Idempotent open: the renderer restores persisted tabs via
    // browser:open on every page load. Without dedupe each load
    // minted fresh tabs for the same (url, owner) until the cap
    // rejected all opens ("browser pages stopped opening").
    // Reuse the existing tab for the same url+owner instead.
    {
        let tabs = ctx.browser_tabs.lock().unwrap();
        if let Some(existing) = tabs.iter().find(|t| {
            t.url == url
                && t.owner_thread == owner_thread_s
                && t.owner_agent == owner_agent_s
        }) {
            let record = browser_tab_record(existing);
            let id = existing.id.clone();
            drop(tabs);
            *ctx.browser_active.lock().unwrap() = Some(id);
            return Ok(record);
        }
    }
    let tab = BrowserTab {
        id: uuid4_string().unwrap_or_else(|_| "tab-1".to_string()),
        title: browser_tab_title(url),
        url: url.to_string(),
        owner_thread: owner_thread_s,
        owner_agent: owner_agent_s,
    };
    let record = browser_tab_record(&tab);
    let id = tab.id.clone();
    {
        let mut tabs = ctx.browser_tabs.lock().unwrap();
        if tabs.len() >= BROWSER_TABS_MAX {
            return Err(format!("browser tab limit reached ({})", BROWSER_TABS_MAX));
        }
        tabs.push(tab);
    }
    *ctx.browser_active.lock().unwrap() = Some(id);
    Ok(record)
}

fn browser_tab_close(ctx: &Arc<Ctx>, id: &str) -> bool {
    let mut tabs = ctx.browser_tabs.lock().unwrap();
    let before = tabs.len();
    tabs.retain(|t| t.id != id);
    let removed = tabs.len() != before;
    if removed {
        let mut active = ctx.browser_active.lock().unwrap();
        if active.as_deref() == Some(id) {
            *active = tabs.last().map(|t| t.id.clone());
        }
    }
    removed
}

fn browser_tab_activate(ctx: &Arc<Ctx>, id: &str) -> bool {
    let tabs = ctx.browser_tabs.lock().unwrap();
    if tabs.iter().any(|t| t.id == id) {
        *ctx.browser_active.lock().unwrap() = Some(id.to_string());
        true
    } else {
        false
    }
}

fn browser_tab_navigate(
    ctx: &Arc<Ctx>,
    id: &str,
    url: &str,
) -> Result<bool, String> {
    if url != "about:blank" {
        browser_guard_url(url)?;
    }
    if url.len() > 8192 {
        return Err("browser tab url too long".to_string());
    }
    Ok(browser_tab_navigate_inner(ctx, id, url))
}

fn browser_tab_navigate_inner(ctx: &Arc<Ctx>, id: &str, url: &str) -> bool {
    let mut tabs = ctx.browser_tabs.lock().unwrap();
    match tabs.iter_mut().find(|t| t.id == id) {
        Some(tab) => {
            tab.url = url.to_string();
            tab.title = browser_tab_title(url);
            true
        }
        None => false,
    }
}

/// JPEG preview for a tab (decoder shape: dataUrl/width/height,
/// jpeg data-url, <=960x600) via the WebKitGTK helper.
fn browser_capture_preview(ctx: &Arc<Ctx>, tab_id: &str) -> Result<alloyscript::Object, String> {
    let url = {
        let tabs = ctx.browser_tabs.lock().unwrap();
        tabs.iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.url.clone())
            .ok_or_else(|| format!("browser tab not found: {}", tab_id))?
    };
    let url = browser_guard_url(&url)?;
    let (bytes, width, height) = render_session_shot(ctx, &url, "jpeg")?;
    if bytes.len() > 1_900_000 {
        return Err("preview too large".to_string());
    }
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert(
        "dataUrl".into(),
        alloyscript::Object::Str(format!(
            "data:image/jpeg;base64,{}",
            base64_encode_bytes(&bytes)
        )),
    );
    rec.insert("width".into(), alloyscript::Object::Int(width));
    rec.insert("height".into(), alloyscript::Object::Int(height));
    Ok(alloyscript::Object::Record(rec))
}

fn terminal_snapshot_record(inner: &TerminalInner) -> alloyscript::Object {
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert(
        "agentId".into(),
        alloyscript::Object::Str(inner.agent_id.clone()),
    );
    rec.insert("cwd".into(), alloyscript::Object::Str(inner.cwd.clone()));
    rec.insert(
        "data".into(),
        alloyscript::Object::Str(lock_poison(&inner.buffer).clone()),
    );
    rec.insert(
        "seq".into(),
        alloyscript::Object::Int(*lock_poison(&inner.seq)),
    );
    rec.insert(
        "running".into(),
        alloyscript::Object::Bool(*lock_poison(&inner.running)),
    );
    alloyscript::Object::Record(rec)
}

fn terminal_exists(ctx: &Arc<Ctx>, agent_id: &str) -> bool {
    ctx.terminals.lock().unwrap().contains_key(agent_id)
}

const TERMINAL_MAX: usize = 16;
const TERMINAL_BUFFER_CAP: usize = 524_288;

fn terminal_append(inner: &TerminalInner, text: &str) {
    let mut b = lock_poison(&inner.buffer);
    b.push_str(text);
    *lock_poison(&inner.total_bytes) += text.len() as u64;
    if b.len() > TERMINAL_BUFFER_CAP {
        let mut cut = b.len() - TERMINAL_BUFFER_CAP;
        while cut < b.len() && !b.is_char_boundary(cut) {
            cut += 1;
        }
        b.drain(..cut);
        *lock_poison(&inner.dropped_bytes) += cut as u64;
    }
    drop(b);
    *lock_poison(&inner.seq) += 1;
}

/// Feed a raw chunk through UTF-8 carry-over so multibyte chars split
/// across reads are never lossily corrupted.
fn terminal_feed_bytes(inner: &TerminalInner, carry: &mut Vec<u8>, chunk: &[u8]) {
    carry.extend_from_slice(chunk);
    match std::str::from_utf8(carry) {
        Ok(s) => {
            let text = s.to_string();
            carry.clear();
            if !text.is_empty() {
                terminal_append(inner, &text);
            }
        }
        Err(e) => {
            let valid = e.valid_up_to();
            if valid > 0 {
                let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
                terminal_append(inner, &text);
            }
            let rest: Vec<u8> = carry[valid..].to_vec();
            carry.clear();
            // Drop the invalid sequence (if any) and keep a possible
            // incomplete tail for the next chunk.
            match e.error_len() {
                Some(n) => {
                    let tail: Vec<u8> = rest.iter().skip(n).copied().collect();
                    carry.extend_from_slice(&tail);
                    terminal_append(inner, "\u{fffd}");
                }
                None => carry.extend_from_slice(&rest),
            }
        }
    }
}

fn terminal_open(
    ctx: &Arc<Ctx>,
    agent_id: &str,
    cwd_in: &str,
) -> Result<alloyscript::Object, String> {
    // Hold the map lock across check+spawn+insert: serializes opens
    // (no orphan shells from concurrent opens).
    let mut terms = ctx.terminals.lock().unwrap();
    if let Some(existing) = terms.get(agent_id) {
        if *lock_poison(&existing.running) {
            return Ok(terminal_snapshot_record(existing));
        }
        // Dead terminal: respawn fresh.
        terms.remove(agent_id);
    }
    if terms.len() >= TERMINAL_MAX {
        return Err(format!(
            "terminal limit reached ({}) — close a terminal first",
            TERMINAL_MAX
        ));
    }
    let cwd = if !cwd_in.is_empty() && std::path::Path::new(cwd_in).is_dir() {
        cwd_in.to_string()
    } else {
        std::env::var("HOME").unwrap_or_default()
    };
    let mut child = std::process::Command::new("bash")
        .arg("-i")
        .current_dir(&cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("TERM", "xterm-256color")
        .env("PS1", "$ ")
        .spawn()
        .map_err(|e| format!("spawn terminal shell: {}", e))?;
    let stdin = child.stdin.take().expect("piped stdin");
    let inner = Arc::new(TerminalInner {
        agent_id: agent_id.to_string(),
        cwd: cwd.clone(),
        stdin: Mutex::new(stdin),
        child: Mutex::new(Some(child)),
        buffer: Mutex::new(String::new()),
        seq: Mutex::new(0),
        running: Mutex::new(true),
        total_bytes: Mutex::new(0),
        dropped_bytes: Mutex::new(0),
        exit_code: Mutex::new(None),
    });
    // Reader threads (stdout).
    if let Some(stdout) = lock_poison(&inner.child)
        .as_mut()
        .and_then(|c| c.stdout.take())
    {
        let inner2 = Arc::clone(&inner);
        std::thread::spawn(move || {
            use std::io::Read;
            let mut s = stdout;
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            loop {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => terminal_feed_bytes(&inner2, &mut carry, &buf[..n]),
                }
            }
            if !carry.is_empty() {
                let text = String::from_utf8_lossy(&carry).into_owned();
                terminal_append(&inner2, &text);
            }
            *lock_poison(&inner2.running) = false;
        });
    }
    // Reader thread (stderr).
    if let Some(stderr) = lock_poison(&inner.child)
        .as_mut()
        .and_then(|c| c.stderr.take())
    {
        let inner2 = Arc::clone(&inner);
        std::thread::spawn(move || {
            use std::io::Read;
            let mut s = stderr;
            let mut buf = [0u8; 8192];
            let mut carry: Vec<u8> = Vec::new();
            loop {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => terminal_feed_bytes(&inner2, &mut carry, &buf[..n]),
                }
            }
            if !carry.is_empty() {
                let text = String::from_utf8_lossy(&carry).into_owned();
                terminal_append(&inner2, &text);
            }
        });
    }
    // Reaper: poll exit status, record the real code.
    {
        let inner2 = Arc::clone(&inner);
        std::thread::spawn(move || loop {
            let done = {
                let mut guard = lock_poison(&inner2.child);
                match guard.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(status)) => {
                            *lock_poison(&inner2.exit_code) =
                                Some(status.code().unwrap_or(-1));
                            *lock_poison(&inner2.running) = false;
                            true
                        }
                        Ok(None) => false,
                        Err(_) => true,
                    },
                    None => true,
                }
            };
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        });
    }
    let record = terminal_snapshot_record(&inner);
    terms.insert(agent_id.to_string(), inner);
    Ok(record)
}

fn terminal_close(ctx: &Arc<Ctx>, agent_id: &str) -> bool {
    // Keep a tombstone entry (running=false) instead of removing:
    // the SSE loop only iterates map entries, so removal would
    // swallow the terminal:exit event for user-closed panes.
    // Reopen replaces the entry; exited panes already persist
    // in the map the same way.
    let inner = ctx.terminals.lock().unwrap().get(agent_id).cloned();
    match inner {
        Some(inner) => {
            if let Some(mut child) = lock_poison(&inner.child).take() {
                let _ = child.kill();
            }
            *lock_poison(&inner.running) = false;
            true
        }
        None => false,
    }
}

fn terminal_write(ctx: &Arc<Ctx>, agent_id: &str, data: &str) -> bool {
    use std::io::Write;
    let inner = {
        let terms = ctx.terminals.lock().unwrap();
        match terms.get(agent_id) {
            Some(t) => Arc::clone(t),
            None => return false,
        }
    };
    if !*lock_poison(&inner.running) {
        return false;
    }
    // Bounded write: a blocked foreground pipe must not pin the
    // caller's HTTP thread forever.
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let data_owned = data.to_string();
    std::thread::spawn(move || {
        let mut stdin = lock_poison(&inner.stdin);
        let ok = stdin.write_all(data_owned.as_bytes()).is_ok() && stdin.flush().is_ok();
        let _ = tx.send(ok);
    });
    rx.recv_timeout(std::time::Duration::from_secs(3))
        .unwrap_or(false)
}

fn terminal_snapshot(ctx: &Arc<Ctx>, agent_id: &str) -> alloyscript::Object {
    let inner = {
        let terms = ctx.terminals.lock().unwrap();
        terms.get(agent_id).map(Arc::clone)
    };
    match inner {
        Some(inner) => terminal_snapshot_record(&inner),
        None => alloyscript::Object::Null,
    }
}


fn openbot_write_gate() -> Result<(), String> {
    let strict = std::env::var("PHOTON_OPENBOT_STRICT_GATE").as_deref() == Ok("1");
    if strict && openbot_process_running() {
        return Err(
            "openbot is running — writes refused (PHOTON_OPENBOT_STRICT_GATE=1). Stop OpenBot to write, or unset the strict gate."
                .to_string(),
        );
    }
    Ok(())
}

fn openbot_member_for_thread(
    conn: &rusqlite::Connection,
    thread_id: &str,
) -> Result<String, String> {
    let mut stmt = conn.prepare(
        "SELECT message_json FROM projection_thread_messages WHERE thread_id = ?1 AND author = 'user' ORDER BY ordinal DESC LIMIT 20",
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(rusqlite::params![thread_id], |r| r.get::<_, String>(0));
    if let Ok(rows) = rows {
        for row in rows.flatten() {
            if let Ok(v) = serde_json::from_str::<Value>(&row) {
                if let Some(id) = v
                    .get("senderMember")
                    .and_then(|s| s.get("id"))
                    .and_then(|x| x.as_str())
                {
                    if !id.is_empty() && id.len() <= 128 {
                        return Ok(id.to_string());
                    }
                }
            }
        }
    }
    Ok("local-user".to_string())
}

fn openbot_read_state_record(
    conn: &rusqlite::Connection,
    thread_id: &str,
    member_id: &str,
) -> Result<alloyscript::Object, String> {
    let through: Option<String> = conn
        .query_row(
            "SELECT through_message_id FROM projection_thread_reads WHERE thread_id = ?1 AND member_id = ?2",
            rusqlite::params![thread_id, member_id],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    let through_ordinal: i64 = match &through {
        Some(tid) => conn
            .query_row(
                "SELECT ordinal FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
                rusqlite::params![thread_id, tid],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(-1),
        None => -1,
    };
    let unread_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM projection_thread_messages WHERE thread_id = ?1 AND author <> 'user' AND ordinal > ?2",
            rusqlite::params![thread_id, through_ordinal],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let first_unread: Option<String> = conn
        .query_row(
            "SELECT message_id FROM projection_thread_messages WHERE thread_id = ?1 AND author <> 'user' AND ordinal > ?2 ORDER BY ordinal ASC LIMIT 1",
            rusqlite::params![thread_id, through_ordinal],
            |r| r.get(0),
        )
        .ok();
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert("unreadCount".into(), alloyscript::Object::Int(unread_count));
    rec.insert(
        "firstUnreadMessageId".into(),
        first_unread
            .map(alloyscript::Object::Str)
            .unwrap_or(alloyscript::Object::Null),
    );
    rec.insert(
        "throughMessageId".into(),
        through
            .map(alloyscript::Object::Str)
            .unwrap_or(alloyscript::Object::Null),
    );
    Ok(alloyscript::Object::Record(rec))
}

fn openbot_thread_for_agent(
    conn: &rusqlite::Connection,
    agent_id: &str,
) -> Result<String, String> {
    let agent_json: String = conn
        .query_row(
            "SELECT agent_json FROM projection_agents WHERE agent_id = ?1",
            rusqlite::params![agent_id],
            |r| r.get(0),
        )
        .map_err(|_| format!("agent not found: {}", agent_id))?;
    let obj: Value = serde_json::from_str(&agent_json).unwrap_or(Value::Null);
    Ok(obj
        .get("threadId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("openbot-thread-{}", agent_id)))
}

fn openbot_mark_read(
    agent_id: &str,
    message_id: Option<&str>,
    unread: bool,
) -> Result<alloyscript::Object, String> {
    openbot_write_gate().map_err(|e| e.to_string())?;
    let db_path = openbot_db_path();
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<alloyscript::Object, String> {
        let schema_version: i64 = conn.query_row(
            "SELECT COALESCE(MAX(version), -1) FROM schema_migrations",
            [],
            |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if schema_version != 73 {
            return Err(format!(
                "unsupported OpenBot schema version {} (port pinned to 73)",
                schema_version
            ));
        }
        let thread_id = openbot_thread_for_agent(&conn, agent_id).map_err(|e| e.to_string())?;
        let member_id = openbot_member_for_thread(&conn, &thread_id).map_err(|e| e.to_string())?;
        let (_, now) = now_iso_ms();
        let through: Option<String> = if unread {
            let from_id = message_id.unwrap_or("");
            let from_ord: Option<i64> = conn
                .query_row(
                    "SELECT ordinal FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
                    rusqlite::params![thread_id, from_id],
                    |r| r.get(0),
                )
                .ok();
            match from_ord {
                Some(ord) => conn
                    .query_row(
                        "SELECT message_id FROM projection_thread_messages WHERE thread_id = ?1 AND ordinal < ?2 ORDER BY ordinal DESC LIMIT 1",
                        rusqlite::params![thread_id, ord],
                        |r| r.get(0),
                    )
                    .ok(),
                None => None,
            }
        } else {
            match message_id {
                Some(mid) if !mid.is_empty() => Some(mid.to_string()),
                _ => conn
                    .query_row(
                        "SELECT message_id FROM projection_thread_messages WHERE thread_id = ?1 ORDER BY ordinal DESC LIMIT 1",
                        rusqlite::params![thread_id],
                        |r| r.get(0),
                    )
                    .ok(),
            }
        };
        conn.execute(
            "INSERT INTO projection_thread_reads (thread_id, member_id, through_message_id, updated_at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(thread_id, member_id) DO UPDATE SET through_message_id = excluded.through_message_id, updated_at = excluded.updated_at",
            rusqlite::params![thread_id, member_id, through, now],
        ).map_err(|e| e.to_string())?;
        openbot_read_state_record(&conn, &thread_id, &member_id)
    })();
    match result {
        Ok(v) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| e.to_string())?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn openbot_read_states() -> Result<alloyscript::Object, String> {
    let db_path = openbot_db_path();
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    let mut stmt = conn.prepare(
        "SELECT a.agent_id, t.thread_id FROM projection_agents a JOIN projection_threads t ON t.agent_id = a.agent_id ORDER BY a.sort_order",
    ).map_err(|e| e.to_string())?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    drop(stmt);
    let mut out: Vec<alloyscript::Object> = Vec::new();
    for (agent_id, thread_id) in rows {
        let member_id = openbot_member_for_thread(&conn, &thread_id)
            .unwrap_or_else(|_| "local-user".to_string());
        if let Ok(state) = openbot_read_state_record(&conn, &thread_id, &member_id) {
            if let alloyscript::Object::Record(mut rec) = state {
                rec.insert(
                    "agentId".into(),
                    alloyscript::Object::Str(agent_id),
                );
                out.push(alloyscript::Object::Record(rec));
            }
        }
    }
    Ok(alloyscript::Object::Array(out))
}

fn path_under_openbot_config(path: &str) -> bool {
    if path.split('/').any(|seg| seg == "..") {
        return false;
    }
    let cfg = openbot_config_dir();
    std::path::Path::new(path).starts_with(&cfg)
}

/// OpenCode model catalog via the local OpenCode server, fetched
/// in-daemon (credentials never enter argv or AlloyScript strings).
/// URL host must be loopback. Returns [{id, provider}] for
/// text-output models.
fn opencode_catalog() -> Result<alloyscript::Object, String> {
    let svc_path = std::env::var("PHOTON_OPENCODE_SERVICE_JSON").unwrap_or_else(|_| {
        format!(
            "{}/.local/state/opencode/service.json",
            std::env::var("HOME").unwrap_or_default()
        )
    });
    let text = std::fs::read_to_string(&svc_path)
        .map_err(|e| format!("read {}: {}", svc_path, e))?;
    let svc: Value =
        serde_json::from_str(&text).map_err(|e| format!("parse service.json: {}", e))?;
    let url = svc
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "service.json: missing url".to_string())?
        .trim_end_matches('/')
        .to_string();
    let password = svc
        .get("password")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "service.json: missing password".to_string()).map_err(|e| e.to_string())?;
    let authority = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "service url must be http(s)".to_string())?
        .split('/')
        .next()
        .unwrap_or("");
    let host = authority
        .strip_prefix('[')
        .map(|h| h.split(']').next().unwrap_or(h))
        .unwrap_or_else(|| authority.split(':').next().unwrap_or(authority));
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return Err(format!("opencode service url host is not loopback: {}", host));
    }
    let auth = format!(
        "Basic {}",
        base64_encode_bytes(format!("opencode:{}", password).as_bytes())
    );
    use std::io::Read;
    let resp = ureq::get(&format!("{}/api/model", url))
        .set("Authorization", &auth)
        .timeout(std::time::Duration::from_secs(15))
        .call()
        .map_err(|e| format!("opencode catalog fetch: {}", e))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("opencode catalog read: {}", e))?;
    let parsed: Value =
        serde_json::from_str(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("opencode catalog JSON: {}", e))?;
    let items = if let Some(arr) = parsed.as_array() {
        arr.clone()
    } else {
        parsed
            .get("data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let mut out: Vec<alloyscript::Object> = Vec::new();
    for item in &items {
        let is_text = item
            .get("capabilities")
            .and_then(|c| c.get("output"))
            .and_then(|o| o.as_array())
            .map(|arr| arr.iter().any(|v| v.as_str() == Some("text")))
            .unwrap_or(false);
        if !is_text {
            continue;
        }
        let id = item
            .get("modelID")
            .or_else(|| item.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let provider = item
            .get("providerID")
            .and_then(|v| v.as_str())
            .unwrap_or("opencode");
        let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
        rec.insert("id".into(), alloyscript::Object::Str(id.to_string()));
        rec.insert(
            "provider".into(),
            alloyscript::Object::Str(provider.to_string()),
        );
        out.push(alloyscript::Object::Record(rec));
        if out.len() >= 400 {
            break;
        }
    }
    Ok(alloyscript::Object::Array(out))
}

fn openbot_write_conn() -> Result<rusqlite::Connection, String> {
    let db_path = openbot_db_path();
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn openbot_check_pin(conn: &rusqlite::Connection) -> Result<(), String> {
    let schema_version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), -1) FROM schema_migrations",
        [],
        |r| r.get(0),
    ).map_err(|e| e.to_string())?;
    if schema_version != 73 {
        return Err(format!(
            "unsupported OpenBot schema version {} (port pinned to 73)",
            schema_version
        ));
    }
    Ok(())
}

fn openbot_react(
    agent_id: &str,
    message_id: &str,
    emoji: Option<&str>,
) -> Result<alloyscript::Object, String> {
    openbot_write_gate().map_err(|e| e.to_string())?;
    let conn = openbot_write_conn().map_err(|e| e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<alloyscript::Object, String> {
        openbot_check_pin(&conn).map_err(|e| e.to_string())?;
        let thread_id = openbot_thread_for_agent(&conn, agent_id).map_err(|e| e.to_string())?;
        let msg_json: String = conn
            .query_row(
                "SELECT message_json FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
                rusqlite::params![thread_id, message_id],
                |r| r.get(0),
            )
            .map_err(|_| format!("message not found: {}", message_id))?;
        let mut obj: Value =
            serde_json::from_str(&msg_json).map_err(|e| format!("message json: {}", e))?;
        let mut reactions: Vec<Value> = obj
            .get("reactions")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        reactions.retain(|r| {
            r.get("actor").and_then(|a| a.get("kind")).and_then(|k| k.as_str()) != Some("user")
        });
        let reaction_value = match emoji {
            Some(e) if !e.is_empty() => {
                reactions.push(serde_json::json!({"emoji": e, "actor": {"kind": "user"}}));
                Value::String(e.to_string())
            }
            _ => Value::Null,
        };
        if let Some(map) = obj.as_object_mut() {
            map.insert("reactions".into(), Value::Array(reactions));
            map.insert("reaction".into(), reaction_value);
        }
        let (_, now) = now_iso_ms();
        conn.execute(
            "UPDATE projection_thread_messages SET message_json = ?1 WHERE thread_id = ?2 AND message_id = ?3",
            rusqlite::params![obj.to_string(), thread_id, message_id],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM projection_reactions WHERE agent_id = ?1 AND message_id = ?2 AND actor_kind = 'user'",
            rusqlite::params![agent_id, message_id],
        ).map_err(|e| e.to_string())?;
        if let Some(e) = emoji.filter(|e| !e.is_empty()) {
            let max_seq: i64 = conn.query_row(
                "SELECT COALESCE(MAX(sequence), 0) FROM orchestration_events",
                [],
                |r| r.get(0),
            ).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO projection_reactions (agent_id, message_id, emoji, actor_kind, actor_agent_id, updated_at, last_event_sequence) VALUES (?1, ?2, ?3, 'user', '', ?4, ?5)",
                rusqlite::params![agent_id, message_id, e, now, max_seq],
            ).map_err(|e| e.to_string())?;
        }
        Ok(alloyscript::Object::Bool(true))
    })();
    match result {
        Ok(v) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| e.to_string())?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn openbot_delete_message(
    agent_id: &str,
    message_id: &str,
) -> Result<alloyscript::Object, String> {
    openbot_write_gate().map_err(|e| e.to_string())?;
    let conn = openbot_write_conn().map_err(|e| e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<alloyscript::Object, String> {
        openbot_check_pin(&conn).map_err(|e| e.to_string())?;
        let thread_id = openbot_thread_for_agent(&conn, agent_id).map_err(|e| e.to_string())?;
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
            rusqlite::params![thread_id, message_id],
            |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if exists == 0 {
            return Err(format!("message not found: {}", message_id));
        }
        let (_, now) = now_iso_ms();
        conn.execute(
            "INSERT OR IGNORE INTO projection_deleted_thread_messages (thread_id, message_id, deleted_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![thread_id, message_id, now],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM projection_reactions WHERE agent_id = ?1 AND message_id = ?2",
            rusqlite::params![agent_id, message_id],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM projection_pinned_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
            rusqlite::params![thread_id, message_id],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
            rusqlite::params![thread_id, message_id],
        ).map_err(|e| e.to_string())?;
        Ok(alloyscript::Object::Bool(true))
    })();
    match result {
        Ok(v) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| e.to_string())?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn openbot_set_pinned(
    agent_id: &str,
    message_id: &str,
    pinned: bool,
) -> Result<alloyscript::Object, String> {
    openbot_write_gate().map_err(|e| e.to_string())?;
    let conn = openbot_write_conn().map_err(|e| e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = (|| -> Result<alloyscript::Object, String> {
        openbot_check_pin(&conn).map_err(|e| e.to_string())?;
        let thread_id = openbot_thread_for_agent(&conn, agent_id).map_err(|e| e.to_string())?;
        if pinned {
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
                rusqlite::params![thread_id, message_id],
                |r| r.get(0),
            ).map_err(|e| e.to_string())?;
            if exists == 0 {
                return Err(format!("message not found: {}", message_id));
            }
            // Pinner identity: latest user senderMember in thread,
            // else both-null person pin (schema CHECK allows pairs).
            let (pinner_id, pinner_name): (Option<String>, Option<String>) = {
                let mut found = (None, None);
                let mut stmt = conn.prepare(
                    "SELECT message_json FROM projection_thread_messages WHERE thread_id = ?1 AND author = 'user' ORDER BY ordinal DESC LIMIT 20",
                ).map_err(|e| e.to_string())?;
                if let Ok(rows) =
                    stmt.query_map(rusqlite::params![thread_id], |r| r.get::<_, String>(0))
                {
                    for row in rows.flatten() {
                        if let Ok(v) = serde_json::from_str::<Value>(&row) {
                            if let Some(sm) = v.get("senderMember") {
                                let id = sm.get("id").and_then(|x| x.as_str()).unwrap_or("");
                                let name = sm.get("name").and_then(|x| x.as_str()).unwrap_or("");
                                if !id.is_empty() && !name.is_empty() {
                                    found = (Some(id.to_string()), Some(name.to_string()));
                                    break;
                                }
                            }
                        }
                    }
                }
                found
            };
            let (_, now) = now_iso_ms();
            conn.execute(
                "INSERT INTO projection_pinned_thread_messages (thread_id, message_id, pinned_at, pinned_by_kind, pinned_by_id, pinned_by_name) VALUES (?1, ?2, ?3, 'person', ?4, ?5) ON CONFLICT(thread_id, message_id) DO UPDATE SET pinned_at = excluded.pinned_at, pinned_by_id = excluded.pinned_by_id, pinned_by_name = excluded.pinned_by_name",
                rusqlite::params![thread_id, message_id, now, pinner_id, pinner_name],
            ).map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "DELETE FROM projection_pinned_thread_messages WHERE thread_id = ?1 AND message_id = ?2",
                rusqlite::params![thread_id, message_id],
            ).map_err(|e| e.to_string())?;
        }
        Ok(alloyscript::Object::Bool(true))
    })();
    match result {
        Ok(v) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| e.to_string())?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn openbot_pinned(agent_id: &str) -> Result<alloyscript::Object, String> {
    let db_path = openbot_db_path();
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    let thread_id = openbot_thread_for_agent(&conn, agent_id).map_err(|e| e.to_string())?;
    let thread_title: Option<String> = conn
        .query_row(
            "SELECT title FROM projection_threads WHERE thread_id = ?1",
            rusqlite::params![thread_id],
            |r| r.get(0),
        )
        .ok();
    let mut stmt = conn.prepare(
        "SELECT p.message_id, p.pinned_at, p.pinned_by_kind, p.pinned_by_id, p.pinned_by_name, m.author, m.message_json FROM projection_pinned_thread_messages p JOIN projection_thread_messages m ON m.thread_id = p.thread_id AND m.message_id = p.message_id WHERE p.thread_id = ?1 ORDER BY p.pinned_at ASC",
    ).map_err(|e| e.to_string())?;
    let rows = stmt.query_map(rusqlite::params![thread_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
        ))
    }).map_err(|e| e.to_string())?;
    let mut out: Vec<alloyscript::Object> = Vec::new();
    for row in rows.flatten() {
        let (message_id, pinned_at, pinner_kind, pinner_id, pinner_name, author, msg_json) = row;
        let msg: Value = serde_json::from_str(&msg_json).unwrap_or(Value::Null);
        let sender = msg.get("senderMember").cloned().unwrap_or(Value::Null);
        let sender_agent = msg
            .get("senderAgentId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let pinned_by = if pinner_kind == "agent" {
            serde_json::json!({"kind": "agent", "agentId": pinner_id.clone().unwrap_or_default()})
        } else {
            let sender_val = match (&pinner_id, &pinner_name) {
                (Some(id), Some(name)) => {
                    serde_json::json!({"id": id, "name": name})
                }
                _ => Value::Null,
            };
            serde_json::json!({"kind": "person", "sender": sender_val})
        };
        let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
        rec.insert(
            "messageId".into(),
            alloyscript::Object::Str(message_id),
        );
        rec.insert("taskId".into(), alloyscript::Object::Null);
        rec.insert(
            "threadTitle".into(),
            thread_title
                .clone()
                .map(alloyscript::Object::Str)
                .unwrap_or(alloyscript::Object::Null),
        );
        rec.insert("pinnedAt".into(), alloyscript::Object::Str(pinned_at));
        rec.insert(
            "pinnedBy".into(),
            AlloyscriptValue::from_json_value(pinned_by.clone()),
        );
        rec.insert(
            "author".into(),
            alloyscript::Object::Str(
                if author == "user" { "user".into() } else { "agent".into() },
            ),
        );
        rec.insert(
            "sender".into(),
            AlloyscriptValue::from_json_value(sender.clone()),
        );
        rec.insert(
            "senderAgentId".into(),
            sender_agent
                .map(alloyscript::Object::Str)
                .unwrap_or(alloyscript::Object::Null),
        );
        rec.insert(
            "createdAt".into(),
            alloyscript::Object::Str(
                msg.get("createdAt")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            ),
        );
        let text_full = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
        rec.insert(
            "text".into(),
            alloyscript::Object::Str(text_full.chars().take(1000).collect()),
        );
        out.push(alloyscript::Object::Record(rec));
    }
    Ok(alloyscript::Object::Array(out))
}

#[allow(dead_code)]
struct AlloyscriptValue(alloyscript::Object);
impl AlloyscriptValue {
    fn from_json_value(v: Value) -> alloyscript::Object {
        match v {
            Value::Null => alloyscript::Object::Null,
            Value::Bool(b) => alloyscript::Object::Bool(b),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    alloyscript::Object::Int(i)
                } else {
                    alloyscript::Object::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            Value::String(s) => alloyscript::Object::Str(s),
            Value::Array(items) => alloyscript::Object::Array(
                items.into_iter().map(Self::from_json_value).collect(),
            ),
            Value::Object(map) => alloyscript::Object::Record(
                map.into_iter()
                    .map(|(k, v)| (k, Self::from_json_value(v)))
                    .collect(),
            ),
        }
    }
}

fn render_session_spawn() -> Result<RenderSession, String> {
    let helper = webkit_helper_path()
        .ok_or_else(|| "webkit-render.py not found (set PHOTON_WEBKIT_HELPER)".to_string())?;
    // Always xvfb-run: direct DISPLAY=:0 Gtk snapshot segfaults in
    // this WebKitGTK build (proven); xvfb is slower but reliable.
    let mut cmd = std::process::Command::new("xvfb-run");
    cmd.arg("-a").arg("python3").arg(&helper).arg("--serve");
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("spawn render session: {}", e))?;
    let stdin = child.stdin.take().ok_or("render session stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("render session stdout unavailable")?;
    Ok(RenderSession {
        child,
        stdin,
        reader: std::io::BufReader::new(stdout),
        loaded_url: String::new(),
    })
}

fn render_session_exchange(
    session: &mut RenderSession,
    request: &Value,
) -> Result<Value, String> {
    use std::io::{BufRead, Write};
    writeln!(session.stdin, "{}", request.to_string())
        .map_err(|e| format!("render session write: {}", e))?;
    session
        .stdin
        .flush()
        .map_err(|e| format!("render session flush: {}", e))?;
    // Skip non-JSON noise lines (GTK/EGL warnings can reach stdout
    // under xvfb) until the helper's JSON response line arrives.
    for _ in 0..50 {
        let mut line = String::new();
        let n = session
            .reader
            .read_line(&mut line)
            .map_err(|e| format!("render session read: {}", e))?;
        if n == 0 {
            return Err("render session produced no response (EOF)".to_string());
        }
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            return Ok(v);
        }
    }
    Err("render session produced no JSON response".to_string())
}

/// Screenshot via the persistent render session (spawns on demand,
/// reloads only when the URL changes). Returns (bytes, width, height).
fn render_session_shot(
    ctx: &Arc<Ctx>,
    url: &str,
    format: &str,
) -> Result<(Vec<u8>, i64, i64), String> {
    let mut guard = ctx.render_session.lock().unwrap();
    if guard.is_none() {
        *guard = Some(render_session_spawn()?);
    }
    let session = guard.as_mut().expect("session just spawned");
    if session.loaded_url != url {
        let resp = render_session_exchange(session, &json!({"op": "load", "url": url}))?;
        if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            if let Some(mut old) = guard.take() {
                let _ = old.child.kill();
            }
            return Err(format!(
                "render load failed: {}",
                resp.get("error").and_then(|v| v.as_str()).unwrap_or("unknown")
            ));
        }
        session.loaded_url = url.to_string();
    }
    let resp = render_session_exchange(session, &json!({"op": "shot", "format": format}))?;
    if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        if let Some(mut old) = guard.take() {
            let _ = old.child.kill();
        }
        return Err(format!(
            "render shot failed: {}",
            resp.get("error").and_then(|v| v.as_str()).unwrap_or("unknown")
        ));
    }
    let b64 = resp
        .get("dataB64")
        .and_then(|v| v.as_str())
        .ok_or("render shot: missing dataB64")?;
    let bytes = base64_decode_bytes(b64).ok_or("render shot: bad base64")?;
    let width = resp.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
    let height = resp.get("height").and_then(|v| v.as_i64()).unwrap_or(0);
    Ok((bytes, width, height))
}

/// Forward one live-view input event (renderer BrowserLiveView
/// `sendLiveViewInput` payload, JSON-encoded by main.as) to the
/// persistent WebKit render session as a JS eval at fractional
/// coordinates. Input has NO tabId (renderer relies on the host's
/// live tab), so the tab comes from ctx.browser_live — the same
/// source the SSE frame loop uses (main.rs SSE live block).
/// Types handled: pointer{down,up,move,wheel}, key{down,up,char},
/// paste, cut. "ack" is a deliberate no-op BEFORE any session work
/// (renderer acks every frame; eval-ing it would serialize a
/// round-trip per frame against render_session_shot).
/// "copy"/"dialog" are Err: copy needs a reply queue back to the
/// renderer (live-view-event "copied" variant, no producer today)
/// and dialog needs WebKit dialog-signal handling in the helper —
/// neither exists; failing loudly beats faking it.
/// `modifiers` (bitmask int) and per-frame `sequence` are ignored:
/// the ALT/CONTROL/META/SHIFT bit values are renderer-internal and
/// synthetic Mouse/KeyboardEvents here carry no modifier state.
fn browser_live_input(ctx: &Arc<Ctx>, input_json: &str) -> Result<alloyscript::Object, String> {
    let input: Value = serde_json::from_str(input_json)
        .map_err(|e| format!("live input: bad json: {}", e))?;
    if input.get("type").and_then(|v| v.as_str()) == Some("ack") {
        return Ok(alloyscript::Object::Bool(true));
    }
    let script = browser_live_input_script(&input)?;
    let Some(script) = script else {
        return Ok(alloyscript::Object::Bool(true));
    };
    let tab_id = ctx
        .browser_live
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "live input: no live tab (start-live-view first)".to_string())?;
    let tab_url = {
        let tabs = ctx.browser_tabs.lock().unwrap();
        tabs.iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.url.clone())
            .ok_or_else(|| "live input: live tab not found".to_string())?
    };
    if tab_url == "about:blank" {
        return Err("live input: live tab is about:blank".to_string());
    }
    let url = browser_guard_url(&tab_url)?;
    // Same spawn/load dance as render_session_shot (lock is held
    // across load+eval so a concurrent shot cannot interleave a
    // second request line into the session protocol).
    let mut guard = ctx.render_session.lock().unwrap();
    if guard.is_none() {
        *guard = Some(render_session_spawn()?);
    }
    let session = guard.as_mut().expect("session just spawned");
    if session.loaded_url != url {
        let resp = render_session_exchange(session, &json!({"op": "load", "url": url}))?;
        if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            if let Some(mut old) = guard.take() {
                let _ = old.child.kill();
            }
            return Err(format!(
                "live input load failed: {}",
                resp.get("error").and_then(|v| v.as_str()).unwrap_or("unknown")
            ));
        }
        session.loaded_url = url.to_string();
    }
    let resp = render_session_exchange(session, &json!({"op": "eval", "script": script}))?;
    if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        if let Some(mut old) = guard.take() {
            let _ = old.child.kill();
        }
        return Err(format!(
            "live input eval failed: {}",
            resp.get("error").and_then(|v| v.as_str()).unwrap_or("unknown")
        ));
    }
    // A click may have navigated the WebKit view; adopt its URI so
    // the next shot does not reload the stale tab URL over it.
    if let Some(u) = resp.get("url").and_then(|v| v.as_str()) {
        if !u.is_empty() {
            session.loaded_url = u.to_string();
        }
    }
    Ok(alloyscript::Object::Bool(true))
}

fn live_input_num(input: &Value, key: &str) -> Result<f64, String> {
    let v = input
        .get(key)
        .and_then(|v| v.as_f64())
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("live input: {} must be a finite number", key))?;
    Ok(v)
}

fn live_input_str(input: &Value, key: &str, max_chars: usize) -> Result<String, String> {
    let s = input
        .get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("live input: {} must be a string", key))?;
    if s.chars().count() > max_chars {
        return Err(format!("live input: {} too long", key));
    }
    Ok(s.to_string())
}

/// Build the eval script for one input, or None for a no-op.
/// All interpolated strings pass through serde_json::to_string
/// (valid JS string literal) or are validated enums/numbers —
/// renderer text is never string-interpolated raw.
fn browser_live_input_script(input: &Value) -> Result<Option<String>, String> {
    let ty = input
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "live input: type must be a string".to_string())?;
    match ty {
        "ack" => Ok(None),
        "pointer" => {
            let action = live_input_str(input, "action", 8)?;
            if !matches!(action.as_str(), "down" | "up" | "move" | "wheel") {
                return Err(format!("live input: bad pointer action {}", action));
            }
            let button = match input.get("button").and_then(|v| v.as_str()) {
                Some("middle") => 1,
                Some("right") => 2,
                _ => 0,
            };
            // Renderer sends fractional 0..1 coords (frame-relative).
            let x = live_input_num(input, "x")?.clamp(0.0, 1.0);
            let y = live_input_num(input, "y")?.clamp(0.0, 1.0);
            let dx = if action == "wheel" {
                live_input_num(input, "deltaX")?.clamp(-100_000.0, 100_000.0)
            } else {
                0.0
            };
            let dy = if action == "wheel" {
                live_input_num(input, "deltaY")?.clamp(-100_000.0, 100_000.0)
            } else {
                0.0
            };
            let tmpl = r#"(()=>{const x=__X__*window.innerWidth,y=__Y__*window.innerHeight;const t=document.elementFromPoint(x,y)||document.body||document.documentElement;const c={bubbles:true,cancelable:true,clientX:x,clientY:y,screenX:x,screenY:y,view:window};const a="__ACTION__";const b=__BUTTON__;if(a==="wheel"){const e=new WheelEvent("wheel",{...c,deltaX:__DX__,deltaY:__DY__});if(!t.dispatchEvent(e))window.scrollBy(__DX__,__DY__);return true;}t.dispatchEvent(new MouseEvent(a==="down"?"mousedown":a==="up"?"mouseup":"mousemove",{...c,button:b,buttons:a==="down"?(b+1):0}));if(a==="down"){try{if(t.focus)t.focus();}catch(_){}}if(a==="up"){try{t.dispatchEvent(new MouseEvent("click",{...c,button:b,buttons:0}));}catch(_){}}return true;})()"#;
            Ok(Some(
                tmpl.replace("__X__", &x.to_string())
                    .replace("__Y__", &y.to_string())
                    .replace("__ACTION__", &action)
                    .replace("__BUTTON__", &button.to_string())
                    .replace("__DX__", &dx.to_string())
                    .replace("__DY__", &dy.to_string()),
            ))
        }
        "key" | "paste" | "cut" => {
            // char/paste/cut insert into the focused editable.
            // Synthetic KeyboardEvent alone does NOT produce text
            // insertion in WebKit (untrusted), hence setRangeText /
            // execCommand below. down/up only dispatch the event
            // (default actions like form submit on Enter will NOT
            // fire — documented limitation, not faked).
            let action = if ty == "key" {
                let a = live_input_str(input, "action", 8)?;
                if !matches!(a.as_str(), "down" | "up" | "char") {
                    return Err(format!("live input: bad key action {}", a));
                }
                a
            } else {
                ty.to_string()
            };
            let key_s = if ty == "key" {
                live_input_str(input, "key", 64)?
            } else {
                String::new()
            };
            let code_s = if ty == "key" {
                input
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .chars()
                    .take(64)
                    .collect::<String>()
            } else {
                String::new()
            };
            let text_s = if action == "char" {
                // Renderer char sends text=key; fall back to key.
                match input.get("text").and_then(|v| v.as_str()) {
                    Some(t) => {
                        if t.chars().count() > 128 {
                            return Err("live input: char text too long".to_string());
                        }
                        t.to_string()
                    }
                    None => key_s.clone(),
                }
            } else if action == "paste" || action == "cut" {
                live_input_str(input, "text", 100_000)?
            } else {
                String::new()
            };
            let tmpl = r#"(()=>{const a=document.activeElement||document.body;const km={key:__KEY__,code:__CODE__,bubbles:true,cancelable:true,view:window};const act="__ACTION__";const text=__TEXT__;const ins=()=>{const el=a;try{if(el&&(el.tagName==="INPUT"||el.tagName==="TEXTAREA")&&typeof el.setRangeText==="function"){const s=typeof el.selectionStart==="number"?el.selectionStart:el.value.length;const e=typeof el.selectionEnd==="number"?el.selectionEnd:s;if(el.focus)el.focus();el.setRangeText(text,s,e,"end");el.dispatchEvent(new Event("input",{bubbles:true}));el.dispatchEvent(new Event("change",{bubbles:true}));return true;}if(el&&el.isContentEditable){return !!document.execCommand("insertText",false,text);}}catch(_){}return false;};if(act==="char"||act==="paste"||act==="cut"){a.dispatchEvent(new KeyboardEvent("keydown",km));const r=ins();a.dispatchEvent(new KeyboardEvent("keyup",km));return r;}a.dispatchEvent(new KeyboardEvent(act==="up"?"keyup":"keydown",km));return true;})()"#;
            Ok(Some(
                tmpl.replace("__KEY__", &serde_json::to_string(&key_s).map_err(|e| e.to_string())?)
                    .replace("__CODE__", &serde_json::to_string(&code_s).map_err(|e| e.to_string())?)
                    .replace("__ACTION__", &action)
                    .replace("__TEXT__", &serde_json::to_string(&text_s).map_err(|e| e.to_string())?),
            ))
        }
        "copy" | "dialog" => Err(format!(
            "live input: {} not forwarded (needs SSE reply queue / WebKit dialog handling)",
            ty
        )),
        other => Err(format!("live input: unknown type {}", other)),
    }
}


/// Unified bounded DB writes (Phase 2, B+E specs merged): single
/// INSERT/UPDATE/DELETE statement, allowlisted target tables,
/// bound params only. Validation rejects multi-statement/comment/
/// quote smuggling and placeholder/param mismatches. Writes honor
/// openbot_write_gate() (strict env refuses while Electron runs) —
/// callers rely on stopped-app coherence + CAS, same posture as
/// photon.openbot.send/react.
fn db_write_validate(
    sql: &str,
    params: &[alloyscript::Object],
) -> Result<String, String> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() || trimmed.chars().count() > 16384 {
        return Err("db_write: sql must be non-empty and <=16384 chars".to_string());
    }
    if trimmed.contains(';')
        || trimmed.contains("--")
        || trimmed.contains("/*")
        || trimmed.contains('"')
        || trimmed.contains('`')
        || trimmed.contains('[')
    {
        return Err("db_write: sql denied characters (; -- /* \" ` [)".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("insert into ")
        .or_else(|| lower.strip_prefix("update "))
        .or_else(|| lower.strip_prefix("delete from "))
        .ok_or_else(|| "db_write: only INSERT/UPDATE/DELETE allowed".to_string())?;
    let table: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    const ALLOWED: &[&str] = &[
        "workflows",
        "workflow_nodes",
        "workflow_edges",
        "workflow_versions",
        "workflow_triggers",
        "projection_agent_memories",
        "agent_memory_selections",
        "projection_channel_memories",
        "routine_result_destinations",
    ];
    if !ALLOWED.contains(&table.as_str()) {
        return Err(format!("db_write: table {} not allowlisted", table));
    }
    let bytes = trimmed.as_bytes();
    let mut seen = vec![false; params.len() + 1];
    let mut positional = 0usize;
    let mut used_any = false;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'?' {
            used_any = true;
            positional += 1;
            let mut j = i + 1;
            let mut num = String::new();
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                num.push(bytes[j] as char);
                j += 1;
            }
            let idx = if num.is_empty() {
                positional
            } else {
                num.parse::<usize>().unwrap_or(0)
            };
            if idx == 0 || idx > params.len() {
                return Err("db_write: placeholder index out of range".to_string());
            }
            seen[idx] = true;
            i = j;
        } else {
            i += 1;
        }
    }
    if params.is_empty() && used_any {
        return Err("db_write: placeholders without params".to_string());
    }
    if !params.is_empty() && seen.iter().skip(1).any(|b| !*b) {
        return Err("db_write: placeholder/param mismatch".to_string());
    }
    Ok(trimmed.to_string())
}

fn db_write_params(
    params: &[alloyscript::Object],
) -> Result<Vec<rusqlite::types::Value>, String> {
    use alloyscript::Object as O;
    params
        .iter()
        .map(|p| match p {
            O::Null => Ok(rusqlite::types::Value::Null),
            O::Bool(b) => Ok(rusqlite::types::Value::Integer(i64::from(*b))),
            O::Int(n) => Ok(rusqlite::types::Value::Integer(*n)),
            O::Float(f) => Ok(rusqlite::types::Value::Real(*f)),
            O::Str(s) => Ok(rusqlite::types::Value::Text(s.clone())),
            _ => Err(
                "db_write: params must be string/int/bool/null/float".to_string(),
            ),
        })
        .collect()
}

fn sqlite_write(
    path: &str,
    sql: &str,
    params: &[alloyscript::Object],
) -> Result<alloyscript::Object, String> {
    openbot_write_gate()?;
    let sql = db_write_validate(sql, params)?;
    let bound = db_write_params(params)?;
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| format!("sqlite open {}: {}", path, e))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "busy_timeout", 5000)
        .map_err(|e| e.to_string())?;
    let n = conn
        .execute(&sql, rusqlite::params_from_iter(bound))
        .map_err(|e| format!("sqlite write: {}", e))?;
    Ok(alloyscript::Object::Int(n as i64))
}

fn openbot_db_write(
    sql: &str,
    params: &[alloyscript::Object],
) -> Result<alloyscript::Object, String> {
    let sql = db_write_validate(sql, params)?;
    openbot_write_gate()?;
    let conn = openbot_write_conn()?;
    openbot_check_pin(&conn)?;
    let bound = db_write_params(params)?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let result = conn
        .execute(&sql, rusqlite::params_from_iter(bound))
        .map_err(|e| e.to_string());
    match result {
        Ok(n) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok(alloyscript::Object::Int(n as i64))
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

fn path_under_openbot_home(path: &str) -> bool {
    if path.split('/').any(|seg| seg == "..") {
        return false;
    }
    let home = openbot_home_dir();
    std::path::Path::new(path).starts_with(&home)
}

/// True when `path` (canonicalized, resolving symlinks; parent-dir
/// canonicalization when the final component does not exist yet)
/// lands under the canonicalized `root`. Lexical `..`/prefix checks
/// alone are symlink-escapable — this is the post-resolution check
/// (security review F4/F8).
fn canonical_path_under(path: &str, root: &str) -> bool {
    let root_canon = match std::fs::canonicalize(root) {
        Ok(p) => p,
        Err(_) => return false,
    };
    let p = std::path::Path::new(path);
    let target_canon = match std::fs::canonicalize(p) {
        Ok(c) => c,
        Err(_) => {
            let (Some(parent), Some(file_name)) = (p.parent(), p.file_name()) else {
                return false;
            };
            match std::fs::canonicalize(parent) {
                Ok(pc) => pc.join(file_name),
                Err(_) => return false,
            }
        }
    };
    target_canon.starts_with(&root_canon)
}

fn fs_list(path: &str, privileged: bool) -> Result<alloyscript::Object, String> {
    let canon = std::fs::canonicalize(path).map_err(|e| format!("list {}: {}", path, e))?;
    if !privileged && !canon.starts_with(std::fs::canonicalize(openbot_home_dir()).map_err(|e| format!("list {}: {}", path, e))?) {
        return Err(format!(
            "photon.fs.list denied outside OpenBot home in unprivileged context: {}",
            path
        ));
    }
    let mut entries: Vec<alloyscript::Object> = Vec::new();
    let mut names: Vec<(String, bool, String, i64, i64)> = Vec::new();
    let rd = std::fs::read_dir(&canon).map_err(|e| format!("list {}: {}", path, e))?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let p = entry.path().to_string_lossy().into_owned();
        let (size, modified_at) = match entry.metadata() {
            Ok(m) => {
                let sz = m.len() as i64;
                let mt = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                (sz, mt)
            }
            Err(_) => (0, 0),
        };
        names.push((name, is_dir, p, size, modified_at));
    }
    names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (name, is_dir, p, size, modified_at) in names.into_iter().take(500) {
        let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
        rec.insert("name".into(), alloyscript::Object::Str(name));
        rec.insert("path".into(), alloyscript::Object::Str(p));
        rec.insert("isDirectory".into(), alloyscript::Object::Bool(is_dir));
        rec.insert("size".into(), alloyscript::Object::Int(size));
        rec.insert("modifiedAt".into(), alloyscript::Object::Int(modified_at));
        entries.push(alloyscript::Object::Record(rec));
    }
    Ok(alloyscript::Object::Array(entries))
}

/// Binary read for file previews: returns {base64, size, truncated}.
/// AlloyScript has no bytes type, so bytes travel as base64 inside a
/// {__u8b64: "..."} record that photon-bridge.js revives to a real
/// Uint8Array on the response path (renderer guards require it).
fn fs_read_bytes(
    path: &str,
    max_bytes: Option<i64>,
    privileged: bool,
) -> Result<alloyscript::Object, String> {
    if !privileged
        && !canonical_path_under(path, &openbot_config_dir())
        && !canonical_path_under(path, &openbot_home_dir())
    {
        return Err(format!(
            "photon.fs.read_bytes denied outside OpenBot config/home dirs in unprivileged context: {}",
            path
        ));
    }
    const HARD_CAP: i64 = 16_777_216;
    let cap = max_bytes
        .unwrap_or(5_000_000)
        .clamp(0, HARD_CAP) as usize;
    let data = std::fs::read(path).map_err(|e| format!("read {}: {}", path, e))?;
    let total = data.len();
    let truncated = total > cap;
    let slice = if truncated { &data[..cap] } else { &data[..] };
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert(
        "base64".into(),
        alloyscript::Object::Str(base64_encode_bytes(slice)),
    );
    rec.insert("size".into(), alloyscript::Object::Int(total as i64));
    rec.insert("truncated".into(), alloyscript::Object::Bool(truncated));
    Ok(alloyscript::Object::Record(rec))
}

/// Agent workspace from the DB, canonicalized and confined to the
/// OpenBot home tree. `workspacePath` is DB data — never trusted
/// verbatim (security review F2: a spoofed row must not turn
/// instructions read/write into an arbitrary-file primitive).
fn openbot_workspace_for_agent(
    conn: &rusqlite::Connection,
    agent_id: &str,
) -> Result<std::path::PathBuf, String> {
    let agent_json: String = conn
        .query_row(
            "SELECT agent_json FROM projection_agents WHERE agent_id = ?1",
            rusqlite::params![agent_id],
            |r| r.get(0),
        )
        .map_err(|_| format!("agent not found: {}", agent_id))?;
    let obj: Value = serde_json::from_str(&agent_json).unwrap_or(Value::Null);
    let raw = obj
        .get("workspacePath")
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("agent {} has no workspacePath", agent_id))?;
    let home_canon = std::fs::canonicalize(openbot_home_dir())
        .map_err(|e| format!("openbot home: {}", e))?;
    let ws_canon = std::fs::canonicalize(raw)
        .map_err(|e| format!("workspace {}: {}", raw, e))?;
    if !ws_canon.starts_with(&home_canon) {
        return Err(format!(
            "workspace {} denied outside OpenBot home: {}",
            agent_id, raw
        ));
    }
    Ok(ws_canon)
}

fn instructions_record(exists: bool, text: &str) -> alloyscript::Object {
    let mut rec: BTreeMap<String, alloyscript::Object> = BTreeMap::new();
    rec.insert(
        "fileName".into(),
        alloyscript::Object::Str("AGENTS.md".to_string()),
    );
    rec.insert("exists".into(), alloyscript::Object::Bool(exists));
    rec.insert(
        "text".into(),
        alloyscript::Object::Str(text.chars().take(100_000).collect()),
    );
    alloyscript::Object::Record(rec)
}

fn openbot_read_instructions(agent_id: &str) -> Result<alloyscript::Object, String> {
    let db_path = openbot_db_path();
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    let workspace = match openbot_workspace_for_agent(&conn, agent_id) {
        Ok(w) => w,
        Err(e) => {
            // Missing workspace dir reads as "no instructions file";
            // confinement/agent errors stay visible.
            if e.contains("workspace ") && e.contains(": ") && !e.contains("denied") {
                return Ok(instructions_record(false, ""));
            }
            return Err(e);
        }
    };
    let file = workspace.join("AGENTS.md");
    match std::fs::read_to_string(&file) {
        Ok(text) => Ok(instructions_record(true, &text)),
        Err(_) => Ok(instructions_record(false, "")),
    }
}

fn openbot_write_instructions(
    agent_id: &str,
    text: &str,
) -> Result<alloyscript::Object, String> {
    openbot_write_gate()?;
    // Read path truncates at 100k chars in instructions_record —
    // reject oversize writes instead of silently losing the tail
    // on round-trip (security review F5/F7).
    if text.chars().count() > 100_000 {
        return Err("instructions text exceeds 100000 characters".to_string());
    }
    let db_path = openbot_db_path();
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| format!("open db {}: {}", db_path, e))?;
    let workspace = openbot_workspace_for_agent(&conn, agent_id)?;
    let file = workspace.join("AGENTS.md");
    // Atomic replace (temp + rename in the same directory): a plain
    // truncate-then-write can leave a torn AGENTS.md if interrupted.
    let tmp = workspace.join(format!(".AGENTS.md.photon-tmp-{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {}", tmp.display(), e))?;
    if let Err(e) = std::fs::rename(&tmp, &file) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {}", file.display(), e));
    }
    Ok(instructions_record(true, text))
}

fn max_working() -> usize {
    std::env::var("PHOTON_MAX_WORKING")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3usize)
        .max(1)
}

fn send_prompt(session_id: &str, body: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let text = value
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if text.trim().is_empty() {
        return (
            400,
            "application/json",
            json!({ "error": "text is required" }).to_string(),
        );
    }
    let session = match ctx.store.get_session(session_id) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return (
                404,
                "application/json",
                json!({ "error": "session not found" }).to_string(),
            )
        }
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    let running = ctx
        .store
        .list_sessions()
        .map(|sessions| sessions.iter().filter(|s| s.state == SessionState::Running).count())
        .unwrap_or(0);
    if running >= max_working() {
        return (
            429,
            "application/json",
            json!({ "error": format!("too many working sessions (max {}); stop one first", max_working()) }).to_string(),
        );
    }
    let mut envs: Vec<(String, String)> = Vec::new();
    if let Some(mode) = value.get("env_mode").and_then(|v| v.as_str()) {
        envs.push(("FAKE_AGENT_MODE".to_string(), mode.to_string()));
    }
    match spawn_prompt(ctx, &session, &text, &envs) {
        Ok(pid) => (
            202,
            "application/json",
            json!({ "session_id": session_id, "pid": pid, "state": "running" }).to_string(),
        ),
        Err(e) => {
            let _ = ctx.store.set_state(session_id, SessionState::Error);
            let _ = ctx.store.append_event(session_id, "error", &e);
            (500, "application/json", json!({ "error": e }).to_string())
        }
    }
}

fn remove_worktree(session_id: &str, body: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let force = value.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    let session = match ctx.store.get_session(session_id) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return (
                404,
                "application/json",
                json!({ "error": "session not found" }).to_string(),
            )
        }
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    let Some(wt) = session.worktree_path.clone() else {
        return (
            400,
            "application/json",
            json!({ "error": "session has no worktree" }).to_string(),
        );
    };
    match photon_core::worktree::remove(
        PathBuf::from(&session.cwd).as_path(),
        PathBuf::from(&wt).as_path(),
        force,
    ) {
        Ok(()) => {
            let _ = ctx.store.clear_worktree(session_id);
            let _ = ctx
                .store
                .append_event(session_id, "system", &format!("worktree removed: {}", wt));
            match ctx.store.get_session(session_id) {
                Ok(Some(s)) => (
                    200,
                    "application/json",
                    serde_json::to_string(&s).unwrap(),
                ),
                _ => (200, "application/json", json!({ "removed": wt }).to_string()),
            }
        }
        Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
    }
}

fn send_input(session_id: &str, body: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let Some(text) = value.get("text").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return (
            400,
            "application/json",
            json!({ "error": "text is required" }).to_string(),
        );
    };
    let sender = {
        let handles = ctx.handles.lock().unwrap();
        handles.get(session_id).and_then(|h| h.input.clone())
    };
    match sender {
        Some(tx) => match tx.send(text) {
            Ok(()) => (202, "application/json", json!({ "sent": true }).to_string()),
            Err(e) => (500, "application/json", json!({ "error": e.to_string() }).to_string()),
        },
        None => (
            400,
            "application/json",
            json!({ "error": "session is not interactive (PTY providers accept input)" }).to_string(),
        ),
    }
}

fn stop_session(session_id: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let handle = ctx.handles.lock().unwrap().remove(session_id);
    if let Some(handle) = handle {
        kill_process_group(handle.pid);
    }
    let _ = ctx.store.set_state(session_id, SessionState::Stopped);
    let _ = ctx.store.append_event(session_id, "system", "stopped by user");
    match ctx.store.get_session(session_id) {
        Ok(Some(session)) => (
            200,
            "application/json",
            serde_json::to_string(&session).unwrap(),
        ),
        Ok(None) => (
            404,
            "application/json",
            json!({ "error": "session not found" }).to_string(),
        ),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> std::net::IpAddr {
        s.parse().expect("test ip")
    }

    #[test]
    fn ssrf_blocked_ranges() {
        for blocked in [
            "127.0.0.1", "10.0.0.5", "172.16.0.9", "192.168.1.1", "169.254.169.254",
            "100.64.0.1", "192.0.2.1", "198.51.100.7", "203.0.113.9", "198.18.0.1",
            "0.0.0.0", "224.0.0.1", "::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1",
            "fe80::1", "fd00::1", "2001:db8::1", "64:ff9b::a9fe:a9fe",
        ] {
            assert!(ip_is_blocked(ip(blocked)), "{} must be blocked", blocked);
        }
        for allowed in ["8.8.8.8", "1.1.1.1", "93.184.216.34", "2606:2800:220:1:248:1893:25c8:1946"] {
            assert!(!ip_is_blocked(ip(allowed)), "{} must be allowed", allowed);
        }
    }

    #[test]
    fn scoped_tokens_are_app_bound() {
        let master = "m".repeat(64);
        let tok = scoped_token(&master, "openbot");
        let bearer = format!("Bearer {}", tok);
        assert!(scoped_app_allowed(Some(&bearer), "POST", "/api/apps/openbot/run", &master));
        assert!(!scoped_app_allowed(Some(&bearer), "POST", "/api/eval", &master));
        assert!(!scoped_app_allowed(Some(&bearer), "POST", "/api/apps/opencode/run", &master));
        assert!(!scoped_app_allowed(Some(&bearer), "POST", "/api/sessions", &master));
        let master_bearer = format!("Bearer {}", master);
        assert!(!scoped_app_allowed(Some(&master_bearer), "POST", "/api/apps/openbot/run", &master));
    }
}
