#!/usr/bin/env python3
"""Photon Remote — native PC companion window.

A small GTK3 + WebKit2 window that hosts the companion app served by the
Photon daemon at http://127.0.0.1:<port>/apps/companion/. Launched detached by
`photon remote` (or from the desktop entry "Photon Remote Companion").

    remote-companion.py --url http://127.0.0.1:7420/apps/companion/ [--title NAME]

Environment:
    PHOTON_COMPANION_DEBUG=1   Web inspector + console output + context menu
"""
import argparse
import os
import sys
import urllib.parse

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkPixbuf", "2.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk, WebKit2  # noqa: E402

APP_ID = "photon-remote"
BG = (0x0E / 255.0, 0x0C / 255.0, 0x0B / 255.0, 1.0)

FALLBACK_HTML = """<!doctype html><html><head><meta charset="utf-8"><style>
html,body{height:100%;margin:0}
body{background:#0e0c0b;color:#f6eee7;font:14px/1.55 Inter,Cantarell,Ubuntu,sans-serif;
     display:grid;place-items:center;text-align:center}
.card{max-width:420px;padding:30px}
.badge{width:58px;height:58px;margin:0 auto 16px;border-radius:18px;display:grid;place-items:center;
       background:rgba(229,155,111,.12);border:1px solid rgba(229,155,111,.3);color:#f3b791;font-size:26px}
h1{margin:0 0 8px;font-size:19px;letter-spacing:-.02em}
p{margin:0;color:#b4a69b}
code{font-family:"JetBrains Mono",monospace;font-size:12px;color:#f3b791}
</style></head><body><div class="card">
<div class="badge">&#x26A1;</div>
<h1>Waiting for the Photon daemon</h1>
<p>Start it with <code>photon serve</code> on this PC. This window connects on its own as soon as it’s back.</p>
</div></body></html>"""


def debug_enabled():
    return os.environ.get("PHOTON_COMPANION_DEBUG", "") not in ("", "0")


def find_icon():
    here = os.path.dirname(os.path.abspath(__file__))
    candidates = [
        os.path.join(here, "..", "apps", "companion", "icon.svg"),
        os.path.join(os.path.expanduser("~"), ".local", "share", "icons", "hicolor",
                     "scalable", "apps", "photon-remote.svg"),
        "/usr/share/icons/hicolor/scalable/apps/photon-remote.svg",
    ]
    for c in candidates:
        if os.path.isfile(c):
            return c
    return None


def origin_of(url):
    try:
        p = urllib.parse.urlsplit(url)
        return (p.scheme, p.netloc)
    except Exception:
        return ("", "")


class CompanionWindow(Gtk.Window):
    def __init__(self, url, title, debug=False):
        super().__init__(title=title)
        self.url = url
        self.local_origin = origin_of(url)
        self.debug = debug
        self.retry_source = 0
        self.loading_failed = False

        # Fits a 1366x768 desktop (top bar + window frame included) with the
        # whole companion visible; it grows freely if the user maximizes it.
        self.set_default_size(1000, 652)
        self.set_size_request(440, 560)
        self.set_position(Gtk.WindowPosition.CENTER)
        self.set_decorated(True)
        icon = find_icon()
        if icon:
            try:
                self.set_icon(GdkPixbuf.Pixbuf.new_from_file_at_scale(icon, 64, 64, True))
            except Exception:
                pass

        # Keep the frame itself dark so there's no white flash before paint.
        screen = self.get_screen()
        if screen is not None:
            css = Gtk.CssProvider()
            css.load_from_data(b"window, window.background { background-color: #0e0c0b; }")
            Gtk.StyleContext.add_provider_for_screen(
                screen, css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

        self.webview = WebKit2.WebView()
        self.webview.set_background_color(Gdk.RGBA(*BG))
        settings = self.webview.get_settings()
        settings.set_property("enable-javascript", True)
        settings.set_property("enable-smooth-scrolling", True)
        settings.set_property("enable-developer-extras", bool(debug))
        settings.set_property("allow-modal-dialogs", False)
        settings.set_property("enable-write-console-messages-to-stdout", bool(debug))
        if hasattr(settings, "set_enable_back_forward_navigation_gestures"):
            settings.set_property("enable-back-forward-navigation-gestures", False)
        if hasattr(settings, "set_allow_file_access_from_file_urls"):
            settings.set_property("allow-file-access-from-file-urls", False)

        self.webview.connect("decide-policy", self.on_decide_policy)
        self.webview.connect("load-failed", self.on_load_failed)
        self.webview.connect("load-changed", self.on_load_changed)
        if not debug:
            # Native app feel: no browser context menu.
            self.webview.connect("context-menu", lambda *_: True)

        self.add(self.webview)
        self.connect("destroy", self.on_destroy)
        self.show_all()
        self.present()

    # ── navigation policy: stay in the companion, open links externally ──
    def on_decide_policy(self, _view, decision, decision_type):
        try:
            if decision_type == WebKit2.PolicyDecisionType.RESPONSE:
                return False
            nav = decision.get_navigation_action()
            if nav is None:
                return False
            new_window = decision_type == WebKit2.PolicyDecisionType.NEW_WINDOW_ACTION
            clicked = nav.get_navigation_type() == WebKit2.NavigationType.LINK_CLICKED
            if not (new_window or clicked):
                return False
            uri = (nav.get_request().get_uri() or "").strip()
            decision.ignore()
            if uri:
                path = urllib.parse.urlsplit(uri).path or "/"
                is_companion = origin_of(uri) == self.local_origin and (
                    path.startswith("/apps/companion") or path == "/")
                if is_companion:
                    self.webview.load_uri(uri)
                else:
                    self.open_external(uri)
            return True
        except Exception:
            return False

    def open_external(self, uri):
        try:
            Gtk.show_uri_on_window(self, uri, Gdk.CURRENT_TIME)
        except Exception:
            try:
                Gdk.AppLaunchContext().launch_default_for_uri(uri, None)
            except Exception:
                pass

    # ── daemon not up yet: show a friendly card and retry ──
    def on_load_failed(self, _view, _event, uri, _error):
        if uri.startswith("about:") or uri.startswith("data:"):
            return False
        self.loading_failed = True
        # Display our inline waiting page, then poll the real URL again.
        self.webview.stop_loading()
        self.webview.load_html(FALLBACK_HTML, uri)
        self.schedule_retry()
        return True

    def schedule_retry(self, delay=1.6):
        if self.retry_source:
            return
        self.retry_source = GLib.timeout_add(int(delay * 1000), self._retry)

    def _retry(self):
        self.retry_source = 0
        self.webview.load_uri(self.url)
        return False

    def on_load_changed(self, _view, event):
        if event == WebKit2.LoadEvent.COMMITTED:
            self.loading_failed = False

    def on_destroy(self, *_):
        if self.retry_source:
            GLib.source_remove(self.retry_source)
            self.retry_source = 0
        Gtk.main_quit()


def main():
    ap = argparse.ArgumentParser(description="Photon Remote companion window")
    ap.add_argument("--url", default="http://127.0.0.1:7420/apps/companion/",
                    help="companion app URL served by the local daemon")
    ap.add_argument("--title", default="Photon Remote")
    args, _unknown = ap.parse_known_args()

    debug = debug_enabled()
    GLib.set_prgname(APP_ID)
    GLib.set_application_name(args.title)

    settings = Gtk.Settings.get_default()
    if settings is not None:
        try:
            settings.set_property("gtk-application-prefer-dark-theme", True)
        except Exception:
            pass
    Gdk.set_program_class(APP_ID)

    win = CompanionWindow(args.url, args.title, debug=debug)
    win.webview.load_uri(args.url)
    Gtk.main()
    return 0


if __name__ == "__main__":
    sys.exit(main())
