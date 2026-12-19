/* Ichi (Photon app) — graph-memory brain UI.
   Brain shape matches the Python IchiStore exactly:
   {entries: [{id,text,kind,tags,entities,created_ms,updated_ms,source,pinned,redactions}],
    links: [{from,to,relation,weight}]}
   Persistence: daemon file apps/ichi/brain.json via main.as
   (load/save actions), with a localStorage mirror as fallback. */

"use strict";

const TOKEN = "__PHOTON_TOKEN__";
const MIRROR_KEY = "ichi.brain.v1";
const KINDS = ["fact", "preference", "outcome", "note"];
const KIND_LABEL = { fact: "Fact", preference: "Preference", outcome: "Outcome", note: "Note" };

let brain = { entries: [], links: [] };
let linkFromId = null;
let saveTimer = null;
let statusTimer = null;
let armedKey = null;

const $ = (id) => document.getElementById(id);

function uid() {
  return "e" + Date.now().toString(36) + Math.random().toString(36).slice(2, 8);
}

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

/* Secret redaction — mirrors Python IchiStore._redact. */
function redact(text) {
  let redactions = 0;
  const out = String(text || "")
    .replace(/sk-[A-Za-z0-9_-]{8,}/g, () => { redactions++; return "[REDACTED]"; })
    .replace(/Bearer\s+\S+/gi, () => { redactions++; return "Bearer [REDACTED]"; })
    .replace(/(api[_-]?key\s*[:=]\s*)\S+/gi, (_m, p1) => { redactions++; return p1 + "[REDACTED]"; })
    .replace(/(password\s*[:=]\s*)\S+/gi, (_m, p1) => { redactions++; return p1 + "[REDACTED]"; });
  return { text: out, redactions };
}

async function api(action, payload) {
  const res = await fetch("/api/apps/ichi/run", {
    method: "POST",
    headers: { "Content-Type": "application/json", "Authorization": "Bearer " + TOKEN },
    body: JSON.stringify(Object.assign({ action: action }, payload || {})),
  });
  const data = await res.json();
  if (data.error) throw new Error(data.error);
  return data.result ? JSON.parse(data.result) : data;
}

function normalizeBrain(raw) {
  const entries = Array.isArray(raw && raw.entries) ? raw.entries : [];
  const links = Array.isArray(raw && raw.links) ? raw.links : [];
  return {
    entries: entries.filter((e) => e && e.id && e.text).map((e) => ({
      id: String(e.id),
      text: String(e.text),
      kind: KINDS.includes(e.kind) ? e.kind : "note",
      tags: Array.isArray(e.tags) ? e.tags.map(String) : [],
      entities: Array.isArray(e.entities) ? e.entities.map(String) : [],
      created_ms: Number(e.created_ms) || 0,
      updated_ms: Number(e.updated_ms) || Number(e.created_ms) || 0,
      source: String(e.source || "user"),
      pinned: !!e.pinned,
      redactions: Number(e.redactions) || 0,
    })),
    links: links
      .filter((l) => l && l.from && l.to)
      .map((l) => ({
        from: String(l.from),
        to: String(l.to),
        relation: String(l.relation || ""),
        weight: Number(l.weight) || 1.0,
      })),
  };
}

function mirrorSave() {
  try {
    localStorage.setItem(MIRROR_KEY, JSON.stringify(brain));
  } catch (err) { /* mirror is best-effort */ }
}

function persist() {
  mirrorSave();
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(async () => {
    try {
      const res = await api("save", { brain: brain });
      if (res && res.ok === false) throw new Error(res.error || "save failed");
    } catch (err) {
      announce("Brain kept in this browser only — daemon save failed: " + err.message, true);
    }
  }, 400);
}

async function loadBrain() {
  try {
    const res = await api("load");
    if (res && res.exists) {
      brain = normalizeBrain(res);
      mirrorSave();
      render();
      return;
    }
  } catch (err) {
    /* fall through to the local mirror */
  }
  try {
    const raw = localStorage.getItem(MIRROR_KEY);
    if (raw) brain = normalizeBrain(JSON.parse(raw));
  } catch (err) {
    brain = { entries: [], links: [] };
  }
  render();
}

/* Recall scoring — mirrors IchiStore.recall's shape (term overlap +
   tag/entity exact + pinned bonus + recency), deterministic. */
function tokens(text) {
  return String(text || "").toLowerCase().match(/[a-z0-9][a-z0-9_-]*/g) || [];
}

function recall(query, limit) {
  const q = String(query || "").trim();
  const terms = [...new Set(tokens(q))];
  const termSet = new Set(terms);
  const newest = brain.entries.reduce((m, e) => Math.max(m, e.updated_ms || 0), 0) || 1;
  const scored = brain.entries.map((entry) => {
    const entryTokens = tokens(entry.text);
    let score = 0;
    for (const t of termSet) {
      score += entryTokens.filter((x) => x === t).length;
    }
    for (const tag of entry.tags) {
      if (termSet.has(String(tag).toLowerCase())) score += 5;
    }
    for (const ent of entry.entities || []) {
      if (q.toLowerCase().includes(String(ent).toLowerCase())) score += 10;
    }
    if (entry.pinned) score += 4;
    score += (entry.updated_ms || 0) / newest;
    return { entry, score };
  });
  const filtered = q
    ? scored.filter((s) => s.score > (s.entry.pinned ? 4 : 1))
    : scored;
  filtered.sort((a, b) =>
    b.score - a.score ||
    (b.entry.updated_ms || 0) - (a.entry.updated_ms || 0) ||
    (a.entry.id < b.entry.id ? -1 : 1));
  return filtered.slice(0, limit || 10);
}

function snippet(text, n) {
  const t = String(text || "");
  return t.length > 90 ? t.slice(0, 90) + "…" : t;
}

function fmtDate(ms) {
  if (!ms) return "";
  const d = new Date(ms);
  return d.toLocaleDateString([], { day: "numeric", month: "short" }) + " " +
    d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function armButton(btn, key, label) {
  if (armedKey === key) return true;
  armedKey = key;
  btn.textContent = "Confirm?";
  btn.classList.add("btn-armed");
  setTimeout(() => {
    if (armedKey === key) {
      armedKey = null;
      btn.textContent = label;
      btn.classList.remove("btn-armed");
    }
  }, 3000);
  return false;
}

function renderStats() {
  const redactions = brain.entries.reduce((n, e) => n + (e.redactions || 0), 0);
  $("stats-line").textContent =
    brain.entries.length + " entries · " + brain.links.length + " links" +
    (redactions ? " · " + redactions + " redactions" : "") +
    " · apps/ichi/brain.json + browser mirror";
}

function entryRow(entry, score) {
  const row = el("div", "entry");
  row.dataset.id = entry.id;
  if (linkFromId === entry.id) row.classList.add("is-link-source");
  row.appendChild(el("span", "dot kind-" + entry.kind));

  const main = el("div");
  main.appendChild(el("div", "entry-text", entry.text));
  const metaText =
    (KIND_LABEL[entry.kind] || entry.kind) + " · " + fmtDate(entry.updated_ms) +
    (entry.tags.length ? " · " + entry.tags.join(", ") : "") +
    (entry.redactions ? " · " + entry.redactions + " redacted" : "") +
    (score != null ? " · score " + score.toFixed(1) : "");
  main.appendChild(el("div", "entry-meta", metaText));
  row.appendChild(main);

  const actions = el("div", "entry-actions");
  const pinBtn = el("button", "btn btn-small", entry.pinned ? "Unpin" : "Pin");
  pinBtn.type = "button";
  pinBtn.addEventListener("click", () => {
    entry.pinned = !entry.pinned;
    entry.updated_ms = Date.now();
    persist();
    render();
  });
  const linkBtn = el("button", "btn btn-small", "Link");
  linkBtn.type = "button";
  linkBtn.addEventListener("click", () => startLink(entry));
  const forgetBtn = el("button", "btn btn-small", "Forget");
  forgetBtn.type = "button";
  forgetBtn.addEventListener("click", () => {
    if (!armButton(forgetBtn, "forget-" + entry.id, "Forget")) return;
    brain.entries = brain.entries.filter((e) => e.id !== entry.id);
    brain.links = brain.links.filter((l) => l.from !== entry.id && l.to !== entry.id);
    if (linkFromId === entry.id) cancelLink();
    persist();
    render();
    announce("Forgotten: " + snippet(entry.text, 40));
  });
  actions.appendChild(pinBtn);
  actions.appendChild(linkBtn);
  actions.appendChild(forgetBtn);
  row.appendChild(actions);
  return row;
}

function renderEntries() {
  const wrap = $("entries");
  wrap.replaceChildren();
  if (brain.entries.length === 0) {
    wrap.appendChild(el("p", "empty-note", "The brain is empty. Remember the first thing above."));
    return;
  }
  const sorted = brain.entries.slice().sort((a, b) =>
    (b.pinned - a.pinned) || ((b.updated_ms || 0) - (a.updated_ms || 0)));
  for (const entry of sorted) {
    const row = entryRow(entry, null);
    row.addEventListener("click", (ev) => {
      if (ev.target.closest("button") || ev.target.closest("input")) return;
      if (linkFromId && linkFromId !== entry.id) completeLink(entry);
    });
    wrap.appendChild(row);
  }
}

function renderRecall() {
  const wrap = $("recall-results");
  wrap.replaceChildren();
  const q = $("recall-query").value.trim();
  if (!q) return;
  const hits = recall(q, 10);
  if (hits.length === 0) {
    wrap.appendChild(el("p", "empty-note", "Nothing matches “" + q + "” yet."));
    return;
  }
  for (const hit of hits) {
    const row = entryRow(hit.entry, hit.score);
    row.classList.add("recall-hit");
    row.addEventListener("click", (ev) => {
      if (ev.target.closest("button") || ev.target.closest("input")) return;
      const target = document.querySelector('.entry[data-id="' + hit.entry.id + '"]');
      if (target) {
        target.scrollIntoView({ behavior: "smooth", block: "center" });
        target.classList.add("is-flash");
        setTimeout(() => target.classList.remove("is-flash"), 1200);
      }
    });
    wrap.appendChild(row);
  }
}

function renderLinks() {
  const wrap = $("links");
  wrap.replaceChildren();
  if (brain.links.length === 0) {
    wrap.appendChild(el("p", "empty-note", "No links yet. Use Link on an entry, then click its target."));
    return;
  }
  const byId = new Map(brain.entries.map((e) => [e.id, e]));
  brain.links.forEach((link, idx) => {
    const row = el("div", "link-row");
    row.appendChild(el("span", null, snippet((byId.get(link.from) || {}).text || link.from, 36)));
    row.appendChild(el("span", "link-rel", "— " + (link.relation || "related") + " →"));
    row.appendChild(el("span", null, snippet((byId.get(link.to) || {}).text || link.to, 36)));
    const del = el("button", "btn btn-small", "×");
    del.type = "button";
    del.setAttribute("aria-label", "Delete link");
    del.addEventListener("click", () => {
      if (!armButton(del, "link-" + idx, "×")) return;
      brain.links.splice(idx, 1);
      persist();
      render();
    });
    row.appendChild(del);
    wrap.appendChild(row);
  });
}

function render() {
  renderStats();
  renderEntries();
  renderRecall();
  renderLinks();
}

function startLink(entry) {
  linkFromId = entry.id;
  $("link-banner").hidden = false;
  $("link-banner-text").textContent = "Linking from: " + snippet(entry.text, 50) + " — now click the target entry.";
  $("link-relation").focus();
  renderEntries();
}

function cancelLink() {
  linkFromId = null;
  $("link-banner").hidden = true;
  $("link-relation").value = "";
}

function completeLink(target) {
  const from = brain.entries.find((e) => e.id === linkFromId);
  if (!from) { cancelLink(); return; }
  const relation = $("link-relation").value.trim() || "related";
  brain.links.push({ from: from.id, to: target.id, relation, weight: 1.0 });
  cancelLink();
  persist();
  render();
  announce("Linked: " + snippet(from.text, 30) + " — " + relation + " → " + snippet(target.text, 30));
}

function remember() {
  const rawText = $("remember-text").value;
  const red = redact(rawText);
  const text = red.text.trim();
  if (!text) {
    announce("Write something to remember first.", true);
    $("remember-text").focus();
    return;
  }
  let redactions = red.redactions;
  const tags = [];
  for (const rawTag of $("remember-tags").value.split(",")) {
    const r = redact(rawTag.trim());
    redactions += r.redactions;
    if (r.text && r.text !== "[REDACTED]" && !tags.includes(r.text)) tags.push(r.text);
  }
  const now = Date.now();
  brain.entries.push({
    id: uid(),
    text: text,
    kind: $("remember-kind").value,
    tags: tags,
    entities: [],
    created_ms: now,
    updated_ms: now,
    source: "photon-app",
    pinned: $("remember-pinned").checked,
    redactions: redactions,
  });
  $("remember-text").value = "";
  $("remember-tags").value = "";
  $("remember-pinned").checked = false;
  persist();
  render();
  announce("Remembered." + (redactions ? " (" + redactions + " secret-shaped redactions)" : ""));
}

$("remember-btn").addEventListener("click", remember);
$("remember-text").addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key === "Enter") remember();
});
$("recall-query").addEventListener("input", renderRecall);
$("link-cancel").addEventListener("click", () => { cancelLink(); renderEntries(); });

loadBrain();
