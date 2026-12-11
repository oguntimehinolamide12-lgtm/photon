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
    fake_acp_script, kill_process_group, spec_for, start as agent_start, AcpDriver, AgentDriver,
    AgentEvent, PtyDriver,
};
use std::sync::mpsc::{Receiver, Sender};
use photon_core::{SessionState, SessionStore as CoreSessionStore};
use photon_store::Store;
use serde_json::{json, Value};
use std::collections::HashMap;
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

struct Ctx {
    store: Arc<Store>,
    handles: Handles,
    token: String,
    data_dir: PathBuf,
    apps_dir: PathBuf,
    custom_providers: Vec<photon_agent::AgentSpec>,
    schedules: Arc<Mutex<HashMap<String, std::time::Instant>>>,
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
    });
    spawn_scheduler(Arc::clone(&ctx));
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind photon daemon");
    println!(
        "{} {} (protocol v{}) listening on http://127.0.0.1:{} (token in data dir daemon.json)",
        photon_core::FRAMEWORK_NAME,
        photon_core::FRAMEWORK_VERSION,
        photon_core::PROTOCOL_VERSION,
        port
    );
    println!("open: http://127.0.0.1:{}/#token={}", port, token);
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

    if method == "GET" && normalize(&path).ends_with("/events/stream") {
        handle_sse(stream, &ctx, &path, &query, &headers);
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
    let expected = format!("Bearer {}", ctx.token);
    if headers.get("authorization").map(|s| s.as_str()) != Some(expected.as_str()) {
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
        ("POST", Some("apps")) if seg.len() == 5 && seg[4] == "run" => run_app(seg[3], ctx),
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
            match alloyscript::eval_source_with_host(source, make_host(Arc::clone(ctx), None)) {
                Ok((result, output)) => {
                    json(json!({ "result": result.to_string(), "output": output }))
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }
        _ => (404, "application/json", json!({ "error": "not found" }).to_string()),
    }
}

fn serve_app_static(path: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
    let seg: Vec<&str> = path.split('/').collect();
    let app_name = seg.get(2).copied().unwrap_or("");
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
                Some("js") => "text/javascript; charset=utf-8",
                Some("json") => "application/json",
                Some("svg") => "image/svg+xml",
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

fn run_app(name: &str, ctx: &Arc<Ctx>) -> (u16, &'static str, String) {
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
    match alloyscript::eval_source_with_host(&source, make_host(Arc::clone(ctx), None)) {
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
        make_host(Arc::clone(ctx), payload_opt),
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

fn make_host(ctx: Arc<Ctx>, payload: Option<String>) -> alloyscript::HostFn {
    Box::new(move |name: &str, args: Vec<alloyscript::Object>| -> Result<alloyscript::Object, String> {
        use alloyscript::Object as O;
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
            "photon.sys.exec" => match args.as_slice() {
                [O::Str(cmd)] => Ok(O::Str(sys_exec(cmd))),
                _ => Err("photon.sys.exec(command)".to_string()),
            },
            "photon.fs.read" => match args.as_slice() {
                [O::Str(path)] => std::fs::read_to_string(path)
                    .map(O::Str)
                    .map_err(|e| format!("read {}: {}", path, e)),
                _ => Err("photon.fs.read(path)".to_string()),
            },
            "photon.fs.write" => match args.as_slice() {
                [O::Str(path), O::Str(content)] => std::fs::write(path, content)
                    .map(|_| O::Bool(true))
                    .map_err(|e| format!("write {}: {}", path, e)),
                _ => Err("photon.fs.write(path, content)".to_string()),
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
            "photon.neon.payload" => Ok(match &payload {
                Some(text) => O::Str(text.clone()),
                None => O::Null,
            }),
            other => Err(format!("unknown host function: {}", other)),
        }
    })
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
