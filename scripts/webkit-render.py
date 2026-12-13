#!/usr/bin/env python3
"""Photon agent-browser live-render helper (WebKitGTK, non-Chromium).

Usage:
  webkit-render.py <url> text        -> JSON {title,url,text,links} on stdout
  webkit-render.py <url> screenshot <out.png>

Loads the page in a real WebKitGTK webview (JS executes), waits for
network idle-ish settle, then extracts readable text + links, or a
PNG snapshot. Invoked by the Photon daemon for photon.browser.render
/ photon.browser.screenshot. Needs a display or xvfb-run wrapper
(the daemon adds xvfb-run when DISPLAY is unset).
"""
import gi
import json
import sys

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Gtk, WebKit2, GLib, Gio, GdkPixbuf

url = sys.argv[1]
mode = sys.argv[2] if len(sys.argv) > 2 else "text"
out_path = sys.argv[3] if len(sys.argv) > 3 else None
timeout_s = int(sys.argv[4]) if len(sys.argv) > 4 else 25

win = Gtk.Window()
# NOTE: default window size intentionally kept — snapshot() segfaults
# at larger sizes in this WebKitGTK 4.1 build under Xvfb. Preview
# decoder accepts <=960x600, and 200x200 thumbnails are valid.
view = WebKit2.WebView()
win.add(view)
win.show_all()
done = {"fired": False}


def finish(ok=True):
    if done["fired"]:
        return False
    done["fired"] = True

    if mode == "screenshot":
        def on_snap(_v, res, _d=None):
            try:
                surface = view.get_snapshot_finish(res)
                w = surface.get_width()
                h = surface.get_height()
                if out_path.endswith((".jpg", ".jpeg")):
                    # GdkPixbuf encode segfaults in this environment;
                    # convert PNG -> JPEG via Pillow instead.
                    tmp_png = out_path + ".tmp.png"
                    surface.write_to_png(tmp_png)
                    from PIL import Image
                    Image.open(tmp_png).convert("RGB").save(out_path, "JPEG", quality=80)
                    import os
                    os.remove(tmp_png)
                else:
                    surface.write_to_png(out_path)
                print(json.dumps({"ok": True, "path": out_path, "url": view.get_uri(), "width": w, "height": h}))
            except Exception as e:
                print(json.dumps({"ok": False, "error": str(e)}))
            Gtk.main_quit()
        try:
            view.get_snapshot(WebKit2.SnapshotRegion.VISIBLE, WebKit2.SnapshotOptions.NONE, Gio.Cancellable(), on_snap, None)
        except Exception as e:
            print(json.dumps({"ok": False, "error": f"snapshot unavailable: {e}"}))
            Gtk.main_quit()
        return False

    def on_done(_v, res, _d=None):
        try:
            val = view.evaluate_javascript_finish(res)
            payload = json.loads(val.to_string())
            payload["ok"] = True
            payload["url"] = view.get_uri()
        except Exception as e:
            payload = {"ok": False, "error": str(e), "url": view.get_uri()}
        print(json.dumps(payload))
        Gtk.main_quit()

    view.evaluate_javascript(
        """JSON.stringify({
          title: document.title,
          text: (document.body ? document.body.innerText : '').slice(0, 60000),
          links: Array.from(document.querySelectorAll('a[href]')).slice(0, 100).map(a => ({
            text: (a.innerText || '').trim().slice(0, 120), href: a.href
          }))
        })""",
        -1, None, None, None, on_done, None,
    )
    return False


def on_load_changed(_v, event):
    if event == WebKit2.LoadEvent.FINISHED:
        GLib.timeout_add(1200, finish)


view.connect("load-changed", on_load_changed)
view.load_uri(url)
GLib.timeout_add(timeout_s * 1000, finish)
Gtk.main()
