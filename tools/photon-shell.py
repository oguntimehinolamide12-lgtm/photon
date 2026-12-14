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
panel closes.

Run:  photon-shell [url]     (default http://127.0.0.1:7420/apps/openbot/)
Env:  PHOTON_SHELL_URL, PHOTON_BROWSER_HOME_URL
"""
import gi
import json
import os
import re
import sys

# Software rendering: GPU compositing in WebKitGTK on this stack can
# blank-page real sites (Google) while headless/Xvfb renders fine.
os.environ.setdefault("WEBKIT_DISABLE_COMPOSITING_MODE", "1")
os.environ.setdefault("LIBGL_ALWAYS_SOFTWARE", "1")

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, WebKit2, GLib, Gdk

APP_URL = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:7420/apps/openbot/"

win = Gtk.Window()
win.set_title("OpenBot (Photon)")
win.set_default_size(1600, 950)
main_view = WebKit2.WebView()
win.add(main_view)

# --- embedded browser popup window -------------------------------------
browser_win = Gtk.Window(type=Gtk.WindowType.POPUP)
browser_win.set_decorated(False)
browser_view = WebKit2.WebView()
browser_win.add(browser_view)
browser_state = {"visible": False, "url": "", "rect": None}


def ensure_browser_visible(rect):
    x, y, w, h = rect
    if w < 10 or h < 10:
        hide_browser()
        return
    win_x, win_y = win.get_position()
    # main_view fills the window (no decorations offset in practice);
    # add the webview's own allocation offset for correctness.
    alloc = main_view.get_allocation()
    abs_x, abs_y = main_view.translate_coordinates(win, 0, 0)
    left = win_x + abs_x + int(x)
    top = win_y + abs_y + int(y)
    browser_win.move(left, top)
    browser_win.resize(int(w), int(h))
    browser_win.show_all()
    if not browser_state["visible"]:
        print(f"[photon-shell] browser overlay shown at {left},{top} {int(w)}x{int(h)}", flush=True)
    browser_state["visible"] = True
    browser_state["rect"] = rect


def hide_browser():
    if browser_state["visible"]:
        browser_win.hide()
        browser_state["visible"] = False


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
    if kind == "rect":
        rect = data.get("rect")
        url = data.get("url") or ""
        if rect:
            ensure_browser_visible(rect)
        url = normalize_url(url)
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
    style.textContent = '.browser-full-view{display:block !important; position:fixed !important; right:0; top:0; bottom:0; width:680px; z-index:30; background:#0b0e14} .browser-full-card{height:100%; display:flex; flex-direction:column} .browser-full-browser{flex:1; min-height:0; position:relative} .browser-full-address-row{flex:none}';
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
  setInterval(() => {
    const el = findPanel();
    if (!el) { post({kind: 'hide'}); return; }
    // Force a real layout box (renderer inline display:none wins
    // over stylesheets; inline !important wins over both).
    try {
      const sec = el.closest('.browser-full-view');
      if (sec) {
        sec.style.setProperty('display', 'block', 'important');
        sec.style.setProperty('position', 'fixed', 'important');
        sec.style.setProperty('right', '0', 'important');
        sec.style.setProperty('left', 'auto', 'important');
        sec.style.setProperty('top', '0', 'important');
        sec.style.setProperty('bottom', '0', 'important');
        sec.style.setProperty('width', '680px', 'important');
        sec.style.setProperty('z-index', '30', 'important');
        sec.style.setProperty('background', '#0b0e14', 'important');
      }
      const card = el.closest('.browser-full-card');
      if (card) {
        card.style.setProperty('height', '100%', 'important');
        card.style.setProperty('display', 'flex', 'important');
        card.style.setProperty('flex-direction', 'column', 'important');
      }
      el.style.setProperty('flex', '1', 'important');
      el.style.setProperty('min-height', '0', 'important');
      el.style.setProperty('position', 'relative', 'important');
    } catch (e) {}
    const r = el.getBoundingClientRect();
    const secEl = el.closest('.browser-full-view');
    const sr = secEl ? secEl.getBoundingClientRect() : r;
    const rx = sr.width >= 10 ? sr.x : r.x;
    if (r.width < 10 || r.height < 10) { post({kind: 'hide'}); return; }
    const u = panelUrl();
    if (u === lastUrl) { stable++ } else { lastUrl = u; stable = 0; }
    post({kind: 'rect', rect: [rx, r.y, r.width, r.height], url: stable >= 3 ? u : ''});
  }, 250);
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
