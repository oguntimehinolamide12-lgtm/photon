/* Kyoudai Browser (Photon app) — tabbed, text-first browsing over
   the daemon's photon.browser.* host API (see main.as actions:
   search / open / render / shot). Tabs, history and bookmarks
   persist in localStorage; screenshots are never persisted. */

"use strict";

const TOKEN = "__PHOTON_TOKEN__";
const SESSION_KEY = "kybrowser.session.v1";

let tabs = [];
let activeTabId = null;
let bookmarks = [];
let saveTimer = null;
let statusTimer = null;

const $ = (id) => document.getElementById(id);
const pane = $("pane");
const omniboxInput = $("omnibox-input");

function uid() {
  return "t" + Date.now().toString(36) + Math.random().toString(36).slice(2, 7);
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
  statusTimer = setTimeout(() => { bar.hidden = true; }, 6000);
}

async function api(action, payload) {
  const res = await fetch("/api/apps/kybrowser/run", {
    method: "POST",
    headers: { "Content-Type": "application/json", "Authorization": "Bearer " + TOKEN },
    body: JSON.stringify(Object.assign({ action: action }, payload || {})),
  });
  const data = await res.json();
  if (data.error) throw new Error(data.error);
  return data.result ? JSON.parse(data.result) : data;
}

/* ---------------- URL helpers ---------------- */

function normalizeUrl(value) {
  const text = String(value || "").trim();
  if (/^https?:\/\//i.test(text)) return text;
  if (text.indexOf("//") === 0) return "https:" + text;
  return "https://" + text;
}

function isUrlLike(text) {
  const t = String(text || "").trim();
  if (!t || /\s/.test(t)) return false;
  if (/^https?:\/\//i.test(t)) return true;
  if (/^localhost(:\d+)?(\/\S*)?$/i.test(t)) return true;
  return /^[^\s]+\.[^\s]+$/.test(t) && !/^\d+\.\d+$/.test(t);
}

function hostnameLabel(url) {
  try {
    return new URL(url).hostname;
  } catch (err) {
    return String(url || "");
  }
}

/* ---------------- tabs + history state ---------------- */

function makeEntry(fields) {
  return Object.assign({
    view: "home",
    url: "",
    title: "New Tab",
    query: "",
    text: "",
    links: [],
    results: [],
    mode: "reader",
    png: null,
    error: null,
    loading: false,
  }, fields || {});
}

function createTab(entry) {
  const tab = {
    id: uid(),
    history: [entry || makeEntry({})],
    historyIndex: 0,
  };
  tabs.push(tab);
  return tab;
}

function getTab(id) {
  return tabs.find((t) => t.id === id) || null;
}

function activeTab() {
  return getTab(activeTabId) || tabs[0] || null;
}

function currentEntry(tab) {
  const t = tab || activeTab();
  return t ? t.history[t.historyIndex] || null : null;
}

function pushEntry(tab, entry) {
  if (tab.historyIndex < tab.history.length - 1) {
    tab.history = tab.history.slice(0, tab.historyIndex + 1);
  }
  tab.history.push(entry);
  tab.historyIndex = tab.history.length - 1;
  saveSessionSoon();
  return entry;
}

function saveSessionSoon() {
  if (saveTimer) clearTimeout(saveTimer);
  saveTimer = setTimeout(saveSession, 150);
}

function saveSession() {
  try {
    const snapshot = {
      tabs: tabs.map((t) => ({
        id: t.id,
        historyIndex: t.historyIndex,
        history: t.history.map((e) => {
          const copy = Object.assign({}, e);
          delete copy.png;
          delete copy.loading;
          return copy;
        }),
      })),
      activeTabId: activeTabId,
      bookmarks: bookmarks,
    };
    localStorage.setItem(SESSION_KEY, JSON.stringify(snapshot));
  } catch (err) { /* storage unavailable: session just won't persist */ }
}

function restoreSession() {
  try {
    const raw = localStorage.getItem(SESSION_KEY);
    if (!raw) return false;
    const data = JSON.parse(raw);
    if (!data || !Array.isArray(data.tabs) || data.tabs.length === 0) return false;
    tabs = data.tabs
      .filter((t) => t && Array.isArray(t.history) && t.history.length > 0)
      .map((t) => ({
        id: String(t.id || uid()),
        history: t.history.map((e) => makeEntry(e)),
        historyIndex:
          typeof t.historyIndex === "number" && t.historyIndex >= 0 && t.historyIndex < t.history.length
            ? t.historyIndex
            : t.history.length - 1,
      }));
    if (tabs.length === 0) return false;
    bookmarks = Array.isArray(data.bookmarks) ? data.bookmarks : [];
    activeTabId = getTab(data.activeTabId) ? data.activeTabId : tabs[0].id;
    return true;
  } catch (err) {
    return false;
  }
}

function collectRecent(limit) {
  const seen = new Set();
  const out = [];
  for (let ti = tabs.length - 1; ti >= 0 && out.length < limit; ti--) {
    const hist = tabs[ti].history;
    for (let i = hist.length - 1; i >= 0 && out.length < limit; i--) {
      const e = hist[i];
      if (e.view === "page" && e.url && !seen.has(e.url)) {
        seen.add(e.url);
        out.push({ url: e.url, title: e.title || hostnameLabel(e.url) });
      }
    }
  }
  return out;
}

/* ---------------- fetching ---------------- */

async function fetchEntry(entry) {
  entry.loading = true;
  entry.error = null;
  renderPane();
  syncChrome();
  try {
    if (entry.view === "search") {
      const res = await api("search", { query: entry.query });
      entry.results = res.results || [];
    } else if (entry.view === "page") {
      if (entry.mode === "shot") {
        const res = await api("shot", { url: entry.url });
        entry.png = "data:image/png;base64," + (res.png || "");
      } else if (entry.mode === "render") {
        const res = await api("render", { url: entry.url });
        const page = res.page || {};
        if (page.title) entry.title = page.title;
        entry.text = page.text || "";
        entry.links = page.links || [];
      } else {
        const res = await api("open", { url: entry.url });
        entry.text = res.text || "";
        entry.links = res.links || [];
      }
    }
  } catch (err) {
    entry.error = err.message;
  }
  entry.loading = false;
  saveSessionSoon();
  syncChrome();
  renderPane();
}

function navigateToInput(value) {
  const text = String(value || "").trim();
  if (!text) { navigateHome(); return; }
  if (isUrlLike(text)) openUrl(normalizeUrl(text));
  else search(text);
}

function openUrl(url) {
  const tab = activeTab();
  if (!tab) return;
  const entry = pushEntry(tab, makeEntry({
    view: "page",
    url: url,
    title: hostnameLabel(url) || url,
    mode: "reader",
  }));
  activeTabId = tab.id;
  renderTabs();
  syncChrome();
  fetchEntry(entry);
}

function search(query) {
  const tab = activeTab();
  if (!tab) return;
  const entry = pushEntry(tab, makeEntry({
    view: "search",
    query: query,
    title: query,
  }));
  activeTabId = tab.id;
  renderTabs();
  syncChrome();
  fetchEntry(entry);
}

function navigateHome() {
  const tab = activeTab();
  if (!tab) return;
  const entry = makeEntry({});
  pushEntry(tab, entry);
  syncChrome();
  renderPane();
}

function historyBack() {
  const tab = activeTab();
  if (!tab || tab.historyIndex <= 0) return;
  tab.historyIndex -= 1;
  saveSessionSoon();
  syncChrome();
  renderPane();
}

function historyForward() {
  const tab = activeTab();
  if (!tab || tab.historyIndex >= tab.history.length - 1) return;
  tab.historyIndex += 1;
  saveSessionSoon();
  syncChrome();
  renderPane();
}

function reloadCurrent() {
  const entry = currentEntry();
  if (entry && entry.view !== "home") fetchEntry(entry);
}

function switchMode(entry, mode) {
  if (entry.mode === mode && (mode === "reader" ? entry.text : entry.png)) {
    renderPane();
    return;
  }
  entry.mode = mode;
  if (mode === "reader" && entry.text) {
    renderPane();
    syncChrome();
    return;
  }
  fetchEntry(entry);
}

/* ---------------- rendering ---------------- */

function renderTabs() {
  const wrap = $("tabs");
  wrap.replaceChildren();
  for (const tab of tabs) {
    const entry = tab.history[tab.historyIndex] || {};
    const item = el("div", "tab-item" + (tab.id === activeTabId ? " is-active" : ""));
    item.setAttribute("role", "tab");
    item.setAttribute("aria-selected", String(tab.id === activeTabId));
    item.tabIndex = 0;
    item.appendChild(el("span", "tab-title", entry.title || "New Tab"));
    const close = el("button", "tab-close", "×");
    close.type = "button";
    close.setAttribute("aria-label", "Close tab");
    close.addEventListener("click", (ev) => {
      ev.stopPropagation();
      closeTab(tab.id);
    });
    item.appendChild(close);
    item.addEventListener("click", () => activateTab(tab.id));
    item.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        activateTab(tab.id);
      }
    });
    wrap.appendChild(item);
  }
}

function isBookmarked(url) {
  return bookmarks.some((b) => b.url === url);
}

function syncChrome() {
  const tab = activeTab();
  const entry = currentEntry(tab);
  omniboxInput.value = entry
    ? entry.view === "search"
      ? entry.query || ""
      : entry.url || ""
    : "";
  $("back-btn").disabled = !tab || tab.historyIndex <= 0;
  $("forward-btn").disabled = !tab || tab.historyIndex >= tab.history.length - 1;
  const starred = entry && entry.view === "page" && isBookmarked(entry.url);
  $("bookmark-btn").classList.toggle("is-starred", !!starred);
}

function renderHome() {
  const wrap = el("div");
  const hero = el("div", "home-hero");
  hero.appendChild(el("h1", null, "Kyoudai Browser"));
  hero.appendChild(el("p", "sub", "Text-first browsing — search, read, or open a URL."));
  const form = el("form", "home-search");
  const input = el("input");
  input.type = "text";
  input.placeholder = "Search or type a URL";
  input.setAttribute("aria-label", "Search or type a URL");
  const btn = el("button", "btn btn-primary", "Search");
  btn.type = "submit";
  form.appendChild(input);
  form.appendChild(btn);
  form.addEventListener("submit", (ev) => {
    ev.preventDefault();
    navigateToInput(input.value);
  });
  hero.appendChild(form);
  wrap.appendChild(hero);

  const grid = el("div", "home-grid");
  const recentCol = el("div", "home-col");
  recentCol.appendChild(el("h2", null, "RECENT"));
  const recent = collectRecent(8);
  if (recent.length === 0) {
    recentCol.appendChild(el("p", "empty-note", "Nothing here yet"));
  } else {
    for (const item of recent) {
      const b = el("button", "home-item");
      b.type = "button";
      b.appendChild(el("span", null, item.title));
      b.appendChild(el("span", "url", item.url));
      b.addEventListener("click", () => openUrl(item.url));
      recentCol.appendChild(b);
    }
  }
  grid.appendChild(recentCol);

  const bmCol = el("div", "home-col");
  bmCol.appendChild(el("h2", null, "BOOKMARKS"));
  if (bookmarks.length === 0) {
    bmCol.appendChild(el("p", "empty-note", "Nothing here yet"));
  } else {
    for (const bm of bookmarks) {
      const b = el("button", "home-item");
      b.type = "button";
      b.appendChild(el("span", null, bm.title || bm.url));
      b.appendChild(el("span", "url", bm.url));
      b.addEventListener("click", () => openUrl(bm.url));
      bmCol.appendChild(b);
    }
  }
  grid.appendChild(bmCol);
  wrap.appendChild(grid);
  return wrap;
}

function renderSearch(entry) {
  const wrap = el("div");
  wrap.appendChild(el("h1", null, entry.query));
  if (entry.loading) {
    wrap.appendChild(el("p", "empty-note", "Searching…"));
    return wrap;
  }
  if (entry.error) {
    wrap.appendChild(el("p", "empty-note", "Search failed: " + entry.error));
    return wrap;
  }
  if (!entry.results || entry.results.length === 0) {
    wrap.appendChild(el("p", "empty-note", "No results."));
    return wrap;
  }
  for (const r of entry.results) {
    const row = el("button", "result-row");
    row.type = "button";
    row.appendChild(el("span", "result-title", r.title || r.url));
    row.appendChild(el("span", "result-url", r.url));
    if (r.snippet) row.appendChild(el("span", "result-snippet", r.snippet));
    row.addEventListener("click", () => openUrl(r.url));
    wrap.appendChild(row);
  }
  return wrap;
}

function renderPage(entry) {
  const wrap = el("div");
  const head = el("div", "page-head");
  head.appendChild(el("h1", null, entry.title || entry.url));
  head.appendChild(el("div", "page-url", entry.url));
  wrap.appendChild(head);

  const modes = el("div", "mode-row");
  for (const mode of ["reader", "render", "shot"]) {
    const label = mode === "reader" ? "Reader" : mode === "render" ? "Rendered" : "Screenshot";
    const b = el("button", "btn btn-small mode-btn", label);
    b.type = "button";
    b.setAttribute("aria-pressed", String(entry.mode === mode));
    b.addEventListener("click", () => switchMode(entry, mode));
    modes.appendChild(b);
  }
  wrap.appendChild(modes);

  if (entry.loading) {
    wrap.appendChild(el("p", "empty-note", "Loading…"));
  } else if (entry.error) {
    wrap.appendChild(el("p", "empty-note", "Couldn't load this page: " + entry.error));
  } else if (entry.mode === "shot") {
    if (entry.png) {
      const img = el("img", "page-shot");
      img.src = entry.png;
      img.alt = "Screenshot of " + entry.url;
      wrap.appendChild(img);
    } else {
      wrap.appendChild(el("p", "empty-note", "No screenshot yet."));
    }
  } else {
    wrap.appendChild(el("div", "reader-text", entry.text || "No readable text on this page."));
  }

  if (entry.links && entry.links.length > 0 && entry.mode !== "shot") {
    const linksBox = el("div", "page-links");
    linksBox.appendChild(el("h2", null, "LINKS"));
    for (const link of entry.links) {
      const chip = el("button", "link-chip", link.title || link.url);
      chip.type = "button";
      chip.title = link.url;
      chip.addEventListener("click", () => openUrl(link.url));
      linksBox.appendChild(chip);
    }
    wrap.appendChild(linksBox);
  }
  return wrap;
}

function renderPane() {
  pane.replaceChildren();
  const entry = currentEntry();
  if (!entry) return;
  if (entry.view === "search") pane.appendChild(renderSearch(entry));
  else if (entry.view === "page") pane.appendChild(renderPage(entry));
  else pane.appendChild(renderHome());
}

/* ---------------- tab operations ---------------- */

function newTab() {
  const tab = createTab(makeEntry({}));
  activeTabId = tab.id;
  saveSessionSoon();
  renderTabs();
  syncChrome();
  renderPane();
  omniboxInput.focus();
}

function closeTab(id) {
  const idx = tabs.findIndex((t) => t.id === id);
  if (idx < 0) return;
  const wasActive = tabs[idx].id === activeTabId;
  tabs.splice(idx, 1);
  if (tabs.length === 0) {
    const tab = createTab(makeEntry({}));
    activeTabId = tab.id;
  } else if (wasActive) {
    activeTabId = tabs[Math.min(idx, tabs.length - 1)].id;
  }
  saveSessionSoon();
  renderTabs();
  syncChrome();
  renderPane();
}

function activateTab(id) {
  if (!getTab(id)) return;
  activeTabId = id;
  saveSessionSoon();
  renderTabs();
  syncChrome();
  renderPane();
}

function toggleBookmark() {
  const entry = currentEntry();
  if (!entry || entry.view !== "page" || !entry.url) {
    announce("Open a page first, then bookmark it.", true);
    return;
  }
  const idx = bookmarks.findIndex((b) => b.url === entry.url);
  if (idx >= 0) {
    bookmarks.splice(idx, 1);
    announce("Removed bookmark.");
  } else {
    bookmarks.push({ url: entry.url, title: entry.title || entry.url });
    announce("Bookmarked.");
  }
  saveSessionSoon();
  syncChrome();
}

/* ---------------- events ---------------- */

$("new-tab-btn").addEventListener("click", newTab);
$("back-btn").addEventListener("click", historyBack);
$("forward-btn").addEventListener("click", historyForward);
$("reload-btn").addEventListener("click", reloadCurrent);
$("home-btn").addEventListener("click", navigateHome);
$("bookmark-btn").addEventListener("click", toggleBookmark);
$("omnibox-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  navigateToInput(omniboxInput.value);
});

/* Keyboard shortcuts (daily-driver). Ctrl/Cmd+T/W are reserved by
   some browsers at chrome level; Alt twins always reach the page. */
document.addEventListener("keydown", function (event) {
  var mod = event.ctrlKey || event.metaKey;
  var key = event.key || "";
  var lower = key.toLowerCase();
  if ((mod && lower === "t") || (event.altKey && lower === "t")) {
    event.preventDefault();
    newTab();
  } else if ((mod && lower === "w") || (event.altKey && lower === "w")) {
    event.preventDefault();
    var current = activeTab();
    if (current) { closeTab(current.id); }
  } else if (mod && lower === "l") {
    event.preventDefault();
    omniboxInput.focus();
    omniboxInput.select();
  } else if (mod && lower === "r") {
    event.preventDefault();
    reloadCurrent();
  } else if (event.altKey && key === "ArrowLeft") {
    event.preventDefault();
    historyBack();
  } else if (event.altKey && key === "ArrowRight") {
    event.preventDefault();
    historyForward();
  } else if (event.altKey && /^[1-9]$/.test(key)) {
    var idx = parseInt(key, 10) - 1;
    if (tabs[idx]) {
      event.preventDefault();
      activateTab(tabs[idx].id);
    }
  } else if (mod && key === "Tab") {
    event.preventDefault();
    if (tabs.length > 1) {
      var activeIndex = tabs.findIndex(function (t) { return t.id === activeTabId; });
      var next = tabs[(activeIndex + (event.shiftKey ? -1 : 1) + tabs.length) % tabs.length];
      if (next) { activateTab(next.id); }
    }
  }
});

/* ---------------- boot ---------------- */

function boot() {
  if (!restoreSession() || tabs.length === 0) {
    tabs = [createTab(makeEntry({}))];
    activeTabId = tabs[0].id;
  }
  renderTabs();
  syncChrome();
  renderPane();
}

boot();
