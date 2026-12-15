/* Photon Remote — PWA for the daemon's `remote` module.
 * Real mode (the default): pairing over /api/remote/pair, H.264 over the
 * /api/remote/ws WebSocket decoded with WebCodecs, xdotool input, /proc
 * telemetry. Preview mode (?screen=<key>): canvas-drawn desktop and mock
 * readings, marked "Demo" on screen, used for screenshots and design work. */
(() => {
  "use strict";

  /* ───────────────────────── helpers ───────────────────────── */
  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
  const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const rand = (a, b) => a + Math.random() * (b - a);
  const pad2 = (n) => String(n).padStart(2, "0");
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const haptic = (ms = 8) => { try { navigator.vibrate && navigator.vibrate(ms); } catch (e) {} };

  /* ───────────────────────── constants ───────────────────────── */
  const GROUPS = ["capture", "encoder", "quality", "fps", "latency", "transport"];
  const GROUP_NAMES = { capture: "Capture", encoder: "Encoder", quality: "Quality", fps: "Frame rate", latency: "Latency", transport: "Transport" };
  const GROUP_COLS = { capture: 2, encoder: 2, quality: 3, fps: 3, latency: 2, transport: 2 };
  const DEFAULTS = { capture: "auto", encoder: "auto", quality: "720", fps: "60", latency: "low", transport: "ws" };
  const K_SETTINGS = "photon.remote.settings.v1";
  const K_PAIRED = "photon.remote.paired.v1";
  // ?screen=<key> opens a simulated demo screen (used for previews/screenshots).
  // Without it the app talks to the daemon's real `remote` module.
  const IS_PREVIEW = new URLSearchParams(location.search).has("screen");

  // Mirrors what the daemon reports when its remote module is reachable
  // (`/api/remote/caps`); used for previews and before pairing.
  const FALLBACK_CAPS = {
    schema: 1, demo: true, source: "prototype",
    display: { width: 1366, height: 768, name: "eDP-1" },
    capture: [
      { id: "auto", name: "Auto", sub: "Picks the best available", ok: true },
      { id: "xdamage", name: "XDamage", sub: "Event-driven · lowest CPU", ok: true },
      { id: "poll", name: "Polled 60 Hz", sub: "Keeps sending even when idle", ok: true }
    ],
    encoder: [
      { id: "auto", name: "Auto", sub: "Fastest available", ok: true },
      { id: "vaapi-ihd", name: "VAAPI iHD", sub: "Intel Quick Sync · fastest", ok: true },
      { id: "vaapi-i965", name: "VAAPI i965", sub: "Older driver · slower", ok: false, reason: "driver unavailable" },
      { id: "x264", name: "Software x264", sub: "CPU only · caps at 30 fps", ok: true, warn: true }
    ],
    quality: [
      { id: "540", name: "Data saver", sub: "960 × 540", ok: true },
      { id: "720", name: "Balanced", sub: "1280 × 720", rec: true, ok: true },
      { id: "768", name: "Sharp", sub: "1366 × 768", ok: true }
    ],
    fps: [
      { id: "change", name: "On change", sub: "Up to 60 fps while moving", ok: true },
      { id: "30", name: "30 fps", sub: "Smooth · low data", ok: true },
      { id: "60", name: "60 fps", sub: "Ceiling · while moving", rec: true, ok: true }
    ],
    latency: [
      { id: "low", name: "Low latency", sub: "Zero lookahead", rec: true, ok: true },
      { id: "balanced", name: "Balanced", sub: "A little smoother", ok: false, reason: "not implemented yet" }
    ],
    transport: [
      { id: "ws", name: "H.264", sub: "WebSocket · WebCodecs", rec: true, ok: true },
      { id: "mjpeg", name: "MJPEG", sub: "Legacy browsers only", ok: false, warn: true, reason: "not implemented yet" }
    ],
    resolved: { capture: "xdamage", encoder: "vaapi-ihd" }
  };

  const PREVIEW = {
    "pair": { screen: "pair" },
    "install": { screen: "install" },
    "connect": { screen: "connect" },
    "trackpad": { screen: "live", mode: "trackpad" },
    "direct": { screen: "live", mode: "direct" },
    "keyboard": { screen: "live", mode: "trackpad", kbd: true },
    "landscape": { screen: "live", mode: "trackpad", landscape: true },
    "settings": { screen: "live", mode: "trackpad", sheet: "settings" },
    "pc": { screen: "live", mode: "trackpad", sheet: "monitor", tab: "pc" },
    "diagnostics": { screen: "live", mode: "trackpad", sheet: "monitor", tab: "stream" },
    "reconnect": { screen: "live", mode: "trackpad", reconnect: true },
    "offline-pc": { screen: "offline", offlineReason: "pc" },
    "offline-daemon": { screen: "offline", offlineReason: "daemon" }
  };

  /* ───────────────────────── state ───────────────────────── */
  const state = {
    screen: "pair", sheet: null, tab: "pc", mode: "trackpad", kbd: false,
    landscape: false, zoomed: false, zoom: 1, reconnect: false,
    offlineReason: "pc", mods: new Set(), caps: FALLBACK_CAPS,
    settings: { ...DEFAULTS }
  };
  /* ───────────────────────── live backend state ───────────────────────── */
  // `sim` only backs preview mode. In real mode the stream, input, pairing
  // and telemetry all go through the daemon's `remote` module.
  const live = {
    real: false, me: null, stat: null, statBusy: false,
    ws: null, open: false, want: false, shown: false, retries: 0, retryTimer: 0, pingTimer: 0, lastPing: 0,
    dec: null, decCodec: "", awaitKey: true, decFails: 0, errMsg: "",
    frames: 0, bytes: 0, ts: 0, decoded: 0, dropped: 0, rtt: 0, fpsRaw: 0, mbpsRaw: 0, win: [],
    rel: { dx: 0, dy: 0, raf: 0 }, scr: { dx: 0, dy: 0, timer: 0 },
    reconnecting: false, wake: null, lastToastAt: 0, cfg: null
  };
  const hostLabel = () => (live.me && (live.me.tailnet || live.me.host)) || "kyouka-v2.tail3f0e29.ts.net";
  const pcShort = () => (live.me && live.me.host) || "kyouka-v2";

  let isEmbed = false;
  let currentPreviewKey = "pair";
  let connectTimer = 0;
  let deferredPrompt = null;
  let toastTimer = 0;

  const store = {
    get(key, fallback) { try { const raw = localStorage.getItem(key); return raw == null ? fallback : JSON.parse(raw); } catch (e) { return fallback; } },
    set(key, value) { try { localStorage.setItem(key, JSON.stringify(value)); } catch (e) {} }
  };

  /* ───────────────────────── dom refs ───────────────────────── */
  const phone = $("#phone");
  const app = $("#app");
  const feed = $("#feed");
  const ctx = feed.getContext("2d");
  const scrim = $("#scrim");
  const sheets = { settings: $("#sheet-settings"), monitor: $("#sheet-monitor") };
  const liveLayout = $("#live-layout");
  const padLayer = $("#pad-layer");
  const stage = $("#stage");
  const composer = $("#composer");
  const composerInput = $("#composer-input");

  /* ───────────────────────── capabilities + settings ───────────────────────── */
  async function loadCaps() {
    let caps = FALLBACK_CAPS;
    if (!IS_PREVIEW) {
      // Real capability document from the daemon (cookie or Bearer auth).
      try {
        const res = await fetch("/api/remote/caps", { credentials: "same-origin", cache: "no-store" });
        if (res.ok) {
          const c = await res.json();
          if (c && Array.isArray(c.encoder) && Array.isArray(c.capture)) caps = c;
        } else if (res.status === 401) {
          live.needPair = true;
        }
      } catch (e) { /* offline: keep fallback for Settings */ }
    }
    state.caps = caps;
    const stored = store.get(K_SETTINGS, null);
    if (stored && typeof stored === "object") {
      for (const g of GROUPS) {
        const id = stored[g];
        if (id && Array.isArray(caps[g]) && caps[g].some((o) => o.id === id && o.ok !== false)) state.settings[g] = id;
      }
    }
  }

  function meta() {
    const caps = state.caps || FALLBACK_CAPS;
    const s = state.settings;
    const resolved = caps.resolved || {};
    const pick = (group, id) => (caps[group] || []).find((o) => o.id === id) || null;
    const capOpt = pick("capture", s.capture === "auto" ? resolved.capture : s.capture) || { id: "xdamage", name: "XDamage", sub: "" };
    const encOpt = pick("encoder", s.encoder === "auto" ? resolved.encoder : s.encoder) || { id: "vaapi-ihd", name: "VAAPI iHD", sub: "" };
    const qOpt = pick("quality", s.quality) || (caps.quality || [])[1] || { id: "720", name: "Balanced", sub: "1280 × 720" };
    const fpsSet = s.fps;
    const fpsNum = fpsSet === "change" ? 60 : parseInt(fpsSet, 10) || 60;
    const capped = encOpt.id === "x264" && fpsNum > 30;
    const effFps = capped ? 30 : fpsNum;
    const mjpeg = s.transport === "mjpeg";
    const base = { "540": 0.34, "720": 0.62, "768": 0.74 }[qOpt.id] || 0.62;
    const bitrate = +(base * (mjpeg ? 7.5 : 1) * (capped ? 0.62 : 1) * (fpsSet === "30" ? 0.8 : 1)).toFixed(2);
    const resLabel = String(qOpt.sub || "").replace(/\s+/g, "");
    return {
      caps, capOpt, encOpt, qOpt, fpsSet, fpsNum, effFps, capped, mjpeg, bitrate, resLabel,
      fpsLabel: fpsSet === "change" ? "on change" : effFps + " fps"
    };
  }

  function shortValue(group) {
    const m = meta();
    switch (group) {
      case "capture": return m.capOpt.name;
      case "encoder": return m.encOpt.name;
      case "quality": return m.qOpt.sub || m.qOpt.name;
      case "fps": return m.capped ? "30 fps · capped by x264" : (m.fpsSet === "change" ? "On change · 60 max" : m.effFps + " fps");
      case "latency": { const o = (m.caps.latency || []).find((x) => x.id === state.settings.latency); return o ? o.name : state.settings.latency; }
      case "transport": return m.mjpeg ? "MJPEG · legacy" : "H.264 · WebSocket";
      default: return "";
    }
  }

  function renderSettings() {
    const body = $("#settings-body");
    if (!body) return;
    body.innerHTML = GROUPS.map((g) => {
      const opts = state.caps[g] || [];
      const cols = GROUP_COLS[g] === 3 ? "opt-grid-3" : "";
      const items = opts.map((o) => {
        const selected = state.settings[g] === o.id;
        const unavailable = o.ok === false;
        const sub = (o.sub || "") + (unavailable && o.reason ? " · " + o.reason : "");
        return `<button type="button" class="opt${selected ? " selected" : ""}${unavailable ? " unavailable" : ""}${o.warn ? " warn-opt" : ""}" role="radio" aria-checked="${selected}" data-group="${g}" data-id="${esc(o.id)}"${unavailable ? " disabled" : ""}${unavailable && o.reason ? ` title="${esc(o.reason)}"` : ""}>` +
          `<span class="opt-name">${esc(o.name)}</span><span class="opt-sub">${esc(sub)}</span></button>`;
      }).join("");
      let note = "";
      if (g === "encoder") {
        if (state.settings.encoder === "auto") note = `<p class="sgroup-note"><svg class="i"><use href="#i-sliders"/></svg><span>Auto on this PC: ${esc(meta().capOpt.name)} capture + ${esc(meta().encOpt.name)} encode.</span></p>`;
        else if (state.settings.encoder === "x264") note = `<p class="sgroup-note warn"><svg class="i"><use href="#i-alert"/></svg><span>Software x264 can't hold 60 fps at 720p on this CPU. Expect ~30 fps, and drops if you pick 60.</span></p>`;
        else if (state.settings.encoder === "vaapi-i965") note = `<p class="sgroup-note"><svg class="i"><use href="#i-alert"/></svg><span>i965 is the older Intel driver: noticeably slower than iHD, but lighter on RAM.</span></p>`;
      }
      if (g === "transport" && state.settings.transport === "mjpeg") note = `<p class="sgroup-note warn"><svg class="i"><use href="#i-alert"/></svg><span>MJPEG is for old browsers only: several times the data and no inter-frame compression.</span></p>`;
      return `<section class="sgroup"><div class="sgroup-head"><span class="sgroup-name">${GROUP_NAMES[g]}</span><span class="sgroup-val">${esc(shortValue(g))}</span></div>` +
        `<div class="opt-grid ${cols}" role="radiogroup" aria-label="${GROUP_NAMES[g]}">${items}</div>${note}</section>`;
    }).join("");
  }

  function onSettingPick(e) {
    const btn = e.target.closest(".opt[data-group]");
    if (!btn || btn.disabled) return;
    const g = btn.dataset.group, id = btn.dataset.id;
    if (!GROUPS.includes(g)) return;
    state.settings[g] = id;
    store.set(K_SETTINGS, state.settings);
    const body = $("#settings-body");
    const top = body.scrollTop;
    renderSettings();
    body.scrollTop = top;
    haptic(6);
    resetStats();
    updateLiveChrome();
    if (live.real) pushConfig(); // restarts the capture pipeline with the new mode
  }

  function resetSettings() {
    state.settings = { ...DEFAULTS };
    store.set(K_SETTINGS, state.settings);
    renderSettings();
    resetStats();
    updateLiveChrome();
    if (live.real) pushConfig();
    toast("Back to Auto");
  }

  /* ───────────────────────── stats + diagnostics ───────────────────────── */
  const stats = { fps: 60, mbps: 0.62, latency: 42, dropped: 0, history: [] };
  let lastInput = 0;
  const markInput = () => { lastInput = performance.now(); };
  const idleOnChange = () => state.settings.fps === "change" && (performance.now() - lastInput > 1500);

  function resetStats() {
    const m = meta();
    if (live.real) {
      // Measured stream numbers replace the modelled ones; the counters
      // themselves are cumulative, so only the sampling window resets.
      live.win = [{ t: performance.now(), f: live.frames, b: live.bytes }];
      live.fpsRaw = 0; live.mbpsRaw = 0; live.dropped = 0;
      stats.history = new Array(60).fill(0);
      stats.fps = 0; stats.mbps = 0; stats.latency = live.rtt || 0; stats.dropped = 0;
      drawSpark();
      fillDiag();
      return;
    }
    const idle = state.settings.fps === "change";
    stats.history = new Array(60).fill(idle ? 0.02 : m.bitrate);
    stats.fps = idle ? 0 : m.effFps;
    stats.mbps = idle ? 0.02 : m.bitrate;
    stats.latency = 42;
    stats.dropped = 0;
    drawSpark();
    fillDiag();
  }

  function statsTickReal() {
    const now = performance.now();
    live.win.push({ t: now, f: live.frames, b: live.bytes });
    while (live.win.length > 2 && now - live.win[0].t > 1400) live.win.shift();
    const a = live.win[0], b = live.win[live.win.length - 1];
    const dt = (b.t - a.t) / 1000;
    if (dt >= 0.3) {
      live.fpsRaw = (b.f - a.f) / dt;
      live.mbpsRaw = ((b.b - a.b) * 8) / dt / 1e6;
    }
    stats.fps = live.fpsRaw;
    stats.mbps = live.mbpsRaw;
    stats.latency = live.rtt || 0;
    stats.dropped = live.dropped;
    stats.history.push(stats.mbps);
    if (stats.history.length > 60) stats.history.shift();
    const pill = $("#status-pill");
    if (pill && !pill.classList.contains("warn")) {
      $("#status-meta").textContent = `${Math.round(stats.fps)} fps`;
      const bw = $("#status-bw"); if (bw) bw.textContent = ` · ${stats.mbps.toFixed(2)} Mbps`;
    }
    if (state.sheet === "monitor" && state.tab === "stream") fillDiag();
  }

  function statsTick() {
    if (state.screen !== "live" || state.reconnect) return;
    if (live.real) { statsTickReal(); return; }
    const m = meta();
    const idle = idleOnChange();
    const jitter = () => Math.random() - 0.5;
    const fps = idle ? 0 : clamp(m.effFps + (m.effFps > 30 ? jitter() * 0.7 : jitter() * 1.8), 0, m.effFps);
    let mbps = idle ? rand(0.015, 0.03) : Math.max(0.03, m.bitrate * (0.94 + Math.random() * 0.12));
    if (m.mjpeg) mbps = Math.max(0.1, mbps);
    const lat = 36 + Math.random() * 8 + (m.mjpeg ? 18 : 0) + (m.encOpt.id === "x264" ? 9 : 0) + (m.encOpt.id === "vaapi-i965" ? 5 : 0) + (m.capOpt.id === "gst" ? 4 : 0) + (m.encOpt.id === "gst-vaapi" ? 3 : 0);
    stats.fps = fps;
    stats.mbps = mbps;
    stats.latency = lat;
    if (m.capped && !idle && Math.random() < 0.4) stats.dropped += 1;
    stats.history.push(mbps);
    if (stats.history.length > 60) stats.history.shift();
    const pill = $("#status-pill");
    if (pill && !pill.classList.contains("warn")) {
      $("#status-meta").textContent = `${m.fpsSet === "change" ? (idle ? "on change" : m.effFps + " fps") : m.effFps + " fps"}`;
      const bw = $("#status-bw"); if (bw) bw.textContent = ` · ${mbps.toFixed(2)} Mbps`;
    }
    pcTick();
    if (state.sheet === "monitor") { if (state.tab === "stream") fillDiag(); else fillPc(); }
  }

  function setText(id, html) { const el = document.getElementById(id); if (el) el.innerHTML = html; }
  function sendQueueText(m) { return live.real ? "Bounded · 8 frames" : (m.capped ? "1 frame" : "0 frames"); }

  function diagRows() {
    const m = meta();
    const s = state.settings;
    const capDetail = m.capOpt.id === "xdamage" ? " · event-driven" : m.capOpt.id === "poll" ? " · 60 Hz poll" : m.capOpt.id === "gst" ? " · legacy" : "";
    return [
      ["Frame rate", `${stats.fps.toFixed(1)} fps`],
      ["Bitrate", `${stats.mbps.toFixed(2)} Mbps`],
      [live.real ? "Network round trip" : "Glass to glass", `${Math.round(stats.latency)} ms`],
      ["Dropped frames", String(stats.dropped)],
      ["Encoder", m.mjpeg ? "MJPEG · software" : `${m.encOpt.name} · H.264${m.encOpt.id === "x264" ? " (software)" : ""}`],
      ["Capture", `${m.capOpt.name}${capDetail}`],
      ["Transport", m.mjpeg ? "HTTP multipart · MJPEG" : "WebSocket · H.264"],
      ["Resolution", (m.qOpt.sub || "").replace(/\s*×\s*/, " × ")],
      ["Frame-rate mode", m.fpsSet === "change" ? "On change · 60 ceiling" : `${m.effFps} fps${m.capped ? " (capped by x264)" : ""}`],
      ["Latency mode", s.latency === "low" ? "Low latency · no lookahead" : "Balanced · 1-frame buffer"],
      ["Send queue", sendQueueText(m)],
      ["Screen wake lock", live.real && !live.wake ? "Not held" : "Active"]
    ];
  }

  function fillDiag() {
    if (!state.screen || state.screen !== "live") return;
    const m = meta();
    setText("d-fps", `${stats.fps.toFixed(1)}<i>fps</i>`);
    setText("d-bitrate", `${stats.mbps.toFixed(2)}<i>Mbps</i>`);
    setText("d-latency", `${Math.round(stats.latency)}<i>ms</i>`);
    const droppedEl = document.getElementById("d-dropped");
    if (droppedEl) { droppedEl.textContent = String(stats.dropped); droppedEl.className = "stat-v" + (stats.dropped === 0 ? " ok" : " warn"); if (stats.dropped) droppedEl.classList.add("warn"); }
    const sparkLabel = document.getElementById("d-spark-label");
    if (sparkLabel) sparkLabel.textContent = `${m.resLabel.replace(/\s*×\s*/, " × ")} · last 60 s`;
    const rows = {
      "d-encoder": m.mjpeg ? "MJPEG · software" : `${m.encOpt.name} · H.264${m.encOpt.id === "x264" ? " (software)" : ""}`,
      "d-capture": `${m.capOpt.name}${m.capOpt.id === "xdamage" ? " · event-driven" : m.capOpt.id === "poll" ? " · 60 Hz poll" : m.capOpt.id === "gst" ? " · legacy" : ""}`,
      "d-transport": m.mjpeg ? "HTTP multipart · MJPEG" : "WebSocket · H.264",
      "d-resolution": (m.qOpt.sub || "").replace(/\s*×\s*/, " × "),
      "d-latencymode": state.settings.latency === "low" ? "Low latency · no lookahead" : "Balanced · 1-frame buffer",
      "d-queue": sendQueueText(m),
      "d-wake": live.real && !live.wake ? "Not held" : "Active"
    };
    for (const [id, text] of Object.entries(rows)) { const el = document.getElementById(id); if (el) el.textContent = text; }
    drawSpark();
  }

  function drawSpark() {
    const cv = $("#spark");
    if (!cv) return;
    const c = cv.getContext("2d");
    const W = cv.width, H = cv.height;
    c.clearRect(0, 0, W, H);
    const data = stats.history.length ? stats.history : [0.5, 0.5];
    const max = Math.max(0.8, ...data) * 1.18;
    const padT = 12, padB = 10, padX = 4;
    // gridlines
    c.strokeStyle = "rgba(255,255,255,0.07)";
    c.lineWidth = 1;
    for (let i = 0; i < 2; i++) {
      const y = padT + ((H - padT - padB) * i) / 1;
      c.beginPath(); c.moveTo(padX, y + 0.5); c.lineTo(W - padX, y + 0.5); c.stroke();
    }
    const pts = data.map((v, i) => [padX + (i / (data.length - 1)) * (W - padX * 2), H - padB - (clamp(v, 0, max) / max) * (H - padT - padB)]);
    // area
    c.beginPath();
    c.moveTo(pts[0][0], H - padB);
    for (const p of pts) c.lineTo(p[0], p[1]);
    c.lineTo(pts[pts.length - 1][0], H - padB);
    c.closePath();
    const g = c.createLinearGradient(0, padT, 0, H - padB);
    g.addColorStop(0, "rgba(229,155,111,0.28)");
    g.addColorStop(1, "rgba(229,155,111,0.0)");
    c.fillStyle = g;
    c.fill();
    // line
    c.beginPath();
    pts.forEach((p, i) => (i ? c.lineTo(p[0], p[1]) : c.moveTo(p[0], p[1])));
    c.strokeStyle = "#e59b6f";
    c.lineWidth = 2.5;
    c.lineJoin = "round";
    c.lineCap = "round";
    c.stroke();
    // last point
    const last = pts[pts.length - 1];
    c.beginPath(); c.arc(last[0], last[1], 4.5, 0, Math.PI * 2); c.fillStyle = "#e59b6f"; c.fill();
    c.beginPath(); c.arc(last[0], last[1], 8, 0, Math.PI * 2); c.fillStyle = "rgba(229,155,111,0.2)"; c.fill();
  }

  function diagReport() {
    return [`Photon Remote — stream health${live.real ? "" : " (demo feed)"}`, ...diagRows().map(([k, v]) => `${k}: ${v}`)].join("\n");
  }

  /* ───────────────────────── PC monitor ───────────────────────── */
  // `pc` is display-normalised telemetry. Preview mode drifts these numbers
  // randomly; real mode fills them from /api/remote/stat (applyStat).
  const pc = {
    cpuTemp: 56, gpuTemp: 48, cpuLoad: 34, gpuLoad: 21, nvmeTemp: 41,
    ramUsed: 5.8, ramTotal: 7.7, ramAvail: 1.9, down: 4.2, up: 0.6, link: "Wi-Fi · 866 Mbps link",
    procs: [
      { name: "Google Chrome", sub: "11 tabs · PID 4821", cpu: 13.4, mem: 1284, ico: "C", col: "#7fb8c9" },
      { name: "opencode", sub: "TUI + language server", cpu: 8.1, mem: 612, ico: "O", col: "#e59b6f" },
      { name: "Photon", sub: "daemon · port 7420", cpu: 1.9, mem: 412, ico: "P", col: "#e7c06a" },
      { name: "gnome-shell", sub: "desktop compositor", cpu: 2.6, mem: 288, ico: "G", col: "#e58f7a" },
      { name: "Files", sub: "Documents open", cpu: 0.4, mem: 164, ico: "F", col: "#7fb8c9" },
      { name: "Xorg", sub: "display server :0", cpu: 1.2, mem: 142, ico: "X", col: "#b8c4b8" },
      { name: "Tailscale", sub: "tailnet · connected", cpu: 0.3, mem: 46, ico: "T", col: "#9fc4a8" }
    ]
  };
  pc.base = pc.procs.map((p) => ({ cpu: p.cpu, mem: p.mem }));

  function renderProcs() {
    const list = $("#p-proc-list");
    if (!list) return;
    list.innerHTML = pc.procs.map((p, i) => {
      const mem = p.mem >= 1024 ? (p.mem / 1024).toFixed(2) + " GB" : Math.round(p.mem) + " MB";
      const hot = p.cpu >= 8;
      return `<li class="proc"><span class="proc-ico" style="color:${p.col};background:${p.col}1f;border-color:${p.col}40">${esc(p.ico)}</span>` +
        `<span class="proc-main"><b>${esc(p.name)}</b><small>${esc(p.sub)}</small></span>` +
        `<span class="proc-metrics"><b>${mem}</b><small><span class="${hot ? "hot" : ""}" id="p-cpu-${i}">${p.cpu.toFixed(1)}%</span> cpu</small></span></li>`;
    }).join("");
    const count = $("#p-proc-count");
    if (count) count.textContent = `${pc.procs.length} · ${pc.live ? "by CPU" : "by memory"}`;
  }

  function setBar(id, frac) {
    const el = document.getElementById(id);
    if (el) el.style.width = clamp(frac * 100, 0, 100).toFixed(0) + "%";
  }

  function fillPc() {
    const set = (id, html) => { const el = document.getElementById(id); if (el) el.innerHTML = html; };
    const dec1 = (v) => (v == null ? "—" : Math.round(v));
    const cores = (pc.host && pc.host.cores) || 4;
    set("p-cpu-temp", `${dec1(pc.cpuTemp)}<i>°C</i>`);
    setBar("p-cpu-meter", pc.cpuTemp == null ? 0 : clamp((pc.cpuTemp - 30) / 65, 0.05, 1));
    set("p-cpu-sub", `${cores} cores · ${Math.round(pc.cpuLoad)}% load` + (pc.nvmeTemp != null ? ` · NVMe ${Math.round(pc.nvmeTemp)}°C` : ""));
    set("p-gpu-temp", `${dec1(pc.gpuTemp)}<i>°C</i>`);
    setBar("p-gpu-meter", pc.gpuTemp == null ? 0 : clamp((pc.gpuTemp - 30) / 65, 0.05, 1));
    const gsub = [];
    if (pc.gpuModel) gsub.push(pc.gpuModel);
    else gsub.push("Intel UHD");
    if (pc.gpuTemp == null) gsub.push("temp n/a");
    if (pc.gpuLoad != null) gsub.push(`${Math.round(pc.gpuLoad)}% load`);
    else if (pc.gpuClock != null) gsub.push(`${Math.round(pc.gpuClock)}% clock`);
    if (pc.gpuFreq != null) gsub.push(`${Math.round(pc.gpuFreq)}${pc.gpuMax ? "/" + Math.round(pc.gpuMax) : ""} MHz`);
    set("p-gpu-sub", gsub.join(" · "));
    set("p-ram", `${pc.ramUsed.toFixed(1)}<i>/ ${pc.ramTotal.toFixed(1)} GB</i>`);
    setBar("p-ram-meter", pc.ramTotal > 0 ? pc.ramUsed / pc.ramTotal : 0);
    const avail = pc.ramAvail != null ? pc.ramAvail : Math.max(0, pc.ramTotal - pc.ramUsed);
    set("p-ram-sub", `${avail.toFixed(1)} GB available · ${pc.ramTotal > 0 ? Math.round((pc.ramUsed / pc.ramTotal) * 100) : 0}% used`);
    const rate = (v) => (v >= 10 ? v.toFixed(1) : v >= 0.1 ? v.toFixed(2) : v < 0.005 ? "0.00" : v.toFixed(3));
    set("p-down", `${rate(pc.down)}<i>MB/s ↓</i>`);
    set("p-up", `${rate(pc.up)}<i>MB/s ↑</i>`);
    const ns = document.getElementById("p-net-sub");
    if (ns) ns.textContent = pc.link;
    if (!$("#p-proc-list") || !$("#p-proc-list").children.length) renderProcs();
    for (let i = 0; i < pc.procs.length; i++) {
      const el = document.getElementById(`p-cpu-${i}`);
      if (el) { el.textContent = pc.procs[i].cpu.toFixed(1) + "%"; el.className = pc.procs[i].cpu >= 8 ? "hot" : ""; }
    }
  }

  function pcTick() {
    // Only drift the numbers while the sheet is visible so idle CPU stays 0.
    // Real readings are polled from /api/remote/stat instead.
    if (pc.live || state.sheet !== "monitor" || state.tab !== "pc") return;
    const j = (a) => (Math.random() - 0.5) * 2 * a;
    pc.cpuTemp = clamp(pc.cpuTemp + j(0.9), 47, 72);
    pc.gpuTemp = clamp(pc.gpuTemp + j(0.7), 42, 64);
    pc.nvmeTemp = clamp(pc.nvmeTemp + j(0.4), 38, 50);
    pc.cpuLoad = clamp(pc.cpuLoad + j(3), 18, 58);
    pc.gpuLoad = clamp(pc.gpuLoad + j(2.5), 12, 40);
    pc.ramUsed = clamp(pc.ramUsed + j(0.04), 5.5, 6.3);
    pc.down = clamp(pc.down * (0.85 + Math.random() * 0.3), 0.6, 9.5);
    pc.up = clamp(pc.up * (0.85 + Math.random() * 0.3), 0.1, 2.2);
    for (let i = 0; i < pc.procs.length; i++) {
      const p = pc.procs[i], b = pc.base[i];
      p.cpu = Math.max(0, b.cpu * (0.82 + Math.random() * 0.36));
      p.mem = Math.max(12, b.mem * (0.985 + Math.random() * 0.03));
    }
    fillPc();
  }

  function pcReport() {
    const t = (v) => (v == null ? "n/a" : Math.round(v) + "°C");
    const cores = (pc.host && pc.host.cores) || 4;
    const disp = (state.caps && state.caps.display) || { width: 1366, height: 768 };
    const lines = [
      `Photon Remote — PC monitor${pc.live ? "" : " (demo readings)"}`,
      `Host: ${pcShort()}${pc.host && pc.host.cpu_model ? " · " + pc.host.cpu_model : ""} · ${disp.width}×${disp.height} · X11`,
      `CPU temp: ${t(pc.cpuTemp)} · load ${Math.round(pc.cpuLoad)}% · ${cores} cores`,
      `GPU temp: ${t(pc.gpuTemp)} · ${pc.gpuModel || "Intel UHD"}${pc.gpuLoad != null ? ` · load ${Math.round(pc.gpuLoad)}%` : pc.gpuClock != null ? ` · clock ${Math.round(pc.gpuClock)}%` : ""}${pc.gpuFreq != null ? ` · ${Math.round(pc.gpuFreq)} MHz` : ""}`,
      `NVMe temp: ${t(pc.nvmeTemp)}`,
      `Memory: ${pc.ramUsed.toFixed(1)} / ${pc.ramTotal.toFixed(1)} GB (${pc.ramTotal > 0 ? Math.round((pc.ramUsed / pc.ramTotal) * 100) : 0}%)`,
      `Network: ${pc.down.toFixed(2)} MB/s down · ${pc.up.toFixed(2)} MB/s up · ${pc.link}`,
      "Running programs:"
    ];
    pc.procs.forEach((p) => lines.push(`  ${p.name} — ${p.cpu.toFixed(1)}% cpu — ${p.mem >= 1024 ? (p.mem / 1024).toFixed(2) + " GB" : Math.round(p.mem) + " MB"}${p.sub ? " — " + p.sub : ""}`));
    return lines.join("\n");
  }

  function setMonitorTab(tab) {
    state.tab = tab === "stream" ? "stream" : "pc";
    const isPc = state.tab === "pc";
    for (const t of $$("#sheet-monitor .tab")) {
      const on = t.dataset.tab === state.tab;
      t.classList.toggle("active", on);
      t.setAttribute("aria-selected", on ? "true" : "false");
    }
    const pcPanel = $("#panel-pc"), stPanel = $("#panel-stream");
    if (pcPanel) pcPanel.hidden = !isPc;
    if (stPanel) stPanel.hidden = isPc;
    const title = $("#mon-title"), sub = $("#mon-sub");
    if (title) title.textContent = isPc ? "This PC" : "Stream health";
    if (sub) sub.textContent = isPc ? `${pcShort()} · live host readings` : "Live numbers from the current stream";
    const body = $("#sheet-monitor .sheet-body");
    if (body) body.scrollTop = 0;
    if (isPc) { if (live.real) pollStat(); renderProcs(); fillPc(); } else fillDiag();
    currentPreviewKey = previewKeyForState();
    for (const b of $$(".pd-item")) b.classList.toggle("active", b.dataset.preview === currentPreviewKey);
  }

  function renderMonitor() { setMonitorTab(state.tab); }

  async function copyText(text) {
    try {
      if (navigator.clipboard && window.isSecureContext) { await navigator.clipboard.writeText(text); return true; }
    } catch (e) {}
    try {
      const ta = document.createElement("textarea");
      ta.value = text; ta.setAttribute("readonly", ""); ta.style.position = "fixed"; ta.style.opacity = "0";
      document.body.appendChild(ta); ta.select();
      const ok = document.execCommand("copy");
      ta.remove();
      return ok;
    } catch (e) { return false; }
  }

  /* ───────────────────────── toast ───────────────────────── */
  function toast(msg, ms = 2000) {
    const el = $("#toast");
    if (!el) return;
    el.textContent = msg;
    el.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove("show"), ms);
  }

  /* ───────────────────────── screens/sheets/dock ───────────────────────── */
  function previewKeyForState() {
    if (state.screen === "pair") return "pair";
    if (state.screen === "install") return "install";
    if (state.screen === "connect") return "connect";
    if (state.screen === "offline") return "offline-" + state.offlineReason;
    if (state.screen === "live") {
      if (state.reconnect) return "reconnect";
      if (state.sheet === "settings") return "settings";
      if (state.sheet === "monitor") return state.tab === "stream" ? "diagnostics" : "pc";
      if (state.landscape) return "landscape";
      if (state.kbd) return "keyboard";
      if (state.mode === "direct") return "direct";
      return "trackpad";
    }
    return null;
  }

  function showScreen(name) {
    state.screen = name;
    for (const sc of $$(".screen")) sc.hidden = sc.dataset.screen !== name;
    // reset scroll positions of non-active screens
    for (const sc of $$(".screen")) if (sc.dataset.screen === name) sc.scrollTop = 0;
  }

  function phoneIsRealLandscape() {
    return window.matchMedia("(orientation: landscape) and (max-height: 520px) and (max-width: 1000px)").matches;
  }

  function updateMods() {
    for (const b of $$("#keybar .key.mod")) {
      const on = state.mods.has(b.dataset.mod);
      b.classList.toggle("latched", on);
      b.setAttribute("aria-pressed", on ? "true" : "false");
    }
  }

  function updateZoomUI() {
    const show = state.mode === "direct" && state.zoom > 1.06;
    const chip = $("#zoom-chip"), reset = $("#zoom-reset");
    if (chip) { chip.hidden = !show; chip.textContent = state.zoom.toFixed(1) + "×"; }
    if (reset) reset.hidden = !show;
    state.zoomed = show;
  }

  function liveStatus() {
    const m = meta();
    const pill = $("#status-pill");
    if (!pill) return;
    const reconnect = state.reconnect && state.screen === "live";
    pill.classList.toggle("warn", reconnect);
    $("#status-text").textContent = reconnect ? "Reconnecting" : "Live";
    const bw = $("#status-bw"); if (bw) bw.textContent = "";
    if (reconnect) { $("#status-meta").textContent = ""; return; }
    $("#status-meta").textContent = m.fpsLabel;
    if (bw) bw.textContent = ` · ${m.bitrate.toFixed(2)} Mbps`;
  }

  function updateLiveChrome() {
    const m = meta();
    const modeIcon = $("#mode-icon"), modeLabel = $("#mode-label");
    if (modeIcon) modeIcon.setAttribute("href", state.mode === "direct" ? "#i-tap" : "#i-pointer");
    if (modeLabel) modeLabel.textContent = state.mode === "direct" ? "Direct" : "Trackpad";
    const stageMeta = $("#stage-meta");
    if (stageMeta) stageMeta.textContent = `${m.resLabel} · ${m.mjpeg ? "MJPEG" : m.encOpt.name}`;
    const hint = $("#hint-chip");
    if (hint) hint.textContent = state.mode === "direct" ? "Tap to click · pinch to zoom" : "Drag to move · tap to click";
    const input = composerInput;
    if (input) input.placeholder = state.kbd ? "Type on your PC…" : "";
    liveStatus();
  }

  function echoApp() {
    const live = state.screen === "live";
    app.dataset.mode = state.mode;
    app.classList.toggle("kbd-open", live && state.kbd && !state.sheet);
    phone.classList.toggle("force-landscape", live && (state.landscape || phoneIsRealLandscape()));
    composer.hidden = !(live && state.kbd && !state.landscape);
    const scrimEl = $("#reconnect-scrim");
    if (scrimEl) scrimEl.hidden = !(live && state.reconnect);
    for (const [name, el] of Object.entries(sheets)) {
      const open = state.sheet === name;
      el.classList.toggle("open", open);
      el.setAttribute("aria-hidden", open ? "false" : "true");
    }
    scrim.classList.toggle("open", !!state.sheet);
    updateLiveChrome();
    updateMods();
    updateZoomUI();
    currentPreviewKey = previewKeyForState();
    for (const b of $$(".pd-item")) b.classList.toggle("active", b.dataset.preview === currentPreviewKey);
    markDirty();
  }

  let lastFocusBeforeSheet = null;
  function openSheet(name) {
    if (!sheets[name]) return;
    if (!state.sheet) lastFocusBeforeSheet = document.activeElement;
    state.sheet = name;
    if (name === "settings") renderSettings();
    if (name === "monitor") { renderMonitor(); pollStat(); }
    echoApp();
    const closeBtn = sheets[name].querySelector(".sheet-close");
    if (closeBtn && !isEmbed) setTimeout(() => { try { closeBtn.focus({ preventScroll: true }); } catch (e) {} }, 60);
  }

  function closeSheet(refocus = true) {
    if (!state.sheet) return;
    state.sheet = null;
    echoApp();
    if (refocus && lastFocusBeforeSheet && document.contains(lastFocusBeforeSheet)) {
      try { lastFocusBeforeSheet.focus({ preventScroll: true }); } catch (e) {}
    }
    lastFocusBeforeSheet = null;
  }

  function applyOfflineCopy() {
    const reason = state.offlineReason || "pc";
    const title = $("#offline-title"), body = $("#offline-body"), icon = $("#offline-icon"), foot = $("#offline-foot");
    if (!title) return;
    const host = pcShort(), addr = hostLabel();
    if (reason === "daemon") {
      title.textContent = "Photon isn’t running";
      body.textContent = "The PC is online, but Photon isn’t serving on port 7420. Run photon serve on the PC, then try again.";
      icon.setAttribute("href", "#i-power-off");
      foot.textContent = `${addr} reachable · port 7420 closed`;
    } else if (reason === "stream") {
      title.textContent = "Stream didn’t start";
      body.textContent = live.errMsg || `${host} is reachable, but the live stream didn’t start. Another device may be streaming already (3 at once max), or the capture pipeline on the PC stopped.`;
      icon.setAttribute("href", "#i-power-off");
      foot.textContent = `${host} · port 7420 open · no video`;
    } else {
      title.textContent = "PC is offline";
      body.textContent = `${host} isn’t reachable on your tailnet right now. Check that the PC is awake and Tailscale is connected.`;
      icon.setAttribute("href", "#i-monitor-off");
      foot.textContent = `${host} · last seen 2 min ago`;
    }
  }

  function applyPreview(key, opts = {}) {
    const p = PREVIEW[key];
    if (!p) return;
    clearTimeout(connectTimer);
    state.mode = p.mode || "trackpad";
    state.kbd = !!p.kbd;
    state.landscape = !!p.landscape;
    state.reconnect = !!p.reconnect;
    state.zoomed = false;
    state.zoom = 1;
    state.offlineReason = p.offlineReason || "pc";
    state.mods.clear();
    sim.zoomT = 1;
    state.sheet = null; // closed without focus juggling
    showScreen(p.screen);
    if (p.screen === "offline") applyOfflineCopy();
    if (p.sheet) {
      state.sheet = p.sheet;
      if (p.sheet === "settings") renderSettings();
      if (p.sheet === "monitor") { state.tab = p.tab || "pc"; renderMonitor(); }
    }
    if (p.screen === "live") { resetStats(); }
    const pcode = $("#pair-code"); if (pcode && !pcode.value) pcode.value = "7F39KQ"; // preview sample code
    echoApp();
    if (state.kbd) setTimeout(() => { try { composerInput.focus({ preventScroll: true }); } catch (e) {} }, 80);
    if (opts.url !== false && !isEmbed) {
      try {
        const url = new URL(location.href);
        url.searchParams.set("screen", key);
        history.replaceState(null, "", url);
      } catch (e) {}
    }
  }

  function startConnect(auto) {
    clearTimeout(connectTimer);
    state.reconnect = false;
    state.sheet = null;
    state.kbd = false;
    state.landscape = false;
    state.mods.clear();
    state.offlineReason = "pc";
    showScreen("connect");
    echoApp();
    if (live.real) {
      // Real mode: the connect screen stays up until the first decoded frame.
      live.retries = 0;
      live.reconnecting = false;
      live.errMsg = "";
      openStream();
      return;
    }
    if (auto) {
      connectTimer = setTimeout(() => {
        state.screen = "live";
        state.mode = "trackpad";
        showScreen("live");
        resetStats();
        echoApp();
      }, reducedMotion() ? 300 : 1500);
    }
  }

  function setKbd(open) {
    const next = open == null ? !state.kbd : !!open;
    if (next === state.kbd) return;
    state.kbd = next && state.screen === "live";
    if (state.kbd) {
      composerInput.value = sim.typed;
      echoApp();
      setTimeout(() => { try { composerInput.focus({ preventScroll: true }); } catch (e) {} }, 50);
    } else {
      composerInput.blur();
      echoApp();
    }
    markInput();
  }

  /* ───────────────────────── events: navigation + sheets ───────────────────────── */
  function bindNav() {
    $("#pair-code").addEventListener("input", (e) => {
      e.target.value = e.target.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 6);
    });
    $("#pair-code").addEventListener("keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); onPairSubmit(); }
    });
    $("#pair-btn").addEventListener("click", () => onPairSubmit());
    $("#copy-address").addEventListener("click", async () => {
      const ok = await copyText($("#pc-address").textContent.trim());
      toast(ok ? "Address copied" : "Couldn’t copy — long-press to select");
    });
    $("#install-btn").addEventListener("click", () => {
      if (deferredPrompt) {
        try { deferredPrompt.prompt(); } catch (e) {}
        deferredPrompt = null;
        setTimeout(() => startConnect(true), 700);
      } else {
        toast("Chrome menu ⋮ → Add to Home screen", 2400);
        setTimeout(() => startConnect(true), 1100);
      }
    });
    $("#install-skip").addEventListener("click", () => startConnect(true));
    $("#connect-cancel").addEventListener("click", () => {
      clearTimeout(connectTimer);
      if (live.real) {
        if (live.shown) { showScreen("live"); echoApp(); return; }
        live.retries = 0;
        closeStream();
        showScreen("pair"); echoApp();
        return;
      }
      showScreen("pair"); echoApp();
    });
    $("#offline-retry").addEventListener("click", () => startConnect(true));
    $("#offline-pair").addEventListener("click", () => {
      if (live.real) { unpair("Device removed from " + pcShort()); return; }
      store.set(K_PAIRED, false);
      state.offlineReason = "pc";
      showScreen("pair"); echoApp();
    });

    for (const [key, el] of Object.entries(sheets)) {
      el.addEventListener("click", (e) => { if (e.target.closest("[data-close]")) closeSheet(); });
    }
    scrim.addEventListener("click", () => closeSheet());
    $("#settings-btn").addEventListener("click", () => openSheet(state.sheet === "settings" ? null : "settings"));
    $("#monitor-btn").addEventListener("click", () => openSheet(state.sheet === "monitor" ? null : "monitor"));
    if (state.sheet) state.sheet = null;

    $("#settings-body").addEventListener("click", onSettingPick);
    $("#settings-reset").addEventListener("click", resetSettings);
    $("#mon-copy").addEventListener("click", async () => {
      const ok = await copyText(state.tab === "stream" ? diagReport() : pcReport());
      toast(ok ? "Report copied" : "Couldn’t copy report");
    });
    for (const tab of $$("#sheet-monitor .tab")) {
      tab.addEventListener("click", () => { setMonitorTab(tab.dataset.tab); haptic(6); });
    }

    // preview dock
    for (const b of $$(".pd-item")) {
      b.addEventListener("click", () => applyPreview(b.dataset.preview));
    }

    // live controls
    $("#mode-btn").addEventListener("click", () => {
      state.mode = state.mode === "direct" ? "trackpad" : "direct";
      state.zoomed = false;
      state.zoom = 1;
      haptic(8);
      markInput();
      echoApp();
    });
    $("#retry-btn").addEventListener("click", () => {
      if (live.real) {
        // stay on the live screen with the scrim until frames flow again
        live.retries = 0; live.reconnecting = state.reconnect; live.errMsg = "";
        openStream();
        return;
      }
      state.reconnect = false;
      showScreen("connect");
      echoApp();
      clearTimeout(connectTimer);
      connectTimer = setTimeout(() => { showScreen("live"); resetStats(); echoApp(); }, reducedMotion() ? 300 : 1200);
    });
    $("#disconnect-btn").addEventListener("click", () => {
      if (live.real) { live.retries = 0; closeStream(); }
      state.reconnect = false;
      state.offlineReason = "pc";
      showScreen("offline");
      applyOfflineCopy();
      echoApp();
    });
    $("#composer-close").addEventListener("click", () => setKbd(false));
    $("#send-btn").addEventListener("click", () => { commitTyped(); composerInput.focus({ preventScroll: true }); });
    composerInput.addEventListener("input", () => { sim.typed = composerInput.value; sim.scroll = 0; markInput(); markDirty(); });
    composerInput.addEventListener("keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); commitTyped(); }
      else if (e.key === "Escape") { e.preventDefault(); setKbd(false); }
      else if (e.key === "Tab") { e.preventDefault(); typeChar("  "); }
    });
    composerInput.addEventListener("blur", () => { if (state.kbd) { /* keep layout stable */ } });

    // install prompt capture
    window.addEventListener("beforeinstallprompt", (e) => { e.preventDefault(); deferredPrompt = e; });
    window.addEventListener("appinstalled", () => {
      deferredPrompt = null;
      toast("Remote installed");
    });

    document.addEventListener("keydown", onPhysicalKey);
    window.addEventListener("orientationchange", () => { echoApp(); markDirty(); });
    window.addEventListener("resize", () => { echoApp(); markDirty(); });
  }

  /* ───────────────────────── simulated desktop ───────────────────────── */
  // A fake Zorin/GNOME desktop drawn on canvas so the UI can be previewed
  // without the daemon. The Rust `remote` module will replace the draw
  // calls with the real H.264 feed; nothing above this line changes.
  const sim = {
    w: 1366, h: 768,
    t: 0, typed: "", scroll: 0,
    cursor: { x: 683 - 210, y: 330 },
    tap: 0, pressed: false, zoom: 1, zoomT: 1, zoomCx: 0.5, zoomCy: 0.5,
    cx: 683 - 210, cy: 330,
    drag: null, win: null, files: [], dirty: true, lastDraw: 0,
    clockBase: new Date(2026, 11, 15, 14, 42)
  };

  const FILES = [
    ["proposal-v3.pdf", "PDF"], ["budget-2027.ods", "SHEETS"], ["hero-final.png", "IMAGE"],
    ["notes.md", "TEXT"], ["invoice-0412.pdf", "PDF"], ["assets", "FOLDER"], ["screenshots", "FOLDER"]
  ];
  const win = { x: 250, y: 148, w: 880, h: 520, side: 212, top: 46 };
  const winTabs = ["Files", "Terminal", "Editor"];
  let activeTab = 0;

  function typeChar(str) {
    sim.typed += str;
    sim.scroll = 0;
    markInput();
    markDirty();
  }

  function commitTyped() {
    // In keyboard mode the hidden input holds the text (Gboard/IME); on a
    // desktop preview the fake keyboard writes into sim.typed.
    const text = (state.kbd && composerInput ? composerInput.value : sim.typed) || "";
    sim.typed = "";
    sim.scroll = 0;
    if (composerInput) composerInput.value = "";
    markInput();
    markDirty();
    if (live.real) {
      // Text + Return go out as ONE input event: the daemon runs them in a
      // single xdotool call so Return can't overtake the typing.
      const mods = modKeys();
      const enter = mods.length ? [...mods, "Enter"].join("+") : true;
      if (text) sendInput({ a: "text", t: text, enter });
      else sendInput({ a: "key", k: [...mods, "Enter"].join("+") });
      state.mods.clear();
      updateMods();
    }
  }

  function rr(c, x, y, w, h, r) {
    c.beginPath();
    c.moveTo(x + r, y);
    c.arcTo(x + w, y, x + w, y + h, r);
    c.arcTo(x + w, y + h, x, y + h, r);
    c.arcTo(x, y + h, x, y, r);
    c.arcTo(x, y, x + w, y, r);
    c.closePath();
  }

  function fitText(c, text, maxW) {
    if (c.measureText(text).width <= maxW) return text;
    let t = text;
    while (t.length > 1 && c.measureText(t + "…").width > maxW) t = t.slice(0, -1);
    return t + "…";
  }

  const SANS = 'system-ui, -apple-system, "Segoe UI", Roboto, Arial, sans-serif';
  const MONOF = 'ui-monospace, "SF Mono", "Roboto Mono", Menlo, Consolas, monospace';

  function drawDesktop(c, W, H, now) {
    const s = W / sim.w;
    c.save();
    c.scale(s, s);

    // Wallpaper
    let bg = c.createLinearGradient(0, 0, 1366, 768);
    bg.addColorStop(0, "#101b21");
    bg.addColorStop(0.55, "#1c2a2c");
    bg.addColorStop(1, "#3a251b");
    c.fillStyle = bg;
    c.fillRect(0, 0, 1366, 768);
    const glow = c.createRadialGradient(1080, 620, 20, 1080, 620, 620);
    glow.addColorStop(0, "rgba(255, 166, 100, 0.3)");
    glow.addColorStop(0.5, "rgba(255, 150, 90, 0.09)");
    glow.addColorStop(1, "rgba(0, 0, 0, 0)");
    c.fillStyle = glow;
    c.fillRect(0, 0, 1366, 768);
    const glow2 = c.createRadialGradient(240, 120, 10, 240, 120, 560);
    glow2.addColorStop(0, "rgba(110, 190, 185, 0.22)");
    glow2.addColorStop(1, "rgba(0, 0, 0, 0)");
    c.fillStyle = glow2;
    c.fillRect(0, 0, 1366, 768);

    // GNOME top bar
    c.fillStyle = "rgba(8, 10, 14, 0.86)";
    c.fillRect(0, 0, 1366, 30);
    c.fillStyle = "#e9edf2";
    c.font = "600 13px " + SANS;
    c.textBaseline = "middle";
    c.textAlign = "left";
    c.fillText("Activities", 18, 15);
    c.font = "500 13px " + SANS;
    c.fillStyle = "#b9c2cf";
    const dt = new Date(sim.clockBase.getTime() + sim.t * 1000);
    c.fillText("Files — Home", 112, 15);
    c.textAlign = "right";
    c.fillStyle = "#e9edf2";
    c.font = "600 13px " + SANS;
    const hh = String(dt.getHours()).padStart(2, "0");
    const mm = String(dt.getMinutes()).padStart(2, "0");
    c.fillText(`${hh}:${mm}`, 1348, 15);
    c.fillStyle = "#b9c2cf";
    c.font = "500 13px " + SANS;
    c.fillText("Mon " + dt.getDate(), 1300, 15);
    // pill icons right
    c.fillStyle = "#b9c2cf";
    rr(c, 1150, 8, 16, 14, 4); c.fill();
    rr(c, 1180, 8, 18, 14, 4); c.fill();
    rr(c, 1214, 8, 22, 14, 4); c.fill();

    // Desktop icons column
    const iconPos = [[70, 86], [70, 178], [70, 270]];
    for (const [ix, iy] of iconPos) {
      c.fillStyle = "rgba(255,255,255,0.1)";
      rr(c, ix - 26, iy - 28, 52, 48, 10); c.fill();
      c.fillStyle = "rgba(255,255,255,0.5)";
      rr(c, ix - 16, iy - 18, 32, 28, 5); c.fill();
    }

    // Window shadow
    c.save();
    c.shadowColor = "rgba(0,0,0,0.55)";
    c.shadowBlur = 44;
    c.shadowOffsetY = 18;
    c.fillStyle = "#121417";
    rr(c, win.x, win.y, win.w, win.h, 14); c.fill();
    c.restore();

    // Window body
    c.fillStyle = "#121417";
    rr(c, win.x, win.y, win.w, win.h, 14); c.fill();
    // Sidebar
    c.save();
    rr(c, win.x, win.y, win.w, win.h, 14); c.clip();
    c.fillStyle = "#17191c";
    c.fillRect(win.x, win.y, win.side, win.h);
    // Header
    c.fillStyle = "#1b1f22";
    c.fillRect(win.x, win.y, win.w, win.top);
    c.fillStyle = "#2b3033";
    c.fillRect(win.x, win.y + win.top - 1, win.w, 1);
    c.restore();

    // Traffic lights
    const lights = ["#ff5f57", "#febc2e", "#28c840"];
    lights.forEach((col, i) => {
      c.beginPath(); c.arc(win.x + 24 + i * 20, win.y + 23, 6.5, 0, Math.PI * 2); c.fillStyle = col; c.fill();
    });

    // Tabs
    c.textAlign = "left"; c.textBaseline = "middle";
    winTabs.forEach((name, i) => {
      const tx = win.x + win.side + 18 + i * 96;
      if (i === activeTab) {
        c.fillStyle = "#242a2c";
        rr(c, tx - 10, win.y + 8, 84, 30, 9); c.fill();
        c.fillStyle = "#e59b6f";
        rr(c, tx - 10, win.y + 38, 84, 3, 2); c.fill();
      }
      c.fillStyle = i === activeTab ? "#eeebe6" : "#8791a0";
      c.font = (i === activeTab ? "600 " : "500 ") + "13px " + SANS;
      c.fillText(name, tx, win.y + 24);
    });

    // Sidebar content
    c.fillStyle = "#e59b6f";
    c.font = "650 11px " + SANS;
    c.fillText("PLACES", win.x + 20, win.y + win.top + 26);
    const places = ["Home", "Desktop", "Documents", "Downloads", "Pictures", "Trash"];
    places.forEach((p, i) => {
      const py = win.y + win.top + 56 + i * 38;
      if (i === 2) { c.fillStyle = "rgba(229,155,111,0.12)"; rr(c, win.x + 10, py - 16, win.side - 20, 32, 9); c.fill(); }
      c.fillStyle = i === 2 ? "#eeebe6" : "#a7b0bd";
      c.font = (i === 2 ? "600 " : "500 ") + "13.5px " + SANS;
      c.fillText(p, win.x + 38, py);
      c.strokeStyle = i === 2 ? "#e59b6f" : "#6d7686";
      c.lineWidth = 1.7;
      rr(c, win.x + 18, py - 7, 13, 14, 3); c.stroke();
    });
    // Storage
    c.fillStyle = "#1d2224";
    rr(c, win.x + 16, win.y + win.h - 86, win.side - 32, 62, 12); c.fill();
    c.fillStyle = "#8791a0"; c.font = "600 10.5px " + SANS;
    c.fillText("PC · 118 GB free of 256", win.x + 28, win.y + win.h - 64);
    c.fillStyle = "rgba(255,255,255,0.1)"; rr(c, win.x + 28, win.y + win.h - 48, win.side - 56, 7, 4); c.fill();
    c.fillStyle = "#e59b6f"; rr(c, win.x + 28, win.y + win.h - 48, (win.side - 56) * 0.54, 7, 4); c.fill();

    // Toolbar
    const cx0 = win.x + win.side;
    const cw = win.w - win.side;
    c.fillStyle = "#eeebe6"; c.font = "650 15px " + SANS;
    c.fillText("Documents", cx0 + 22, win.y + win.top + 26);
    c.fillStyle = "#7f8897"; c.font = "500 12px " + SANS;
    c.fillText("7 items · 2 selected", cx0 + 22, win.y + win.top + 48);
    // search box
    c.fillStyle = "#1a1e21"; rr(c, win.x + win.w - 208, win.y + win.top + 12, 186, 32, 9); c.fill();
    c.strokeStyle = "#6d7686"; c.lineWidth = 1.8;
    c.beginPath(); c.arc(win.x + win.w - 190, win.y + win.top + 27, 5.5, 0, Math.PI * 2); c.stroke();
    c.fillStyle = "#6d7686"; c.font = "500 12px " + SANS;
    c.fillText("Search", win.x + win.w - 176, win.y + win.top + 28);

    // Divider
    c.fillStyle = "rgba(255,255,255,0.07)";
    c.fillRect(cx0, win.y + win.top + 64, cw, 1);

    // File list
    const startY = win.y + win.top + 82;
    const rowH = 44 + sim.scroll;
    const total = FILES.length;
    c.save();
    c.beginPath();
    c.rect(cx0, win.y + win.top + 64, cw, win.h - win.top - 64);
    c.clip();
    for (let i = 0; i < total; i++) {
      const ry = startY + i * rowH;
      if (ry < win.y + win.top + 50) continue;
      if (ry > win.y + win.h - 20) break;
      const [name, kind] = FILES[i];
      if (i === 1) { c.fillStyle = "rgba(229,155,111,0.09)"; rr(c, cx0 + 12, ry - 4, cw - 24, 38, 9); c.fill(); }
      const col = kind === "PDF" ? "#e58f7a" : kind === "FOLDER" ? "#e59b6f" : kind === "IMAGE" ? "#7fb8c9" : "#e7c06a";
      c.fillStyle = col + "26";
      rr(c, cx0 + 26, ry + 2, 28, 28, 7); c.fill();
      c.fillStyle = col;
      rr(c, cx0 + 32, ry + 9, 16, 14, 3); c.fill();
      c.fillStyle = "#eeebe6"; c.font = (i === 1 ? "600 " : "500 ") + "13.5px " + SANS;
      c.fillText(name, cx0 + 66, ry + 16);
      c.fillStyle = "#79828f"; c.font = "500 11.5px " + SANS;
      c.fillText(kind === "FOLDER" ? "Folder" : kind.charAt(0) + kind.slice(1).toLowerCase(), cx0 + 66, ry + 32);
      c.textAlign = "right";
      c.fillStyle = "#79828f"; c.font = "500 12px " + SANS;
      c.fillText(["2.4 MB", "48 KB", "1.1 MB", "3 KB", "212 KB", "—", "—"][i], win.x + win.w - 26, ry + 16);
      c.fillText(["Yesterday", "Today", "Today", "Today", "Dec 11", "Dec 09", "Dec 08"][i], win.x + win.w - 26, ry + 32);
      c.textAlign = "left";
    }
    c.restore();

    // GNOME dock
    const dockW = 6 * 58 + 26, dockX = (1366 - dockW) / 2, dockY = 768 - 76;
    c.fillStyle = "rgba(14, 16, 22, 0.78)";
    rr(c, dockX, dockY, dockW, 62, 18); c.fill();
    const dockCols = ["#e59b6f", "#e58f7a", "#7fb8c9", "#e7c06a", "#eeebe6", "#9fc4a8"];
    dockCols.forEach((col, i) => {
      const dx = dockX + 30 + i * 58;
      c.fillStyle = col + "30";
      rr(c, dx - 21, dockY + 10, 42, 42, 12); c.fill();
      c.fillStyle = col;
      rr(c, dx - 10, dockY + 21, 20, 20, 6); c.fill();
      if (i === 0) { c.beginPath(); c.arc(dx, dockY + 58, 2.5, 0, Math.PI * 2); c.fillStyle = "#e59b6f"; c.fill(); }
    });

    // Floating "typed" chip when the user sends text from the phone
    if (sim.typed) {
      c.font = "600 14px " + MONOF;
      const label = "▌ " + fitText(c, sim.typed, 560);
      const tw = Math.min(c.measureText(label).width + 36, 620);
      c.fillStyle = "rgba(8,10,14,0.92)";
      rr(c, 250, 690, tw, 42, 12); c.fill();
      c.strokeStyle = "rgba(229,155,111,0.5)"; c.lineWidth = 1.5; c.stroke();
      c.fillStyle = "#eeebe6"; c.font = "600 14px " + MONOF;
      c.fillText(fitText(c, label, 580), 268, 712);
    }

    // Cursor
    const cur = sim.cursor, press = sim.tap;
    if (press > 0) {
      const pr = 14 + (1 - press) * 26;
      c.beginPath(); c.arc(cur.x, cur.y, pr, 0, Math.PI * 2);
      c.strokeStyle = `rgba(229,155,111,${0.75 * press})`; c.lineWidth = 3; c.stroke();
    }
    c.save();
    c.translate(cur.x, cur.y);
    c.shadowColor = "rgba(0,0,0,0.5)"; c.shadowBlur = 6; c.shadowOffsetY = 2;
    c.beginPath();
    c.moveTo(0, 0); c.lineTo(0, 22); c.lineTo(5.6, 16.8); c.lineTo(9.8, 26); c.lineTo(13.4, 24.2); c.lineTo(9.2, 15.4); c.lineTo(16.6, 15.2);
    c.closePath();
    c.fillStyle = "#ffffff"; c.fill();
    c.shadowColor = "transparent";
    c.strokeStyle = "#0a0c10"; c.lineWidth = 1.6; c.stroke();
    c.restore();

    c.restore();
  }

  /* ───────────────────────── feed loop ───────────────────────── */
  function markDirty() { sim.dirty = true; }

  function resizeFeed() {
    if (live.real) return; // the decoder sizes the canvas to the stream
    const q = meta().qOpt.id;
    const dims = { "540": [960, 540], "720": [1280, 720], "768": [1366, 768] }[q] || [1280, 720];
    if (feed.width !== dims[0] || feed.height !== dims[1]) {
      feed.width = dims[0];
      feed.height = dims[1];
      sim.dirty = true;
    }
  }

  function renderFeed(now) {
    const W = feed.width, H = feed.height;
    ctx.save();
    ctx.clearRect(0, 0, W, H);
    // Zoom: scale around the zoom center when zoomed in direct mode.
    const targetZoom = state.screen === "live" && state.mode === "direct" ? state.zoom : 1;
    if (Math.abs(sim.zoomT - targetZoom) > 0.002) {
      sim.zoomT += (targetZoom - sim.zoomT) * 0.22;
      sim.dirty = true;
    } else {
      sim.zoomT = targetZoom;
    }
    if (sim.zoomT > 1.001) {
      // zoom about the focal point, same model as the CSS transform in real mode
      const zx = sim.zoomCx * W, zy = sim.zoomCy * H;
      ctx.translate(zx, zy);
      ctx.scale(sim.zoomT, sim.zoomT);
      ctx.translate(-zx, -zy);
    }
    drawDesktop(ctx, W, H, now);
    // drag marquee in direct mode
    if (sim.drag && sim.drag.moved && state.mode === "direct" && !sim.drag.zooming && sim.drag.pointers === 1) {
      const a = sim.drag.start, b = sim.drag.cur;
      ctx.save();
      ctx.strokeStyle = "rgba(229,155,111,0.85)";
      ctx.fillStyle = "rgba(229,155,111,0.1)";
      ctx.lineWidth = 2;
      ctx.setLineDash([7, 6]);
      const x = Math.min(a.x, b.x), y = Math.min(a.y, b.y), w = Math.abs(a.x - b.x), h = Math.abs(a.y - b.y);
      ctx.fillRect(x, y, w, h);
      ctx.strokeRect(x, y, w, h);
      ctx.restore();
    }
    ctx.restore();
  }

  // Real mode: the decoded frames paint #feed directly; the loop only eases
  // the direct-mode pinch zoom, applied as a CSS transform on the canvas.
  function applyZoomCss() {
    if (!live.real) return;
    const z = sim.zoomT;
    if (z > 1.001) {
      // origin in element-box pixels so the focal point matches toDesk even
      // when the stage is taller than the letterboxed video (direct mode)
      const r = stage.getBoundingClientRect();
      const sc = Math.min(r.width / sim.w, r.height / sim.h);
      const dw = sim.w * sc, dh = sim.h * sc;
      const ox = ((r.width - dw) / 2 + sim.zoomCx * dw).toFixed(1);
      const oy = ((r.height - dh) / 2 + sim.zoomCy * dh).toFixed(1);
      const org = `${ox}px ${oy}px`;
      if (feed.style.transformOrigin !== org) feed.style.transformOrigin = org;
      feed.style.transform = `scale(${z.toFixed(4)})`;
    } else if (feed.style.transform) {
      feed.style.transform = "";
    }
  }

  let lastFrameTs = 0;
  function loop(now) {
    requestAnimationFrame(loop);
    if (state.screen !== "live" || state.reconnect) { lastFrameTs = now; return; }
    if (live.real) {
      const targetZoom = state.mode === "direct" ? state.zoom : 1;
      if (Math.abs(sim.zoomT - targetZoom) > 0.002) sim.zoomT += (targetZoom - sim.zoomT) * 0.22;
      else sim.zoomT = targetZoom;
      applyZoomCss();
      return;
    }
    // Animate cursor easing / tap pulse / clock / zoom; in "on change" mode
    // the feed only paints while something is actually moving.
    let active = sim.dirty;
    sim.dirty = false;
    if (sim.tap > 0) { sim.tap = Math.max(0, sim.tap - 0.045); active = true; }
    if (sim.zoomT !== (state.mode === "direct" ? state.zoom : 1)) active = true;
    const c = sim.cursor;
    if (Math.abs(c.x - sim.cx) > 0.4 || Math.abs(c.y - sim.cy) > 0.4) {
      c.x += (sim.cx - c.x) * 0.42; c.y += (sim.cy - c.y) * 0.42; active = true;
    }
    if (sim.pressed) active = true;
    const idleSeconds = (now - lastInput) / 1000;
    const capFps = meta().effFps;
    const throttle = (1000 / Math.max(15, capFps)) - 1.5;
    const force = !reducedMotion() && (idleSeconds < 3 || sim.typed);
    if (!(active || force)) { lastFrameTs = now; return; }
    if (lastFrameTs && now - lastFrameTs < throttle && !active) return;
    lastFrameTs = now;
    renderFeed(now / 1000);
  }

  /* ───────────────────────── pointer → desktop mapping ───────────────────────── */
  function stageRect() { return stage.getBoundingClientRect(); }
  // Map a client point on the stage to desktop coords, accounting for
  // letterboxing (object-fit: contain) and the current zoom.
  function toDesk(clientX, clientY) {
    const r = stageRect();
    const scale = Math.min(r.width / sim.w, r.height / sim.h);
    const dw = sim.w * scale, dh = sim.h * scale;
    const ox = r.left + (r.width - dw) / 2, oy = r.top + (r.height - dh) / 2;
    let x = (clientX - ox) / scale, y = (clientY - oy) / scale;
    // undo zoom transform: screen = center + z*(p - zoomCenter)
    x = clamp(x, 0, sim.w); y = clamp(y, 0, sim.h);
    const z = sim.zoomT;
    if (z > 1.001) {
      const zx = sim.zoomCx * sim.w, zy = sim.zoomCy * sim.h;
      x = zx + (x - zx) / z;
      y = zy + (y - zy) / z;
    }
    return { x: clamp(x, 0, sim.w - 1), y: clamp(y, 0, sim.h - 1) };
  }

  function clampCursor() {
    sim.cx = clamp(sim.cx, 0, sim.w - 2);
    sim.cy = clamp(sim.cy, 0, sim.h - 2);
  }

  function clickAt(button = "left") {
    sim.tap = 1;
    markInput();
    markDirty();
    haptic(6);
    if (live.real) {
      if (button === "double") sendInput({ a: "dbl", b: 1 });
      else if (button === "right") sendInput({ a: "right" });
      else if (button === "middle") sendInput({ a: "middle" });
      else sendInput({ a: "click", b: 1 });
    }
  }

  function bindStage() {
    let pinch = null;
    let lastTapTs = 0;
    stage.addEventListener("touchstart", (e) => {
      if (state.mode !== "direct" || state.reconnect) return;
      e.preventDefault();
      const r = stageRect();
      if (e.touches.length === 2) {
        const [a, b] = e.touches;
        const dist = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
        const midX = (a.clientX + b.clientX) / 2, midY = (a.clientY + b.clientY) / 2;
        const d = toDesk(midX, midY);
        pinch = { startDist: dist, startZoom: state.zoom, focalX: d.x, focalY: d.y };
        if (sim.drag && sim.drag.held) sendInput({ a: "up", b: 1 });
        sim.drag = null;
        return;
      }
      const t = e.touches[0];
      const d = toDesk(t.clientX, t.clientY);
      sim.drag = { start: d, cur: d, moved: false, held: false, t0: performance.now(), pointers: 1 };
      if (live.real) sendAbs(d);
      markInput();
    }, { passive: false });

    stage.addEventListener("touchmove", (e) => {
      if (state.mode !== "direct" || state.reconnect) return;
      e.preventDefault();
      if (pinch && e.touches.length === 2) {
        const [a, b] = e.touches;
        const dist = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
        // zoom around the desktop point that was between the fingers when the pinch began
        state.zoom = clamp(pinch.startZoom * (dist / pinch.startDist), 1, 3.2);
        sim.zoomCx = clamp(pinch.focalX / sim.w, 0, 1);
        sim.zoomCy = clamp(pinch.focalY / sim.h, 0, 1);
        markInput(); markDirty();
        return;
      }
      if (!sim.drag || e.touches.length !== 1) return;
      const t = e.touches[0];
      const d = toDesk(t.clientX, t.clientY);
      sim.drag.cur = d;
      if (!sim.drag.moved && Math.hypot(d.x - sim.drag.start.x, d.y - sim.drag.start.y) > 10) sim.drag.moved = true;
      if (sim.drag.moved) {
        sim.cx = d.x; sim.cy = d.y;
        sim.dirty = true;
        if (live.real) {
          // past the slop threshold the drag becomes a real button-1 drag
          if (!sim.drag.held) { sim.drag.held = true; sendInput({ a: "down", b: 1 }); }
          sendAbs(d);
        }
      }
      markInput();
    }, { passive: false });

    const endTouch = (e) => {
      if (state.mode !== "direct") return;
      if (pinch && e.touches.length < 2) { pinch = null; state.zoom = state.zoom < 1.08 ? 1 : state.zoom; updateZoomUI(); markDirty(); return; }
      if (!sim.drag) return;
      const drag = sim.drag;
      sim.drag = null;
      if (drag.held && live.real) { sendInput({ a: "up", b: 1 }); return; }
      if (!drag.moved && performance.now() - drag.t0 < 350) {
        const d = toDesk(e.changedTouches[0].clientX, e.changedTouches[0].clientY);
        const now = performance.now();
        const isDouble = now - lastTapTs < 320;
        lastTapTs = now;
        sim.cx = d.x; sim.cy = d.y;
        clickAt(isDouble ? "double" : "left");
      }
    };
    stage.addEventListener("touchend", endTouch, { passive: false });
    stage.addEventListener("touchcancel", () => {
      if (sim.drag && sim.drag.held && live.real) sendInput({ a: "up", b: 1 });
      sim.drag = null; pinch = null; markDirty();
    });
    // Desktop mouse (for previewing direct mode on the PC)
    stage.addEventListener("mousedown", (e) => {
      if (state.mode !== "direct" || e.button !== 0) return;
      const d = toDesk(e.clientX, e.clientY);
      sim.cx = d.x; sim.cy = d.y;
      if (live.real) sendAbs(d);
      clickAt("left");
    });
    $("#zoom-reset").addEventListener("click", () => { state.zoom = 1; state.zoomed = false; markDirty(); echoApp(); });
  }

  /* ───────────────────────── trackpad ───────────────────────── */
  // The whole live screen is the trackpad surface in trackpad mode. Only
  // actual controls (top bar, key bar, composer, keyboard, reconnect card) are excluded.
  const PAD_IGNORE = "button, input, a, .topbar, .keybar, .composer, .fake-kb, .reconnect-card, .sheet, .scrim, .zoom-reset";
  const padBlocked = (target) => !!(target && target.closest && target.closest(PAD_IGNORE));
  function padActive(on) {
    if (padLayer) padLayer.classList.toggle("active", on);
  }

  function bindTouchpad() {
    let mode = null, lastX = 0, lastY = 0, startX = 0, startY = 0, t0 = 0, moved = false, longTimer = 0, lastScroll = 0;
    const pad = padLayer || liveLayout;
    const root = liveLayout;

    const down = (x, y) => {
      padActive(true);
      startX = x; startY = y; lastX = x; lastY = y;
      t0 = performance.now(); moved = false; mode = "move";
      markInput();
      const sx = sim.cx, sy = sim.cy;
      clearTimeout(longTimer);
      longTimer = setTimeout(() => {
        if (mode === "move" && !moved) {
          mode = "rightclick";
          haptic(18);
          clickAt("right");
          padActive(false);
        }
      }, 520);
    };

    const move = (x, y, touches) => {
      const now = performance.now();
      if (touches === 2) {
        // two-finger scroll: natural direction (fingers up → wheel down)
        const fx = x - lastX, fy = y - lastY;
        const dx = fx * 4.2, dy = fy * 4.2;
        sim.scroll = clamp(sim.scroll - dy * 0.5, -150, 0);
        if (live.real) sendScroll(-fx * 0.022, -fy * 0.022);
        lastX = x; lastY = y;
        moved = true;
        markInput(); markDirty();
        return;
      }
      if (!mode) return;
      if (mode === "rightclick") return;
      const dx = x - lastX, dy = y - lastY;
      if (!moved && Math.hypot(x - startX, y - startY) > 6) { moved = true; clearTimeout(longTimer); }
      if (moved) {
        // acceleration: slow drags are precise, fast swipes travel further
        const k = 1.9 + clamp(Math.hypot(dx, dy) / 8, 0, 2.6);
        sim.cx = clamp(sim.cx + dx * k, 0, sim.w - 2);
        sim.cy = clamp(sim.cy + dy * k, 0, sim.h - 2);
        sim.dirty = true;
        if (live.real) sendRel(dx * k, dy * k);
      }
      lastX = x; lastY = y;
      markInput();
    };

    const up = (x, y) => {
      clearTimeout(longTimer);
      padActive(false);
      const now = performance.now();
      if (mode === "move" && !moved && now - t0 < 480) {
        const isDouble = now - lastScroll < 320;
        lastScroll = now;
        clickAt(isDouble ? "double" : "left");
      }
      mode = null;
    };

    root.addEventListener("touchstart", (e) => {
      if (state.mode !== "trackpad" || state.reconnect || padBlocked(e.target)) return;
      e.preventDefault();
      if (e.touches.length === 2) {
        // second finger arrives → scroll mode
        mode = "scroll";
        const [a, b] = e.touches;
        lastX = (a.clientX + b.clientX) / 2; lastY = (a.clientY + b.clientY) / 2;
        moved = true; clearTimeout(longTimer);
        return;
      }
      const t = e.touches[0];
      down(t.clientX, t.clientY);
    }, { passive: false });

    root.addEventListener("touchmove", (e) => {
      if (state.mode !== "trackpad" || state.reconnect || !mode) return;
      e.preventDefault();
      const touches = Math.min(2, e.touches.length);
      const t1 = e.touches[0], t2 = e.touches[1];
      const x = touches === 2 ? (t1.clientX + t2.clientX) / 2 : t1.clientX;
      const y = touches === 2 ? (t1.clientY + t2.clientY) / 2 : t1.clientY;
      if (touches === 2 && mode !== "scroll") {
        mode = "scroll"; lastX = x; lastY = y; moved = true; clearTimeout(longTimer);
        return;
      }
      move(x, y, touches);
    }, { passive: false });

    root.addEventListener("touchend", (e) => {
      if (state.mode !== "trackpad" || !mode) return;
      e.preventDefault();
      const t = e.changedTouches[0];
      up(t.clientX, t.clientY);
    }, { passive: false });
    root.addEventListener("touchcancel", () => { clearTimeout(longTimer); padActive(false); mode = null; });

    // Mouse fallback for previewing on a desktop browser
    let mDown = false;
    root.addEventListener("mousedown", (e) => {
      if (state.mode !== "trackpad" || e.button !== 0 || padBlocked(e.target)) return;
      mDown = true; down(e.clientX, e.clientY);
      // don't let a drag that starts on the pad turn into text selection
      e.preventDefault();
    });
    window.addEventListener("mousemove", (e) => { if (mDown) move(e.clientX, e.clientY, 1); });
    window.addEventListener("mouseup", (e) => { if (!mDown) return; mDown = false; up(e.clientX, e.clientY); });
    root.addEventListener("contextmenu", (e) => { if (state.mode === "trackpad" && !padBlocked(e.target)) e.preventDefault(); });
  }

  /* ───────────────────────── real backend (daemon `remote` module) ───────────────────────── */
  // One WebSocket per tab: JSON up (config, input, ping), Annex-B H.264 down.
  // Each binary frame is one access unit (AUD-delimited, with SPS/PPS repeated
  // before every IDR), so it maps 1:1 onto an EncodedVideoChunk.

  function toastOnce(msg, ms = 2600) {
    const now = performance.now();
    if (now - live.lastToastAt < 2500) return;
    live.lastToastAt = now;
    toast(msg, ms);
  }

  function isKeyAu(u8) {
    for (let i = 0; i + 3 < u8.length; i++) {
      if (u8[i] === 0 && u8[i + 1] === 0 && u8[i + 2] === 1) {
        const t = u8[i + 3] & 0x1f;
        if (t === 5) return true;
        if (t === 1) return false;
        i += 2;
      }
    }
    return false;
  }

  // Build avc1.PPCCLL from the SPS (profile_idc, constraint flags, level_idc).
  function codecFromAu(u8) {
    const hx = (b) => b.toString(16).padStart(2, "0");
    for (let i = 0; i + 7 < u8.length; i++) {
      if (u8[i] === 0 && u8[i + 1] === 0 && u8[i + 2] === 1) {
        const t = u8[i + 3] & 0x1f;
        if (t === 7) return "avc1." + hx(u8[i + 4]) + hx(u8[i + 5]) + hx(u8[i + 6]);
        if (t === 5) break; // key frame without an SPS: wait for the next one
        i += 2;
      }
    }
    return "";
  }

  function wsSend(obj) {
    const ws = live.ws;
    if (!ws || ws.readyState !== 1) return false;
    try { ws.send(JSON.stringify(obj)); return true; } catch (e) { return false; }
  }

  function sendInput(obj) { return live.real && wsSend(obj); }

  function pushConfig() {
    if (!live.real) return;
    const st = state.settings;
    wsSend({ type: "config", capture: st.capture, encoder: st.encoder, quality: st.quality, fps: st.fps, latency: st.latency, transport: st.transport });
  }

  // Relative motion is coalesced to one message per animation frame.
  function sendRel(dx, dy) {
    if (!live.real) return;
    live.rel.dx += dx; live.rel.dy += dy;
    if (live.rel.raf) return;
    live.rel.raf = requestAnimationFrame(() => {
      live.rel.raf = 0;
      const x = Math.round(live.rel.dx), y = Math.round(live.rel.dy);
      live.rel.dx = 0; live.rel.dy = 0;
      if (x || y) sendInput({ a: "rel", dx: x, dy: y });
    });
  }

  // Two-finger scroll: fractional wheel steps, flushed every ~45 ms so a slow
  // swipe never rounds away to zero.
  function sendScroll(dx, dy) {
    if (!live.real) return;
    live.scr.dx += dx; live.scr.dy += dy;
    if (live.scr.timer) return;
    live.scr.timer = setTimeout(() => {
      live.scr.timer = 0;
      const x = Math.trunc(live.scr.dx), y = Math.trunc(live.scr.dy);
      live.scr.dx -= x; live.scr.dy -= y;
      if (x || y) sendInput({ a: "scroll", dx: x, dy: y });
    }, 45);
  }

  function sendAbs(d) {
    return sendInput({ a: "abs", x: clamp(d.x / sim.w, 0, 1), y: clamp(d.y / sim.h, 0, 1) });
  }

  function modsFor(set) {
    const out = [];
    for (const m of set) {
      const k = String(m).toLowerCase();
      if (k === "ctrl" || k === "alt" || k === "shift" || k === "super") out.push(k);
    }
    return out;
  }
  const modKeys = () => modsFor(state.mods);

  function onVideoFrame(frame) {
    try {
      const w = frame.displayWidth || frame.codedWidth || 1280;
      const h = frame.displayHeight || frame.codedHeight || 720;
      if (feed.width !== w || feed.height !== h) { feed.width = w; feed.height = h; }
      if (sim.w !== w || sim.h !== h) { sim.w = w; sim.h = h; }
      ctx.drawImage(frame, 0, 0, w, h);
      live.decoded++;
      live.decFails = 0;
      if (!live.shown) onFirstFrame();
    } finally {
      try { frame.close(); } catch (e) {}
    }
  }

  function onDecoderError(dec, e) {
    if (live.dec !== dec) return;
    live.dec = null; live.decCodec = ""; live.awaitKey = true;
    try { dec.close(); } catch (e2) {}
    live.decFails++;
    const msg = String((e && e.message) || e || "decode error");
    if (live.decFails >= 4) decoderFatal("The phone couldn’t decode the H.264 stream (" + msg + ").");
    else if (live.shown) toastOnce("Decoder hiccup — waiting for the next keyframe");
  }

  function decoderFatal(msg) {
    live.want = false;
    clearTimeout(live.retryTimer);
    clearInterval(live.pingTimer);
    const ws = live.ws; live.ws = null; live.open = false;
    if (ws) { try { ws.close(); } catch (e) {} }
    if (live.dec) { try { live.dec.close(); } catch (e) {} live.dec = null; live.decCodec = ""; }
    live.awaitKey = true;
    live.shown = false; state.reconnect = false;
    live.errMsg = msg;
    state.offlineReason = "stream";
    applyOfflineCopy();
    showScreen("offline");
    echoApp();
  }

  function ensureDecoder(codec) {
    if (live.dec && live.decCodec === codec) return live.dec;
    if (live.dec) { try { live.dec.close(); } catch (e) {} live.dec = null; live.decCodec = ""; }
    if (typeof VideoDecoder === "undefined" || typeof EncodedVideoChunk === "undefined") {
      decoderFatal("This browser has no WebCodecs video decoder. Open this page in Chrome on Android.");
      return null;
    }
    let dec;
    try {
      dec = new VideoDecoder({ output: onVideoFrame, error: (e) => onDecoderError(dec, e) });
      dec.configure({ codec, optimizeForLatency: true });
    } catch (e) {
      decoderFatal("This browser can’t decode " + codec + " (" + ((e && e.message) || e) + ").");
      return null;
    }
    live.dec = dec; live.decCodec = codec; live.awaitKey = false;
    return dec;
  }

  function onWsBinary(buf) {
    const u8 = new Uint8Array(buf);
    live.frames++;
    live.bytes += u8.length;
    const key = isKeyAu(u8);
    if (live.awaitKey && !key) { live.dropped++; return; }
    let codec = live.decCodec;
    if (!live.dec || key) {
      if (!codec) codec = codecFromAu(u8);
      if (!codec) { live.awaitKey = true; return; }
      if (!ensureDecoder(codec)) return;
    }
    const dec = live.dec;
    if (!dec || dec.state !== "configured") { live.awaitKey = true; return; }
    const q = dec.decodeQueueSize || 0;
    // Too far behind: drop deltas and resume on the next key frame (the server
    // does the same for a lagging socket).
    if (!key && q > 3) { live.awaitKey = true; live.dropped++; return; }
    if (key && q > 8) return;
    live.awaitKey = false;
    live.ts += 16667;
    try {
      dec.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: live.ts, duration: 16667, data: u8 }));
    } catch (e) {
      live.awaitKey = true;
      onDecoderError(dec, e);
    }
  }

  function onWsText(text) {
    let msg;
    try { msg = JSON.parse(text); } catch (e) { return; }
    if (msg.type === "config" && msg.ok) {
      live.cfg = msg.config;
      // A config change restarts the pipeline: wait for its first key frame and
      // re-read the codec string (another encoder or resolution may differ).
      if (live.dec) { try { live.dec.close(); } catch (e) {} live.dec = null; live.decCodec = ""; }
      live.awaitKey = true;
      if (live.shown) updateLiveChrome();
    } else if (msg.type === "error") {
      const message = String(msg.message || "");
      if (msg.scope === "config") toastOnce(message || "That setting isn’t available", 2800);
      else if (msg.scope === "pipeline") onPipelineError(message);
    } else if (msg.type === "pong") {
      if (typeof msg.t === "number") live.rtt = Math.max(0, performance.now() - msg.t);
    }
  }

  function onPipelineError(message) {
    live.errMsg = (message || "").split("\n").map((l) => l.trim()).filter(Boolean).slice(0, 2).join(" ").slice(0, 220);
    if (!live.shown) { decoderFatal(live.errMsg || "The capture pipeline on the PC stopped."); return; }
    toastOnce("Capture pipeline stopped — restarting", 2800);
  }

  async function keepAwake(on) {
    try {
      if (on) {
        if ("wakeLock" in navigator && !live.wake && document.visibilityState === "visible") {
          live.wake = await navigator.wakeLock.request("screen").catch(() => null);
        }
      } else if (live.wake) {
        const w = live.wake; live.wake = null;
        try { await w.release(); } catch (e) {}
      }
    } catch (e) {}
  }
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible" && live.real && live.shown && !live.wake) keepAwake(true);
  });

  function onFirstFrame() {
    live.shown = true;
    live.retries = 0;
    live.reconnecting = false;
    live.errMsg = "";
    state.reconnect = false;
    if (state.screen !== "live") showScreen("live");
    resetStats();
    echoApp();
    keepAwake(true);
    pollStat();
  }

  function closeStream() {
    live.want = false;
    clearTimeout(live.retryTimer);
    clearInterval(live.pingTimer);
    const ws = live.ws; live.ws = null; live.open = false;
    if (ws) { try { ws.close(); } catch (e) {} }
    if (live.dec) { try { live.dec.close(); } catch (e) {} live.dec = null; live.decCodec = ""; }
    live.awaitKey = true;
    live.rel.dx = live.rel.dy = 0; live.scr.dx = live.scr.dy = 0;
    keepAwake(false);
  }

  function openStream() {
    clearTimeout(live.retryTimer);
    closeStream();
    live.want = true;
    live.awaitKey = true;
    live.shown = false;
    let ws;
    try {
      ws = new WebSocket((location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/remote/ws");
    } catch (e) { streamFailed(); return; }
    ws.binaryType = "arraybuffer";
    live.ws = ws; live.open = false;
    const guard = setTimeout(() => {
      // handshake + first key frame must land within 7 s or the socket is recycled
      if (live.ws === ws && !live.shown) { try { ws.close(); } catch (e) {} }
    }, 7000);
    ws.onopen = () => {
      if (live.ws !== ws) return;
      live.open = true;
      pushConfig();
      live.lastPing = performance.now();
      wsSend({ type: "ping", t: live.lastPing });
      clearInterval(live.pingTimer);
      live.pingTimer = setInterval(() => {
        if (live.ws !== ws || ws.readyState !== 1) return;
        live.lastPing = performance.now();
        wsSend({ type: "ping", t: live.lastPing });
      }, 1500);
    };
    ws.onmessage = (ev) => {
      if (live.ws !== ws) return;
      if (typeof ev.data === "string") onWsText(ev.data);
      else if (ev.data && ev.data.byteLength) onWsBinary(ev.data);
    };
    ws.onclose = () => {
      if (live.ws !== ws) return;
      clearTimeout(guard);
      clearInterval(live.pingTimer);
      live.ws = null; live.open = false;
      if (live.dec) { try { live.dec.close(); } catch (e) {} live.dec = null; live.decCodec = ""; }
      live.awaitKey = true;
      if (!live.want) return;
      if (live.shown) {
        // Dropped mid-stream: keep the last frame visible under a scrim, retry.
        live.shown = false;
        live.reconnecting = true;
        state.reconnect = true;
        live.retries = 0;
        echoApp();
        live.retryTimer = setTimeout(() => { if (live.want) openStream(); }, 600);
      } else {
        streamFailed();
      }
    };
    ws.onerror = () => {};
  }

  async function streamFailed() {
    if (!live.want) return;
    live.retries++;
    // A first connect gets two quick retries; a stream that dropped mid-use
    // keeps trying for ~15 s under the reconnect scrim (daemon restart, Wi-Fi blip).
    const maxTries = live.reconnecting ? 7 : 2;
    if (live.retries <= maxTries) {
      const wait = live.reconnecting ? Math.min(4000, 500 * Math.pow(2, live.retries - 1)) : 500 * live.retries;
      live.retryTimer = setTimeout(() => { if (live.want) openStream(); }, wait);
      return;
    }
    live.want = false;
    live.shown = false;
    live.reconnecting = false;
    state.reconnect = false;
    // Ask the daemon why: 401 → pair again, unreachable → PC offline, otherwise
    // the daemon is up but the stream didn't start (pipeline error, or 3 clients max).
    let why = "stream";
    try {
      const res = await fetch("/api/remote/me", { credentials: "same-origin", cache: "no-store" });
      if (res.status === 401) {
        live.me = null;
        showScreen("pair"); echoApp();
        toast("Pair this phone again to reconnect", 3000);
        return;
      }
      if (!res.ok) why = "daemon";
    } catch (e) { why = "pc"; }
    state.offlineReason = why;
    applyOfflineCopy();
    showScreen("offline");
    echoApp();
  }

  const PROC_COLS = ["#e59b6f", "#8fb8b0", "#e7c06a", "#e58f7a", "#7fb8c9", "#b8c4b8", "#9fc4a8"];
  function hashStr(str) { let h = 0; for (let i = 0; i < str.length; i++) h = (h * 31 + str.charCodeAt(i)) >>> 0; return h; }

  function applyStat(d) {
    if (!d || !d.ok) return;
    live.stat = d;
    pc.live = true;
    if (d.host) pc.host = d.host;
    pc.cpuTemp = d.cpu && d.cpu.temp_c != null ? +d.cpu.temp_c : null;
    pc.cpuLoad = d.cpu && d.cpu.load_pct != null ? +d.cpu.load_pct : 0;
    pc.gpuTemp = d.gpu && d.gpu.temp_c != null ? +d.gpu.temp_c : null;
    pc.gpuLoad = d.gpu && d.gpu.load_pct != null ? +d.gpu.load_pct : null;
    pc.gpuClock = d.gpu && d.gpu.clock_pct != null ? +d.gpu.clock_pct : null;
    pc.gpuModel = (d.gpu && d.gpu.model) || "Intel UHD Graphics";
    pc.gpuFreq = d.gpu && d.gpu.freq_mhz != null ? +d.gpu.freq_mhz : null;
    pc.gpuMax = d.gpu && d.gpu.max_mhz != null ? +d.gpu.max_mhz : null;
    pc.nvmeTemp = d.nvme && d.nvme.temp_c != null ? +d.nvme.temp_c : null;
    pc.ramUsed = d.ram ? d.ram.used_mb / 1024 : 0;
    pc.ramTotal = d.ram ? d.ram.total_mb / 1024 : 0;
    pc.ramAvail = d.ram ? d.ram.available_mb / 1024 : null;
    pc.down = d.net ? (d.net.down_bps || 0) / 1048576 : 0;
    pc.up = d.net ? (d.net.up_bps || 0) / 1048576 : 0;
    pc.link = d.net ? (d.net.link || d.net.iface || "network") : "";
    if (Array.isArray(d.procs)) {
      pc.procs = d.procs.slice(0, 12).map((p) => {
        const name = String(p.name || "?");
        return { name, sub: String(p.sub || ""), cpu: +p.cpu || 0, mem: +p.mem || 0, ico: name.slice(0, 1).toUpperCase(), col: PROC_COLS[hashStr(name) % PROC_COLS.length] };
      });
    }
  }

  async function pollStat() {
    if (!live.real || live.statBusy || !live.me) return;
    if (document.visibilityState === "hidden") return;
    if (state.screen !== "live" && state.sheet !== "monitor") return;
    live.statBusy = true;
    try {
      const res = await fetch("/api/remote/stat", { credentials: "same-origin", cache: "no-store" });
      if (res.status === 401) { live.want = false; closeStream(); live.me = null; showScreen("pair"); echoApp(); return; }
      if (res.ok) {
        applyStat(await res.json());
        if (state.sheet === "monitor" && state.tab === "pc") { renderProcs(); fillPc(); }
      }
    } catch (e) { /* transient */ } finally { live.statBusy = false; }
  }

  function deviceName() {
    const ua = navigator.userAgent || "";
    const m = ua.match(/Android[^;]*;\s*([^;)]+?)(?:\s+Build|[;)])/i);
    let name = m ? m[1].trim() : "";
    if (!name) name = /iPhone|iPad/.test(ua) ? "iPhone" : /Android/.test(ua) ? "Android phone" : "Browser";
    return name.replace(/\s+/g, " ").slice(0, 40);
  }

  function applyHostInfo(me) {
    if (!me) return;
    live.me = me;
    const addr = me.tailnet || location.hostname;
    const pa = $("#pc-address"); if (pa && addr) pa.textContent = addr;
    const ct = $("#connect-title .mono"); if (ct && me.host) ct.textContent = me.host;
    const hint = $("#pair-hint");
    if (hint) hint.textContent = "Run photon remote on your PC to show its one-time pairing code.";
  }

  async function checkMe() {
    try {
      const res = await fetch("/api/remote/me", { credentials: "same-origin", cache: "no-store" });
      if (res.ok) {
        const me = await res.json().catch(() => null);
        if (me && me.ok) { applyHostInfo(me); return "ok"; }
        return "daemon";
      }
      return res.status === 401 ? "unpaired" : "daemon";
    } catch (e) { return "offline"; }
  }

  async function pairDevice(code) {
    try {
      const res = await fetch("/api/remote/pair", {
        method: "POST", credentials: "same-origin", cache: "no-store",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ code, name: deviceName() })
      });
      let data = null;
      try { data = await res.json(); } catch (e) {}
      if (res.ok && data && data.ok) return { ok: true, data };
      const msg = (data && data.error)
        || (res.status === 429 ? "Too many attempts — wait a minute and try again"
          : res.status === 401 ? "Open this page over your tailnet HTTPS address to pair"
          : "Pairing failed — check the code on your PC");
      return { ok: false, error: msg };
    } catch (e) {
      return { ok: false, error: "Couldn’t reach Photon on your PC — check Tailscale and try again" };
    }
  }

  async function onPairSubmit(opts) {
    const input = $("#pair-code"), btn = $("#pair-btn");
    if (!input || !btn) return;
    // A code that arrived from the companion's QR (#code=...) means the phone
    // was just pointed at the PC: skip the install screen and go live.
    const scanned = !!(opts && opts.scanned);
    const code = input.value.trim().toUpperCase();
    if (code.length !== 6) { toast("Enter the 6-character pairing code"); input.focus(); return; }
    haptic(10);
    if (!live.real) {
      // Preview mode: simulated pairing for the prototype screens.
      store.set(K_PAIRED, true);
      toast("Paired with kyouka-v2");
      state.kbd = false;
      showScreen("install");
      echoApp();
      return;
    }
    if (btn.disabled) return;
    const label = btn.textContent;
    btn.disabled = true; btn.textContent = "Pairing…";
    const r = await pairDevice(code);
    btn.disabled = false; btn.textContent = label;
    if (!r.ok) { haptic(30); toast(r.error, 3400); try { input.select(); } catch (e) {} return; }
    input.value = "";
    applyHostInfo({ ok: true, host: r.data.host, tailnet: r.data.tailnet, display: r.data.display, device: r.data.device });
    toast(`Paired with ${r.data.host}`, 2200);
    state.kbd = false;
    if (scanned) { startConnect(true); return; }
    showScreen("install");
    echoApp();
  }

  async function unpair(say) {
    clearTimeout(live.retryTimer);
    closeStream();
    live.shown = false; live.me = null; live.retries = 0; live.reconnecting = false; live.errMsg = "";
    state.reconnect = false; state.kbd = false; state.sheet = null; state.mods.clear();
    try { await fetch("/api/remote/forget", { method: "POST", credentials: "same-origin" }); } catch (e) {}
    showScreen("pair");
    echoApp();
    if (say) toast(say, 2800);
  }

  function readPairCode() {
    const q = new URLSearchParams(location.search).get("code");
    let h = "";
    try { h = new URLSearchParams(location.hash.replace(/^#/, "")).get("code") || ""; } catch (e) {}
    const c = (q || h || "").toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 6);
    return c.length === 6 ? c : "";
  }

  function markRealChrome() {
    for (const el of $$(".demo-chip, .tag-demo")) el.hidden = true;
    const dock = $("#preview-dock"); if (dock) dock.remove();
    const pc = $("#pair-code"); if (pc) pc.value = "";
    const pa = $("#pc-address"); if (pa && location.hostname) pa.textContent = location.hostname;
    const hint = $("#pair-hint");
    if (hint) hint.textContent = "Run photon remote on your PC to show its one-time pairing code.";
  }

  async function realBoot() {
    const code = readPairCode();
    if (code) { try { history.replaceState(null, "", location.pathname); } catch (e) {} }
    const st = await checkMe();
    if (st === "ok") { startConnect(true); return; }
    if (st === "offline" || st === "daemon") {
      state.offlineReason = st === "offline" ? "pc" : "daemon";
      applyOfflineCopy(); showScreen("offline"); echoApp();
      return;
    }
    showScreen("pair"); echoApp();
    if (code) { $("#pair-code").value = code; onPairSubmit({ scanned: true }); }
  }

  /* ───────────────────────── keys + composer ───────────────────────── */
  const KEY_NAMES = { Tab: "Tab", Esc: "Esc", Backspace: "Backspace", Enter: "Enter" };

  function pulse(el) {
    el.classList.add("pulse");
    setTimeout(() => el.classList.remove("pulse"), 140);
  }

  function bindKeys() {
    for (const b of $$("#keybar .key")) {
      b.addEventListener("click", () => {
        if (b.dataset.mod) {
          const m = b.dataset.mod;
          if (state.mods.has(m)) state.mods.delete(m); else state.mods.add(m);
          updateMods();
          haptic(6);
          markInput();
          return;
        }
        if (b.dataset.key === "keyboard") {
          haptic(8);
          setKbd(!state.kbd);
          return;
        }
        // Tab / Esc / Backspace / Enter: consume latched modifiers, then release
        pulse(b);
        const key = b.dataset.key;
        let local = false;
        if (key === "Backspace" && sim.typed.length) {
          sim.typed = sim.typed.slice(0, -1);
          if (composerInput) composerInput.value = sim.typed;
          local = true;
        }
        if (key === "Tab" && state.kbd) { typeChar("  "); local = true; }
        if (key === "Enter") { commitTyped(); local = true; }
        if (live.real && !local) {
          // real key press with any latched modifiers, e.g. ctrl+alt+t
          sendInput({ a: "key", k: [...modsFor(state.mods), key].join("+") });
        }
        state.mods.clear(); updateMods();
        markInput();
        markDirty();
        haptic(6);
      });
    }
    // physical Escape closes the top-most thing first: sheet → keyboard → disconnect
    document.addEventListener("click", (e) => {
      const fk = e.target.closest(".fkey");
      if (!fk) return;
      const k = fk.dataset.k;
      if (k === "shift") { setKbd(false); return; }
      if (k === "back") { if (sim.typed.length) { sim.typed = sim.typed.slice(0, -1); if (composerInput) composerInput.value = sim.typed; } else typeChar("\b"); markDirty(); return; }
      if (k === "space") { typeChar(" "); return; }
      if (k === "return") { commitTyped(); return; }
      typeChar(k);
    });
  }

  function buildFakeKeyboard() {
    const kb = $("#fake-kb");
    if (!kb) return;
    const rows = [
      ["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
      ["a", "s", "d", "f", "g", "h", "j", "k", "l"],
      [{ k: "shift", l: "Shift", cls: "fkey-special" }, "z", "x", "c", "v", "b", "n", "m", { k: "back", l: "⌫", cls: "fkey-special" }],
      [{ k: "?123", l: "?123", cls: "fkey-special" }, ",", { k: "space", l: "", cls: "fkey-space" }, ".", { k: "return", l: "return", cls: "fkey-return" }]
    ];
    kb.innerHTML = rows.map((row) => `<div class="fkb-row">${row.map((key) => {
      const o = typeof key === "string" ? { k: key, l: key } : key;
      return `<button type="button" class="fkey ${o.cls || ""}" data-k="${esc(o.k)}" aria-label="${esc(o.k === "back" ? "Backspace" : o.k)}">${esc(o.l)}</button>`;
    }).join("")}</div>`).join("");
  }

  function onPhysicalKey(e) {
    // Escape always works, even when the hidden input isn't focused.
    if (e.key === "Escape") {
      if (state.sheet) { e.preventDefault(); closeSheet(); }
      else if (state.screen === "live" && state.kbd) { e.preventDefault(); setKbd(false); }
    }
  }

  /* ───────────────────────── boot ───────────────────────── */
  function tickClock() {
    const el = $("#clock");
    if (!el) return;
    const d = new Date();
    el.textContent = `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  }

  async function boot() {
    const params = new URLSearchParams(location.search);
    isEmbed = params.has("embed");
    if (isEmbed) document.body.classList.add("embed");

    applyOfflineCopy();
    renderProcs();
    fillPc();
    fillDiag();
    buildFakeKeyboard();
    bindNav();
    bindStage();
    bindTouchpad();
    bindKeys();
    tickClock();
    setInterval(tickClock, 20000);
    setInterval(statsTick, 500);
    requestAnimationFrame(loop);
    resizeFeed();

    await loadCaps();

    // ?screen=<key> opens a simulated preview screen. Everything else runs
    // against the real `remote` module: paired → connect + stream; unpaired →
    // pair; unreachable → offline.
    const wanted = params.get("screen");
    if (IS_PREVIEW) {
      applyPreview(PREVIEW[wanted] ? wanted : "pair");
    } else {
      live.real = true;
      markRealChrome();
      setInterval(pollStat, 1500);
      await realBoot();
    }

    if ("serviceWorker" in navigator && /^https?:$/.test(location.protocol)) {
      try { await navigator.serviceWorker.register("sw.js"); } catch (e) { /* served without SW scope in preview */ }
    }
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", boot);
  else boot();
})();
