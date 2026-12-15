/* Photon Remote — PC companion
   Polls the local daemon's master-token endpoints and keeps the QR code,
   countdown, live-stream metrics and paired-phone list in sync.
   No frameworks, no external requests: everything goes to 'self'. */
(() => {
  "use strict";

  // The daemon replaces this literal when it serves HTML/JS from a trusted
  // app (see app.toml: trusted = true). It never reaches a log or the DOM.
  const TOKEN = "__PHOTON_TOKEN__";
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));

  const el = {
    qrCard: $("#qr-card"),
    qrPlate: $("#qr-plate"),
    qr: $("#qr"),
    timer: $("#timer"),
    timerLabel: $("#timer-label"),
    timerFill: $("#timer-fill"),
    rotateQuiet: $("#rotate-quiet"),
    codeUrl: $("#code-url"),
    codeText: $("#code-text"),
    copyCode: $("#copy-code"),
    rotateBtn: $("#rotate-btn"),
    copyLink: $("#copy-link"),
    openLink: $("#open-link"),
    serveBtn: $("#serve-btn"),
    hostChip: $("#host-chip"),
    hostName: $("#host-name"),
    httpsChip: $("#https-chip"),
    httpsLabel: $("#https-label"),
    liveCard: $("#live-card"),
    liveState: $("#live-state"),
    liveStateText: $("#live-state-text"),
    mClients: $("#m-clients"),
    mClientsLab: $("#m-clients-lab"),
    mFps: $("#m-fps"),
    mMbps: $("#m-mbps"),
    spark: $("#spark"),
    liveNote: $("#live-note"),
    deviceCount: $("#device-count"),
    deviceList: $("#device-list"),
    deviceEmpty: $("#device-empty"),
    footMeta: $("#foot-meta"),
    toast: $("#toast"),
    overlay: $("#overlay"),
    overlayText: $("#overlay-text"),
    overlayRetry: $("#overlay-retry"),
  };

  const S = {
    pair: null,          // last pairing JSON
    code: "",            // last rendered code
    pairUrl: "",         // last rendered pair url
    expiresAt: 0,        // local epoch ms when the code dies
    ttl: 600,
    serve: true,
    devices: [],         // last devices list
    deviceNodes: new Map(),
    clients: 0,
    liveSince: 0,        // local ms when clients last rose from 0
    lastAdvance: 0,      // local ms when the frame counter last moved
    prevSample: null,    // { at, frames, bytes } from /stat
    fps: null,
    mbps: null,
    history: [],         // [{ f: fps, b: mbps }] while a phone is streaming
    pipeline: "",
    lastError: "",
    online: true,
    authenticated: true,
    rotating: false,
    serving: false,
    confirmId: null,
    confirmTimer: 0,
    toastTimer: 0,
    pairBusy: false,
    statBusy: false,
    devBusy: false,
  };

  /* ───────────────────────── tiny helpers ───────────────────────── */
  function api(path, opts = {}) {
    const init = {
      method: opts.method || "GET",
      cache: "no-store",
      credentials: "same-origin",
      headers: { Authorization: "Bearer " + TOKEN },
    };
    if (opts.body !== undefined) {
      init.headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(opts.body);
    }
    if (typeof AbortController !== "undefined") {
      const ac = new AbortController();
      const timer = setTimeout(() => ac.abort(), opts.timeout || 4000);
      init.signal = ac.signal;
      return fetch(path, init)
        .then(async (res) => {
          clearTimeout(timer);
          let data = null;
          try { data = await res.json(); } catch (e) {}
          return { ok: res.ok, status: res.status, data };
        })
        .catch((err) => {
          clearTimeout(timer);
          return { ok: false, status: 0, error: String((err && err.message) || err || "network") };
        });
    }
    return fetch(path, init).then(async (res) => {
      let data = null;
      try { data = await res.json(); } catch (e) {}
      return { ok: res.ok, status: res.status, data };
    }).catch((err) => ({ ok: false, status: 0, error: String(err) }));
  }

  function fmtCode(code) {
    const c = String(code || "").toUpperCase();
    return c.length === 6 ? c.slice(0, 3) + " " + c.slice(3) : c || "— — —";
  }

  function fmtClock(secs) {
    const s = Math.max(0, Math.floor(secs));
    return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  }

  function relTime(ts) {
    if (!ts) return "";
    const d = Math.max(0, Math.floor(Date.now() / 1000) - ts);
    if (d < 45) return "just now";
    if (d < 3600) return Math.round(d / 60) + " min ago";
    if (d < 86400) return Math.round(d / 3600) + " h ago";
    return Math.round(d / 86400) + " d ago";
  }

  function setText(node, text) {
    if (node && node.textContent !== text) node.textContent = text;
  }

  function pulseClass(node, cls, ms) {
    if (!node) return;
    node.classList.remove(cls);
    // Force a reflow so the animation restarts even on rapid changes.
    void node.offsetWidth;
    node.classList.add(cls);
    setTimeout(() => node.classList.remove(cls), ms || 560);
  }

  function toast(msg, tone) {
    const t = el.toast;
    if (!t) return;
    t.textContent = msg;
    t.dataset.tone = tone || "info";
    t.classList.add("show");
    clearTimeout(S.toastTimer);
    S.toastTimer = setTimeout(() => t.classList.remove("show"), 2800);
  }

  function setOverlay(show, text, online) {
    if (el.overlay) el.overlay.hidden = !show;
    if (text && el.overlayText) el.overlayText.textContent = text;
    S.online = online !== undefined ? online : !show;
  }

  async function copyText(text) {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (e) {}
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      ta.style.top = "0";
      document.body.appendChild(ta);
      ta.focus();
      ta.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(ta);
      return ok;
    } catch (e) {
      return false;
    }
  }

  function handleAuth(res) {
    if (res && res.status === 401) {
      S.authenticated = false;
      setOverlay(
        true,
        "This window isn’t authorized to talk to the daemon. Reopen it from the terminal with photon remote, or reload after photon serve is running.",
        false
      );
      return true;
    }
    return false;
  }

  /* ───────────────────────── pairing + QR ───────────────────────── */
  function applyPairing(data, animate, force) {
    if (!data || !data.ok) return;
    S.pair = data;
    S.serve = data.serve !== false;
    S.ttl = data.ttl || 600;

    const host = data.host || data.tailnet || "this PC";
    setText(el.hostName, host);
    if (el.hostChip) el.hostChip.title = data.tailnet ? "This PC on your tailnet: " + data.tailnet : "This PC";
    setText(el.httpsLabel, S.serve ? "Tailnet HTTPS" : "Enable HTTPS");
    if (el.httpsChip) {
      el.httpsChip.dataset.ok = S.serve ? "1" : "0";
      el.httpsChip.title = S.serve
        ? "Phone reaches this PC over your private tailnet with HTTPS."
        : "Tailnet HTTPS isn’t proxying this PC yet — click to enable it.";
    }
    if (el.serveBtn) el.serveBtn.hidden = S.serve;

    const pairUrl = data.pair_url || "";
    const baseUrl = data.url || "";
    const changed = !!S.code && data.code !== S.code;

    if (pairUrl && (pairUrl !== S.pairUrl || data.code !== S.code || !el.qr.firstChild)) {
      if (data.qr && data.qr.svg) {
        el.qr.innerHTML = data.qr.svg;
        el.qr.setAttribute("aria-label", "Pairing QR code for " + fmtCode(data.code));
      } else {
        el.qr.innerHTML = "";
      }
      S.pairUrl = pairUrl;
    }
    if (data.code && data.code !== S.code) {
      S.code = data.code;
      el.codeText.textContent = fmtCode(data.code);
    }
    if (baseUrl) {
      const pretty = baseUrl.replace(/^https?:\/\//, "");
      setText(el.codeUrl, pretty);
      if (el.openLink.getAttribute("href") !== baseUrl) el.openLink.href = baseUrl;
    }
    // Refresh the countdown deadline from the server's remaining time. Keep it
    // stable if it only drifted a second or two from our local clock.
    const serverExpires = Date.now() + Math.max(0, Number(data.expires_in) || 0) * 1000;
    if (!S.expiresAt || Math.abs(serverExpires - S.expiresAt) > 2500) S.expiresAt = serverExpires;

    if (animate && (changed || (force && data.code))) {
      pulseClass(el.qrPlate, "swap", 560);
      pulseClass(el.codeText, "swap", 480);
    }
    tickTimer();
  }

  async function refreshPairing(manual) {
    if (S.pairBusy && !manual) return;
    S.pairBusy = true;
    const res = await api("/api/remote/pairing");
    S.pairBusy = false;
    if (handleAuth(res)) return;
    if (res.ok && res.data && res.data.ok) {
      if (!S.online || !el.overlay.hidden) setOverlay(false, null, true);
      applyPairing(res.data, true);
      return true;
    }
    return false;
  }

  function tickTimer() {
    if (!S.pair) return;
    const left = (S.expiresAt - Date.now()) / 1000;
    const ttl = S.ttl || 600;
    const pct = Math.max(0, Math.min(100, (left / ttl) * 100));
    el.timerFill.style.width = pct.toFixed(1) + "%";
    el.timer.classList.toggle("urgent", left > 0 && left <= 60);
    const expired = left <= 0;
    el.timer.classList.toggle("done", expired);
    const clock = expired ? "0:00" : fmtClock(Math.ceil(left));
    const label = expired ? "Fresh code in a moment — " : "Fresh code in — ";
    const want = label + "<b>" + clock + "</b>";
    if (el.timerLabel.dataset.want !== want) {
      el.timerLabel.dataset.want = want;
      el.timerLabel.innerHTML = want;
    }
    if (expired && !S.expiredKicked) {
      // Nudge the daemon right away instead of waiting for the next poll.
      S.expiredKicked = true;
      refreshPairing();
      setTimeout(() => { S.expiredKicked = false; }, 2500);
    }
  }

  async function rotate() {
    if (S.rotating) return;
    S.rotating = true;
    el.rotateBtn.classList.add("busy");
    el.rotateBtn.disabled = true;
    const res = await api("/api/remote/pairing/rotate", { method: "POST" });
    S.rotating = false;
    el.rotateBtn.classList.remove("busy");
    el.rotateBtn.disabled = false;
    if (handleAuth(res)) return;
    if (res.ok && res.data && res.data.ok) {
      // A manual rotation should always feel like a swap, even on the first one.
      applyPairing(res.data, true, true);
      toast("Fresh code ready — scan again", "info");
    } else {
      toast("Couldn’t rotate the code. Is the daemon still running?", "bad");
      pingConnectivity();
    }
  }

  /* ───────────────────────── tailnet HTTPS ───────────────────────── */
  async function enableServe() {
    if (S.serving) return;
    if (S.serve) { toast("Tailnet HTTPS is already on", "good"); return; }
    S.serving = true;
    el.serveBtn.classList.add("busy");
    el.serveBtn.disabled = true;
    const res = await api("/api/remote/serve", { method: "POST", timeout: 12000 });
    S.serving = false;
    el.serveBtn.classList.remove("busy");
    el.serveBtn.disabled = false;
    if (handleAuth(res)) return;
    const d = res.data || {};
    if (res.ok && d.ok && d.served) {
      S.serve = true;
      el.serveBtn.hidden = true;
      el.httpsChip.dataset.ok = "1";
      setText(el.httpsLabel, "Tailnet HTTPS");
      toast(d.message || "Tailnet HTTPS enabled", "good");
      pairingSoon();
    } else {
      const msg = (d && d.message) || "Couldn’t enable tailnet HTTPS";
      toast(msg, "bad");
    }
  }

  let soonTimer = 0;
  function pairingSoon() {
    clearTimeout(soonTimer);
    soonTimer = setTimeout(() => refreshPairing(true), 120);
  }

  /* ───────────────────────── devices ───────────────────────── */
  function deviceRow(d) {
    const li = document.createElement("li");
    li.className = "device";
    li.dataset.id = d.id;
    li.dataset.streaming = d.streaming ? "1" : "0";

    const av = document.createElement("span");
    av.className = "device-avatar";
    av.setAttribute("aria-hidden", "true");

    const main = document.createElement("div");
    main.className = "device-main";
    const nameRow = document.createElement("div");
    nameRow.className = "device-name";
    const name = document.createElement("span");
    name.className = "name";
    const tag = document.createElement("span");
    tag.className = "live-tag";
    const tagDot = document.createElement("span");
    tagDot.className = "dot";
    tag.appendChild(tagDot);
    tag.appendChild(document.createTextNode("Live"));
    nameRow.appendChild(name);
    nameRow.appendChild(tag);
    const sub = document.createElement("div");
    sub.className = "device-sub";
    main.appendChild(nameRow);
    main.appendChild(sub);

    const btn = document.createElement("button");
    btn.className = "remove-btn";
    btn.type = "button";
    btn.title = "Revoke this phone";
    btn.setAttribute("aria-label", "Revoke device");
    btn.innerHTML =
      '<svg class="ico"><use href="#i-x"/></svg>' +
      '<svg class="ico" hidden><use href="#i-plug"/></svg>' +
      '<span class="remove-lab" hidden>Revoke?</span>';
    btn.addEventListener("click", () => onRemoveClick(d.id, btn));

    li.appendChild(av);
    li.appendChild(main);
    li.appendChild(btn);
    return li;
  }

  function updateRow(li, d) {
    li.dataset.streaming = d.streaming ? "1" : "0";
    const nm = (d.name || "Phone").trim() || "Phone";
    setText($(".device-avatar", li), (nm[0] || "P").toUpperCase());
    setText($(".device-name .name", li), nm);
    li.title = nm;
    const tag = $(".live-tag", li);
    if (tag) tag.hidden = !d.streaming;
    let sub = "Paired " + (relTime(d.created) || "recently");
    if (d.streaming) sub = "Streaming now";
    else if (d.last_seen && d.last_seen > (d.created || 0) + 5) sub += " · last seen " + relTime(d.last_seen);
    setText($(".device-sub", li), sub);
  }

  function renderDevices() {
    const list = S.devices || [];
    setText(el.deviceCount, String(list.length));
    if (el.deviceEmpty) el.deviceEmpty.hidden = list.length > 0;

    const seen = new Set();
    list.forEach((d, i) => {
      seen.add(d.id);
      let li = S.deviceNodes.get(d.id);
      if (!li) {
        li = deviceRow(d);
        S.deviceNodes.set(d.id, li);
      }
      updateRow(li, d);
      const at = el.deviceList.children[i];
      if (at !== li) el.deviceList.insertBefore(li, at || null);
    });
    for (const [id, li] of Array.from(S.deviceNodes.entries())) {
      if (!seen.has(id)) {
        li.remove();
        S.deviceNodes.delete(id);
      }
    }
    if (S.confirmId && !seen.has(S.confirmId)) {
      S.confirmId = null;
      clearTimeout(S.confirmTimer);
    }
  }

  function setConfirm(btn, on) {
    const icons = $$(".ico", btn);
    const lab = $(".remove-lab", btn);
    btn.dataset.confirm = on ? "1" : "0";
    if (icons[0]) icons[0].hidden = on;
    if (icons[1]) icons[1].hidden = !on;
    if (lab) lab.hidden = !on;
    btn.setAttribute("aria-label", on ? "Confirm revoke" : "Revoke device");
  }

  function clearConfirm() {
    if (!S.confirmId) return;
    const old = S.deviceNodes.get(S.confirmId);
    if (old) {
      const b = $(".remove-btn", old);
      if (b) setConfirm(b, false);
    }
    S.confirmId = null;
    clearTimeout(S.confirmTimer);
  }

  function onRemoveClick(id, btn) {
    if (btn.disabled) return;
    if (S.confirmId !== id) {
      clearConfirm();
      S.confirmId = id;
      setConfirm(btn, true);
      S.confirmTimer = setTimeout(clearConfirm, 3800);
      return;
    }
    clearTimeout(S.confirmTimer);
    S.confirmId = null;
    btn.disabled = true;
    const dev = S.devices.find((x) => x.id === id);
    const label = dev ? dev.name || "phone" : "phone";
    api("/api/remote/devices/remove", { method: "POST", body: { id } }).then((res) => {
      btn.disabled = false;
      if (handleAuth(res)) return;
      if (res.ok && res.data && res.data.ok) {
        setConfirm(btn, false);
        S.devices = res.data.devices || [];
        renderDevices();
        toast(label + " revoked — it’ll have to pair again", "good");
        refreshDevices();
      } else if (res.status === 404) {
        toast("That phone was already removed", "info");
        refreshDevices();
      } else {
        toast("Couldn’t revoke that phone — daemon not answering", "bad");
        pingConnectivity();
      }
    });
  }

  async function refreshDevices() {
    if (S.devBusy) return;
    S.devBusy = true;
    const res = await api("/api/remote/devices");
    S.devBusy = false;
    if (handleAuth(res)) return;
    if (!res.ok || !res.data || !res.data.ok) return;
    const list = res.data.devices || [];
    const sig = (arr) => arr.map((d) => [d.id, d.name, d.created, d.last_seen, d.streaming ? 1 : 0].join("|")).join(";");
    const changed = sig(list) !== sig(S.devices);
    S.devices = list;
    if (changed) renderDevices();
    setClients(Number(res.data.clients) || 0);
    reveal();
  }

  function reveal() {
    if (el.overlay && !el.overlay.hidden) setOverlay(false, null, true);
  }

  /* ───────────────────────── live metrics ───────────────────────── */
  function setClients(n) {
    const prev = S.clients;
    S.clients = n;
    if (n > 0 && prev === 0) {
      S.liveSince = Date.now();
      S.lastAdvance = Date.now();
      S.prevSample = null;
      S.fps = null;
      S.mbps = null;
      S.history = [];
      el.liveCard.classList.remove("just-on");
      void el.liveCard.offsetWidth;
      el.liveCard.classList.add("just-on");
      setTimeout(() => el.liveCard.classList.remove("just-on"), 1500);
    }
    if (n === 0 && prev > 0) {
      S.prevSample = null;
      S.fps = null;
      S.mbps = null;
      S.lastAdvance = 0;
      S.history = [];
    }
    paintLive();
  }

  // Rolling fps / bitrate chart for the Live stream card. Canvas keeps it
  // crisp on any DPI without any per-sample DOM.
  function drawSpark() {
    const cv = el.spark;
    if (!cv || !cv.getContext) return;
    const rect = cv.getBoundingClientRect();
    const w = Math.max(40, Math.floor(rect.width)), h = Math.max(24, Math.floor(rect.height));
    const dpr = Math.min(3, window.devicePixelRatio || 1);
    if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
      cv.width = Math.round(w * dpr);
      cv.height = Math.round(h * dpr);
    }
    const ctx = cv.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const padT = 15, padB = 6, padL = 2, padR = 3;
    const plotW = w - padL - padR, plotH = h - padT - padB;
    const font = '600 9px "JetBrains Mono", ui-monospace, monospace';

    // faint baseline grid (3 lines)
    ctx.lineWidth = 1;
    ctx.strokeStyle = "rgba(255, 238, 224, 0.06)";
    ctx.setLineDash([2, 4]);
    for (let i = 0; i <= 2; i++) {
      const y = Math.round(padT + (plotH * i) / 2) + 0.5;
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(w - padR, y);
      ctx.stroke();
    }
    ctx.setLineDash([]);

    const on = S.clients > 0;
    const data = S.history;
    const cap = 48;

    // caption
    ctx.font = font;
    ctx.textBaseline = "middle";
    ctx.fillStyle = "rgba(180, 166, 155, 0.72)";
    ctx.textAlign = "left";
    ctx.fillText("FPS · LAST 48 S", padL + 2, 8);
    ctx.textAlign = "right";
    ctx.fillStyle = "rgba(131, 118, 109, 0.85)";

    if (!on || data.length < 2) {
      ctx.fillText(on ? "STARTING" : "IDLE", w - padR - 2, 8);
      // quiet baseline with a single warm dot waiting for data
      const y = padT + plotH * 0.72 + 0.5;
      ctx.strokeStyle = on ? "rgba(143, 184, 176, 0.4)" : "rgba(255, 238, 224, 0.11)";
      ctx.lineWidth = 1.4;
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(w - padR, y);
      ctx.stroke();
      if (on) {
        const x = padL + Math.min(1, (Date.now() - S.liveSince) / 9000) * plotW;
        ctx.fillStyle = "#b4d6cf";
        ctx.beginPath();
        ctx.arc(x, y, 2.6, 0, Math.PI * 2);
        ctx.fill();
      }
      return;
    }

    let maxF = 10;
    for (const d of data) if (d.f > maxF) maxF = d.f;
    maxF = Math.ceil(maxF / 10) * 10;
    const peak = Math.max(30, maxF);
    ctx.fillStyle = "rgba(180, 166, 155, 0.72)";
    ctx.fillText(peak + " FPS", w - padR - 2, 8);

    const n = data.length;
    const xAt = (i) => padL + (plotW * i) / (cap - 1);
    const yAt = (v) => padT + plotH - Math.max(0, Math.min(1, v / peak)) * plotH;

    // area fill
    const grad = ctx.createLinearGradient(0, padT, 0, padT + plotH);
    grad.addColorStop(0, "rgba(143, 184, 176, 0.30)");
    grad.addColorStop(1, "rgba(143, 184, 176, 0)");
    ctx.beginPath();
    ctx.moveTo(xAt(0), padT + plotH);
    for (let i = 0; i < n; i++) ctx.lineTo(xAt(i), yAt(data[i].f));
    ctx.lineTo(xAt(n - 1), padT + plotH);
    ctx.closePath();
    ctx.fillStyle = grad;
    ctx.fill();

    // line: copper → teal → apricot
    const stroke = ctx.createLinearGradient(padL, 0, w - padR, 0);
    stroke.addColorStop(0, "rgba(229, 155, 111, 0.85)");
    stroke.addColorStop(0.6, "rgba(143, 184, 176, 0.95)");
    stroke.addColorStop(1, "#b4d6cf");
    ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const x = xAt(i), y = yAt(data[i].f);
      if (i === 0) { ctx.moveTo(x, y); continue; }
      const px = xAt(i - 1), py = yAt(data[i - 1].f);
      const cx = (px + x) / 2;
      ctx.bezierCurveTo(cx, py, cx, y, x, y);
    }
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 2;
    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    ctx.stroke();

    // head dot
    const hx = xAt(n - 1), hy = yAt(data[n - 1].f);
    ctx.beginPath();
    ctx.arc(hx, hy, 5.5, 0, Math.PI * 2);
    ctx.fillStyle = "rgba(143, 184, 176, 0.22)";
    ctx.fill();
    ctx.beginPath();
    ctx.arc(hx, hy, 2.6, 0, Math.PI * 2);
    ctx.fillStyle = "#cfe6e1";
    ctx.fill();
  }

  function paintLive() {
    const on = S.clients > 0;
    const now = Date.now();
    el.liveCard.classList.toggle("is-on", on);
    el.qrPlate.dataset.live = on ? "1" : "0";

    let state = "Waiting";
    let live = false;
    const onChange = /(^|\s)change(\s|$)/.test(S.pipeline || "");
    if (on) {
      const stalled = !onChange && S.lastAdvance && now - S.lastAdvance > 4500;
      const starting = now - S.liveSince < 3200 && !S.fps;
      if (stalled) state = "Reconnecting…";
      else if (starting) state = "Connecting…";
      else { state = "Live"; live = true; }
    }
    el.liveState.dataset.on = live ? "1" : "0";
    setText(el.liveStateText, state);

    setText(el.mClients, String(S.clients));
    setText(el.mClientsLab, S.clients === 1 ? "phone live" : "phones live");
    setText(el.mFps, S.clients > 0 && S.fps !== null ? (S.fps >= 10 ? String(Math.round(S.fps)) : S.fps.toFixed(1)) : "—");
    setText(el.mMbps, S.clients > 0 && S.mbps !== null ? (S.mbps >= 10 ? S.mbps.toFixed(1) : S.mbps.toFixed(2)) : "—");

    let note;
    if (!on) {
      if (S.lastError) note = "Last capture error: " + S.lastError;
      else note = "The capture pipeline starts the moment a phone connects.";
    } else if (state === "Reconnecting…") {
      note = S.lastError ? "Capture error: " + S.lastError : "Waiting for the next frame from the capture pipeline…";
    } else if (onChange && S.fps === 0) {
      note = "On-change capture is on — the picture updates as soon as this desktop moves.";
      if (S.lastError) note = "Capture error: " + S.lastError;
    } else {
      note = S.pipeline ? "Capturing " + S.pipeline + "." : "Encoded H.264 is on its way to your phone.";
      if (S.lastError) note = "Capture error: " + S.lastError;
    }
    setText(el.liveNote, note);
    drawSpark();

    const host = (location && location.host) || "127.0.0.1";
    setText(el.footMeta, host + " · " + (on && S.pipeline ? S.pipeline : "capture idle"));
  }

  async function refreshStat() {
    if (S.statBusy) return;
    if (document.hidden) return;
    S.statBusy = true;
    const res = await api("/api/remote/stat");
    S.statBusy = false;
    if (!res.ok || !res.data || !res.data.ok) return;
    const st = res.data.stream || {};
    const now = Date.now();
    const frames = Number(st.frames) || 0;
    const bytes = Number(st.bytes) || 0;
    S.pipeline = st.pipeline || "";
    S.lastError = st.last_error || "";

    // The stat endpoint's stream.clients counts sockets; trust /devices for
    // the paired-phone count, but keep this as a fallback signal.
    if (S.prevSample) {
      const dt = (now - S.prevSample.at) / 1000;
      if (dt >= 0.4 && dt < 8) {
        const df = frames - S.prevSample.frames;
        const db = bytes - S.prevSample.bytes;
        if (S.clients > 0) {
          if (df > 0) S.lastAdvance = now;
          const fps = df / dt;
          const mbps = (db * 8) / dt / 1e6;
          // Smooth lightly so the readout doesn't flicker every second.
          S.fps = S.fps === null ? fps : S.fps * 0.45 + fps * 0.55;
          S.mbps = S.mbps === null ? mbps : S.mbps * 0.45 + mbps * 0.55;
          if (df === 0 && S.mbps < 0.01) S.mbps = 0;
          S.history.push({ f: S.fps, b: S.mbps });
          if (S.history.length > 48) S.history.shift();
        }
      }
    }
    if (S.clients > 0 && S.prevSample && frames === S.prevSample.frames && now - S.lastAdvance > 4500) {
      // Stalled (not "on change"): don't leave stale numbers on screen.
      S.fps = 0;
      S.mbps = 0;
    }
    S.prevSample = { at: now, frames, bytes };
    paintLive();
  }

  /* ───────────────────────── connectivity / polling ───────────────────────── */
  let failures = 0;
  async function pingConnectivity() {
    const res = await api("/api/remote/pairing");
    if (handleAuth(res)) return;
    if (res.ok && res.data && res.data.ok) {
      failures = 0;
      setOverlay(false, null, true);
      applyPairing(res.data, true);
    } else {
      failures++;
      if (failures >= 2 || res.status === 0) {
        if (S.clients > 0) setClients(0);
        if (S.devices.some((d) => d.streaming)) {
          S.devices = S.devices.map((d) => (d.streaming ? Object.assign({}, d, { streaming: false }) : d));
          renderDevices();
        }
        setOverlay(
          true,
          res.status === 0
            ? "Make sure photon serve is running on this PC. This window reconnects on its own as soon as it’s back."
            : "The daemon answered with an error. This window keeps retrying on its own.",
          false
        );
      }
    }
  }

  // Pairing poll: keeps code/QR/timer/serve-state fresh (and rotates expired codes).
  async function pollPairing() {
    if (document.hidden) return;
    if (S.online) {
      const ok = await refreshPairing();
      if (ok === false) { failures++; if (failures >= 2) pingConnectivity(); }
      else failures = 0;
    } else {
      pingConnectivity();
    }
  }

  function startPolling() {
    setInterval(pollPairing, 2500);
    setInterval(refreshDevices, 2000);
    setInterval(refreshStat, 1000);
    setInterval(tickTimer, 500);
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) { pollPairing(); refreshDevices(); refreshStat(); }
    });
    window.addEventListener("online", () => { pollPairing(); });
    window.addEventListener("resize", () => drawSpark());
  }

  /* ───────────────────────── events ───────────────────────── */
  function bind() {
    el.rotateBtn.addEventListener("click", rotate);
    el.rotateQuiet.addEventListener("click", rotate);
    el.copyCode.addEventListener("click", async () => {
      if (!S.code) return;
      const ok = await copyText(S.code);
      toast(ok ? "Code " + fmtCode(S.code) + " copied" : "Couldn’t copy — read it from the window", ok ? "good" : "bad");
      if (ok) pulseClass(el.codeText, "swap", 460);
    });
    el.copyLink.addEventListener("click", async () => {
      if (!S.pairUrl) return;
      const ok = await copyText(S.pairUrl);
      toast(ok ? "Pairing link copied — it pairs the phone automatically" : "Couldn’t copy the link", ok ? "good" : "bad");
    });
    if (!el.openLink.getAttribute("href") || el.openLink.getAttribute("href") === "#") {
      el.openLink.addEventListener("click", (e) => e.preventDefault());
    }
    el.httpsChip.addEventListener("click", () => { if (!S.serve) enableServe(); });
    el.serveBtn.addEventListener("click", enableServe);
    el.overlayRetry.addEventListener("click", () => { failures = 0; pingConnectivity().then(() => { refreshDevices(); refreshStat(); }); });
    // Double-click the QR card to copy the pairing link (handy in kiosks).
    el.qrCard.addEventListener("dblclick", () => { if (S.pairUrl) el.copyLink.click(); });
    window.addEventListener("keydown", (e) => { if (e.key === "Escape") clearConfirm(); });
  }

  async function start() {
    bind();
    paintLive();
    // First paint: fetch pairing + devices together, then start the loops.
    const [p, d] = await Promise.all([api("/api/remote/pairing"), api("/api/remote/devices")]);
    if (handleAuth(p) || handleAuth(d)) {
      failures = 0;
      startPolling();
      return;
    }
    if (p.ok && p.data && p.data.ok) {
      setOverlay(false, null, true);
      applyPairing(p.data, false);
    } else {
      failures = 1;
      pingConnectivity();
    }
    if (d.ok && d.data && d.data.ok) {
      S.devices = d.data.devices || [];
      renderDevices();
      setClients(Number(d.data.clients) || 0);
    }
    refreshStat();
    startPolling();
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
