#!/usr/bin/env python3
"""Photon Shell — native GTK/WebKitGTK host for the OpenBot port.

The OpenBot UI runs in a WebView (served by the Photon daemon). When
the UI opens its browser panel, this shell places a REAL embedded
WebKitGTK browser view exactly over the panel surface (the same
overlay technique Electron's BrowserView uses) — fully interactive,
no screenshots, no Chromium, no Snap (system WebKitGTK library).

Geometry sync: an injected script polls the panel element's rect and
posts it to the shell via a script message handler; the shell moves
its borderless popup window to match. The popup hides when the
panel closes (rect-null / hide message), returning focus to the
main view; a size-allocate handler keeps geometry in sync during
resizes between polls. If the daemon is down at load, the shell
polls its /api/health endpoint and reloads the UI once it returns.

Run:  photon-shell [url]     (default http://127.0.0.1:7420/apps/openbot/)
Env:  PHOTON_SHELL_URL (fallback URL when no url arg is given)
"""
import gi
import json
import os
import re
import sys
import threading
import urllib.error
import urllib.request
import warnings
from urllib.parse import urlparse

# Software rendering: GPU compositing in WebKitGTK on this stack can
# blank-page real sites (Google) while headless/Xvfb renders fine.
os.environ.setdefault("WEBKIT_DISABLE_COMPOSITING_MODE", "1")
os.environ.setdefault("LIBGL_ALWAYS_SOFTWARE", "1")

# Crash observability: a silent death (segfault in WebKit/GTK C code, or
# an external signal) must leave a trace in the log instead of just
# vanishing. faulthandler prints the Python+C stack on fatal signals.
import faulthandler
import datetime
faulthandler.enable()


def _on_fatal_signal(signum, _frame):
    try:
        name = signal.Signals(signum).name
    except ValueError:
        name = str(signum)
    print(f"[photon-shell] FATAL signal {name} ({signum}) "
          f"at {datetime.datetime.now():%H:%M:%S}", flush=True)
    sys.stdout.flush()
    os._exit(128 + signum)


import signal
for _sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP,
             signal.SIGSEGV, signal.SIGABRT, signal.SIGBUS, signal.SIGILL):
    try:
        signal.signal(_sig, _on_fatal_signal)
    except (OSError, ValueError):
        pass

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, WebKit2, GLib, Gdk

# Argv wins over the documented PHOTON_SHELL_URL fallback; an empty
# env value is treated as unset (identical to pre-env behaviour).
APP_URL = (
    sys.argv[1]
    if len(sys.argv) > 1
    else os.environ.get("PHOTON_SHELL_URL")
    or "http://127.0.0.1:7420/apps/openbot/"
)
# Reverse-DNS app id for WM/dock grouping (desktop file id
# openbot-photon should carry StartupWMClass=photon.openbot to match).
APP_ID = "photon.openbot"


def _set_app_identity(window):
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", DeprecationWarning)
            window.set_wmclass(APP_ID, APP_ID)
    except Exception:
        pass
    try:
        window.set_role(APP_ID)
    except Exception:
        pass


try:
    GLib.set_prgname(APP_ID)
except Exception:
    pass

win = Gtk.Window()
win.set_title("OpenBot (Photon)")
win.set_default_size(1600, 950)
_set_app_identity(win)
main_view = WebKit2.WebView()
win.add(main_view)

# --- embedded browser popup window -------------------------------------
# Separate POPUP toplevel (not a GtkOverlay child of win): when hidden
# it is unmapped and can never intercept clicks meant for main_view.
# set_no_show_all + explicit show() below make that guarantee robust
# against any parent show_all() cascade; focus-on-map off means
# showing it never grabs keyboard focus — only a click into it does.
browser_win = Gtk.Window(type=Gtk.WindowType.POPUP)
browser_win.set_decorated(False)
browser_win.set_transient_for(win)
browser_win.set_no_show_all(True)
try:
    browser_win.set_focus_on_map(False)
except Exception:
    pass
_set_app_identity(browser_win)
browser_view = WebKit2.WebView()
browser_view.set_visible(False)
# Dark page background matching the panel (#0b0e14): an unloaded
# overlay otherwise flashes a big WHITE block over the chat.
try:
    browser_view.set_background_color(Gdk.RGBA(0.043, 0.055, 0.078, 1.0))
except Exception:
    pass
browser_win.add(browser_view)
browser_state = {"visible": False, "url": "", "rect": None, "bridge_visible": None}
# Last main_view allocation a rect was measured against (for the
# size-allocate delta sync below).
_last_alloc = {"w": None, "h": None}
browser_win.hide()


def _record_main_alloc(alloc=None):
    if alloc is None:
        alloc = main_view.get_allocation()
    _last_alloc["w"] = alloc.width
    _last_alloc["h"] = alloc.height


def ensure_browser_visible(rect):
    x, y, w, h = rect
    # main_view fills the window (no decorations offset in practice);
    # add the webview's own allocation offset for correctness.
    alloc = main_view.get_allocation()
    # Clamp to the main view: a bad rect (e.g. a zoom-scaled one) must
    # never size the native overlay larger than the window or push it
    # off-screen, where WebKit would rasterize a huge invisible page.
    x = max(0.0, min(float(x), max(0.0, alloc.width - 10)))
    y = max(0.0, min(float(y), max(0.0, alloc.height - 10)))
    w = max(0.0, min(float(w), alloc.width - x))
    h = max(0.0, min(float(h), alloc.height - y))
    if w < 10 or h < 10:
        hide_browser()
        return
    # Pixel-budget backstop, mirroring Electron BrowserHost's
    # viewFrameBox caps (2048px per side, ~2.2MP total). The window
    # clamp above already bounds the overlay on normal windows, but
    # a maximized/large window must never let WebKit rasterize an
    # unbounded surface under software rendering — that is what blew
    # up RAM and killed the WebProcess ("browser crashes the app").
    w = min(w, 2048.0)
    h = min(h, 2048.0)
    max_pixels = 2_211_840
    if w * h > max_pixels:
        scale = (max_pixels / (w * h)) ** 0.5
        w *= scale
        h *= scale
    rect = [x, y, w, h]
    win_x, win_y = win.get_position()
    abs_x, abs_y = main_view.translate_coordinates(win, 0, 0)
    left = win_x + abs_x + int(x)
    top = win_y + abs_y + int(y)
    browser_win.move(left, top)
    browser_win.resize(int(w), int(h))
    # Explicit show() (not show_all): browser_win is no_show_all, and
    # never grab_focus() here — the overlay takes focus only when the
    # user clicks into it (native widget behaviour).
    browser_view.show()
    browser_win.show()
    if not browser_state["visible"]:
        print(f"[photon-shell] browser overlay shown at {left},{top} {int(w)}x{int(h)}", flush=True)
    browser_state["visible"] = True
    browser_state["rect"] = rect


def hide_browser():
    # Edge-triggered: JS posts "hide" every poll while the panel is
    # closed, so focus must be returned only on visible->hidden.
    if browser_state["visible"]:
        browser_win.hide()
        browser_view.hide()
        browser_state["visible"] = False
        browser_state["rect"] = None
        print("[photon-shell] browser overlay hidden", flush=True)
        try:
            main_view.grab_focus()
        except Exception:
            pass


def _valid_rect(rect):
    if not isinstance(rect, (list, tuple)) or len(rect) != 4:
        return None
    try:
        return [float(v) for v in rect]
    except (TypeError, ValueError):
        return None


def on_main_size_allocate(_view, alloc):
    # Resize robustness: reposition the overlay immediately on
    # main_view allocation change instead of waiting for the next
    # JS rect poll (250ms backstop). The panel is right-anchored
    # (fixed 680px at right:0) and the surface is flex:1, so adjust
    # the stored rect by the allocation delta since it was measured:
    # x follows the right edge, width fixed, height grows with the
    # window, y (below the address row) is unchanged.
    rect = browser_state["rect"]
    if rect is None or not browser_state["visible"]:
        _record_main_alloc(alloc)
        return
    if _last_alloc["w"] is None:
        _record_main_alloc(alloc)
        return
    dx = alloc.width - _last_alloc["w"]
    dy = alloc.height - _last_alloc["h"]
    _record_main_alloc(alloc)
    if dx == 0 and dy == 0:
        return
    adjusted = [rect[0] + dx, rect[1], rect[2], rect[3] + dy]
    ensure_browser_visible(adjusted)


def on_main_configure(_window, _event):
    # Window moved (drag): allocation/CSS rect unchanged, but the
    # absolute position moved — re-apply the stored rect at once.
    # Size changes are corrected by on_main_size_allocate; the JS
    # poll remains the backstop for any layout drift.
    if browser_state["visible"] and browser_state["rect"] is not None:
        ensure_browser_visible(browser_state["rect"])
    return False


main_view.connect("size-allocate", on_main_size_allocate)
win.connect("configure-event", on_main_configure)
win.connect("unmap", lambda *_a: hide_browser())


def normalize_url(raw):
    # F6 (H-security): scheme allowlist. Only http:/https: (and
    # about:blank) may reach load_uri; every other scheme —
    # file:, javascript:, data:, vbscript:, blob:, ftp:, … —
    # is treated as a search query instead of being loaded.
    # Detection tolerates leading whitespace/control chars and
    # is case-insensitive. Order matters: host:port
    # (example.com:8080, localhost:7420, 127.0.0.1:7420) must be
    # recognized before generic scheme detection, or the colon
    # looks like a scheme separator.
    s = (raw or "").strip()
    # Browsers ignore tab/CR/LF inside URLs; drop them before
    # scheme detection so "java\tscript:" cannot slip through.
    s = s.replace("\t", "").replace("\r", "").replace("\n", "")
    s = s.lstrip("".join(chr(i) for i in range(0x21)))
    if not s:
        return ""
    from urllib.parse import quote_plus

    def search(text):
        return "https://html.duckduckgo.com/html/?q=" + quote_plus(text)

    if s.startswith("//"):
        return "https:" + s
    m = re.match(r"^([^:\s/]+):(\d+)(?:[/?#]|$)", s)
    if m and ("." in m.group(1) or m.group(1).lower() == "localhost"):
        return "https://" + s
    m = re.match(r"^([A-Za-z][A-Za-z0-9+.-]*):(.*)$", s, re.DOTALL)
    if m:
        scheme = m.group(1).lower()
        rest = m.group(2)
        if scheme in ("http", "https"):
            if rest.startswith("//"):
                return s
            if rest:
                return scheme + "://" + rest.lstrip("/")
            return search(s)
        if scheme == "about" and rest.lower() == "blank":
            return "about:blank"
        return search(s)
    if " " not in s and ("." in s or s.split("/")[0].lower() == "localhost"):
        return "https://" + s
    return search(s)


def on_script_message(_manager, message):
    try:
        data = json.loads(message.get_js_value().to_string())
    except Exception:
        return
    kind = data.get("kind")
    if kind == "debug":
        print(f"[photon-shell] page: {data.get('text')}", flush=True)
        return
    if kind == "visible":
        # Electron contract (BrowserHost.setVisible): renderer alone
        # decides visibility + bounds. Honor it authoritatively when
        # present; DOM rect polls are only a fallback before the
        # first signal arrives.
        browser_state["bridge_visible"] = bool(data.get("visible"))
        print(f"[photon-shell] bridge visible={data.get('visible')} bounds={data.get('bounds')}", flush=True)
        if browser_state["bridge_visible"]:
            b = data.get("bounds")
            rect = None
            if isinstance(b, dict):
                rect = _valid_rect([b.get("x"), b.get("y"), b.get("width"), b.get("height")])
            if rect is not None:
                # WebKitGTK's zoom level IS the scale factor (1.0 = 100%);
                # Electron bounds are in CSS pixels, so multiply by it
                # directly. (10 ** level here made the overlay 10x too
                # large at the default zoom.)
                try:
                    factor = main_view.get_zoom_level()
                    if not (0.1 <= factor <= 5.0):
                        factor = 1.0
                except Exception:
                    factor = 1.0
                ensure_browser_visible([rect[0] * factor, rect[1] * factor, rect[2] * factor, rect[3] * factor])
        else:
            hide_browser()
        return
    if kind == "rect":
        rect = _valid_rect(data.get("rect"))
        url = normalize_url(data.get("url") or "")
        if rect is not None and browser_state.get("bridge_visible") is not False and (url or browser_state["url"]):
            # Show only when a page is actually being browsed. The
            # panel rect exists (forced layout) even on the empty
            # "Open a page" state — showing the still-blank native
            # view then blocks half the screen with white.
            _record_main_alloc()
            ensure_browser_visible(rect)
        else:
            # Rect-null/malformed, or panel in its empty state with
            # no URL loaded yet: hide on the edge.
            hide_browser()
        if url and url != browser_state["url"] and not url.lower().startswith("about:"):
            browser_state["url"] = url
            browser_view.load_uri(url)
            print(f"[photon-shell] browser -> {url}", flush=True)
    elif kind == "hide":
        hide_browser()


ucm = main_view.get_user_content_manager()
registered = False
# WebKit2 4.1 (GTK3) vs 6.0 (GTK4) naming drift: try both.
for name in ("add_script_message_handler", "register_script_message_handler"):
    fn = getattr(ucm, name, None)
    if fn is not None:
        try:
            fn("photonShell")
            registered = True
            break
        except Exception:
            pass
if registered:
    try:
        ucm.connect("script-message-received::photonShell", on_script_message)
    except Exception:
        # Old-style: signal with detail passed as connect data arg.
        try:
            ucm.connect("script-message-received", on_script_message, "photonShell")
        except Exception as e:
            print(f"[photon-shell] connect failed: {e}", flush=True)

    # Console forwarding: WebKit2 4.1 has no console-message signal on
    # UserContentManager; instead route renderer console output to our
    # stdout (captured by the launcher/journal) so silent no-ops and
    # failed channels are visible. Errors surface via stderr too.
    for _v in (main_view, browser_view):
        try:
            _s = _v.get_settings()
            if _s is not None:
                _s.set_enable_write_console_messages_to_stdout(True)
        except Exception as e:
            print(f"[photon-shell] console routing unavailable: {e}", flush=True)
else:
    print("[photon-shell] script handler unavailable (no registration method)", flush=True)

INIT_SCRIPT = r"""
(() => {
  const post = (obj) => {
    try { window.webkit.messageHandlers.photonShell.postMessage(JSON.stringify(obj)); } catch (e) {}
  };
  // The surface div is collapsed (Electron sizes it natively via
  // BrowserView bounds). Give the panel a real layout box on the
  // right so the native overlay view has exact geometry to follow.
  try {
    const style = document.createElement('style');
    style.textContent = '.browser-full-view:not([hidden]){display:block !important; position:fixed !important; right:0; top:0; bottom:0; width:680px; z-index:30; background:#0b0e14} .browser-full-view:not([hidden]) .browser-full-card{height:100%; display:flex; flex-direction:column} .browser-full-view:not([hidden]) .browser-full-browser{flex:1; min-height:0; position:relative} .browser-full-view:not([hidden]) .browser-full-address-row{flex:none} body:has(.browser-full-view:not([hidden])){padding-right:680px !important}';
    document.documentElement.appendChild(style);
  } catch (e) {}
  const findPanel = () => document.querySelector('.browser-full-view .browser-full-browser') || document.querySelector('.browser-full-browser');
  let lastUrl = ''; let stable = 0;
  const panelUrl = () => {
    const input = document.querySelector('.browser-full-capsule-input, input[type="text"][aria-label="Browser address"]');
    if (!input) return '';
    // F6 scheme allowlist, mirroring normalize_url() in Python:
    // only http:/https: (and about:blank) pass through; any other
    // scheme (file:, javascript:, data:, …) becomes a search.
    // Host:port must be detected before generic schemes.
    let v = (input.value || '').replace(/[\t\r\n]/g, '').replace(/^[\u0000-\u0020]+/, '').trim();
    if (!v) return '';
    const search = 'https://html.duckduckgo.com/html/?q=' + encodeURIComponent(v);
    if (v.startsWith('//')) return 'https:' + v;
    let m = v.match(/^([^:\s/]+):(\d+)(?:[/?#]|$)/);
    if (m && (m[1].includes('.') || m[1].toLowerCase() === 'localhost')) return 'https://' + v;
    m = v.match(/^([A-Za-z][A-Za-z0-9+.-]*):([\s\S]*)$/);
    if (m) {
      const scheme = m[1].toLowerCase(), rest = m[2];
      if (scheme === 'http' || scheme === 'https') {
        if (rest.startsWith('//')) return v;
        if (rest) return scheme + '://' + rest.replace(/^\/+/, '');
      } else if (scheme === 'about' && rest.toLowerCase() === 'blank') {
        return 'about:blank';
      }
      return search;
    }
    if (!/\s/.test(v) && (v.includes('.') || v.split('/')[0].toLowerCase() === 'localhost')) return 'https://' + v;
    return search;
  };
  let lastRectKey = '';
  let lastTabUrl = '';
  let lastStateFetch = 0;
  const fetchTabUrl = () => {
    const now = Date.now();
    if (now - lastStateFetch < 2000) return;
    lastStateFetch = now;
    try {
      const p = window.openbot && window.openbot.browser && window.openbot.browser.getDisplayState ? window.openbot.browser.getDisplayState() : null;
      if (p && p.then) p.then((s) => {
        if (s && Array.isArray(s.tabs)) {
          const t = s.tabs.find((x) => x.id === s.activeTabId) || s.tabs[0];
          if (t && t.url) lastTabUrl = t.url;
        }
      }).catch(() => {});
    } catch (e) {}
  };
  const postRect = (rect, url) => {
    const key = [Math.round(rect[0]), Math.round(rect[1]), Math.round(rect[2]), Math.round(rect[3]), url || ''].join(',');
    if (key !== lastRectKey) {
      lastRectKey = key;
      post({kind: 'rect', rect: rect, url: url || ''});
    }
  };
  const tick = () => {
    const sec = document.querySelector('.browser-full-view');
    // Expanded flow: renderer removed [hidden] itself (verified live
    // in the Shell). Force layout box + track the SURFACE rect.
    if (sec && !sec.hasAttribute('hidden')) {
      const el = sec.querySelector('.browser-full-browser');
      if (!el) { post({kind: 'hide'}); return; }
      try {
        const alreadyForced = sec.dataset && sec.dataset.photonForced === '1' && Math.abs(sec.getBoundingClientRect().width - 680) <= 1;
        if (!alreadyForced) {
          if (sec.dataset) sec.dataset.photonForced = '1';
          sec.style.setProperty('display', 'block', 'important');
          sec.style.setProperty('position', 'fixed', 'important');
          sec.style.setProperty('right', '0', 'important');
          sec.style.setProperty('left', 'auto', 'important');
          sec.style.setProperty('top', '0', 'important');
          sec.style.setProperty('bottom', '0', 'important');
          sec.style.setProperty('width', '680px', 'important');
          sec.style.setProperty('z-index', '30', 'important');
          sec.style.setProperty('background', '#0b0e14', 'important');
          const card = el.closest('.browser-full-card');
          if (card) {
            card.style.setProperty('height', '100%', 'important');
            card.style.setProperty('display', 'flex', 'important');
            card.style.setProperty('flex-direction', 'column', 'important');
          }
          el.style.setProperty('flex', '1', 'important');
          el.style.setProperty('min-height', '0', 'important');
          el.style.setProperty('position', 'relative', 'important');
        }
      } catch (e) {}
      const surf = el.querySelector('.browser-full-surface') || el;
      const r = surf.getBoundingClientRect();
      if (r.width < 10 || r.height < 10) { post({kind: 'hide'}); return; }
      const u = panelUrl();
      if (u === lastUrl) { stable++ } else { lastUrl = u; stable = 0; }
      fetchTabUrl();
      postRect([r.x, r.y, r.width, r.height], stable >= 3 ? u : lastTabUrl);
      return;
    }
    // Compact flow: full view hidden/absent, browser lives in the
    // side-panel preview card. Overlay tracks the CARD rect so the
    // real browser renders inside the agent's browser UI (~360px),
    // never as a floating half-screen takeover.
    const card = document.querySelector('.browser-preview-card');
    if (card) {
      const r = card.getBoundingClientRect();
      if (r.width >= 10 && r.height >= 10) {
        fetchTabUrl();
        postRect([r.x, r.y, r.width, r.height], lastTabUrl);
        return;
      }
    }
    if (lastRectKey !== 'hidden') { lastRectKey = 'hidden'; post({kind: 'hide'}); }
  };
  // Event-driven sync (mirrors Electron's ResizeObserver + rAF pattern
  // in conversation-scope.ts): the 400ms interval stays as a backstop,
  // but layout changes now repaint the overlay within one frame.
  let observed = null;
  let observer = null;
  let framePending = false;
  const scheduleTick = () => {
    if (framePending) return;
    framePending = true;
    requestAnimationFrame(() => { framePending = false; tick(); });
  };
  const ensureObserver = () => {
    const sec = document.querySelector('.browser-full-view');
    const el = sec && !sec.hasAttribute('hidden')
      ? (sec.querySelector('.browser-full-browser') || sec)
      : document.querySelector('.browser-preview-card');
    if (el === observed) return;
    observed = el;
    try { if (observer) observer.disconnect(); } catch (e) {}
    if (!el || typeof ResizeObserver === 'undefined') return;
    try {
      observer = new ResizeObserver(scheduleTick);
      observer.observe(el);
    } catch (e) { observer = null; }
  };
  const bootObserver = () => { ensureObserver(); setInterval(ensureObserver, 1000); };
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', bootObserver);
  } else {
    bootObserver();
  }
  setInterval(tick, 400);
})();
"""
try:
    script = WebKit2.UserScript.new(
        INIT_SCRIPT,
        WebKit2.UserContentInjectedFrames.TOP_FRAME,
        WebKit2.UserScriptInjectionTime.START,
        None,
        None,
    )
    ucm.add_script(script)
except Exception as e:
    print(f"[photon-shell] init script failed: {e}", flush=True)

# --- daemon-down resilience --------------------------------------------
# If the daemon is unreachable at load the main view shows a blank
# error page. Poll <scheme>://<host:port>/api/health (derived from
# APP_URL, so a custom port in the URL arg is honoured) via a GLib
# timeout ticking every 2s; the actual urllib probe (2s timeout)
# runs in a worker thread so the UI thread never blocks. When the
# daemon comes up, reload the UI view exactly once — but only if
# the initial load actually failed. Stops after 30 tries (~60s).


def _health_url(app_url):
    try:
        parsed = urlparse(app_url)
    except Exception:
        parsed = None
    if parsed and parsed.scheme in ("http", "https") and parsed.netloc:
        return f"{parsed.scheme}://{parsed.netloc}/api/health"
    return "http://127.0.0.1:7420/api/health"


HEALTH_URL = _health_url(APP_URL)
_daemon = {"tries": 0, "inflight": False, "done": False,
           "load_failed": False, "reloaded": False}


def _probe_daemon_health():
    try:
        with urllib.request.urlopen(HEALTH_URL, timeout=2) as resp:
            status = getattr(resp, "status", 200) or 200
            return 200 <= status < 300
    except Exception:
        return False


def _daemon_probe_done(ok):
    _daemon["inflight"] = False
    if _daemon["done"]:
        return False
    if ok:
        _daemon["done"] = True
        if _daemon["load_failed"] and not _daemon["reloaded"]:
            _daemon["reloaded"] = True
            print(f"[photon-shell] daemon reachable again at {HEALTH_URL}; reloading UI view", flush=True)
            try:
                main_view.load_uri(APP_URL)
            except Exception as e:
                print(f"[photon-shell] daemon reload failed: {e}", flush=True)
        else:
            print(f"[photon-shell] daemon healthy at {HEALTH_URL}", flush=True)
        return False
    if _daemon["tries"] >= 30:
        _daemon["done"] = True
        print(f"[photon-shell] daemon still unreachable ({HEALTH_URL}) after {_daemon['tries']} tries; stopping health poll", flush=True)
    else:
        print(f"[photon-shell] daemon unreachable (try {_daemon['tries']}/30) at {HEALTH_URL}; retrying", flush=True)
    return False


def _daemon_poll_tick():
    if _daemon["done"] or _daemon["reloaded"]:
        return False
    if _daemon["inflight"]:
        return True
    _daemon["tries"] += 1
    _daemon["inflight"] = True

    def _worker():
        GLib.idle_add(_daemon_probe_done, _probe_daemon_health())

    threading.Thread(target=_worker, daemon=True).start()
    return True


def _on_main_load_failed(_view, _event, uri, error):
    _daemon["load_failed"] = True
    print(f"[photon-shell] main view load failed ({uri}): {error}; polling {HEALTH_URL}", flush=True)
    return False


main_view.connect("load-failed", _on_main_load_failed)


# --- WebProcess crash resilience ---------------------------------------
# A crashed/killed WebProcess must never take the app down or leave a
# dead white panel. WebKit kills the web process on OOM/crash; we log,
# then reload the affected view once after a short delay. Only one
# reload per crash generation to avoid reload loops on poison pages.
_crash_gen = {"main": 0, "browser": 0}


def _on_web_process_crash(which):
    _crash_gen[which] += 1
    gen = _crash_gen[which]
    print(f"[photon-shell] {which} web process crashed; scheduling reload (gen {gen})", flush=True)

    def _reload():
        if _crash_gen[which] != gen:
            return False  # a newer crash superseded this reload
        try:
            if which == "browser":
                url = browser_state.get("url") or "about:blank"
                browser_view.load_uri(url)
            else:
                main_view.load_uri(APP_URL)
        except Exception as e:
            print(f"[photon-shell] {which} crash reload failed: {e}", flush=True)
        return False

    GLib.timeout_add(750, _reload)
    return False


for _view, _which in ((main_view, "main"), (browser_view, "browser")):
    try:
        # WebKit2 4.1 exposes web-process-crashed / web-process-terminated
        # on the WebView itself (not on WebContext, and not as
        # "web-process-crash").
        _view.connect("web-process-crashed", lambda _v, w=_which: _on_web_process_crash(w))
    except Exception as e:
        print(f"[photon-shell] {_which} crash hook unavailable: {e}", flush=True)

GLib.timeout_add(2000, _daemon_poll_tick)

win.show_all()
main_view.load_uri(APP_URL)
print(f"[photon-shell] app -> {APP_URL}", flush=True)

# Test hook (automation only): PHOTON_SHELL_EVAL=/path/to/script.js
# evaluates the file in the app webview after a delay, then quits.
import os

_eval_path = os.environ.get("PHOTON_SHELL_EVAL")
if _eval_path:
    def _run_eval():
        try:
            with open(_eval_path) as fh:
                js = fh.read()
            main_view.evaluate_javascript(js, -1, None, None, None, None, None)
            print("[photon-shell] eval injected", flush=True)
        except Exception as e:
            print(f"[photon-shell] eval failed: {e}", flush=True)
        return False

    def _quit():
        print("[photon-shell] test quit", flush=True)
        Gtk.main_quit()
        return False

    GLib.timeout_add(18000, _run_eval)
    GLib.timeout_add(55000, _quit)

Gtk.main()
