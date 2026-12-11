#!/usr/bin/env python3
"""Photon native widget host — frameless always-on-top overlay (GTK 3).

Floats over other apps showing live Photon daemon state. Movable by
dragging the header (or Ctrl+drag anywhere), resizable from the
bottom-right grip (or right-drag anywhere), close with ×. Session rows
are clickable (open the Photon Console). Polling runs on a worker
thread and widgets only rebuild when data changes — no UI stutters.

Usage:  photon serve   (in another terminal)
        python3 tools/widget_window.py [--root photon-root]
Requires PyGObject GTK 3. Production shell remains the Tauri spike;
this host proves the native-overlay app model on X11 today.
"""
import argparse
import json
import os
import subprocess
import threading
import urllib.request

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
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
        self.token = None
        self._fetching = False
        self._providers_text = None
        self._sessions_sig = None

        css = Gtk.CssProvider()
        css.load_from_data(
            b"""
            window { background: rgba(11,14,20,0.97); border-radius: 12px; }
            label { color: #d6deeb; }
            .title { color: #2dd4bf; font-weight: bold; letter-spacing: 2px; }
            .dim { color: #7f8ba3; }
            .ok { color: #7ee787; }
            .grip { color: #7f8ba3; }
            button { background: transparent; border: none; color: #7f8ba3; }
            button:hover { color: #ff7b72; }
            """
        )
        Gtk.StyleContext.add_provider_for_screen(
            Gdk.Screen.get_default(), css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )

        self.set_decorated(False)
        self.set_resizable(True)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_type_hint(Gdk.WindowTypeHint.UTILITY)
        self.set_default_size(360, 190)

        outer = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        outer.set_margin_top(10)
        outer.set_margin_bottom(4)
        outer.set_margin_start(14)
        outer.set_margin_end(6)

        # ── Header (drag to move) ──
        header = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        title = Gtk.Label(label="PHOTON WIDGET")
        title.get_style_context().add_class("title")
        title.set_halign(Gtk.Align.START)
        title.set_hexpand(True)
        close_btn = Gtk.Button(label="✕")
        close_btn.connect("clicked", lambda _b: self.destroy())
        header.pack_start(title, False, False, 0)
        header.pack_start(close_btn, False, False, 0)
        header_event = Gtk.EventBox()
        header_event.set_visible_window(False)
        header_event.add(header)
        header_event.get_style_context().add_class("grab")
        header_event.connect("button-press-event", self._on_drag_press)
        outer.pack_start(header_event, False, False, 0)

        # ── Body ──
        head1 = Gtk.Label(label="PROVIDERS")
        head1.get_style_context().add_class("dim")
        head1.set_halign(Gtk.Align.START)
        self.providers_label = Gtk.Label(label="connecting…")
        self.providers_label.set_halign(Gtk.Align.START)
        head2 = Gtk.Label(label="SESSIONS")
        head2.get_style_context().add_class("dim")
        head2.set_halign(Gtk.Align.START)
        self.sessions_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
        for child in (head1, self.providers_label, head2, self.sessions_box):
            outer.pack_start(child, False, False, 0)

        # ── Resize grip row ──
        grip_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL)
        grip_row.set_halign(Gtk.Align.END)
        grip = Gtk.Label(label="◢")
        grip.get_style_context().add_class("grip")
        grip_event = Gtk.EventBox()
        grip_event.set_visible_window(False)
        grip_event.set_size_request(22, 18)
        grip_event.add(grip)
        grip_event.connect("button-press-event", self._on_resize_press)
        grip_row.pack_start(grip_event, False, False, 0)
        outer.pack_end(grip_row, False, False, 0)

        self.add(outer)
        self._drag_offset = None
        self._resize_start = None
        self.connect("button-press-event", self._on_window_press)
        self.connect("motion-notify-event", self._on_motion)
        self.connect("button-release-event", self._on_release)

        self._refresh_async()
        GLib.timeout_add(1500, self._refresh_async)
        GLib.timeout_add(300, self._place_bottom_right)

    # ── placement ──
    def _place_bottom_right(self):
        try:
            monitor = Gdk.Display.get_default().get_monitor(0)
            geo = monitor.get_geometry()
            width = geo.width
            height = geo.height
            alloc = self.get_allocation()
            self.move(width - alloc.width - 20, height - alloc.height - 20)
        except Exception:
            pass
        return False

    # ── drag interactions (manual move/resize: no WM-timestamp quirks) ──
    def _begin_drag(self, event):
        wx, wy = self.get_position()
        self._drag_offset = (event.x_root - wx, event.y_root - wy)

    def _begin_resize(self, event):
        wx, wy = self.get_position()
        alloc = self.get_allocation()
        self._resize_start = (event.x_root, event.y_root, alloc.width, alloc.height, wx, wy)

    def _on_drag_press(self, _widget, event):
        if event.button == 1:
            self._begin_drag(event)
            return True
        return False

    def _on_resize_press(self, _widget, event):
        if event.button == 1:
            self._begin_resize(event)
            return True
        return False

    def _on_window_press(self, _widget, event):
        # Ctrl+drag anywhere moves; right-drag anywhere resizes.
        if event.button == 1 and event.state & Gdk.ModifierType.CONTROL_MASK:
            self._begin_drag(event)
            return True
        if event.button == 3:
            self._begin_resize(event)
            return True
        return False

    def _on_motion(self, _widget, event):
        if self._drag_offset is not None:
            off_x, off_y = self._drag_offset
            self.move(int(event.x_root - off_x), int(event.y_root - off_y))
            return True
        if self._resize_start is not None:
            start_x, start_y, start_w, start_h, _wx, _wy = self._resize_start
            new_w = max(260, start_w + int(event.x_root - start_x))
            new_h = max(140, start_h + int(event.y_root - start_y))
            self.resize(new_w, new_h)
            return True
        return False

    def _on_release(self, _widget, _event):
        self._drag_offset = None
        self._resize_start = None
        return False

    def _open_console(self, _widget, _event):
        subprocess.Popen(
            ["xdg-open", BASE + "/"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return True

    # ── polling (worker thread; UI thread only applies results) ──
    def _refresh_async(self):
        if self._fetching:
            return True
        self._fetching = True
        threading.Thread(target=self._fetch_worker, daemon=True).start()
        return True

    def _fetch_worker(self):
        try:
            if self.token is None:
                self.token = load_token(self.root)
            status = api_get("/api/status", self.token)
            sessions = api_get("/api/sessions", self.token)
            GLib.idle_add(self._apply_result, status, sessions)
        except Exception:
            GLib.idle_add(self._apply_error)

    def _apply_error(self):
        self._fetching = False
        if self._providers_text != "err":
            self._providers_text = "err"
            self.providers_label.set_markup(
                '<span foreground="#7f8ba3">daemon unreachable — is `photon serve` running?</span>'
            )
        return False

    def _apply_result(self, status, sessions):
        self._fetching = False
        found = sum(1 for p in status.get("providers", []) if p.get("found"))
        total = len(status.get("providers", []))
        text = f'providers found: <span foreground="#7ee787">{found} / {total}</span>'
        if text != self._providers_text:
            self._providers_text = text
            self.providers_label.set_markup(text)

        sig = tuple((s["id"], s["title"], s["provider"], s["state"]) for s in sessions)
        if sig != self._sessions_sig:
            self._sessions_sig = sig
            for child in self.sessions_box.get_children():
                self.sessions_box.remove(child)
            if not sig:
                empty = Gtk.Label(label="no sessions yet")
                empty.set_halign(Gtk.Align.START)
                empty.get_style_context().add_class("dim")
                self.sessions_box.pack_start(empty, False, False, 0)
            for _sid, title, provider, state in sig[-6:]:
                row = Gtk.Label(
                    label=f'{title}  <span foreground="#7f8ba3">{provider} · {state}</span>'
                )
                row.set_halign(Gtk.Align.START)
                row.set_use_markup(True)
                row.connect("button-press-event", self._open_console)
                self.sessions_box.pack_start(row, False, False, 0)
            self.sessions_box.show_all()
        return False


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--root",
        default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
        help="photon repo root (holds data/daemon.json)",
    )
    parser.add_argument("--width", type=int, default=360)
    parser.add_argument("--height", type=int, default=190)
    args = parser.parse_args()

    app = Gtk.Application(application_id="dev.photon.widget")
    app.connect("activate", lambda a: _activate(a, args))
    app.run([])


def _activate(app, args):
    win = WidgetWindow(args.root)
    win.set_application(app)
    win.set_default_size(args.width, args.height)
    app.add_window(win)
    win.show_all()
    win.present()


if __name__ == "__main__":
    main()
