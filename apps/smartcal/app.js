/* SmartCal — vanilla JS app logic.
   Storage: localStorage["smartcal.v1"] = {schema: 1, events: [...]}.
   Backend: POST /api/apps/smartcal/run (AlloyScript main.as actions
   ping / briefing_start / briefing_poll / briefing / export_ics),
   authorized with the daemon-injected app-scoped token below. */

"use strict";

const TOKEN = "__PHOTON_TOKEN__";
const STORAGE_KEY = "smartcal.v1";

const CATEGORIES = [
  { id: "anime", label: "Anime", formLabel: "Anime release" },
  { id: "email", label: "Email", formLabel: "Email deadline" },
  { id: "hackathon", label: "Hackathon", formLabel: "Hackathon deadline" },
  { id: "personal", label: "Personal", formLabel: "Personal" },
];
const CAT_LABEL = Object.fromEntries(CATEGORIES.map((c) => [c.id, c.label]));

const MONTH_NAMES = ["January", "February", "March", "April", "May", "June",
                     "July", "August", "September", "October", "November", "December"];
const MONTH_ABBR = ["Jan", "Feb", "Mar", "Apr", "May", "Jun",
                    "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAY_NAMES = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const WEEKDAY_ABBR = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/* ---------------- date helpers (all local, string-based) ---------------- */

function pad2(n) { return String(n).padStart(2, "0"); }

function toStr(y, m, d) { return y + "-" + pad2(m) + "-" + pad2(d); } // m is 1-based

function todayStr() {
  const t = new Date();
  return toStr(t.getFullYear(), t.getMonth() + 1, t.getDate());
}

function parseStr(s) {
  const p = String(s || "").split("-").map(Number);
  return { y: p[0], m: p[1], d: p[2] };
}

function utcMs(s) {
  const p = parseStr(s);
  return Date.UTC(p.y, p.m - 1, p.d);
}

function addDaysStr(s, n) {
  const dt = new Date(utcMs(s) + n * 86400000);
  return toStr(dt.getUTCFullYear(), dt.getUTCMonth() + 1, dt.getUTCDate());
}

function diffDays(fromS, toS) {
  return Math.round((utcMs(toS) - utcMs(fromS)) / 86400000);
}

function fmtShort(s) {
  const p = parseStr(s);
  const wd = WEEKDAY_ABBR[new Date(utcMs(s)).getUTCDay()];
  return wd + " " + p.d + " " + MONTH_ABBR[p.m - 1];
}

function fmtLong(s) {
  const p = parseStr(s);
  const wd = WEEKDAY_NAMES[new Date(utcMs(s)).getUTCDay()];
  return wd + " " + p.d + " " + MONTH_NAMES[p.m - 1];
}

function byDateTime(a, b) {
  const ka = (a.date || "") + " " + (a.time || "");
  const kb = (b.date || "") + " " + (b.time || "");
  return ka < kb ? -1 : ka > kb ? 1 : 0;
}

/* ---------------- state + storage ---------------- */

let events = [];
let viewY = 0, viewM = 0;              // month shown (viewM 0-based)
let selected = todayStr();
let filterCat = "all";
let editingId = null;
let pendingSource = "manual";
let deleteArmed = false;
let briefingRun = 0;
let statusTimer = null;

function loadEvents() {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const data = JSON.parse(raw);
    if (!data || data.schema !== 1 || !Array.isArray(data.events)) return [];
    return data.events.filter((e) =>
      e && typeof e.id === "string" && typeof e.title === "string" &&
      typeof e.date === "string" && /^\d{4}-\d{2}-\d{2}$/.test(e.date));
  } catch (err) {
    return [];
  }
}

function saveEvents() {
  localStorage.setItem(STORAGE_KEY, JSON.stringify({ schema: 1, events: events }));
}

function newId() {
  return "evt_" + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
}

/* ---------------- settings storage ---------------- */

const SETTINGS_KEY = "smartcal.settings.v1";
let settings = null;

function defaultSettings() {
  return {
    reminders: { enabled: true, leadMinutes: 15, reminded: {} },
    google: {
      clientId: "", accessToken: "", refreshToken: "",
      expiry: 0, calendarId: "primary", lastSyncAt: 0,
    },
    tombstones: [],
  };
}

function loadSettings() {
  const d = defaultSettings();
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (!raw) return d;
    const p = JSON.parse(raw);
    if (!p || typeof p !== "object") return d;
    return {
      reminders: Object.assign({}, d.reminders, p.reminders || {}),
      google: Object.assign({}, d.google, p.google || {}),
      tombstones: Array.isArray(p.tombstones) ? p.tombstones : [],
    };
  } catch (err) {
    return d;
  }
}

function saveSettings() {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
  } catch (err) { /* storage unavailable: settings just won't persist */ }
}

/* ---------------- DOM helpers ---------------- */

const $ = (id) => document.getElementById(id);

function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text != null) node.textContent = text;
  return node;
}

function announce(msg, isError) {
  const bar = $("status-line");
  bar.textContent = msg;
  bar.classList.toggle("is-error", !!isError);
  bar.hidden = false;
  if (statusTimer) clearTimeout(statusTimer);
  statusTimer = setTimeout(() => { bar.hidden = true; }, 4500);
}

function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }

/* ---------------- backend API ---------------- */

async function api(action, payload) {
  const res = await fetch("/api/apps/smartcal/run", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "Authorization": "Bearer " + TOKEN,
    },
    body: JSON.stringify(Object.assign({ action: action }, payload || {})),
  });
  const data = await res.json();
  if (data.error) throw new Error(data.error);
  return data.result ? JSON.parse(data.result) : data;
}

/* ---------------- rendering: month ---------------- */

function visibleEvents() {
  return filterCat === "all" ? events : events.filter((e) => e.category === filterCat);
}

function renderMonth(animate) {
  $("month-title").textContent = MONTH_NAMES[viewM] + " " + viewY;
  const grid = $("month-grid");
  grid.replaceChildren();

  const today = todayStr();
  const byDate = new Map();
  for (const e of visibleEvents()) {
    if (!byDate.has(e.date)) byDate.set(e.date, []);
    byDate.get(e.date).push(e);
  }
  for (const list of byDate.values()) list.sort(byDateTime);

  const first = Date.UTC(viewY, viewM, 1);
  const offset = (new Date(first).getUTCDay() + 6) % 7; // Monday start
  const startMs = first - offset * 86400000;

  for (let i = 0; i < 42; i++) {
    const dt = new Date(startMs + i * 86400000);
    const y = dt.getUTCFullYear(), m = dt.getUTCMonth(), d = dt.getUTCDate();
    const str = toStr(y, m + 1, d);
    const dow = dt.getUTCDay();

    const cell = el("button", "day-cell");
    cell.type = "button";
    cell.dataset.date = str;
    if (m !== viewM) cell.classList.add("is-outside");
    if (dow === 0 || dow === 6) cell.classList.add("is-weekend");
    if (str === today) cell.classList.add("is-today");
    if (str === selected) cell.classList.add("is-selected");
    cell.setAttribute("aria-label",
      fmtLong(str) + (str === today ? ", today" : "") +
      (str === selected ? ", selected" : ""));

    cell.appendChild(el("span", "day-num", String(d)));

    const dayEvents = byDate.get(str) || [];
    if (dayEvents.length > 0) {
      const ticks = el("span", "ticks");
      for (const e of dayEvents.slice(0, 3)) {
        const tick = el("span", "tick");
        tick.appendChild(el("span", "dot cat-" + e.category));
        tick.appendChild(el("span", "tick-title", e.title));
        ticks.appendChild(tick);
      }
      if (dayEvents.length > 3) {
        ticks.appendChild(el("span", "tick-more", "+" + (dayEvents.length - 3) + " more"));
      }
      cell.appendChild(ticks);
    }

    cell.addEventListener("click", () => {
      selected = str;
      renderMonth(false);
      renderAgenda();
    });
    cell.addEventListener("dblclick", () => openDialog(null, str));
    grid.appendChild(cell);
  }

  if (animate) {
    grid.classList.remove("animate");
    void grid.offsetWidth;
    grid.classList.add("animate");
  }
}

/* ---------------- rendering: filters ---------------- */

function renderFilters() {
  const wrap = $("category-filters");
  wrap.replaceChildren();
  const defs = [{ id: "all", label: "All streams" }].concat(CATEGORIES);
  for (const def of defs) {
    const count = def.id === "all"
      ? events.length
      : events.filter((e) => e.category === def.id).length;
    const chip = el("button", "chip");
    chip.type = "button";
    chip.setAttribute("aria-pressed", String(filterCat === def.id));
    if (def.id !== "all") chip.appendChild(el("span", "dot cat-" + def.id));
    chip.appendChild(el("span", null, def.label));
    chip.appendChild(el("span", "count", String(count)));
    chip.addEventListener("click", () => {
      filterCat = def.id;
      render();
    });
    wrap.appendChild(chip);
  }
}

/* ---------------- rendering: agenda ---------------- */

function relLabel(e, today) {
  const diff = diffDays(today, e.date);
  if (diff < 0) return { text: diff === -1 ? "Overdue 1d" : "Overdue " + (-diff) + "d", hot: true };
  if (diff === 0) return { text: e.time || "Today", hot: true };
  if (diff === 1) return { text: "Tomorrow", hot: false };
  if (diff <= 30) return { text: "in " + diff + "d", hot: false };
  return { text: fmtShort(e.date), hot: false };
}

function agendaRow(e, today) {
  const p = parseStr(e.date);
  const row = el("button", "agenda-row");
  row.type = "button";
  row.setAttribute("aria-label", "Edit: " + e.title + ", " + fmtLong(e.date));

  const dateBlock = el("span", "agenda-date");
  dateBlock.appendChild(el("span", "agenda-day", String(p.d)));
  dateBlock.appendChild(el("span", "agenda-mon", MONTH_ABBR[p.m - 1]));
  row.appendChild(dateBlock);

  const main = el("span", "agenda-main");
  main.appendChild(el("span", "agenda-title", e.title));
  const meta = el("span", "agenda-meta");
  meta.appendChild(el("span", "dot cat-" + e.category));
  let metaText = CAT_LABEL[e.category] || e.category;
  if (e.time) metaText += " · " + e.time;
  meta.appendChild(el("span", null, metaText));
  if (e.url) meta.appendChild(el("span", "agenda-link", "Link"));
  main.appendChild(meta);
  row.appendChild(main);

  const rel = relLabel(e, today);
  const relEl = el("span", "agenda-rel" + (rel.hot ? " is-hot" : ""), rel.text);
  row.appendChild(relEl);

  row.addEventListener("click", () => openDialog(e));
  return row;
}

function agendaEmpty(message, presetDate) {
  const box = el("div", "agenda-empty");
  box.appendChild(el("p", null, message));
  const btn = el("button", "btn btn-small", "New event");
  btn.type = "button";
  btn.addEventListener("click", () => openDialog(null, presetDate));
  box.appendChild(btn);
  return box;
}

function renderAgenda() {
  const wrap = $("agenda");
  const title = $("agenda-title");
  wrap.replaceChildren();
  const today = todayStr();
  const list = visibleEvents().slice().sort(byDateTime);

  if (selected !== today) {
    title.textContent = fmtLong(selected);
    const rows = list.filter((e) => e.date === selected);
    if (rows.length === 0) {
      wrap.appendChild(agendaEmpty("Nothing on this day — yet.", selected));
    } else {
      for (const e of rows) wrap.appendChild(agendaRow(e, today));
    }
    return;
  }

  title.textContent = "Coming up";
  const tomorrow = addDaysStr(today, 1);
  const weekEnd = addDaysStr(today, 6);
  const groups = [
    { label: "Overdue", hot: true, items: list.filter((e) => e.date < today) },
    { label: "Today", hot: false, items: list.filter((e) => e.date === today) },
    { label: "Tomorrow", hot: false, items: list.filter((e) => e.date === tomorrow) },
    { label: "This week", hot: false, items: list.filter((e) => e.date > tomorrow && e.date <= weekEnd) },
    { label: "Later", hot: false, items: list.filter((e) => e.date > weekEnd) },
  ];

  let any = false;
  for (const g of groups) {
    if (g.items.length === 0) continue;
    any = true;
    const head = el("h3", "agenda-group-title" + (g.hot ? " is-overdue" : ""), g.label);
    wrap.appendChild(head);
    for (const e of g.items) wrap.appendChild(agendaRow(e, today));
  }
  if (!any) {
    wrap.appendChild(agendaEmpty(
      filterCat === "all"
        ? "Nothing coming up. Add the first deadline — a release, a reply, a submission."
        : "Nothing coming up in this stream.",
      today));
  }
}

function render() {
  renderMonth(false);
  renderFilters();
  renderAgenda();
  renderSettings();
  scanReminders();
}

/* ---------------- dialog: create / edit / delete ---------------- */

const dialog = $("event-dialog");

function disarmDelete() {
  deleteArmed = false;
  const btn = $("delete-btn");
  btn.textContent = "Delete";
  btn.classList.remove("armed");
}

function openDialog(eventToEdit, presetDate, presetFields, presetSource) {
  editingId = eventToEdit ? eventToEdit.id : null;
  pendingSource = presetSource || "manual";
  disarmDelete();
  $("f-error").hidden = true;
  $("dialog-title").textContent = eventToEdit ? "Edit event" : "New event";
  $("save-btn").textContent = eventToEdit ? "Save changes" : "Save event";
  $("delete-btn").hidden = !eventToEdit;

  const preset = presetFields || {};
  $("f-title").value = eventToEdit ? eventToEdit.title : (preset.title || "");
  $("f-date").value = eventToEdit ? eventToEdit.date : (preset.date || presetDate || selected);
  $("f-time").value = eventToEdit ? (eventToEdit.time || "") : (preset.time || "");
  $("f-category").value = eventToEdit ? eventToEdit.category : (preset.category || "personal");
  $("f-url").value = eventToEdit ? (eventToEdit.url || "") : (preset.url || "");
  $("f-notes").value = eventToEdit ? (eventToEdit.notes || "") : (preset.notes || "");

  dialog.showModal();
  $("f-title").focus();
}

function closeDialog() {
  dialog.close();
}

function formError(message, fieldId) {
  const err = $("f-error");
  err.textContent = message;
  err.hidden = false;
  if (fieldId) $(fieldId).focus();
}

function normalizeUrl(raw) {
  const u = (raw || "").trim();
  if (!u) return "";
  if (/^[a-z][a-z0-9+.-]*:/i.test(u)) return u;
  return "https://" + u;
}

$("event-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  const title = $("f-title").value.trim();
  const date = $("f-date").value;
  if (!title) { formError("Give the event a title.", "f-title"); return; }
  if (!date || !/^\d{4}-\d{2}-\d{2}$/.test(date)) {
    formError("Pick a date for this one.", "f-date");
    return;
  }

  const now = Date.now();
  const fields = {
    title: title,
    date: date,
    time: $("f-time").value || null,
    category: $("f-category").value,
    url: normalizeUrl($("f-url").value),
    notes: $("f-notes").value.trim(),
    updatedAt: now,
  };

  if (editingId) {
    const idx = events.findIndex((e) => e.id === editingId);
    if (idx >= 0) events[idx] = Object.assign({}, events[idx], fields);
    announce("Saved “" + title + "”.");
  } else {
    events.push(Object.assign({
      id: newId(),
      source: pendingSource || "manual",
      googleId: null,
      createdAt: now,
    }, fields));
    announce("Added “" + title + "”.");
  }

  selected = date;
  saveEvents();
  closeDialog();
  render();
});

$("cancel-btn").addEventListener("click", closeDialog);

$("delete-btn").addEventListener("click", () => {
  if (!editingId) return;
  if (!deleteArmed) {
    deleteArmed = true;
    const btn = $("delete-btn");
    btn.textContent = "Confirm delete";
    btn.classList.add("armed");
    return;
  }
  const ev = events.find((e) => e.id === editingId);
  events = events.filter((e) => e.id !== editingId);
  if (ev && ev.googleId && settings) {
    settings.tombstones.push({ googleId: ev.googleId, deletedAt: Date.now() });
    saveSettings();
  }
  saveEvents();
  closeDialog();
  render();
  announce("Deleted “" + (ev ? ev.title : "event") + "”.");
});

/* ---------------- briefing ---------------- */

function setBriefingStatus(text) {
  $("briefing-status").textContent = text || "";
}

function localFallbackBriefing() {
  const today = todayStr();
  const sorted = events.slice().sort(byDateTime);
  const overdue = sorted.filter((e) => e.date < today);
  const upcoming = sorted.filter((e) => e.date >= today);
  if (overdue.length === 0 && upcoming.length === 0) {
    return "Nothing scheduled right now. A clear day — add a deadline when one lands.";
  }
  let text = "";
  const line = (e) =>
    "- " + fmtShort(e.date) + (e.time ? ", " + e.time : "") +
    " — " + e.title + " [" + e.category + "]";
  if (overdue.length > 0) {
    text += "Overdue (" + overdue.length + "):\n";
    for (const e of overdue) text += line(e) + "\n";
    text += "\n";
  }
  if (upcoming.length > 0) {
    text += "Coming up:\n";
    for (const e of upcoming.slice(0, 8)) text += line(e) + "\n";
  }
  return text.trim();
}

async function refreshBriefing() {
  const run = ++briefingRun;
  const btn = $("briefing-btn");
  const note = $("briefing-text");
  btn.disabled = true;
  note.classList.add("is-loading");
  note.textContent = "Asking the assistant…";
  setBriefingStatus("");

  const payload = { today: todayStr(), events: events };

  let start;
  try {
    start = await api("briefing_start", payload);
  } catch (err) {
    if (run !== briefingRun) return;
    note.classList.remove("is-loading");
    note.textContent = localFallbackBriefing();
    setBriefingStatus("Couldn't reach the assistant — plain summary for now.");
    btn.disabled = false;
    return;
  }
  if (run !== briefingRun) return;

  if (start.source === "fallback") {
    note.classList.remove("is-loading");
    note.textContent = start.briefing || localFallbackBriefing();
    setBriefingStatus("Plain summary — no assistant available right now.");
    btn.disabled = false;
    return;
  }

  // Pending: show the plain summary straight away, swap in the
  // assistant's text when it lands. Polls are cheap; the session
  // itself lives in the daemon, so no eval deadline applies.
  note.classList.remove("is-loading");
  note.textContent = start.fallback || localFallbackBriefing();
  setBriefingStatus("Your assistant is writing the briefing…");

  for (let i = 0; i < 48; i++) {
    if (run !== briefingRun) return;
    await sleep(2500);
    let poll;
    try {
      poll = await api("briefing_poll", Object.assign({ sessionId: start.sessionId }, payload));
    } catch (err) {
      continue;
    }
    if (run !== briefingRun) return;
    if (poll.source === "ai") {
      note.textContent = poll.briefing;
      setBriefingStatus("Written by your assistant.");
      btn.disabled = false;
      return;
    }
    if (poll.source === "fallback") {
      setBriefingStatus("The assistant didn't answer — plain summary for now.");
      btn.disabled = false;
      return;
    }
  }
  if (run !== briefingRun) return;
  setBriefingStatus("The assistant is taking a long time — plain summary for now. Brief me again to retry.");
  btn.disabled = false;
}

$("briefing-btn").addEventListener("click", () => refreshBriefing());

/* ---------------- export ---------------- */

function utcStamp(d) {
  return d.toISOString().replace(/[-:]/g, "").split(".")[0] + "Z";
}

$("export-btn").addEventListener("click", async () => {
  const btn = $("export-btn");
  btn.disabled = true;
  try {
    const res = await api("export_ics", { stamp: utcStamp(new Date()), events: events });
    const blob = new Blob([res.ics], { type: "text/calendar" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = "smartcal.ics";
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
    announce("Exported " + events.length + (events.length === 1 ? " event" : " events") + " to smartcal.ics.");
  } catch (err) {
    announce("Export failed — is the Photon daemon running?", true);
  } finally {
    btn.disabled = false;
  }
});

/* ---------------- navigation + keyboard ---------------- */

function shiftMonth(delta) {
  viewM += delta;
  if (viewM < 0) { viewM = 11; viewY -= 1; }
  if (viewM > 11) { viewM = 0; viewY += 1; }
  renderMonth(true);
}

function goToday() {
  const t = parseStr(todayStr());
  viewY = t.y; viewM = t.m - 1;
  selected = todayStr();
  renderMonth(true);
  renderAgenda();
}

$("prev-month").addEventListener("click", () => shiftMonth(-1));
$("next-month").addEventListener("click", () => shiftMonth(1));
$("today-btn").addEventListener("click", goToday);
$("new-event-btn").addEventListener("click", () => openDialog(null, selected));

document.addEventListener("keydown", (e) => {
  if (e.metaKey || e.ctrlKey || e.altKey) return;
  const t = e.target;
  const typing = t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" ||
                       t.tagName === "SELECT" || t.isContentEditable);
  if (typing || dialog.open) return;
  if (e.key === "ArrowLeft") { shiftMonth(-1); e.preventDefault(); }
  else if (e.key === "ArrowRight") { shiftMonth(1); e.preventDefault(); }
  else if (e.key === "t" || e.key === "T") { goToday(); }
  else if (e.key === "n" || e.key === "N") { openDialog(null, selected); }
});

/* ---------------- reminders ---------------- */

function scanReminders() {
  if (!settings || !settings.reminders || settings.reminders.enabled === false) return;
  const now = new Date();
  const today = todayStr();
  const tomorrow = addDaysStr(today, 1);
  const canNotify = ("Notification" in window) && Notification.permission === "granted";
  const reminded = settings.reminders.reminded || (settings.reminders.reminded = {});
  let changed = false;

  const cutoff = addDaysStr(today, -2);
  for (const k of Object.keys(reminded)) {
    const d = (k.split("@")[1] || "").split(":")[0];
    if (d && d < cutoff) { delete reminded[k]; changed = true; }
  }

  const lead = settings.reminders.leadMinutes || 0;
  const nowMins = now.getHours() * 60 + now.getMinutes();

  function fire(e, kind, title, body) {
    const key = e.id + "@" + e.date + ":" + kind;
    if (reminded[key]) return;
    reminded[key] = Date.now();
    changed = true;
    if (canNotify) {
      try { new Notification(title, { body: body || undefined, tag: "smartcal-" + key }); }
      catch (err) { /* notification failed; the agenda still shows it */ }
    }
  }

  for (const e of events) {
    if (e.date < today) {
      fire(e, "overdue", "Overdue: " + e.title,
           "Was due " + fmtShort(e.date) + (e.time ? " at " + e.time : ""));
    } else if (e.date === today) {
      if (e.time) {
        const parts = e.time.split(":");
        const evtMins = (+parts[0]) * 60 + (+parts[1]);
        if (nowMins >= evtMins - lead && nowMins < evtMins + 60) {
          fire(e, "today", (evtMins - nowMins > 1 ? "Due soon: " : "Due now: ") + e.title,
               fmtShort(e.date) + " " + e.time);
        }
      } else if (now.getHours() >= 9 && now.getHours() < 12) {
        fire(e, "today", "Due today: " + e.title, "");
      }
    } else if (e.date === tomorrow && now.getHours() >= 9 && now.getHours() < 10) {
      fire(e, "tomorrow", "Tomorrow: " + e.title, e.time ? ("at " + e.time) : "");
    }
  }

  if (changed) saveSettings();
}

/* ---------------- rail settings blocks ---------------- */

function setGoogleStatus(text, isError) {
  const s = $("google-status");
  if (!s) return;
  s.textContent = text || "";
  s.classList.toggle("is-error", !!isError);
}

function renderSettings() {
  if (!settings) return;

  const perm = ("Notification" in window) ? Notification.permission : "unsupported";
  const rStatus = $("reminders-status");
  const rBtn = $("notif-btn");
  const leadSel = $("reminder-lead");
  if (leadSel.querySelector('option[value="' + settings.reminders.leadMinutes + '"]')) {
    leadSel.value = String(settings.reminders.leadMinutes);
  }
  if (perm === "unsupported") {
    rStatus.textContent = "This browser can't send notifications — due items still show in the agenda.";
    rBtn.hidden = true;
  } else if (perm === "granted") {
    rStatus.textContent = "Notifications on. Overdue, today, and tomorrow items will ping you while this tab is open.";
    rBtn.hidden = true;
  } else if (perm === "denied") {
    rStatus.textContent = "Notifications are blocked for this site in the browser. The agenda still shows what's due.";
    rBtn.hidden = true;
  } else {
    rStatus.textContent = "Allow notifications and SmartCal will ping you about overdue and upcoming deadlines while this tab is open.";
    rBtn.hidden = false;
  }

  const g = settings.google;
  $("google-client-id").value = g.clientId || "";
  $("google-calendar-id").value = g.calendarId || "primary";
  const connected = !!(g.accessToken || g.refreshToken);
  setGoogleStatus(connected
    ? "Connected — tokens refresh automatically. Press Sync now."
    : (g.clientId
        ? "Client ID saved — press Connect Google to sign in."
        : "Not connected. Add the client ID from your Google Cloud project (exact steps in the README)."));
  $("google-connect-btn").textContent = connected ? "Reconnect Google" : "Connect Google";
  $("google-disconnect-btn").hidden = !connected;
  $("google-sync-btn").disabled = !connected;
}

$("notif-btn").addEventListener("click", async () => {
  if (!("Notification" in window)) return;
  try {
    const p = await Notification.requestPermission();
    renderSettings();
    if (p === "granted") { scanReminders(); announce("Notifications on."); }
    else { announce("Notifications not granted — the agenda still shows what's due.", true); }
  } catch (err) { /* permission UI unavailable; agenda remains the source of truth */ }
});

$("reminder-lead").addEventListener("change", (e) => {
  settings.reminders.leadMinutes = parseInt(e.target.value, 10) || 0;
  saveSettings();
  scanReminders();
});

$("google-client-id").addEventListener("change", (e) => {
  settings.google.clientId = e.target.value.trim();
  saveSettings();
  renderSettings();
});

$("google-calendar-id").addEventListener("change", (e) => {
  settings.google.calendarId = e.target.value.trim() || "primary";
  saveSettings();
  renderSettings();
});

/* ---------------- smart add (AI intake) ---------------- */

let intakeRun = 0;

function setIntakeStatus(text, isError) {
  const s = $("intake-status");
  s.textContent = text || "";
  s.classList.toggle("is-error", !!isError);
}

function parseExtraction(text) {
  if (!text) return null;
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start < 0 || end <= start) return null;
  let obj;
  try { obj = JSON.parse(text.slice(start, end + 1)); } catch (err) { return null; }
  const title = String(obj.title || "").trim();
  const date = String(obj.date || "");
  if (!title || !/^\d{4}-\d{2}-\d{2}$/.test(date)) return null;
  const category = CATEGORIES.some((c) => c.id === obj.category) ? obj.category : "personal";
  const time = (typeof obj.time === "string" && /^\d{2}:\d{2}$/.test(obj.time)) ? obj.time : null;
  return {
    title: title, date: date, time: time, category: category,
    notes: String(obj.notes || "").slice(0, 500), url: "",
  };
}

async function smartAdd() {
  const input = $("intake-input").value.trim();
  const btn = $("intake-btn");
  if (!input) { setIntakeStatus("Paste an email or a link first.", true); return; }

  const run = ++intakeRun;
  btn.disabled = true;
  setIntakeStatus("Reading it with the assistant…");

  const isUrl = /^https?:\/\/\S+$/.test(input);
  const payload = isUrl
    ? { url: input, today: todayStr() }
    : { text: input, today: todayStr() };

  let start;
  try {
    start = await api("intake_start", payload);
  } catch (err) {
    if (run !== intakeRun) return;
    setIntakeStatus("Couldn't reach the assistant — add it manually with New event.", true);
    btn.disabled = false;
    return;
  }
  if (run !== intakeRun) return;
  if (!start.ok || start.source === "error") {
    setIntakeStatus("Couldn't read that source (" + (start.error || "assistant unavailable") +
                    "). You can still add it manually.", true);
    btn.disabled = false;
    return;
  }

  for (let i = 0; i < 48; i++) {
    if (run !== intakeRun) return;
    await sleep(2500);
    let poll;
    try {
      poll = await api("ai_poll", { sessionId: start.sessionId });
    } catch (err) {
      continue;
    }
    if (run !== intakeRun) return;
    if (poll.source === "ai") {
      btn.disabled = false;
      const ex = parseExtraction(poll.text);
      if (!ex) {
        setIntakeStatus("The assistant answered, but not in a form I could read. Your text is still in the box — or add it manually.", true);
        return;
      }
      if (isUrl) ex.url = input;
      setIntakeStatus("Extracted — check it over in the dialog, then Save.");
      $("intake-input").value = "";
      openDialog(null, ex.date, ex, "ai-intake");
      return;
    }
    if (poll.source === "error" || poll.ok === false) {
      setIntakeStatus("The assistant didn't finish reading it. Add it manually with New event.", true);
      btn.disabled = false;
      return;
    }
  }
  if (run !== intakeRun) return;
  setIntakeStatus("Still reading — try again in a moment, or add it manually.", true);
  btn.disabled = false;
}

$("intake-btn").addEventListener("click", smartAdd);

/* ---------------- Google Calendar sync ---------------- */

const GOOGLE_AUTH_URL = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_SCOPE = "https://www.googleapis.com/auth/calendar";
// NOTE: the app CSP (connect-src 'self') forbids browser-direct calls
// to Google, so token exchange/refresh and Calendar API calls are
// relayed server-side by main.as actions google_token / google_api
// (curl via photon.sys.exec; the app is trusted=true for this).

function b64urlBytes(bytes) {
  let bin = "";
  bytes.forEach((b) => { bin += String.fromCharCode(b); });
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function randomB64url(n) {
  const a = new Uint8Array(n);
  crypto.getRandomValues(a);
  return b64urlBytes(a);
}

async function sha256B64url(text) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return b64urlBytes(new Uint8Array(digest));
}

function storeGoogleTokens(tk) {
  settings.google.accessToken = tk.access_token || "";
  if (tk.refresh_token) settings.google.refreshToken = tk.refresh_token;
  settings.google.expiry = tk.expires_in ? Date.now() + tk.expires_in * 1000 : 0;
  saveSettings();
}

async function startGoogleConnect() {
  const clientId = $("google-client-id").value.trim();
  settings.google.clientId = clientId;
  settings.google.calendarId = $("google-calendar-id").value.trim() || "primary";
  saveSettings();
  if (!clientId) {
    setGoogleStatus("Paste your Google client ID first — the README has the 5-minute setup.", true);
    $("google-client-id").focus();
    return;
  }
  const verifier = randomB64url(32);
  const challenge = await sha256B64url(verifier);
  const state = randomB64url(16);
  const redirectUri = window.location.origin + window.location.pathname;
  try {
    sessionStorage.setItem("smartcal.gAuth", JSON.stringify({ verifier: verifier, state: state, redirectUri: redirectUri }));
  } catch (err) { /* sessionStorage unavailable: connect will fail state check */ }
  const qs = new URLSearchParams({
    client_id: clientId,
    response_type: "code",
    redirect_uri: redirectUri,
    scope: GOOGLE_SCOPE,
    access_type: "offline",
    prompt: "consent",
    state: state,
    code_challenge: challenge,
    code_challenge_method: "S256",
  });
  window.location.href = GOOGLE_AUTH_URL + "?" + qs.toString();
}

async function handleGoogleRedirect() {
  let params;
  try { params = new URLSearchParams(window.location.search); } catch (err) { return; }
  const code = params.get("code");
  if (!code && !params.get("error")) return;

  const clean = () => {
    try { window.history.replaceState({}, "", window.location.pathname); } catch (err) {}
  };

  if (params.get("error")) {
    clean();
    setGoogleStatus("Google sign-in was cancelled or denied. Press Connect Google to try again.", true);
    return;
  }

  let saved = null;
  try { saved = JSON.parse(sessionStorage.getItem("smartcal.gAuth") || "null"); } catch (err) {}
  if (!saved || saved.state !== params.get("state")) {
    clean();
    setGoogleStatus("Couldn't verify the Google sign-in state — press Connect Google and try again.", true);
    return;
  }

  try {
    const res = await api("google_token", {
      clientId: settings.google.clientId,
      code: code,
      verifier: saved.verifier,
      redirectUri: saved.redirectUri,
    });
    if (!res.ok) throw new Error("token exchange failed");
    storeGoogleTokens(res.token);
    try { sessionStorage.removeItem("smartcal.gAuth"); } catch (err) {}
    clean();
    renderSettings();
    setGoogleStatus("Connected. Press Sync now to pull your calendar and push SmartCal events.");
    announce("Google Calendar connected.");
  } catch (err) {
    clean();
    setGoogleStatus("Token exchange failed — check the client ID and the redirect URI from the README setup.", true);
  }
}

async function validAccessToken() {
  const g = settings.google;
  if (g.accessToken && g.expiry > Date.now() + 60000) return g.accessToken;
  if (!g.refreshToken) {
    throw new Error("Connect Google first — add your client ID above, then press Connect Google.");
  }
  const res = await api("google_token", {
    clientId: g.clientId,
    refreshToken: g.refreshToken,
  });
  if (!res.ok) throw new Error("Google session expired — press Reconnect Google.");
  storeGoogleTokens(res.token);
  return settings.google.accessToken;
}

async function googleFetchJson(path, method, body) {
  const token = await validAccessToken();
  const res = await api("google_api", {
    method: method || "GET",
    path: path,
    accessToken: token,
    body: body || null,
  });
  if (!res.ok) {
    const detail = String(res.raw || res.error || "").slice(0, 160);
    throw new Error("Google API " + (res.status || "?") + (detail ? ": " + detail : ""));
  }
  return res.json || {};
}

function remoteToLocalFields(item) {
  const start = item.start || {};
  const dt = start.dateTime || "";
  const date = start.date || (dt ? dt.slice(0, 10) : "");
  const time = dt ? dt.slice(11, 16) : null;
  const priv = (item.extendedProperties && item.extendedProperties.private) || {};
  const category = CATEGORIES.some((c) => c.id === priv.smartcalCategory)
    ? priv.smartcalCategory : "personal";
  return {
    title: item.summary || "(untitled)",
    date: date, time: time, category: category,
    notes: item.description || "", url: item.htmlLink || "",
  };
}

function endDateTimeFor(e) {
  const parts = e.time.split(":").map(Number);
  const p = parseStr(e.date);
  const dt = new Date(p.y, p.m - 1, p.d, parts[0], parts[1]);
  dt.setHours(dt.getHours() + 1);
  return toStr(dt.getFullYear(), dt.getMonth() + 1, dt.getDate()) +
    "T" + pad2(dt.getHours()) + ":" + pad2(dt.getMinutes()) + ":00";
}

function localToRemote(e) {
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const body = {
    summary: e.title,
    extendedProperties: {
      private: {
        smartcalCategory: e.category || "personal",
        smartcalSource: e.source || "manual",
      },
    },
  };
  if (e.notes) body.description = e.notes;
  if (e.time) {
    body.start = { dateTime: e.date + "T" + e.time + ":00", timeZone: tz };
    body.end = { dateTime: endDateTimeFor(e), timeZone: tz };
  } else {
    body.start = { date: e.date };
    body.end = { date: addDaysStr(e.date, 1) };
  }
  return body;
}

async function syncGoogle() {
  const syncBtn = $("google-sync-btn");
  const connBtn = $("google-connect-btn");
  syncBtn.disabled = true;
  connBtn.disabled = true;
  let pushed = 0, pulled = 0, deleted = 0, skipped = 0;
  try {
    const calId = settings.google.calendarId || "primary";
    const calPath = "/calendars/" + encodeURIComponent(calId);
    const lastSync = settings.google.lastSyncAt || 0;
    setGoogleStatus("Syncing…");

    if (settings.tombstones.length > 0) {
      const remaining = [];
      for (const t of settings.tombstones) {
        try {
          const token = await validAccessToken();
          const res = await api("google_api", {
            method: "DELETE",
            path: calPath + "/events/" + encodeURIComponent(t.googleId),
            accessToken: token,
            body: null,
          });
          if (res.ok || res.status === 404 || res.status === 410) deleted++;
          else remaining.push(t);
        } catch (err) {
          remaining.push(t);
        }
      }
      settings.tombstones = remaining;
      saveSettings();
    }

    const timeMin = new Date(lastSync ? lastSync - 6 * 3600 * 1000 : Date.now() - 30 * 86400000).toISOString();
    const timeMax = new Date(Date.now() + 370 * 86400000).toISOString();
    const qs = new URLSearchParams({
      timeMin: timeMin, timeMax: timeMax,
      singleEvents: "true", maxResults: "2500",
      showDeleted: "true", orderBy: "startTime",
    });
    const data = await googleFetchJson(calPath + "/events?" + qs.toString(), "GET");

    const pulledIds = new Set();
    for (const item of (data.items || [])) {
      const gid = item.id;
      if (!gid) continue;
      const idx = events.findIndex((e) => e.googleId === gid);
      if (item.status === "cancelled") {
        if (idx >= 0 && (events[idx].updatedAt || 0) <= lastSync) {
          events.splice(idx, 1);
          deleted++;
        }
        continue;
      }
      const fields = remoteToLocalFields(item);
      if (!fields.date) { skipped++; continue; }
      const remoteUpdated = Date.parse(item.updated || "") || 0;
      if (idx >= 0) {
        pulledIds.add(gid);
        if (remoteUpdated > (events[idx].updatedAt || 0)) {
          events[idx] = Object.assign({}, events[idx], fields,
            { source: "google", updatedAt: remoteUpdated });
          pulled++;
        }
      } else {
        events.push(Object.assign({
          id: newId(), source: "google", googleId: gid,
          createdAt: remoteUpdated || Date.now(),
          updatedAt: remoteUpdated || Date.now(),
        }, fields));
        pulledIds.add(gid);
        pulled++;
      }
    }

    for (const e of events.slice()) {
      if (!e.googleId) {
        const created = await googleFetchJson(calPath + "/events", "POST", localToRemote(e));
        if (created && created.id) { e.googleId = created.id; pushed++; }
      } else if (!pulledIds.has(e.googleId) && lastSync && (e.updatedAt || 0) > lastSync) {
        await googleFetchJson(calPath + "/events/" + encodeURIComponent(e.googleId), "PATCH", localToRemote(e));
        pushed++;
      }
    }

    settings.google.lastSyncAt = Date.now();
    saveSettings();
    saveEvents();
    render();
    const msg = "Synced " + new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) +
      " — " + pushed + " pushed, " + pulled + " pulled" +
      (deleted ? ", " + deleted + " deleted" : "") +
      (skipped ? ", " + skipped + " skipped" : "") + ".";
    setGoogleStatus(msg);
    announce(msg);
  } catch (err) {
    setGoogleStatus((err && err.message ? err.message : "Sync failed.") +
      " Check the README setup, then try again.", true);
  } finally {
    connBtn.disabled = false;
    syncBtn.disabled = !(settings.google.accessToken || settings.google.refreshToken);
  }
}

$("google-connect-btn").addEventListener("click", startGoogleConnect);
$("google-sync-btn").addEventListener("click", syncGoogle);
$("google-disconnect-btn").addEventListener("click", () => {
  settings.google.accessToken = "";
  settings.google.refreshToken = "";
  settings.google.expiry = 0;
  saveSettings();
  renderSettings();
  setGoogleStatus("Disconnected — tokens cleared from this browser.");
  announce("Google Calendar disconnected.");
});

/* ---------------- init ---------------- */

events = loadEvents();
settings = loadSettings();
selected = todayStr();
const nowParts = parseStr(selected);
viewY = nowParts.y;
viewM = nowParts.m - 1;
render();
handleGoogleRedirect();
scanReminders();
setInterval(scanReminders, 30000);
refreshBriefing();
