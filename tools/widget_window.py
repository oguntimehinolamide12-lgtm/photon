#!/usr/bin/env python3
"""Photon native widget host — frameless always-on-top overlay (X11/Wayland).

A GTK4 window that floats over other apps showing live Photon daemon
state (providers + sessions), polling every 1.5 s. This is the native
proof for Photon widgets; the production shell is the Tauri spike,
which hosts the same web UI in a native window.

Usage:  photon serve   (in another terminal)
        python3 tools/widget_window.py [--root photon-root]
Drag by the header. Close with the × button. Requires PyGObject GTK 4.
"""
import argparse
import json
import os
import sys
import urllib.request

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

BASE = "http://127.0.0.1:7420"


def load_token(root):
    with open(os.path.join(root, "data", "daemon.json")) as f:
        return json.load(f)["token"]


def api_get(path, token):
    req = urllib.request.Request(BASE + path)
    req.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(req, timeout=3) as resp:
        return json.loads(resp.read().decode())


class WidgetWindow(Gtk.Window):
    def __init__(self, root):
        super().__init__(title="Photon Widget")
        self.root = root
        try:
            self.token = load_token(root)
        except Exception:
            self.token = None

        css = Gtk.CssProvider()
        css.load_from_data(
            b"""
            window { background: rgba(11,14,20,0.96); border-radius: 12px; }
            label { color: #d6deeb; }
            .title { color: #2dd4bf; font-weight: bold; letter-spacing: 2px; }
            .dim { color: #7f8ba3; }
            .ok { color: #7ee787; }
            button { background: transparent; border: none; color: #7f8ba3; }
            button:hover { color: #ff7b72; }
            """,
            -1,
        )
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )

        self.set_decorated(False)
        self.set_resizable(False)
        self.set_default_size(360, 190)
        # Always-on-top / skip-taskbar are applied post-map via EWMH
        # client messages (GTK4 dropped those Window APIs); see
        # _apply_x11_hints, scheduled from _activate.

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        box.set_margin_top(12)
        box.set_margin_bottom(12)
        box.set_margin_start(14)
        box.set_margin_end(14)

        header = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        title = Gtk.Label(label="PHOTON WIDGET")
        title.add_css_class("title")
        title.set_halign(Gtk.Align.START)
        title.set_hexpand(True)
        close_btn = Gtk.Button(label="✕")
        close_btn.connect("clicked", lambda _b: self.destroy())
        header.append(title)
        header.append(close_btn)

        drag = Gtk.GestureDrag()
        drag.connect("drag-begin", self._on_drag_begin)
        header.add_controller(drag)

        self.providers_label = Gtk.Label(label="connecting…")
        self.providers_label.set_halign(Gtk.Align.START)
        head1 = Gtk.Label(label="PROVIDERS")
        head1.add_css_class("dim")
        head1.set_halign(Gtk.Align.START)
        self.sessions_label = Gtk.Label(label="")
        self.sessions_label.set_halign(Gtk.Align.START)
        self.sessions_label.set_xalign(0)
        self.sessions_label.set_justify(Gtk.Justification.LEFT)
        head2 = Gtk.Label(label="SESSIONS")
        head2.add_css_class("dim")
        head2.set_halign(Gtk.Align.START)

        for child in (header, head1, self.providers_label, head2, self.sessions_label):
            box.append(child)
        self.set_child(box)

        # Bottom-right corner placement (best effort; WM decides on Wayland).
        try:
            monitor = Gdk.Display.get_default().get_monitors().get_item(0)
            geo = monitor.get_geometry()
            self.move(geo.width - 380, geo.height - 290)
        except Exception:
            pass

        self._refresh()
        GLib.timeout_add(1500, self._refresh)

    def _apply_x11_hints(self):
        """EWMH: above + sticky + skip_taskbar, moved bottom-right.

        GTK4 has no keep-above API; on X11 the window manager honors
        _NET_WM_STATE client messages, which wmctrl issues. Best
        effort: silently no-ops where wmctrl/WM support is absent.
        """
        import shutil
        import subprocess

        try:
            if not shutil.which("wmctrl"):
                return False
            wid = None
            out = subprocess.run(
                ["wmctrl", "-l"], capture_output=True, text=True, timeout=3
            ).stdout
            for line in out.splitlines():
                parts = line.split(None, 3)
                if len(parts) == 4 and "Photon Widget" in parts[3]:
                    wid = parts[0]
                    break
            if not wid:
                return False
            monitor = Gdk.Display.get_default().get_monitors().get_item(0)
            geo = monitor.get_geometry()
            subprocess.run(
                ["wmctrl", "-i", "-r", wid, "-e", f"0,{geo.width - 380},{geo.height - 210},360,190"],
                timeout=3,
            )
            subprocess.run(
                ["wmctrl", "-i", "-r", wid, "-b", "add,above,sticky,skip_taskbar,skip_pager"],
                timeout=3,
            )
        except Exception:
            pass
        return False

    def _on_drag_begin(self, gesture, start_x, start_y):
        try:
            self.begin_move_drag(1, start_x, start_y, Gtk.get_current_event_time())
        except Exception:
            pass

    def _refresh(self):
        if self.token is None:
            try:
                self.token = load_token(self.root)
            except Exception:
                self.providers_label.set_markup(
                    '<span foreground="#7f8ba3">daemon token not found — start: photon serve</span>'
                )
                return True
        try:
            status = api_get("/api/status", self.token)
            sessions = api_get("/api/sessions", self.token)
        except Exception:
            self.providers_label.set_markup(
                '<span foreground="#7f8ba3">daemon unreachable — is `photon serve` running?</span>'
            )
            return True
        found = sum(1 for p in status.get("providers", []) if p.get("found"))
        total = len(status.get("providers", []))
        self.providers_label.set_markup(
            f'providers found: <span foreground="#7ee787">{found} / {total}</span>'
        )
        if sessions:
            lines = "\n".join(
                f'{s["title"]}  <span foreground="#7f8ba3">{s["provider"]} · {s["state"]}</span>'
                for s in sessions[-6:]
            )
        else:
            lines = '<span foreground="#7f8ba3">no sessions yet</span>'
        self.sessions_label.set_markup(lines)
        return True


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--root",
        default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
        help="photon repo root (holds data/daemon.json)",
    )
    args = parser.parse_args()
    app = Gtk.Application(application_id="dev.photon.widget")
    app.connect("activate", lambda a: _activate(a, args.root))
    app.run([])


def _activate(app, root):
    win = WidgetWindow(root)
    win.set_application(app)
    app.add_window(win)
    win.present()
    # After the WM maps the window: EWMH hints + bottom-right placement.
    GLib.timeout_add(300, win._apply_x11_hints)


if __name__ == "__main__":
    main()
