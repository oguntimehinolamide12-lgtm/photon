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
}

/* ---------------- dialog: create / edit / delete ---------------- */

const dialog = $("event-dialog");

function disarmDelete() {
  deleteArmed = false;
  const btn = $("delete-btn");
  btn.textContent = "Delete";
  btn.classList.remove("armed");
}

function openDialog(eventToEdit, presetDate) {
  editingId = eventToEdit ? eventToEdit.id : null;
  disarmDelete();
  $("f-error").hidden = true;
  $("dialog-title").textContent = eventToEdit ? "Edit event" : "New event";
  $("save-btn").textContent = eventToEdit ? "Save changes" : "Save event";
  $("delete-btn").hidden = !eventToEdit;

  $("f-title").value = eventToEdit ? eventToEdit.title : "";
  $("f-date").value = eventToEdit ? eventToEdit.date : (presetDate || selected);
  $("f-time").value = eventToEdit ? (eventToEdit.time || "") : "";
  $("f-category").value = eventToEdit ? eventToEdit.category : "personal";
  $("f-url").value = eventToEdit ? (eventToEdit.url || "") : "";
  $("f-notes").value = eventToEdit ? (eventToEdit.notes || "") : "";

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
      source: "manual",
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

/* ---------------- init ---------------- */

events = loadEvents();
selected = todayStr();
const nowParts = parseStr(selected);
viewY = nowParts.y;
viewM = nowParts.m - 1;
render();
refreshBriefing();
