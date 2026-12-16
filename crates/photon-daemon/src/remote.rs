//! Photon Remote — app-scoped remote desktop backend.
//!
//! Serves the `apps/remote` PWA over the tailnet:
//!   POST /api/remote/pair            one-time code -> HttpOnly device cookie
//!   GET  /api/remote/me              who am I / host info
//!   GET  /api/remote/caps            capability document (drives Settings)
//!   GET  /api/remote/stat            live host telemetry (temps, RAM, net, procs)
//!   POST /api/remote/input           inject mouse/key/text via xdotool
//!   GET  /api/remote/ws              WebSocket: H.264 Annex-B down, JSON input up
//!   GET  /api/remote/pairing         current code + QR SVG (master token only, companion)
//!   POST /api/remote/pairing/rotate  fresh code (master token only)
//!   GET  /api/remote/devices         paired devices + streaming state (master)
//!   POST /api/remote/devices/remove  revoke one device + its live sockets (master)
//!   POST /api/remote/serve           enable `tailscale serve` for this port (master)
//!   POST /api/remote/forget          drop this device's cookie + token
//!
//! Auth: the master Bearer token (console) or a device cookie minted by pairing.
//! The cookie is HttpOnly; Secure; SameSite=Strict. Only its SHA-256 is stored
//! on disk (data/remote-devices.json, 0600).

#[path = "qr.rs"]
pub mod qr;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{IsTerminal, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const COOKIE_NAME: &str = "photon_remote";
const PAIR_TTL_SECS: u64 = 600;
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_WS_CLIENTS: u64 = 3;
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/* ───────────────────────── state ───────────────────────── */

#[derive(Clone)]
struct Device {
    name: String,
    created: u64,
    last_seen: u64,
}

struct Pairing {
    code: String,
    expires_at: u64,
    fails: u32,
    locked_until: u64,
}

struct NetSample {
    at: Instant,
    rx: u64,
    tx: u64,
}

struct ProcSample {
    ticks: HashMap<u32, u64>,
}

pub struct RemoteState {
    dir: PathBuf,
    pairing: Mutex<Pairing>,
    devices: Mutex<HashMap<String, Device>>,
    input: Mutex<Option<InputProc>>,
    /// Last known desktop pointer position in display pixels (+ when it was
    /// last confirmed). Kept current as input is injected and reconciled with
    /// X when stale, so the phone can draw its own cursor.
    pointer: Mutex<Option<(i32, i32, Instant)>>,
    net: Mutex<Option<NetSample>>,
    procs: Mutex<Option<ProcSample>>,
    cpu: Mutex<Option<(u64, u64)>>,
    display: Mutex<Option<(u32, u32)>>,
    frames: AtomicU64,
    bytes: AtomicU64,
    clients_v: Mutex<Vec<Arc<ClientHandle>>>,
    desired: Mutex<CaptureCfg>,
    pipeline: Mutex<Option<String>>,
    last_error: Mutex<String>,
    last_total: AtomicU64,
    next_client: AtomicU64,
    sup_started: Once,
}

static STATE: OnceLock<Arc<RemoteState>> = OnceLock::new();

fn state() -> Arc<RemoteState> {
    STATE
        .get()
        .cloned()
        .unwrap_or_else(|| init(std::env::var("PHOTON_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("data"))))
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

fn new_code() -> String {
    let raw = random_bytes(6);
    raw.iter().map(|b| CODE_ALPHABET[(*b as usize) % CODE_ALPHABET.len()] as char).collect()
}

fn devices_path(dir: &PathBuf) -> PathBuf {
    dir.join("remote-devices.json")
}

fn load_devices(dir: &PathBuf) -> HashMap<String, Device> {
    let mut out = HashMap::new();
    if let Ok(text) = fs::read_to_string(devices_path(dir)) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(obj) = v.get("devices").and_then(|d| d.as_object()) {
                for (k, d) in obj {
                    out.insert(
                        k.clone(),
                        Device {
                            name: d.get("name").and_then(|x| x.as_str()).unwrap_or("Phone").to_string(),
                            created: d.get("created").and_then(|x| x.as_u64()).unwrap_or(0),
                            last_seen: d.get("last_seen").and_then(|x| x.as_u64()).unwrap_or(0),
                        },
                    );
                }
            }
        }
    }
    out
}

fn save_devices(dir: &PathBuf, devices: &HashMap<String, Device>) {
    let mut obj = serde_json::Map::new();
    for (k, d) in devices {
        obj.insert(k.clone(), json!({"name": d.name, "created": d.created, "last_seen": d.last_seen}));
    }
    let body = json!({"schema": 1, "devices": obj}).to_string();
    let tmp = devices_path(dir).with_extension("json.tmp");
    if let Ok(mut f) = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp) {
        let _ = f.write_all(body.as_bytes());
        let _ = fs::rename(&tmp, devices_path(dir));
    }
}

pub fn init(dir: PathBuf) -> Arc<RemoteState> {
    if let Some(s) = STATE.get() {
        return s.clone();
    }
    let code = new_code();
    let devices = load_devices(&dir);
    let (rx, tx, _iface) = net_totals();
    let cpu0 = read_cpu_times();
    let p = probe();
    let default_cfg = CaptureCfg {
        capture: resolved_capture(p).if_empty("xdamage"),
        encoder: resolved_encoder(p).if_empty("x264"),
        quality: "720".to_string(),
        fps: "60".to_string(),
        latency: "low".to_string(),
    };
    let st = Arc::new(RemoteState {
        dir: dir.clone(),
        pairing: Mutex::new(Pairing { code: code.clone(), expires_at: now_secs() + PAIR_TTL_SECS, fails: 0, locked_until: 0 }),
        devices: Mutex::new(devices),
        input: Mutex::new(None),
        pointer: Mutex::new(None),
        net: Mutex::new(Some(NetSample { at: Instant::now(), rx, tx })),
        procs: Mutex::new(Some(ProcSample { ticks: seed_proc_ticks() })),
        cpu: Mutex::new(Some(cpu0)),
        display: Mutex::new(None),
        frames: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        clients_v: Mutex::new(Vec::new()),
        desired: Mutex::new(default_cfg),
        pipeline: Mutex::new(None),
        last_error: Mutex::new(String::new()),
        last_total: AtomicU64::new(cpu0.0),
        next_client: AtomicU64::new(0),
        sup_started: Once::new(),
    });
    let _ = STATE.set(st.clone());
    write_pairing_file(&st);
    if std::env::var("PHOTON_REMOTE_QUIET").is_err() {
        eprintln!(
            "remote: pairing code {} (valid {} min) — open https://{}/apps/remote/",
            code,
            PAIR_TTL_SECS / 60,
            tailnet_host()
        );
    }
    st
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}
impl IfEmpty for &'static str {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() { fallback.to_string() } else { self.to_string() }
    }
}

fn port_hint() -> u16 {
    std::env::var("PHOTON_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(7420)
}

/// Writes data/remote-pairing.json (0600) for the `photon remote` console command.
fn write_pairing_file(st: &RemoteState) {
    let (code, expires_at) = {
        let p = st.pairing.lock().unwrap_or_else(|e| e.into_inner());
        (p.code.clone(), p.expires_at)
    };
    let tail = tailnet_host();
    let url = if tail.is_empty() {
        format!("http://127.0.0.1:{}/apps/remote/", port_hint())
    } else {
        format!("https://{}/apps/remote/", tail)
    };
    let body = json!({
        "code": code,
        "url": url,
        "tailnet": tail,
        "expires_at": expires_at,
        "expires_in": expires_at.saturating_sub(now_secs()),
        "pid": std::process::id(),
    })
    .to_string();
    let path = st.dir.join("remote-pairing.json");
    let tmp = path.with_extension("json.tmp");
    if let Ok(mut f) = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp) {
        let _ = f.write_all(body.as_bytes());
        let _ = fs::rename(&tmp, &path);
    }
}

/// Tailnet MagicDNS name of this node (from `tailscale status --json`), cached.
pub fn tailnet_host() -> String {
    static TAILNET: OnceLock<String> = OnceLock::new();
    TAILNET
        .get_or_init(|| {
            let out = Command::new("tailscale").args(["status", "--json"]).output();
            if let Ok(out) = out {
                if out.status.success() {
                    if let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) {
                        if let Some(dns) = v.get("Self").and_then(|s| s.get("DNSName")).and_then(|d| d.as_str()) {
                            return dns.trim_end_matches('.').to_string();
                        }
                    }
                }
            }
            String::new()
        })
        .clone()
}

/// Requests addressed to this node's tailnet DNS name are allowed for remote
/// paths (tailscale serve proxies them to loopback and keeps the Host header).
pub fn host_allowed(bare_host: &str) -> bool {
    let t = tailnet_host();
    !t.is_empty() && bare_host.eq_ignore_ascii_case(&t)
}

/* ───────────────────────── crypto bits ───────────────────────── */

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        out.push(T[(b[0] >> 2) as usize] as char);
        out.push(T[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if c.len() > 1 { T[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char } else { '=' });
        out.push(if c.len() > 2 { T[(b[2] & 63) as usize] as char } else { '=' });
    }
    out
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/* ───────────────────────── auth ───────────────────────── */

fn cookie_token(headers: &HashMap<String, String>) -> Option<String> {
    let raw = headers.get("cookie")?;
    for part in raw.split(';') {
        let (k, v) = part.trim().split_once('=')?;
        if k.trim() == COOKIE_NAME && !v.trim().is_empty() {
            return Some(v.trim().to_string());
        }
    }
    None
}

fn is_master(headers: &HashMap<String, String>, master: &str) -> bool {
    headers.get("authorization").map(|s| s.as_str()) == Some(format!("Bearer {}", master).as_str())
}

/// Returns the device key (sha256 of its cookie token) when the request carries
/// a valid device cookie. Touches last_seen (in memory; flushed on change ops).
fn device_from_headers(headers: &HashMap<String, String>, st: &RemoteState) -> Option<String> {
    let token = cookie_token(headers)?;
    let key = sha256_hex(&token);
    let mut devices = st.devices.lock().ok()?;
    let dev = devices.get_mut(&key)?;
    dev.last_seen = now_secs();
    Some(key)
}

fn authorized(headers: &HashMap<String, String>, master: &str, st: &RemoteState) -> bool {
    is_master(headers, master) || device_from_headers(headers, st).is_some()
}

/* ───────────────────────── HTTP plumbing ───────────────────────── */

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn respond(stream: &mut TcpStream, status: u16, extra_headers: &[String], body: &str) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        status,
        reason(status),
        body.len()
    );
    for h in extra_headers {
        head.push_str(h);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn err_body(msg: &str) -> String {
    json!({"error": msg}).to_string()
}

/* ───────────────────────── endpoints: HTTP ───────────────────────── */

pub fn handle_http(
    mut stream: TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &str,
    headers: &HashMap<String, String>,
    master_token: &str,
) {
    let st = state();
    if method == "GET" && path == "/api/remote/ws" {
        handle_ws(stream, query, headers, master_token, st);
        return;
    }
    let master = is_master(headers, master_token);

    let (status, extra, payload) = match (method, path) {
        ("POST", "/api/remote/pair") => pair(&st, body, headers),
        ("POST", "/api/remote/forget") => forget(&st, headers),
        ("GET", "/api/remote/me") => {
            if !authorized(headers, master_token, &st) {
                (401, vec![], err_body("unauthorized"))
            } else {
                let device = device_from_headers(headers, &st)
                    .and_then(|k| st.devices.lock().ok().and_then(|d| d.get(&k).cloned()));
                let (w, h) = display_size(&st);
                (200, vec![], json!({
                    "ok": true,
                    "host": host_name(),
                    "tailnet": tailnet_host(),
                    "display": {"width": w, "height": h},
                    "device": device.map(|d| json!({"name": d.name, "created": d.created})),
                }).to_string())
            }
        }
        ("GET", "/api/remote/caps") => {
            if !authorized(headers, master_token, &st) {
                (401, vec![], err_body("unauthorized"))
            } else {
                (200, vec![], caps(&st).to_string())
            }
        }
        ("GET", "/api/remote/stat") => {
            if !authorized(headers, master_token, &st) {
                (401, vec![], err_body("unauthorized"))
            } else {
                (200, vec![], stat_json(&st).to_string())
            }
        }
        ("POST", "/api/remote/input") => {
            if !authorized(headers, master_token, &st) {
                (401, vec![], err_body("unauthorized"))
            } else {
                match serde_json::from_str::<Value>(body) {
                    Ok(ev) => match apply_input(&st, &ev) {
                        Ok(()) => (200, vec![], json!({"ok": true}).to_string()),
                        Err(e) => (400, vec![], err_body(&e)),
                    },
                    Err(_) => (400, vec![], err_body("invalid JSON")),
                }
            }
        }
        ("GET", "/api/remote/pairing") => {
            if !master {
                (401, vec![], err_body("master token required"))
            } else {
                (200, vec![], pairing_json(&st))
            }
        }
        ("POST", "/api/remote/pairing/rotate") => {
            if !master {
                (401, vec![], err_body("master token required"))
            } else {
                rotate_code(&st);
                (200, vec![], pairing_json(&st))
            }
        }
        ("GET", "/api/remote/devices") => {
            if !master {
                (401, vec![], err_body("master token required"))
            } else {
                (200, vec![], devices_json(&st).to_string())
            }
        }
        ("POST", "/api/remote/devices/remove") => {
            if !master {
                (401, vec![], err_body("master token required"))
            } else {
                remove_device(&st, body)
            }
        }
        ("POST", "/api/remote/serve") => {
            if !master {
                (401, vec![], err_body("master token required"))
            } else {
                (200, vec![], enable_serve().to_string())
            }
        }
        _ => (404, vec![], err_body("not found")),
    };
    let _ = query;
    respond(&mut stream, status, &extra, &payload);
}

fn pairing_json(st: &RemoteState) -> String {
    // An expired code is replaced on the next poll, so the companion window
    // and the printed QR never show a dead code.
    let expired = {
        let p = st.pairing.lock().unwrap_or_else(|e| e.into_inner());
        p.expires_at <= now_secs() && p.locked_until <= now_secs()
    };
    if expired {
        rotate_code(st);
    }
    let p = st.pairing.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_secs();
    let tail = tailnet_host();
    let url = if tail.is_empty() { String::new() } else { format!("https://{}/apps/remote/", tail) };
    let pair_url = if url.is_empty() { String::new() } else { format!("{}#code={}", url, p.code) };
    let qr = if pair_url.is_empty() {
        Value::Null
    } else {
        match qr::encode(&pair_url) {
            Some(q) => json!({
                "svg": q.svg(3, "#17120f", "#fbf6ef"),
                "size": q.size,
                "version": q.version,
                "modules": q.modules.len(),
                "dark": q.modules.iter().filter(|&&m| m).count(),
            }),
            None => Value::Null,
        }
    };
    json!({
        "ok": true,
        "code": p.code,
        "expires_in": p.expires_at.saturating_sub(now),
        "ttl": PAIR_TTL_SECS,
        "url": url,
        "pair_url": pair_url,
        "qr": qr,
        "tailnet": tail,
        "host": host_name(),
        "serve": serve_ok(false),
        "devices": st.devices.lock().map(|d| d.len()).unwrap_or(0),
    })
    .to_string()
}

/// Is `tailscale serve` proxying this daemon's port on the tailnet? Cached for a few seconds.
fn serve_ok(force: bool) -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    if !force {
        if let Ok(g) = CACHE.lock() {
            if let Some((at, v)) = *g {
                if at.elapsed() < Duration::from_secs(5) {
                    return v;
                }
            }
        }
    }
    let port = port_hint().to_string();
    let v = Command::new("tailscale")
        .args(["serve", "status"])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains(&port))
        .unwrap_or(false);
    if let Ok(mut g) = CACHE.lock() {
        *g = Some((Instant::now(), v));
    }
    v
}

fn enable_serve() -> Value {
    if serve_ok(true) {
        return json!({"ok": true, "served": true, "message": "Tailnet HTTPS is already proxying this PC."});
    }
    let port = port_hint().to_string();
    let out = Command::new("tailscale").args(["serve", "--bg", &port]).output();
    let served = serve_ok(true);
    match out {
        Ok(_) if served => json!({"ok": true, "served": true, "message": "Tailnet HTTPS enabled for this PC."}),
        Ok(o) => {
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            json!({"ok": false, "served": false, "message": if msg.is_empty() { "tailscale serve did not start".to_string() } else { msg }})
        }
        Err(e) => json!({"ok": false, "served": false, "message": format!("could not run tailscale: {}", e)}),
    }
}

fn devices_json(st: &RemoteState) -> Value {
    let live: Vec<String> = st
        .clients_v
        .lock()
        .map(|c| c.iter().filter(|h| !h.is_closed()).filter_map(|h| h.device.clone()).collect())
        .unwrap_or_default();
    let devices = st.devices.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<Value> = devices
        .iter()
        .map(|(k, d)| {
            json!({
                "id": k,
                "name": d.name,
                "created": d.created,
                "last_seen": d.last_seen,
                "streaming": live.iter().any(|x| x == k),
            })
        })
        .collect();
    list.sort_by(|a, b| b["created"].as_u64().cmp(&a["created"].as_u64()));
    json!({"ok": true, "devices": list, "streaming": live.len(), "clients": live.len()})
}

fn remove_device(st: &RemoteState, body: &str) -> (u16, Vec<String>, String) {
    let id = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(|s| s.to_string()))
        .unwrap_or_default();
    let removed = {
        let mut devices = st.devices.lock().unwrap_or_else(|e| e.into_inner());
        let r = devices.remove(&id).is_some();
        if r {
            save_devices(&st.dir, &devices);
        }
        r
    };
    if !removed {
        return (404, vec![], err_body("no such device"));
    }
    // Revoke live sockets that authenticated with this device's cookie.
    if let Ok(clients) = st.clients_v.lock() {
        for h in clients.iter() {
            if h.device.as_deref() == Some(id.as_str()) {
                h.closed.store(true, Ordering::Relaxed);
            }
        }
    }
    eprintln!("remote: removed device {} ({} device(s) now)", &id[..8.min(id.len())], st.devices.lock().map(|d| d.len()).unwrap_or(0));
    (200, vec![], devices_json(st).to_string())
}

fn rotate_code(st: &RemoteState) {
    {
        let mut p = st.pairing.lock().unwrap_or_else(|e| e.into_inner());
        p.code = new_code();
        p.expires_at = now_secs() + PAIR_TTL_SECS;
        p.fails = 0;
        p.locked_until = 0;
    }
    write_pairing_file(st);
}

fn pair(st: &RemoteState, body: &str, _headers: &HashMap<String, String>) -> (u16, Vec<String>, String) {
    let v: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return (400, vec![], err_body("invalid JSON")),
    };
    let given = v.get("code").and_then(|c| c.as_str()).unwrap_or("").trim().to_ascii_uppercase();
    let name_raw = v.get("name").and_then(|n| n.as_str()).unwrap_or("Phone").trim();
    let name: String = name_raw.chars().filter(|c| !c.is_control()).take(40).collect();
    let now = now_secs();
    let tail = tailnet_host();

    let mut p = st.pairing.lock().unwrap_or_else(|e| e.into_inner());
    if p.locked_until > now {
        return (429, vec![], err_body("too many attempts — wait a minute and try again"));
    }
    if p.expires_at <= now {
        // Expired: mint a fresh code and ask the user to read it from the console.
        p.code = new_code();
        p.expires_at = now + PAIR_TTL_SECS;
        p.fails = 0;
        drop(p);
        write_pairing_file(st);
        return (403, vec![], err_body("pairing code expired — run `photon remote` on the PC for the new code"));
    }
    if given.is_empty() || given != p.code {
        p.fails += 1;
        if p.fails >= 8 {
            p.locked_until = now + 60;
            p.fails = 0;
        }
        return (403, vec![], err_body("wrong pairing code"));
    }
    // Success: mint a device token, rotate the one-time code.
    let token = hex(&random_bytes(32));
    let key = sha256_hex(&token);
    let device_name = if name.is_empty() { "Phone".to_string() } else { name };
    {
        let mut devices = st.devices.lock().unwrap_or_else(|e| e.into_inner());
        devices.insert(key, Device { name: device_name.clone(), created: now, last_seen: now });
        save_devices(&st.dir, &devices);
    }
    p.code = new_code();
    p.expires_at = now + PAIR_TTL_SECS;
    p.fails = 0;
    drop(p);
    write_pairing_file(st);
    eprintln!("remote: paired device \"{}\" ({} device(s) now)", device_name, st.devices.lock().map(|d| d.len()).unwrap_or(0));

    // Secure cookie over HTTPS (tailscale serve); browsers treat localhost as
    // secure too, so local previews keep working. SameSite=Strict per spec.
    let cookie = format!(
        "Set-Cookie: {}={}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=31536000",
        COOKIE_NAME, token
    );
    let (w, h) = display_size(st);
    let payload = json!({
        "ok": true,
        "device": {"name": device_name},
        "host": host_name(),
        "tailnet": tail,
        "display": {"width": w, "height": h},
    })
    .to_string();
    (200, vec![cookie], payload)
}

fn forget(st: &RemoteState, headers: &HashMap<String, String>) -> (u16, Vec<String>, String) {
    if let Some(key) = device_from_headers(headers, st) {
        let mut devices = st.devices.lock().unwrap_or_else(|e| e.into_inner());
        devices.remove(&key);
        save_devices(&st.dir, &devices);
    }
    let cookie = format!("Set-Cookie: {}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0", COOKIE_NAME);
    (200, vec![cookie], json!({"ok": true}).to_string())
}

pub fn host_name() -> String {
    fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_else(|_| "PC".to_string())
}


/* ───────────────────────── capabilities ───────────────────────── */

struct Probe {
    gst: bool,
    ximagesrc: bool,
    vaapi_enc: bool,
    vaapi_post: bool,
    dri: bool,
    ihd: bool,
    i965: bool,
    x264: bool,
    xdotool: bool,
    vendor_intel: bool,
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(bin).is_file()))
        .unwrap_or(false)
}

fn gst_has(el: &str) -> bool {
    Command::new("gst-inspect-1.0")
        .arg(el)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Some VA drivers register no elements at all when the driver cannot init
/// (e.g. i965 on newer kernels), so probe the element under that driver.
fn gst_has_driver(el: &str, driver: &str) -> bool {
    Command::new("gst-inspect-1.0")
        .arg(el)
        .env("LIBVA_DRIVER_NAME", driver)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn probe() -> &'static Probe {
    static P: OnceLock<Probe> = OnceLock::new();
    P.get_or_init(|| {
        let gst = on_path("gst-launch-1.0");
        let dri = PathBuf::from("/dev/dri/renderD128").exists();
        let ihd_file = PathBuf::from("/usr/lib/x86_64-linux-gnu/dri/iHD_drv_video.so").exists()
            || PathBuf::from("/usr/lib/dri/iHD_drv_video.so").exists();
        let i965_file = PathBuf::from("/usr/lib/x86_64-linux-gnu/dri/i965_drv_video.so").exists()
            || PathBuf::from("/usr/lib/dri/i965_drv_video.so").exists();
        let ihd = gst && ihd_file && gst_has_driver("vaapipostproc", "iHD") && gst_has_driver("vaapih264enc", "iHD");
        let i965 = gst && i965_file && gst_has_driver("vaapipostproc", "i965") && gst_has_driver("vaapih264enc", "i965");
        Probe {
            gst,
            ximagesrc: gst && gst_has("ximagesrc"),
            vaapi_enc: gst && gst_has("vaapih264enc"),
            vaapi_post: gst && gst_has("vaapipostproc"),
            dri,
            ihd,
            i965,
            x264: gst && gst_has("x264enc"),
            xdotool: on_path("xdotool"),
            vendor_intel: fs::read_to_string("/sys/class/drm/card0/device/vendor")
                .or_else(|_| fs::read_to_string("/sys/class/drm/card1/device/vendor"))
                .map(|v| v.trim() == "0x8086")
                .unwrap_or(false),
        }
    })
}

fn vaapi_ok(p: &Probe) -> bool {
    p.vaapi_enc && p.vaapi_post && p.dri
}

fn resolved_encoder(p: &Probe) -> &'static str {
    if vaapi_ok(p) && p.ihd {
        "vaapi-ihd"
    } else if vaapi_ok(p) && p.i965 {
        "vaapi-i965"
    } else if p.x264 {
        "x264"
    } else {
        ""
    }
}

fn resolved_capture(p: &Probe) -> &'static str {
    if p.ximagesrc {
        "xdamage"
    } else {
        ""
    }
}

fn display_name() -> String {
    if let Ok(out) = Command::new("xrandr").arg("--current").output() {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if line.contains(" connected") {
                    if let Some(name) = line.split_whitespace().next() {
                        return name.to_string();
                    }
                }
            }
        }
    }
    "X11".to_string()
}

fn query_display_size() -> (u32, u32, String) {
    let mut w = 1366u32;
    let mut h = 768u32;
    if let Ok(out) = Command::new("xrandr").arg("--current").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines().take(3) {
                if let Some(idx) = line.find("current ") {
                    let rest = &line[idx + 8..];
                    let mut it = rest.split_whitespace();
                    if let (Some(a), Some(x), Some(b)) = (it.next(), it.next(), it.next()) {
                        if x == "x" {
                            if let (Ok(nw), Ok(nh)) = (a.parse(), b.parse()) {
                                w = nw;
                                h = nh;
                            }
                        }
                    }
                    break;
                }
            }
        }
    }
    (w, h, display_name())
}

/// Display size of the X screen, cached once measured.
pub fn display_size(st: &RemoteState) -> (u32, u32) {
    let mut guard = st.display.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = *guard {
        return d;
    }
    let (w, h, _) = query_display_size();
    *guard = Some((w, h));
    (w, h)
}

fn caps_json(st: &RemoteState) -> Value {
    let p = probe();
    let (w, h) = display_size(st);
    let dname = display_name();
    let x11 = std::env::var("DISPLAY").map(|v| !v.trim().is_empty()).unwrap_or(false);
    let cap_ok = p.gst && p.ximagesrc;
    let cap_reason = if !x11 {
        "no X11 display"
    } else if !p.gst {
        "GStreamer not installed"
    } else if !p.ximagesrc {
        "ximagesrc plugin missing"
    } else {
        ""
    };
    let enc_reason = if !x11 {
        "no X11 display"
    } else if !p.gst {
        "GStreamer not installed"
    } else {
        "not available on this PC"
    };
    let x264_reason = if p.gst && !p.x264 { "x264enc plugin missing" } else { enc_reason };

    let capture = json!([
        {"id": "auto", "name": "Auto", "sub": "Picks the best available", "ok": cap_ok, "reason": cap_reason},
        {"id": "xdamage", "name": "XDamage", "sub": "Event-driven · lowest CPU", "ok": cap_ok, "reason": cap_reason},
        {"id": "poll", "name": "Polled 60 Hz", "sub": "Keeps sending even when idle", "ok": cap_ok, "reason": cap_reason},
    ]);
    let encoder = json!([
        {"id": "auto", "name": "Auto", "sub": "Fastest available", "ok": resolved_encoder(p) != "", "reason": if resolved_encoder(p) != "" { "" } else { enc_reason }},
        {"id": "vaapi-ihd", "name": "VAAPI iHD", "sub": "Intel Quick Sync · fastest", "ok": vaapi_ok(p) && p.ihd, "reason": if vaapi_ok(p) && p.ihd { "" } else { "Intel VAAPI iHD not available" }},
        {"id": "vaapi-i965", "name": "VAAPI i965", "sub": "Older driver · slower", "ok": vaapi_ok(p) && p.i965, "reason": if vaapi_ok(p) && p.i965 { "" } else { "i965 VAAPI driver not available" }},
        {"id": "x264", "name": "Software x264", "sub": "CPU only · caps at 30 fps", "ok": p.x264, "warn": true, "reason": if p.x264 { "" } else { x264_reason }},
    ]);
    let quality = json!([
        {"id": "540", "name": "Data saver", "sub": "960 × 540", "ok": cap_ok},
        {"id": "720", "name": "Balanced", "sub": "1280 × 720", "rec": true, "ok": cap_ok},
        {"id": "768", "name": "Sharp", "sub": format!("{} × {}", w, h), "ok": cap_ok},
    ]);
    let fps = json!([
        {"id": "change", "name": "On change", "sub": "Up to 60 fps while moving", "ok": cap_ok},
        {"id": "30", "name": "30 fps", "sub": "Smooth · low data", "ok": cap_ok},
        {"id": "60", "name": "60 fps", "sub": "Ceiling · while moving", "rec": true, "ok": cap_ok},
    ]);
    let latency = json!([
        {"id": "low", "name": "Low latency", "sub": "Zero lookahead", "rec": true, "ok": cap_ok},
        {"id": "balanced", "name": "Balanced", "sub": "A little smoother", "ok": false, "reason": "not implemented yet"},
    ]);
    let transport = json!([
        {"id": "ws", "name": "H.264", "sub": "WebSocket · WebCodecs", "rec": true, "ok": cap_ok, "reason": cap_reason},
        {"id": "mjpeg", "name": "MJPEG", "sub": "Legacy browsers only", "ok": false, "warn": true, "reason": "not implemented yet"},
    ]);
    json!({
        "schema": 1,
        "demo": false,
        "source": "daemon",
        "display": {"width": w, "height": h, "name": dname},
        "host": {"name": host_name(), "tailnet": tailnet_host()},
        "capture": capture,
        "encoder": encoder,
        "quality": quality,
        "fps": fps,
        "latency": latency,
        "transport": transport,
        "resolved": {"capture": resolved_capture(p), "encoder": resolved_encoder(p)},
        "features": {"xdotool": p.xdotool && x11, "telemetry": true},
    })
}

pub fn caps(st: &RemoteState) -> Value {
    caps_json(st)
}

/* ───────────────────────── host telemetry ───────────────────────── */

fn read_trim(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_num(path: &str) -> Option<f64> {
    read_trim(path).and_then(|s| s.parse::<f64>().ok())
}

fn hwmon_temp(chip: &str) -> Option<f64> {
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for e in entries.flatten() {
        let dir = e.path();
        if read_trim(&format!("{}/name", dir.display())).as_deref() == Some(chip) {
            if let Some(v) = read_num(&format!("{}/temp1_input", dir.display())) {
                return Some(v / 1000.0);
            }
        }
    }
    None
}

fn read_cpu_times() -> (u64, u64) {
    if let Some(line) = fs::read_to_string("/proc/stat").ok().and_then(|s| s.lines().next().map(|l| l.to_string())) {
        let nums: Vec<u64> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
        if nums.len() >= 5 {
            let total: u64 = nums.iter().sum();
            let idle = nums[3] + nums[4];
            return (total, idle);
        }
    }
    (0, 0)
}

fn meminfo_kb(key: &str) -> u64 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                let mut it = l.split_whitespace();
                if it.next()?.trim_end_matches(':') == key {
                    it.next()?.parse::<u64>().ok()
                } else {
                    None
                }
            })
        })
        .unwrap_or(0)
}

fn net_totals() -> (u64, u64, String) {
    let mut rx = 0u64;
    let mut tx = 0u64;
    let mut iface = String::new();
    if let Ok(text) = fs::read_to_string("/proc/net/dev") {
        for line in text.lines().skip(2) {
            let Some((name, rest)) = line.split_once(':') else { continue };
            let name = name.trim();
            if name == "lo" {
                continue;
            }
            let cols: Vec<u64> = rest.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            if cols.len() >= 9 {
                rx += cols[0];
                tx += cols[8];
                if iface.is_empty() && read_trim(&format!("/sys/class/net/{}/operstate", name)).as_deref() == Some("up") {
                    iface = name.to_string();
                }
            }
        }
    }
    (rx, tx, iface)
}

fn net_link(iface: &str) -> String {
    if iface.is_empty() {
        return "offline".to_string();
    }
    let wireless = std::path::Path::new(&format!("/sys/class/net/{}/wireless", iface)).exists()
        || iface.starts_with('w');
    format!("{} · {}", iface, if wireless { "Wi-Fi" } else { "Ethernet" })
}

fn cpu_load(st: &RemoteState, total: u64, idle: u64) -> f64 {
    let mut g = st.cpu.lock().unwrap_or_else(|e| e.into_inner());
    let pct = match *g {
        Some((pt, pi)) if total > pt && idle >= pi => {
            let dt = (total - pt) as f64;
            let di = (idle - pi) as f64;
            (((dt - di) / dt) * 100.0).clamp(0.0, 100.0)
        }
        _ => 0.0,
    };
    *g = Some((total, idle));
    pct
}

fn gpu_info() -> Value {
    let p = probe();
    let mut temp: Option<f64> = None;
    let mut freq: Option<f64> = None;
    let mut max: Option<f64> = None;
    if let Ok(entries) = fs::read_dir("/sys/class/drm") {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("card") || name.contains('-') {
                continue;
            }
            let dir = e.path();
            if temp.is_none() {
                if let Ok(hw) = fs::read_dir(dir.join("device/hwmon")) {
                    for h in hw.flatten() {
                        if let Some(v) = read_num(&format!("{}/temp1_input", h.path().display())) {
                            temp = Some(v / 1000.0);
                        }
                    }
                }
            }
            if freq.is_none() {
                freq = read_num(&format!("{}/gt_act_freq_mhz", dir.display())).or_else(|| read_num(&format!("{}/gt_cur_freq_mhz", dir.display())));
                max = read_num(&format!("{}/gt_max_freq_mhz", dir.display()));
            }
        }
    }
    let model = if p.vendor_intel { "Intel UHD Graphics" } else { "GPU" };
    let clock_pct = match (freq, max) {
        (Some(f), Some(m)) if m > 0.0 => Some(((f / m) * 100.0).round()),
        _ => None,
    };
    json!({
        "model": model,
        "temp_c": temp,
        "load_pct": Value::Null,
        "freq_mhz": freq,
        "max_mhz": max,
        "clock_pct": clock_pct,
    })
}

/// Read a process table snapshot: name -> (cpu ticks, rss pages, count, first pid)
fn list_procs() -> Vec<(String, u64, u64, u32, u32)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else { return out };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(pid) = name.parse::<u32>() else { continue };
        // Kernel threads have an empty cmdline; skip them.
        let cmdline = fs::read(format!("/proc/{}/cmdline", pid)).unwrap_or_default();
        if cmdline.is_empty() {
            continue;
        }
        let Ok(stat) = fs::read_to_string(format!("/proc/{}/stat", pid)) else { continue };
        let Some(open) = stat.find('(') else { continue };
        let Some(close) = stat.rfind(')') else { continue };
        let comm = stat[open + 1..close].to_string();
        let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
        if rest.len() < 13 {
            continue;
        }
        let utime: u64 = rest[11].parse().unwrap_or(0);
        let stime: u64 = rest[12].parse().unwrap_or(0);
        let rss_pages: u64 = fs::read_to_string(format!("/proc/{}/statm", pid))
            .ok()
            .and_then(|s| s.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
            .unwrap_or(0);
        // Prefer the executable basename (comm is truncated to 15 chars).
        let exe = fs::read_link(format!("/proc/{}/exe", pid))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or(comm);
        out.push((exe, utime + stime, rss_pages, 1, pid));
    }
    out
}

fn seed_proc_ticks() -> HashMap<u32, u64> {
    let mut m = HashMap::new();
    for (_, ticks, _, _, pid) in list_procs() {
        m.insert(pid, ticks);
    }
    m
}

fn procs_json(st: &RemoteState, total: u64, total_prev: Option<u64>) -> Vec<Value> {
    let ncpu = std::thread::available_parallelism().map(|n| n.get() as f64).unwrap_or(4.0);
    let snap = list_procs();
    let mut prev = st.procs.lock().unwrap_or_else(|e| e.into_inner());
    let prev_ticks: HashMap<u32, u64> = prev.as_ref().map(|p| p.ticks.clone()).unwrap_or_default();
    let mut ticks = HashMap::new();
    let mut merged: std::collections::BTreeMap<String, (f64, f64, u32, u32)> = std::collections::BTreeMap::new();
    let dt = match total_prev {
        Some(pt) if total > pt => (total - pt) as f64,
        _ => 0.0,
    };
    for (name, ticks_now, rss_pages, _one, pid) in snap {
        ticks.insert(pid, ticks_now);
        let cpu = if dt > 0.0 {
            let d = ticks_now.saturating_sub(*prev_ticks.get(&pid).unwrap_or(&ticks_now)) as f64;
            ((d / dt) * ncpu * 100.0).clamp(0.0, 100.0 * ncpu)
        } else {
            0.0
        };
        let mem_mb = (rss_pages * 4096) as f64 / (1024.0 * 1024.0);
        let entry = merged.entry(name).or_insert((0.0, 0.0, 0, pid));
        entry.0 += cpu;
        entry.1 += mem_mb;
        entry.2 += 1;
        if pid < entry.3 {
            entry.3 = pid;
        }
    }
    *prev = Some(ProcSample { ticks });
    let mut list: Vec<(String, f64, f64, u32, u32)> = merged.into_iter().map(|(n, (c, m, cnt, pid))| (n, c, m, cnt, pid)).collect();
    list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal)));
    list.truncate(10);
    list.into_iter()
        .map(|(name, cpu, mem, count, pid)| {
            let sub = if count > 1 {
                format!("{} processes · PID {}", count, pid)
            } else {
                format!("PID {}", pid)
            };
            json!({"name": name, "sub": sub, "cpu": (cpu * 10.0).round() / 10.0, "mem": (mem * 10.0).round() / 10.0, "pids": count})
        })
        .collect()
}

fn stat_json(st: &RemoteState) -> Value {
    let (total, idle) = read_cpu_times();
    let load = cpu_load(st, total, idle);
    let mem_total = meminfo_kb("MemTotal");
    let mem_avail = meminfo_kb("MemAvailable");
    let used_mb = mem_total.saturating_sub(mem_avail) as f64 / 1024.0;
    let total_mb = mem_total as f64 / 1024.0;
    let (rx, tx, iface) = net_totals();
    let (down_bps, up_bps) = {
        let mut g = st.net.lock().unwrap_or_else(|e| e.into_inner());
        let res = match &*g {
            Some(prev) => {
                let dt = prev.at.elapsed().as_secs_f64().max(0.05);
                (rx.saturating_sub(prev.rx) as f64 / dt, tx.saturating_sub(prev.tx) as f64 / dt)
            }
            None => (0.0, 0.0),
        };
        *g = Some(NetSample { at: Instant::now(), rx, tx });
        res
    };
    let cpu_model = fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|t| t.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string())))
        .unwrap_or_else(|| "CPU".to_string());
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let procs = procs_json(st, total, st.last_total.swap(total, Ordering::Relaxed).into());
    let gpu = gpu_info();
    json!({
        "ok": true,
        "ts": now_secs(),
        "host": {
            "name": host_name(),
            "kernel": read_trim("/proc/sys/kernel/osrelease").unwrap_or_default(),
            "cpu_model": cpu_model,
            "cores": cores,
        },
        "cpu": {
            "temp_c": hwmon_temp("coretemp").or_else(|| hwmon_temp("acpitz")),
            "load_pct": (load * 10.0).round() / 10.0,
        },
        "gpu": gpu,
        "nvme": {"temp_c": hwmon_temp("nvme")},
        "ram": {
            "used_mb": (used_mb * 10.0).round() / 10.0,
            "total_mb": (total_mb * 10.0).round() / 10.0,
            "available_mb": (mem_avail as f64 / 1024.0 * 10.0).round() / 10.0,
        },
        "net": {
            "down_bps": down_bps.round(),
            "up_bps": up_bps.round(),
            "iface": iface,
            "link": net_link(&iface),
            "speed_mbps": Value::Null,
        },
        "procs": procs,
        "stream": {
            "clients": st.clients_v.lock().map(|c| c.len()).unwrap_or(0),
            "pipeline": st.pipeline.lock().map(|p| p.clone().unwrap_or_default()).unwrap_or_default(),
            "last_error": st.last_error.lock().map(|e| e.clone()).unwrap_or_default(),
            "frames": st.frames.load(Ordering::Relaxed),
            "bytes": st.bytes.load(Ordering::Relaxed),
        },
    })
}


/* ───────────────────────── input injection (xdotool) ───────────────────────── */

struct InputProc {
    child: Child,
}

fn input_send(st: &RemoteState, line: &str) -> Result<(), String> {
    let mut guard = st.input.lock().unwrap_or_else(|e| e.into_inner());
    for attempt in 0..3 {
        if guard.is_none() {
            let child = Command::new("xdotool")
                .arg("-")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("xdotool not available: {}", e))?;
            *guard = Some(InputProc { child });
        }
        let ok = guard
            .as_mut()
            .and_then(|p| p.child.stdin.as_mut())
            .map(|sin| {
                sin.write_all(line.as_bytes()).is_ok()
                    && sin.write_all(b"\n").is_ok()
                    && sin.flush().is_ok()
            })
            .unwrap_or(false);
        if ok {
            return Ok(());
        }
        if let Some(mut p) = guard.take() {
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
        if attempt == 2 {
            break;
        }
    }
    Err("xdotool input pipe closed".to_string())
}

/// Read the real X pointer (display pixels) with `xdotool getmouselocation`.
fn pointer_read_x() -> Option<(i32, i32)> {
    let out = Command::new("xdotool")
        .args(["getmouselocation", "--shell"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (mut x, mut y) = (None, None);
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("X=") {
            x = v.trim().parse::<i32>().ok();
        } else if let Some(v) = line.strip_prefix("Y=") {
            y = v.trim().parse::<i32>().ok();
        }
    }
    Some((x?, y?))
}

fn clamp_pointer(st: &RemoteState, x: i32, y: i32) -> (i32, i32) {
    let (w, h) = display_size(st);
    (
        x.max(0).min(w.saturating_sub(1) as i32),
        y.max(0).min(h.saturating_sub(1) as i32),
    )
}

fn pointer_set(st: &RemoteState, x: i32, y: i32) {
    let mut g = st.pointer.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some((x, y, Instant::now()));
}

/// Where the desktop pointer is now, in display pixels. Injecting `abs`/`rel`
/// keeps the cache current without asking X; when the cache is older than
/// `max_age` it is reconciled with X, because the PC's own mouse or keyboard
/// can move the pointer at any time.
fn pointer_now(st: &RemoteState, max_age: Duration) -> (i32, i32) {
    {
        let g = st.pointer.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((x, y, at)) = *g {
            if at.elapsed() < max_age {
                return (x, y);
            }
        }
    }
    if let Some((x, y)) = pointer_read_x() {
        let (x, y) = clamp_pointer(st, x, y);
        pointer_set(st, x, y);
        return (x, y);
    }
    let g = st.pointer.lock().unwrap_or_else(|e| e.into_inner());
    g.map(|(x, y, _)| (x, y)).unwrap_or((0, 0))
}

/// Buttons and keys a client is still holding down (sent `down`/`keydown`
/// without the matching `up`/`keyup` yet).
#[derive(Default)]
struct Held {
    buttons: BTreeSet<i64>,
    keys: BTreeSet<String>,
}

/// Let go of every mouse button and key this client still holds down. Runs
/// when its socket closes (tab closed, network dropped, network blip, device
/// revoked) and on an explicit `{ "a": "release" }` or "Stop piloting", so the
/// PC is never left with a stuck button or a held Ctrl after the phone leaves.
fn release_held(st: &RemoteState, handle: &ClientHandle) {
    let held = {
        let mut h = handle.held.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *h)
    };
    if held.buttons.is_empty() && held.keys.is_empty() {
        return;
    }
    for b in &held.buttons {
        let _ = input_send(st, &format!("mouseup {}", b));
    }
    for k in &held.keys {
        let _ = input_send(st, &format!("keyup {}", k));
    }
    eprintln!(
        "remote: released {} held button(s) and {} key(s) for client {}",
        held.buttons.len(),
        held.keys.len(),
        handle.id
    );
}

/// Release held input for every connected client (used by the HTTP input API).
fn release_all(st: &RemoteState) {
    let clients: Vec<Arc<ClientHandle>> = st.clients_v.lock().map(|c| c.clone()).unwrap_or_default();
    for h in clients {
        release_held(st, &h);
    }
}

/// Map a client key name to an xdotool keysym. Only known keys pass.
fn xdo_key(raw: &str) -> Option<String> {
    let k = raw.trim();
    let mapped: &str = match k {
        "Ctrl" | "Control" | "ctrl" | "control" => "ctrl",
        "Alt" | "alt" => "alt",
        "Shift" | "shift" => "shift",
        "Super" | "Meta" | "Win" | "super" | "meta" => "super",
        "Esc" | "Escape" => "Escape",
        "Enter" | "Return" => "Return",
        "Backspace" | "BackSpace" => "BackSpace",
        "Tab" => "Tab",
        "Delete" | "Del" => "Delete",
        "Space" | "space" => "space",
        "Up" | "Down" | "Left" | "Right" => k,
        "Home" | "End" | "Insert" | "Menu" | "Print" => k,
        "Prior" | "Page_Up" => "Prior",
        "Next" | "Page_Down" => "Next",
        "F1" | "F2" | "F3" | "F4" | "F5" | "F6" | "F7" | "F8" | "F9" | "F10" | "F11" | "F12" => k,
        _ if k.chars().count() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric() || "-_=[];,./`".contains(c)) => k,
        _ => return None,
    };
    Some(mapped.to_string())
}

fn fnum(v: &Value, key: &str) -> Option<f64> {
    let x = v.get(key)?;
    if let Some(f) = x.as_f64() {
        return Some(f);
    }
    x.as_str().and_then(|s| s.parse::<f64>().ok())
}

fn clamp_num(x: f64, lo: f64, hi: f64) -> f64 {
    if x.is_nan() { 0.0 } else { x.max(lo).min(hi) }
}

/// Apply one input event. Shared by `POST /api/remote/input` and the WS feed.
pub fn apply_input(st: &RemoteState, ev: &Value) -> Result<(), String> {
    let action = ev.get("a").and_then(|a| a.as_str()).unwrap_or("");
    if !probe().xdotool {
        return Err("xdotool is not installed on the host".to_string());
    }
    match action {
        "rel" => {
            let dx = clamp_num(fnum(ev, "dx").unwrap_or(0.0), -2000.0, 2000.0).round() as i64;
            let dy = clamp_num(fnum(ev, "dy").unwrap_or(0.0), -2000.0, 2000.0).round() as i64;
            if dx == 0 && dy == 0 {
                return Ok(());
            }
            // Read the start position before the move is queued so the cache
            // can't count the same motion twice.
            let (cx, cy) = pointer_now(st, Duration::from_secs(2));
            input_send(st, &format!("mousemove_relative -- {} {}", dx, dy))?;
            let (nx, ny) = clamp_pointer(st, cx + dx as i32, cy + dy as i32);
            pointer_set(st, nx, ny);
            Ok(())
        }
        "abs" => {
            let nx = clamp_num(fnum(ev, "x").unwrap_or(0.0), 0.0, 1.0);
            let ny = clamp_num(fnum(ev, "y").unwrap_or(0.0), 0.0, 1.0);
            let (w, h) = display_size(st);
            let px = (nx * (w.saturating_sub(1)) as f64).round() as u32;
            let py = (ny * (h.saturating_sub(1)) as f64).round() as u32;
            input_send(st, &format!("mousemove {} {}", px, py))?;
            pointer_set(st, px as i32, py as i32);
            Ok(())
        }
        // "Stop piloting": let go of anything a client is holding down.
        "release" => {
            release_all(st);
            Ok(())
        }
        "click" | "dbl" | "right" | "middle" => {
            let btn = match action {
                "right" => 3,
                "middle" => 2,
                _ => ev.get("b").and_then(|b| b.as_i64()).unwrap_or(1).clamp(1, 3),
            };
            let n = match action {
                "dbl" => 2,
                _ => ev.get("n").and_then(|b| b.as_i64()).unwrap_or(1).clamp(1, 3),
            };
            if n > 1 {
                input_send(st, &format!("click --repeat {} --delay 70 {}", n, btn))
            } else {
                input_send(st, &format!("click {}", btn))
            }
        }
        "down" | "up" => {
            let btn = ev.get("b").and_then(|b| b.as_i64()).unwrap_or(1).clamp(1, 5);
            input_send(st, &format!("mouse{} {}", action, btn))
        }
        "scroll" => {
            let dy = fnum(ev, "dy").unwrap_or(0.0);
            let dx = fnum(ev, "dx").unwrap_or(0.0);
            let mut sent = false;
            if dy.abs() >= 0.01 {
                let n = dy.abs().round().clamp(1.0, 12.0) as i64;
                let btn = if dy > 0.0 { 5 } else { 4 };
                input_send(st, &format!("click --repeat {} --delay 12 {}", n, btn))?;
                sent = true;
            }
            if dx.abs() >= 0.01 {
                let n = dx.abs().round().clamp(1.0, 12.0) as i64;
                let btn = if dx > 0.0 { 7 } else { 6 };
                input_send(st, &format!("click --repeat {} --delay 12 {}", n, btn))?;
                sent = true;
            }
            let _ = sent;
            Ok(())
        }
        "key" | "keydown" | "keyup" => {
            let raw = ev.get("k").and_then(|k| k.as_str()).unwrap_or("");
            let parts: Vec<String> = if action == "key" {
                let mut out = Vec::new();
                for tok in raw.split('+') {
                    match xdo_key(tok) {
                        Some(s) => out.push(s),
                        None => return Err(format!("unknown key: {}", tok)),
                    }
                }
                out
            } else {
                match xdo_key(raw) {
                    Some(s) => vec![s],
                    None => return Err(format!("unknown key: {}", raw)),
                }
            };
            if parts.is_empty() {
                return Err("missing key".to_string());
            }
            let combo = parts.join("+");
            match action {
                "keydown" => input_send(st, &format!("keydown {}", combo)),
                "keyup" => input_send(st, &format!("keyup {}", combo)),
                _ => input_send(st, &format!("key --delay 12 {}", combo)),
            }
        }
        "text" => {
            let text = ev.get("t").and_then(|t| t.as_str()).unwrap_or("");
            let text: String = text.chars().filter(|c| *c != '\u{0}').take(2000).collect();
            // Optional trailing key press in the same xdotool invocation, so it
            // can never overtake the typed text (the composer sends text + Enter).
            let tail: Option<String> = match ev.get("enter") {
                Some(Value::Bool(true)) => Some("Return".to_string()),
                Some(Value::String(s)) if !s.is_empty() => {
                    let mut out = Vec::new();
                    for tok in s.split('+') {
                        match xdo_key(tok) {
                            Some(k) => out.push(k),
                            None => return Err(format!("unknown key: {}", tok)),
                        }
                    }
                    Some(out.join("+"))
                }
                _ => None,
            };
            if text.is_empty() && tail.is_none() {
                return Ok(());
            }
            // `xdotool` runs ONE command per invocation (`type ... key ...`
            // would type the word "key" as text), so type and the trailing key
            // are two separate calls, run back to back in one worker thread.
            // Workers are serialised so two sends can never interleave their
            // typing and their Return keys.
            std::thread::spawn(move || {
                static TEXT_QUEUE: Mutex<()> = Mutex::new(());
                let _turn = TEXT_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                if !text.is_empty() {
                    let _ = Command::new("xdotool")
                        .args(["type", "--delay", "6", "--"])
                        .arg(&text)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                if let Some(combo) = tail {
                    let _ = Command::new("xdotool")
                        .args(["key", "--delay", "12"])
                        .arg(&combo)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            });
            Ok(())
        }
        other => Err(format!("unknown input action: {}", other)),
    }
}

/* ───────────────────────── WebSocket + capture pipeline ───────────────────────── */

const WS_MAX_CLIENT_QUEUE: usize = 8;

#[derive(Clone, PartialEq, Debug)]
struct CaptureCfg {
    capture: String, // xdamage | poll
    encoder: String, // vaapi-ihd | vaapi-i965 | x264
    quality: String, // 540 | 720 | 768
    fps: String,     // 60 | 30
    latency: String, // low
}

impl Default for CaptureCfg {
    fn default() -> Self {
        CaptureCfg {
            capture: "xdamage".to_string(),
            encoder: "vaapi-ihd".to_string(),
            quality: "720".to_string(),
            fps: "60".to_string(),
            latency: "low".to_string(),
        }
    }
}

enum Outbound {
    Frame(Vec<u8>),
    Text(String),
    Pong(Vec<u8>),
}

struct ClientHandle {
    id: u64,
    out: std::sync::mpsc::SyncSender<Outbound>,
    cfg: Mutex<CaptureCfg>,
    await_idr: std::sync::atomic::AtomicBool,
    closed: std::sync::atomic::AtomicBool,
    /// SHA-256 of the device cookie this socket authenticated with (None = master token).
    device: Option<String>,
    /// Presses this client started and has not ended yet.
    held: Mutex<Held>,
    /// Set by the reader on `{type:"pointer"}`; the writer sends one reply.
    pointer_want: std::sync::atomic::AtomicBool,
}

impl ClientHandle {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

fn capture_cfg(_st: &RemoteState, v: &Value) -> Result<CaptureCfg, String> {
    let p = probe();
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let capture = match get("capture").as_str() {
        "" | "auto" => "xdamage".to_string(),
        x @ ("xdamage" | "poll") => x.to_string(),
        other => return Err(format!("unknown capture mode: {}", other)),
    };
    if !(p.gst && p.ximagesrc) {
        return Err("capture unavailable: GStreamer ximagesrc is missing".to_string());
    }
    let encoder = match get("encoder").as_str() {
        "" | "auto" => resolved_encoder(p).to_string(),
        "vaapi-ihd" if vaapi_ok(p) && p.ihd => "vaapi-ihd".to_string(),
        "vaapi-i965" if vaapi_ok(p) && p.i965 => "vaapi-i965".to_string(),
        "x264" if p.x264 => "x264".to_string(),
        other => return Err(format!("encoder unavailable on this PC: {}", other)),
    };
    if encoder.is_empty() {
        return Err("no H.264 encoder is available on this PC".to_string());
    }
    let quality = match get("quality").as_str() {
        "" => "720".to_string(),
        q @ ("540" | "720" | "768") => q.to_string(),
        other => return Err(format!("unknown quality: {}", other)),
    };
    let fps = match get("fps").as_str() {
        "" | "60" | "change" => "60".to_string(),
        "30" => "30".to_string(),
        other => return Err(format!("unknown fps: {}", other)),
    };
    let latency = match get("latency").as_str() {
        "" | "low" => "low".to_string(),
        "balanced" => return Err("latency mode \"balanced\" is not implemented".to_string()),
        other => return Err(format!("unknown latency: {}", other)),
    };
    if let Some(t) = v.get("transport").and_then(|x| x.as_str()) {
        if !t.is_empty() && t != "ws" {
            return Err(format!("transport not implemented: {}", t));
        }
    }
    Ok(CaptureCfg { capture, encoder, quality, fps, latency })
}

fn pipeline_args(cfg: &CaptureCfg, dw: u32, dh: u32, display: &str) -> (Vec<String>, Option<&'static str>) {
    let (ow, oh) = match cfg.quality.as_str() {
        "540" => (960u32, 540u32),
        "768" => (dw, dh),
        _ => (1280u32, 720u32),
    };
    let qp: u32 = match cfg.quality.as_str() {
        "540" => 26,
        "768" => 22,
        _ => 24,
    };
    let fps_req: u32 = cfg.fps.parse().unwrap_or(60);
    let fps = if cfg.encoder == "x264" { fps_req.min(30) } else { fps_req.min(60) };
    let gop = fps.max(30);
    let mut a: Vec<String> = vec![
        "-q".into(),
        "ximagesrc".into(),
        format!("display-name={}", display),
        format!("use-damage={}", cfg.capture != "poll"),
        // The X cursor is not burned into the stream: the phone draws its own
        // cursor at the pointer position the daemon reports.
        "show-pointer=false".into(),
        "startx=0".into(),
        "starty=0".into(),
        format!("endx={}", dw.saturating_sub(1)),
        format!("endy={}", dh.saturating_sub(1)),
        "!".into(),
        format!("video/x-raw,framerate={}/1", fps),
        "!".into(),
    ];
    let mut drv = None;
    if cfg.encoder.starts_with("vaapi") {
        a.extend([
            "vaapipostproc".into(),
            format!("width={}", ow),
            format!("height={}", oh),
            "!".into(),
            "video/x-raw(memory:VASurface),format=NV12".into(),
            "!".into(),
            "vaapih264enc".into(),
            "rate-control=cqp".into(),
            format!("init-qp={}", qp),
            format!("min-qp={}", qp.saturating_sub(4)),
            format!("max-qp={}", qp + 8),
            format!("keyframe-period={}", gop),
            "aud=true".into(),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ]);
        drv = Some(if cfg.encoder == "vaapi-i965" { "i965" } else { "iHD" });
    } else {
        a.extend([
            "videoscale".into(),
            "!".into(),
            format!("video/x-raw,width={},height={}", ow, oh),
            "!".into(),
            "videoconvert".into(),
            "!".into(),
            "video/x-raw,format=I420".into(),
            "!".into(),
            "x264enc".into(),
            "tune=zerolatency".into(),
            "speed-preset=ultrafast".into(),
            format!("key-int-max={}", gop),
            "bframes=0".into(),
            "aud=true".into(),
            "byte-stream=true".into(),
            "!".into(),
            "fdsink".into(),
            "fd=1".into(),
        ]);
    }
    (a, drv)
}

struct Pipeline {
    child: Child,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    stderr: Arc<Mutex<String>>,
}

fn spawn_pipeline(cfg: &CaptureCfg, dw: u32, dh: u32) -> Result<Pipeline, String> {
    let display = std::env::var("DISPLAY").ok().filter(|d| !d.trim().is_empty()).unwrap_or_else(|| ":0".to_string());
    let (args, drv) = pipeline_args(cfg, dw, dh, &display);
    let mut cmd = Command::new("gst-launch-1.0");
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(d) = drv {
        cmd.env("LIBVA_DRIVER_NAME", d);
    }
    let mut child = cmd.spawn().map_err(|e| format!("failed to start gst-launch-1.0: {}", e))?;
    let mut out = child.stdout.take().ok_or_else(|| "pipeline stdout missing".to_string())?;
    let mut err = child.stderr.take().ok_or_else(|| "pipeline stderr missing".to_string())?;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new()
        .name("remote-capture".into())
        .spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let errbuf = Arc::new(Mutex::new(String::new()));
    let eb = errbuf.clone();
    let _ = std::thread::Builder::new().name("remote-capture-err".into()).spawn(move || {
        let mut b = [0u8; 1024];
        loop {
            match err.read(&mut b) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut g = eb.lock().unwrap_or_else(|e| e.into_inner());
                    if g.len() > 4000 {
                        g.drain(..2000);
                    }
                    g.push_str(&String::from_utf8_lossy(&b[..n]));
                }
            }
        }
    });
    Ok(Pipeline { child, rx, stderr: errbuf })
}

fn kill_pipeline(p: &mut Pipeline) {
    let _ = p.child.kill();
    let _ = p.child.wait();
}

/// Split an Annex-B byte stream into access units on AUD NALs and make sure
/// every IDR carries the cached SPS/PPS (late joiners and restart recovery).
#[derive(Default)]
struct AuSplitter {
    pending: Vec<u8>,
    sps: Vec<u8>,
    pps: Vec<u8>,
}

/// (start including start-code prefix, payload offset, nal type)
fn scan_nals(au: &[u8]) -> Vec<(usize, usize, u8)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 3 <= au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            let payload = i + 3;
            if payload >= au.len() {
                break;
            }
            let t = au[payload] & 0x1f;
            let start = if i > 0 && au[i - 1] == 0 { i - 1 } else { i };
            out.push((start, payload, t));
            i = payload + 1;
        } else {
            i += 1;
        }
    }
    out
}

impl AuSplitter {
    fn finish(&mut self, au_raw: Vec<u8>) -> (bool, Vec<u8>) {
        let nals = scan_nals(&au_raw);
        if nals.is_empty() {
            return (false, au_raw);
        }
        let mut has_sps = false;
        let mut has_pps = false;
        let mut key = false;
        for (idx, &(start, _payload, t)) in nals.iter().enumerate() {
            let end = if idx + 1 < nals.len() { nals[idx + 1].0 } else { au_raw.len() };
            match t {
                7 => {
                    has_sps = true;
                    self.sps = au_raw[start..end].to_vec();
                }
                8 => {
                    has_pps = true;
                    self.pps = au_raw[start..end].to_vec();
                }
                5 => key = true,
                _ => {}
            }
        }
        if key && (!has_sps || !has_pps) && !self.sps.is_empty() && !self.pps.is_empty() {
            let first_end = if nals.len() > 1 { nals[1].0 } else { au_raw.len() };
            let mut out = Vec::with_capacity(au_raw.len() + self.sps.len() + self.pps.len());
            out.extend_from_slice(&au_raw[..first_end]);
            if !has_sps {
                out.extend_from_slice(&self.sps);
            }
            if !has_pps {
                out.extend_from_slice(&self.pps);
            }
            out.extend_from_slice(&au_raw[first_end..]);
            return (key, out);
        }
        (key, au_raw)
    }

    fn push(&mut self, data: &[u8], sink: &mut dyn FnMut(bool, Vec<u8>)) {
        self.pending.extend_from_slice(data);
        if self.pending.len() > 8 * 1024 * 1024 {
            self.pending.clear();
        }
        loop {
            let mut auds: Vec<usize> = Vec::new();
            let mut i = 0usize;
            while i + 4 <= self.pending.len() {
                if self.pending[i] == 0 && self.pending[i + 1] == 0 && self.pending[i + 2] == 1 && self.pending[i + 3] == 9 {
                    auds.push(i);
                    i += 4;
                } else {
                    i += 1;
                }
            }
            if auds.len() < 2 {
                break;
            }
            let starts: Vec<usize> = auds.iter().map(|&p| if p > 0 && self.pending[p - 1] == 0 { p - 1 } else { p }).collect();
            for w in starts.windows(2) {
                let au = self.pending[w[0]..w[1]].to_vec();
                let (key, bytes) = self.finish(au);
                sink(key, bytes);
            }
            let last = *starts.last().unwrap();
            self.pending.drain(..last);
        }
    }
}

pub fn broadcast_text(st: &RemoteState, v: &Value) {
    let s = v.to_string();
    let Ok(clients) = st.clients_v.lock() else { return };
    for h in clients.iter() {
        if !h.is_closed() {
            let _ = h.out.try_send(Outbound::Text(s.clone()));
        }
    }
}

fn broadcast_frame(st: &RemoteState, key: bool, au: Vec<u8>) {
    st.frames.fetch_add(1, Ordering::Relaxed);
    st.bytes.fetch_add(au.len() as u64, Ordering::Relaxed);
    let Ok(clients) = st.clients_v.lock() else { return };
    for h in clients.iter() {
        if h.is_closed() {
            continue;
        }
        if h.await_idr.load(Ordering::Relaxed) && !key {
            continue;
        }
        match h.out.try_send(Outbound::Frame(au.clone())) {
            Ok(()) => {
                if key {
                    h.await_idr.store(false, Ordering::Relaxed);
                }
            }
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                // Lagging client: skip deltas until the next IDR.
                h.await_idr.store(true, Ordering::Relaxed);
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                h.closed.store(true, Ordering::Relaxed);
            }
        }
    }
}

fn supervisor_loop(st: Arc<RemoteState>) {
    let mut pipe: Option<(CaptureCfg, Pipeline, AuSplitter)> = None;
    loop {
        let has_clients = st.clients_v.lock().map(|c| c.iter().any(|h| !h.is_closed())).unwrap_or(false);
        let want = st.desired.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !has_clients {
            if let Some((_, mut p, _)) = pipe.take() {
                kill_pipeline(&mut p);
                *st.pipeline.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            std::thread::sleep(Duration::from_millis(120));
            continue;
        }
        let running_ok = match pipe.as_mut() {
            Some((cfg, p, _)) => *cfg == want && !matches!(p.child.try_wait(), Ok(Some(_))),
            None => false,
        };
        if !running_ok {
            if let Some((_, mut p, _)) = pipe.take() {
                kill_pipeline(&mut p);
                let _ = p.stderr.lock().map(|s| s.trim().to_string());
            }
            let (dw, dh) = display_size(&st);
            match spawn_pipeline(&want, dw, dh) {
                Ok(p) => {
                    *st.pipeline.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!(
                        "{} · {} · {}p · {} fps",
                        want.encoder, want.capture, want.quality, want.fps
                    ));
                    *st.last_error.lock().unwrap_or_else(|e| e.into_inner()) = String::new();
                    if let Ok(clients) = st.clients_v.lock() {
                        for h in clients.iter() {
                            h.await_idr.store(true, Ordering::Relaxed);
                        }
                    }
                    pipe = Some((want.clone(), p, AuSplitter::default()));
                }
                Err(e) => {
                    *st.last_error.lock().unwrap_or_else(|e| e.into_inner()) = e.clone();
                    broadcast_text(&st, &json!({"type": "error", "scope": "pipeline", "message": e}));
                    std::thread::sleep(Duration::from_millis(900));
                    continue;
                }
            }
        }
        let disconnected = {
            let (_, p, splitter) = pipe.as_mut().unwrap();
            match p.rx.recv_timeout(Duration::from_millis(120)) {
                Ok(chunk) => {
                    splitter.push(&chunk, &mut |key, au| broadcast_frame(&st, key, au));
                    false
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => true,
            }
        };
        if disconnected {
            if let Some((_, mut p, _)) = pipe.take() {
                let status = p.child.wait().map(|s| s.to_string()).unwrap_or_default();
                kill_pipeline(&mut p);
                let msg = p.stderr.lock().map(|s| s.trim().to_string()).unwrap_or_default();
                let detail = if msg.is_empty() {
                    format!("capture pipeline exited ({})", status.trim())
                } else {
                    format!("capture pipeline stopped: {}", msg.chars().take(300).collect::<String>())
                };
                *st.last_error.lock().unwrap_or_else(|e| e.into_inner()) = detail.clone();
                *st.pipeline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                broadcast_text(&st, &json!({"type": "error", "scope": "pipeline", "message": detail}));
                std::thread::sleep(Duration::from_millis(1200));
            }
        }
    }
}

fn ws_accept(key: &str) -> String {
    b64(&sha1(format!("{}{}", key, WS_GUID).as_bytes()))
}

fn ws_write_frame(w: &mut impl Write, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut head = [0u8; 10];
    head[0] = 0x80 | opcode;
    let n = payload.len();
    let hlen = if n < 126 {
        head[1] = n as u8;
        2
    } else if n < 65536 {
        head[1] = 126;
        head[2..4].copy_from_slice(&(n as u16).to_be_bytes());
        4
    } else {
        head[1] = 127;
        head[2..10].copy_from_slice(&(n as u64).to_be_bytes());
        10
    };
    w.write_all(&head[..hlen])?;
    w.write_all(payload)?;
    w.flush()
}

/// Read one client frame: (fin, opcode, payload). Ok(None) on clean EOF.
fn ws_read_frame(r: &mut impl Read) -> Result<Option<(bool, u8, Vec<u8>)>, String> {
    let mut b = [0u8; 2];
    match r.read_exact(&mut b) {
        Ok(()) => {}
        Err(_) => return Ok(None),
    }
    let fin = b[0] & 0x80 != 0;
    let opcode = b[0] & 0x0f;
    let masked = b[1] & 0x80 != 0;
    let len7 = b[1] & 0x7f;
    let len: u64 = match len7 {
        126 => {
            let mut e = [0u8; 2];
            r.read_exact(&mut e).map_err(|e| e.to_string())?;
            u16::from_be_bytes(e) as u64
        }
        127 => {
            let mut e = [0u8; 8];
            r.read_exact(&mut e).map_err(|e| e.to_string())?;
            u64::from_be_bytes(e)
        }
        x => x as u64,
    };
    if len > 1_048_576 {
        return Err("client frame too large".to_string());
    }
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask).map_err(|e| e.to_string())?;
    }
    let mut payload = vec![0u8; len as usize];
    if len > 0 {
        r.read_exact(&mut payload).map_err(|e| e.to_string())?;
    }
    if masked {
        for (i, p) in payload.iter_mut().enumerate() {
            *p ^= mask[i % 4];
        }
    }
    Ok(Some((fin, opcode, payload)))
}

fn on_ws_text(st: &Arc<RemoteState>, handle: &Arc<ClientHandle>, text: &str) {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return };
    match v.get("type").and_then(|t| t.as_str()) {
        Some("config") => match capture_cfg(st, &v) {
            Ok(cfg) => {
                if let Ok(mut c) = handle.cfg.lock() {
                    *c = cfg.clone();
                }
                if let Ok(mut d) = st.desired.lock() {
                    let changed = *d != cfg;
                    *d = cfg.clone();
                    if changed {
                        let _ = handle.out.try_send(Outbound::Text(json!({"type": "config", "ok": true, "config": {
                            "capture": cfg.capture, "encoder": cfg.encoder, "quality": cfg.quality, "fps": cfg.fps, "latency": cfg.latency
                        }}).to_string()));
                    }
                }
            }
            Err(e) => {
                let _ = handle.out.try_send(Outbound::Text(json!({"type": "error", "scope": "config", "message": e}).to_string()));
            }
        },
        // Input from the phone's live socket: tracked per client so whatever
        // is still held gets released when this client stops or disconnects.
        Some("input") => ws_input(st, handle, &v),
        Some("pointer") => {
            // ~10 Hz while the phone shows the live view. Answered by the
            // writer thread itself (see ClientHandle::pointer_want) so a full
            // video queue can never drop a cursor update. `pointer_now` only
            // asks X when nothing was injected recently, so a phone-driven
            // pointer costs no extra processes, while the PC's own mouse
            // still shows up within one poll.
            handle.pointer_want.store(true, Ordering::Release);
        }
        Some("ping") => {
            let ts = v.get("t").cloned().unwrap_or(Value::Null);
            let _ = handle.out.try_send(Outbound::Text(json!({"type": "pong", "t": ts}).to_string()));
        }
        _ => {
            if v.get("a").is_some() {
                ws_input(st, handle, &v);
            }
        }
    }
}

/// One input event from a live socket. Applies it, remembers held buttons and
/// keys for the release-on-disconnect, and reports rejected events back to
/// the phone so a key that can't be injected is never silently dropped.
fn ws_input(st: &RemoteState, handle: &ClientHandle, v: &Value) {
    let action = v.get("a").and_then(|a| a.as_str()).unwrap_or("");
    if action == "release" {
        release_held(st, handle);
        return;
    }
    match apply_input(st, v) {
        Ok(()) => {
            let mut h = handle.held.lock().unwrap_or_else(|e| e.into_inner());
            match action {
                "down" => {
                    h.buttons.insert(v.get("b").and_then(|b| b.as_i64()).unwrap_or(1).clamp(1, 5));
                }
                "up" => {
                    h.buttons.remove(&v.get("b").and_then(|b| b.as_i64()).unwrap_or(1).clamp(1, 5));
                }
                "keydown" => {
                    if let Some(k) = v.get("k").and_then(|k| k.as_str()).and_then(xdo_key) {
                        h.keys.insert(k);
                    }
                }
                "keyup" => {
                    if let Some(k) = v.get("k").and_then(|k| k.as_str()).and_then(xdo_key) {
                        h.keys.remove(&k);
                    }
                }
                _ => {}
            }
        }
        Err(e) => {
            let _ = handle.out.try_send(
                Outbound::Text(json!({"type": "error", "scope": "input", "message": e}).to_string()),
            );
        }
    }
}

fn handle_ws(mut stream: TcpStream, _query: &str, headers: &HashMap<String, String>, master_token: &str, st: Arc<RemoteState>) {
    if !authorized(headers, master_token, &st) {
        respond(&mut stream, 401, &[], &err_body("unauthorized"));
        return;
    }
    let key = headers.get("sec-websocket-key").cloned().unwrap_or_default();
    let upgrade = headers.get("upgrade").map(|u| u.to_lowercase().contains("websocket")).unwrap_or(false);
    if key.is_empty() || !upgrade {
        respond(&mut stream, 400, &[], &err_body("expected WebSocket upgrade"));
        return;
    }
    let active = st.clients_v.lock().map(|c| c.iter().filter(|h| !h.is_closed()).count()).unwrap_or(0);
    if active as u64 >= MAX_WS_CLIENTS {
        respond(&mut stream, 503, &[], &err_body("too many stream clients (max 3)"));
        return;
    }
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
        ws_accept(&key)
    );
    if stream.write_all(handshake.as_bytes()).is_err() {
        return;
    }
    let _ = stream.set_nodelay(true);
    // The phone pings every ~1.5 s while the view is on screen. A socket that
    // has been silent for 15 s is gone (Wi-Fi drop, screen off, app killed):
    // closing it frees a client slot and releases any held buttons/keys.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let Ok(read_half) = stream.try_clone() else { return };

    let (tx, rx) = std::sync::mpsc::sync_channel::<Outbound>(WS_MAX_CLIENT_QUEUE);
    let id = st.next_client.fetch_add(1, Ordering::Relaxed) + 1;
    let default_cfg = st.desired.lock().map(|d| d.clone()).unwrap_or_default();
    let handle = Arc::new(ClientHandle {
        id,
        out: tx.clone(),
        cfg: Mutex::new(default_cfg.clone()),
        await_idr: std::sync::atomic::AtomicBool::new(true),
        closed: std::sync::atomic::AtomicBool::new(false),
        device: device_from_headers(headers, &st),
        held: Mutex::new(Held::default()),
        pointer_want: std::sync::atomic::AtomicBool::new(false),
    });
    if let Ok(mut clients) = st.clients_v.lock() {
        clients.push(handle.clone());
    }
    st.sup_started.call_once(|| {
        let sup_st = st.clone();
        let _ = std::thread::Builder::new().name("remote-capture-sup".into()).spawn(move || supervisor_loop(sup_st));
    });
    let hello = json!({
        "type": "hello",
        "client": id,
        "host": host_name(),
        "display": {"width": display_size(&st).0, "height": display_size(&st).1},
        "input": probe().xdotool,
    })
    .to_string();
    let _ = tx.try_send(Outbound::Text(hello));

    // Reader: client → server JSON frames.
    let r_st = st.clone();
    let r_handle = handle.clone();
    let _ = std::thread::Builder::new().name("remote-ws-reader".into()).spawn(move || {
        let mut r = read_half;
        let mut frag: Vec<u8> = Vec::new();
        let mut frag_op: u8 = 0;
        loop {
            let (fin, op, payload) = match ws_read_frame(&mut r) {
                Ok(Some(f)) => f,
                _ => break,
            };
            match op {
                0x8 => break,
                0x9 => {
                    let _ = r_handle.out.try_send(Outbound::Pong(payload));
                }
                0xA => {}
                0x0 | 0x1 | 0x2 => {
                    if op != 0x0 {
                        frag.clear();
                        frag_op = op;
                    }
                    frag.extend_from_slice(&payload);
                    if frag.len() > 512 * 1024 {
                        break;
                    }
                    if fin {
                        if frag_op == 0x1 {
                            if let Ok(text) = String::from_utf8(frag.clone()) {
                                on_ws_text(&r_st, &r_handle, &text);
                            }
                        }
                        frag.clear();
                    }
                }
                _ => break,
            }
        }
        r_handle.closed.store(true, Ordering::Relaxed);
        // Release right away from the reader: the writer may be parked in
        // recv_timeout with no frames left to send.
        release_held(&r_st, &r_handle);
    });

    // Writer: server → client frames + keepalive pings.
    let mut last_ping = Instant::now();
    loop {
        if handle.is_closed() {
            break;
        }
        // Pointer replies are coalesced through an atomic flag instead of the
        // outbound queue: the queue can be full of video frames, and a cursor
        // update must never be dropped or wait behind them.
        if handle.pointer_want.swap(false, Ordering::AcqRel) {
            let (x, y) = pointer_now(&st, Duration::from_millis(120));
            let (w, h) = display_size(&st);
            let msg = json!({"type": "pointer", "x": x, "y": y, "w": w, "h": h}).to_string();
            if ws_write_frame(&mut stream, 0x1, msg.as_bytes()).is_err() {
                break;
            }
            last_ping = Instant::now();
            continue;
        }
        // Short poll so a pointer request arriving while the stream is idle
        // is answered right away (a blocked recv would hold it for seconds).
        match rx.recv_timeout(Duration::from_millis(60)) {
            Ok(Outbound::Frame(f)) => {
                if ws_write_frame(&mut stream, 0x2, &f).is_err() {
                    break;
                }
            }
            Ok(Outbound::Text(t)) => {
                if ws_write_frame(&mut stream, 0x1, t.as_bytes()).is_err() {
                    break;
                }
            }
            Ok(Outbound::Pong(p)) => {
                if ws_write_frame(&mut stream, 0xA, &p).is_err() {
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if last_ping.elapsed() >= Duration::from_secs(10) {
                    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                    if ws_write_frame(&mut stream, 0x9, &ts.to_be_bytes()).is_err() {
                        break;
                    }
                    last_ping = Instant::now();
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    handle.closed.store(true, Ordering::Relaxed);
    // Idempotent backstop: whatever the reader couldn't release (e.g. the
    // writer failed first) is let go here.
    release_held(&st, &handle);
    if let Ok(mut clients) = st.clients_v.lock() {
        clients.retain(|h| h.id != id);
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}


/// Ask the running daemon for the live pairing state (rotates an expired code,
/// includes the QR SVG). Falls back to None when the daemon is not reachable.
fn fetch_pairing_live(dir: &PathBuf) -> Option<Value> {
    let meta: Value = serde_json::from_str(&fs::read_to_string(dir.join("daemon.json")).ok()?).ok()?;
    let token = meta.get("token")?.as_str()?.to_string();
    let port = meta.get("port").and_then(|p| p.as_u64()).unwrap_or(port_hint() as u64);
    let res = ureq::get(&format!("http://127.0.0.1:{}/api/remote/pairing", port))
        .set("Authorization", &format!("Bearer {}", token))
        .timeout(Duration::from_secs(2))
        .call()
        .ok()?;
    let v: Value = serde_json::from_str(&res.into_string().ok()?).ok()?;
    if v.get("ok").and_then(|o| o.as_bool()) == Some(true) { Some(v) } else { None }
}

/// Locate remote-companion.py: env override, the install prefix
/// (<prefix>/share/photon/), or the repo checkout next to target/.
fn find_companion_script() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("PHOTON_COMPANION_SCRIPT") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let exe = std::env::current_exe().ok()?;
    if let Some(prefix) = exe.parent().and_then(|b| b.parent()) {
        let p = prefix.join("share/photon/remote-companion.py");
        if p.is_file() {
            return Some(p);
        }
    }
    for anc in exe.ancestors().skip(1) {
        let p = anc.join("scripts/remote-companion.py");
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn uid() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| t.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|n| n.parse().ok()))
        .unwrap_or(1000)
}

/// True if a companion window already holds the per-port flock (the same
/// lock scripts/remote-companion.py holds for its lifetime). Probing both
/// candidate dirs mirrors the script's XDG_RUNTIME_DIR → ~/.cache fallback.
fn companion_already_open(port: u16) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let name = format!("photon-remote-companion-{}.lock", port);
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
            if !rt.is_empty() {
                dirs.push(PathBuf::from(rt));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                dirs.push(PathBuf::from(home).join(".cache/photon-remote"));
            }
        }
        for d in dirs {
            let path = d.join(&name);
            if let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
                let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                if rc != 0 {
                    return true;
                }
                unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            }
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = port;
        false
    }
}

/// Detached GTK/WebKit companion window pointing at http://127.0.0.1:<port>/apps/companion/.
pub fn open_companion(dir: &PathBuf) -> bool {
    let Some(script) = find_companion_script() else {
        return false;
    };
    let port = fs::read_to_string(dir.join("daemon.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("port").and_then(|p| p.as_u64()))
        .unwrap_or(port_hint() as u64);
    // Single-instance: a companion for this daemon already holds its lock.
    // Report success (a window is open) without spawning another one; the
    // script's own flock is the backstop if two spawns race past this.
    if companion_already_open(port as u16) {
        return true;
    }
    let url = format!("http://127.0.0.1:{}/apps/companion/", port);
    let mut cmd = Command::new("setsid");
    cmd.arg("python3")
        .arg(&script)
        .arg("--url")
        .arg(&url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Launched from a non-graphical shell (SSH, cron, agent): point GTK at the
    // logged-in desktop session of this user.
    let missing = |k: &str| std::env::var(k).map(|v| v.is_empty()).unwrap_or(true);
    let rt = format!("/run/user/{}", uid());
    if missing("DISPLAY") {
        cmd.env("DISPLAY", ":0");
        if missing("XAUTHORITY") {
            let xa = format!("{}/gdm/Xauthority", rt);
            if std::path::Path::new(&xa).is_file() {
                cmd.env("XAUTHORITY", xa);
            }
        }
    }
    if missing("XDG_RUNTIME_DIR") && std::path::Path::new(&rt).is_dir() {
        cmd.env("XDG_RUNTIME_DIR", &rt);
        if missing("DBUS_SESSION_BUS_ADDRESS") {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/bus", rt));
        }
    }
    cmd.spawn().map(|_| true).unwrap_or(false)
}

/// `photon remote` — print the pairing URL, code and terminal QR, and open the
/// PC companion window (unless --no-window / PHOTON_REMOTE_NO_WINDOW).
pub fn print_pairing(dir: &PathBuf) {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let no_window = args.iter().any(|a| a == "--no-window")
        || std::env::var("PHOTON_REMOTE_NO_WINDOW").map(|v| !v.is_empty()).unwrap_or(false);
    let no_qr = args.iter().any(|a| a == "--no-qr");

    // Prefer the live daemon state (fresh code, auto-rotate); fall back to the file.
    let live = fetch_pairing_live(dir);
    let file: Option<Value> = fs::read_to_string(dir.join("remote-pairing.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    println!("Photon Remote");
    if live.is_none() && file.is_none() {
        println!("  No pairing info yet — start `photon serve` first (it writes data/remote-pairing.json).");
        return;
    }
    let v = live.clone().or(file);
    let v = v.unwrap_or(Value::Null);
    let url = v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let code = v.get("code").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let left = if v.get("expires_in").is_some() {
        v.get("expires_in").and_then(|x| x.as_u64()).unwrap_or(0)
    } else {
        v.get("expires_at").and_then(|x| x.as_u64()).unwrap_or(0).saturating_sub(now_secs())
    };
    let devices = v
        .get("devices")
        .map(|d| d.as_u64().map(|n| n as usize).or_else(|| d.as_array().map(|a| a.len())).unwrap_or_else(|| load_devices(dir).len()))
        .unwrap_or(0);
    if live.is_none() {
        println!("  (daemon not reachable on port {} — showing the last code written to disk)", port_hint());
    }
    println!("  Open on your phone: {}", url);
    println!("  Pairing code:       {}", code);
    if left > 0 {
        println!("  Code valid for:     {} min", (left + 59) / 60);
    } else {
        println!("  Code expired — ask the companion window or the phone page for a fresh one.");
    }
    println!("  Paired devices:     {}", devices);
    let served = v.get("serve").and_then(|x| x.as_bool()).unwrap_or_else(|| serve_ok(false));
    if !tailnet_host().is_empty() && url.starts_with("https://") && !served {
        println!("  Note: tailscale serve is not proxying port {} yet. Run:", port_hint());
        println!("        tailscale serve --bg {}   (or press Enable in the companion window)", port_hint());
    }
    if !no_qr && std::io::stdout().is_terminal() && !url.is_empty() && !code.is_empty() {
        let pair_url = format!("{}#code={}", url, code);
        if let Some(q) = qr::encode(&pair_url) {
            println!();
            print!("{}", q.terminal());
            println!();
        }
    }
    if !no_window {
        if open_companion(dir) {
            println!("  Companion window:   opening on this PC — scan its QR code with your phone");
        } else {
            println!(
                "  Companion window:   unavailable here (needs python3 + WebKitGTK). Open http://127.0.0.1:{}/apps/companion/ in a browser.",
                port_hint()
            );
        }
    }
}
