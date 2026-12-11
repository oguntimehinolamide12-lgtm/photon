#!/usr/bin/env python3
"""Photon Dynamic Island — a notch-style floating pill for this desktop.

Top-center, transparent, always-on-top. Three morphing states with
spring (easeOutBack) geometry animation:

  idle     compact pill: pulsing photon core + live status text
  alert    springs open on agent session state changes, auto-dismisses
  expanded click/hover: providers, sessions, daemon line at a glance

Motion graphics: animated pulse rings / equalizer bars drawn on a
small canvas, content cross-swaps mid-morph, pill corner radius
morphs (999px -> 28px) between compact and expanded.

Usage:  photon serve   (in another terminal)
        python3 tools/dynamic_island.py [--root photon-root]
Hover/click to expand, click again to collapse, right-click to quit.
Polling runs on a worker thread; the UI thread only animates.
"""
import argparse
import json
import math
import os
import threading
import time
import urllib.request

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("Gdk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

BASE = "http://127.0.0.1:7420"

# ── palette: matched to this desktop's dark theme + Photon accents ──
BG = (13 / 255, 17 / 255, 23 / 255, 0.94)
TEAL = (45 / 255, 212 / 255, 191 / 255, 1.0)
SKY = (56 / 255, 189 / 255, 248 / 255, 1.0)
VIOLET = (167 / 255, 139 / 255, 250 / 255, 1.0)
GREEN = (126 / 255, 231 / 255, 135 / 255, 1.0)
AMBER = (227 / 255, 179 / 255, 65 / 255, 1.0)
RED = (255 / 255, 123 / 255, 114 / 255, 1.0)
TEXT = (230 / 255, 237 / 255, 243 / 255, 1.0)
DIM = (139 / 255, 152 / 255, 169 / 255, 1.0)

SIZES = {
    "idle": (136, 30),
    "alert": (260, 60),
    "expanded": (300, 150),
}


def load_token(root):
    with open(os.path.join(root, "data", "daemon.json")) as f:
        return json.load(f)["token"]


def api_get(path, token):
    req = urllib.request.Request(BASE + path)
    req.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(req, timeout=3) as resp:
        return json.loads(resp.read().decode())


def ease_out_back(t):
    c1 = 1.70158
    c3 = c1 + 1.0
    return 1 + c3 * (t - 1) ** 3 + c1 * (t - 1) ** 2


class MotionCanvas(Gtk.DrawingArea):
    """Pulsing photon core (idle) / equalizer bars (active), drawn live."""

    def __init__(self):
        super().__init__()
        self.set_size_request(22, 22)
        self.mode = "pulse"  # pulse | eq
        self._phase = 0.0
        self.connect("draw", self._draw)
        GLib.timeout_add(50, self._tick)

    def _tick(self):
        self._phase += 0.05
        if self.get_visible():
            self.queue_draw()
        return True

    def _draw(self, _widget, cr):
        w = self.get_allocated_width()
        h = self.get_allocated_height()
        cx, cy = w / 2, h / 2
        if self.mode == "eq":
            bars = 5
            bar_w = 4
            gap = 3
            total_w = bars * bar_w + (bars - 1) * gap
            x = cx - total_w / 2
            for i in range(bars):
                level = 0.5 + 0.5 * math.sin(self._phase * 2.2 + i * 0.9)
                bh = 4 + level * (h - 12)
                cr.set_source_rgba(*TEAL[:3], 0.95)
                cr.rectangle(x + i * (bar_w + gap), cy - bh / 2, bar_w, bh)
                cr.fill()
            return True
        # pulse: expanding fading rings around the photon core
        for ring in range(3):
            p = ((self._phase * 0.45) + ring / 3.0) % 1.0
            radius = 3 + p * 8
            cr.set_source_rgba(*TEAL[:3], (1.0 - p) * 0.8)
            cr.set_line_width(1.6)
            cr.arc(cx, cy, radius, 0, 2 * math.pi)
            cr.stroke()
        cr.set_source_rgba(125 / 255, 211 / 255, 252 / 255, 1.0)
        cr.arc(cx, cy, 5, 0, 2 * math.pi)
        cr.fill()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.9)
        cr.arc(cx - 1.5, cy - 1.5, 1.8, 0, 2 * math.pi)
        cr.fill()
        return True


class DynamicIsland(Gtk.Window):
    def __init__(self, root):
        super().__init__(title="Photon Island")
        self.root = root
        self.token = None
        self._fetching = False
        self.state = "idle"
        self.base_state = "idle"  # idle | expanded (hover/click driven)
        self.hovered = False
        self._anim = None
        self._alert_token = 0
        self._collapse_source = None
        self._prev_states = {}
        self._running = 0

        screen = Gdk.Screen.get_default()
        if screen.is_composited():
            visual = screen.get_rgba_visual()
            if visual:
                self.set_visual(visual)
        self.set_app_paintable(True)

        css = Gtk.CssProvider()
        css.load_from_data(
            b"""
            window { background: transparent; }
            .island {
                background-color: rgba(13,17,23,0.94);
                border: 1px solid rgba(45,212,191,0.45);
                border-top: none;
                border-radius: 0 0 999px 999px;
                box-shadow: 0 10px 36px rgba(0,0,0,0.55);
            }
            .island.expanded { border-radius: 0 0 24px 24px; }
            label { color: #e6edf3; }
            .dim { color: #8b98a9; }
            .ok { color: #7ee787; }
            .title { color: #2dd4bf; font-weight: bold; letter-spacing: 2px; }
            """
        )
        Gtk.StyleContext.add_provider_for_screen(
            screen, css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )

        self.set_decorated(False)
        self.set_resizable(True)
        self.set_keep_above(True)
        self.set_skip_taskbar_hint(True)
        self.set_type_hint(Gdk.WindowTypeHint.DOCK)
        self.set_default_size(*SIZES["idle"])
        self.set_accept_focus(False)

        # ── island card ──
        self.card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
        self.card.get_style_context().add_class("island")
        self.card.set_margin_top(0)
        self.card.set_margin_bottom(0)
        self.card.set_margin_start(0)
        self.card.set_margin_end(0)

        self.canvas = MotionCanvas()

        # idle face: core + short status
        idle = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        idle.set_margin_start(10)
        idle.set_margin_end(14)
        idle.set_margin_top(1)
        idle.set_margin_bottom(1)
        self.idle_label = Gtk.Label(label="Photon")
        self.idle_label.set_xalign(0)
        idle.pack_start(self.canvas, False, False, 0)
        idle.pack_start(self.idle_label, False, False, 0)
        # Camera lens dot (right end of the island, like the real thing).
        lens = Gtk.Label(label="●")
        lens.set_markup('<span foreground="#334155">●</span>')
        lens.set_hexpand(True)
        lens.set_halign(Gtk.Align.END)
        idle.pack_start(lens, False, False, 0)
        self.idle_box = idle

        # alert face: event text
        alert = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        alert.set_margin_start(18)
        alert.set_margin_end(18)
        alert.set_margin_top(8)
        alert.set_margin_bottom(8)
        self.alert_label = Gtk.Label(label="")
        self.alert_label.set_xalign(0)
        self.alert_label.set_justify(Gtk.Justification.LEFT)
        self.alert_label.set_line_wrap(True)
        alert.pack_start(self.alert_label, True, True, 0)
        self.alert_box = alert

        # expanded face: dashboard
        expanded = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=3)
        expanded.set_margin_start(16)
        expanded.set_margin_end(16)
        expanded.set_margin_top(10)
        expanded.set_margin_bottom(10)
        title = Gtk.Label(label="PHOTON")
        title.get_style_context().add_class("title")
        title.set_halign(Gtk.Align.START)
        self.exp_providers = Gtk.Label(label="…")
        self.exp_providers.set_halign(Gtk.Align.START)
        self.exp_sessions = Gtk.Label(label="")
        self.exp_sessions.set_halign(Gtk.Align.START)
        self.exp_sessions.set_xalign(0)
        self.exp_sessions.set_justify(Gtk.Justification.LEFT)
        try:
            from gi.repository import Pango

            self.exp_providers.set_ellipsize(Pango.EllipsizeMode.END)
            self.exp_sessions.set_ellipsize(Pango.EllipsizeMode.END)
        except Exception:
            pass
        self.exp_daemon = Gtk.Label(label="")
        self.exp_daemon.get_style_context().add_class("dim")
        self.exp_daemon.set_halign(Gtk.Align.START)
        hint = Gtk.Label(label="click to collapse · right-click to quit")
        hint.get_style_context().add_class("dim")
        hint.set_halign(Gtk.Align.START)
        for child in (title, self.exp_providers, self.exp_sessions, self.exp_daemon, hint):
            expanded.pack_start(child, False, False, 0)
        self.expanded_box = expanded

        # Faces toggled by visibility (not GtkStack: a Stack sizes to its
        # LARGEST child, which would force the idle pill to expanded
        # dimensions). Hidden children do not count toward minimum size.
        self.faces = {
            "idle": self.idle_box,
            "alert": self.alert_box,
            "expanded": self.expanded_box,
        }
        for name, face in self.faces.items():
            face.set_visible(name == "idle")
            self.card.pack_start(face, True, True, 0)
        self.add(self.card)

        self.connect("button-press-event", self._on_click)
        self.connect("enter-notify-event", self._on_enter)
        self.connect("leave-notify-event", self._on_leave)

        self._place(168, 42)
        self._refresh_async()
        GLib.timeout_add(1500, self._refresh_async)

    # ── geometry / animation ──
    def _screen_width(self):
        monitor = Gdk.Display.get_default().get_monitor(0)
        return monitor.get_geometry().width

    def _place(self, w, h):
        # Flush under the GNOME top panel (32px): the notch hangs from
        # the panel's bottom edge, fully visible and hoverable. True
        # y=0 would hide it behind the shell panel.
        self.move(int(self._screen_width() / 2 - w / 2), 32)
        self.resize(w, h)

    def _initial_place(self):
        # First allocation can be expanded-sized (container minimums
        # before visibility settles). Normalize to the correct state:
        # hovered (pointer was already here at map) -> expanded face +
        # size; otherwise animate down to the idle pill.
        if self.hovered:
            self.state = "expanded"
            self.base_state = "expanded"
            self._switch_face("expanded")
            self._place(*SIZES["expanded"])
        else:
            self._animate_to("idle")
        return False

    def _animate_to(self, target):
        tw, th = SIZES[target]
        alloc = self.get_allocation()
        start_w, start_h = max(alloc.width, 1), max(alloc.height, 1)
        if (start_w, start_h) == (tw, th) and self.state == target:
            return
        self.state = target
        self._anim = {
            "t0": time.monotonic(),
            "dur": 0.45,
            "from": (start_w, start_h),
            "to": (tw, th),
            "target": target,
            "switched": False,
        }
        GLib.timeout_add(16, self._anim_tick)

    def _anim_tick(self):
        anim = self._anim
        if anim is None:
            return False
        p = min(1.0, (time.monotonic() - anim["t0"]) / anim["dur"])
        eased = ease_out_back(p)
        (fw, fh), (tw, th) = anim["from"], anim["to"]
        w = int(round(fw + (tw - fw) * eased))
        h = int(round(fh + (th - fh) * eased))
        self.resize(max(w, 10), max(h, 10))
        self.move(int(self._screen_width() / 2 - w / 2), 32)
        if p >= 0.45 and not anim["switched"]:
            anim["switched"] = True
            self._switch_face(anim["target"])
            ctx = self.card.get_style_context()
            if anim["target"] == "expanded":
                ctx.add_class("expanded")
            else:
                ctx.remove_class("expanded")
        if p >= 1.0:
            self.resize(tw, th)
            self.move(int(self._screen_width() / 2 - tw / 2), 32)
            self._anim = None
            return False
        return True

    def _switch_face(self, target):
        for name, face in self.faces.items():
            face.set_visible(name == target)

    def _show(self, target):
        if self.state == target:
            self._switch_face(target)
            return
        self._animate_to(target)

    def _trigger_alert(self, message):
        self.alert_label.set_markup(message)
        self._alert_token += 1
        token = self._alert_token
        self._show("alert")
        GLib.timeout_add(3500, lambda: self._dismiss_alert(token))

    def _dismiss_alert(self, token):
        if token == self._alert_token and self.state == "alert":
            self.base_state = "expanded" if self.hovered else "idle"
            self._show(self.base_state)
        return False

    # ── pointer interactions ──
    def _on_enter(self, _w, _e):
        self.hovered = True
        if self._collapse_source is not None:
            GLib.source_remove(self._collapse_source)
            self._collapse_source = None
        if self.state == "idle":
            self.base_state = "expanded"
            self._show("expanded")
        return False

    def _on_leave(self, _w, _e):
        self.hovered = False
        if self._collapse_source is not None:
            GLib.source_remove(self._collapse_source)
        self._collapse_source = GLib.timeout_add(300, self._maybe_collapse)
        return False

    def _maybe_collapse(self):
        self._collapse_source = None
        if not self.hovered and self.state == "expanded":
            self.base_state = "idle"
            self._show("idle")
        return False

    def _on_click(self, _w, event):
        if event.button == 3:
            self.destroy()
            return True
        if event.button == 1:
            if self.state == "alert":
                self._alert_token += 1
                self.base_state = "idle"
                self._show("idle")
            elif self.state == "expanded":
                self.base_state = "idle"
                self._show("idle")
            else:
                self.base_state = "expanded"
                self._show("expanded")
            return True
        return False

    # ── polling (worker thread; UI thread only animates) ──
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
        self.idle_label.set_text("offline")
        self.canvas.mode = "pulse"
        return False

    def _apply_result(self, status, sessions):
        self._fetching = False
        providers = status.get("providers", [])
        found = sum(1 for p in providers if p.get("found"))
        running = sum(1 for s in sessions if s.get("state") == "running")
        done = sum(1 for s in sessions if s.get("state") == "done")
        self._running = running

        if running:
            self.idle_label.set_text(f"{running} running")
            self.canvas.mode = "eq"
        else:
            self.idle_label.set_text("Photon")
            self.canvas.mode = "pulse"

        # Expanded dashboard content (only touched on change).
        prov_text = (
            f'providers found: <span foreground="#7ee787">{found} / {len(providers)}</span>'
        )
        if getattr(self, "_prov_text", None) != prov_text:
            self._prov_text = prov_text
            self.exp_providers.set_markup(prov_text)
        lines = []
        for s in sessions[-2:]:
            state = s.get("state", "")
            color = {"done": "#7ee787", "running": "#79c0ff", "error": "#ff7b72"}.get(
                state, "#8b98a9"
            )
            lines.append(
                f'{s["title"]}  <span foreground="#8b98a9">{s["provider"]} · '
                f'<span foreground="{color}">{state}</span></span>'
            )
        sess_text = "\n".join(lines) if lines else '<span foreground="#8b98a9">no sessions yet</span>'
        if getattr(self, "_sess_text", None) != sess_text:
            self._sess_text = sess_text
            self.exp_sessions.set_markup(sess_text)
        daemon_text = f"{len(sessions)} sessions · {running} running · {done} done"
        if getattr(self, "_daemon_text", None) != daemon_text:
            self._daemon_text = daemon_text
            self.exp_daemon.set_text(daemon_text)

        # Alert on session state transitions (spring pop).
        new_states = {s["id"]: s["state"] for s in sessions}
        for sid, state in new_states.items():
            prev = self._prev_states.get(sid)
            if prev is not None and prev != state:
                title = next((s["title"] for s in sessions if s["id"] == sid), sid)
                color = {"done": "#7ee787", "error": "#ff7b72", "running": "#79c0ff"}.get(
                    state, "#e6edf3"
                )
                self._trigger_alert(
                    f'<span foreground="{color}">●</span>  {title} '
                    f'<span foreground="#8b98a9">{prev} → {state}</span>'
                )
                break
        self._prev_states = new_states
        return False


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--root",
        default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
        help="photon repo root (holds data/daemon.json)",
    )
    args = parser.parse_args()
    app = Gtk.Application(application_id="dev.photon.island")
    app.connect("activate", lambda a: _activate(a, args.root))
    app.run([])


def _activate(app, root):
    win = DynamicIsland(root)
    win.set_application(app)
    app.add_window(win)
    win.show_all()
    win.present()
    GLib.timeout_add(300, win._initial_place)


if __name__ == "__main__":
    main()
