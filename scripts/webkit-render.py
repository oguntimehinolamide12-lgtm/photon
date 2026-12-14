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
gi.require_version("Gdk", "3.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Gtk, WebKit2, GLib, Gio, Gdk, GdkPixbuf

if len(sys.argv) > 1 and sys.argv[1] == "--serve":
    # Persistent render session for the Photon daemon's live-view
    # streaming: one WebView, line-delimited JSON commands on stdin,
    # one JSON line per response on stdout.
    #   {"op":"load","url":"https://…"}      -> {ok,url,title}
    #   {"op":"shot","format":"png"|"jpeg"}  -> {ok,width,height,dataB64}
    #   {"op":"text"}                        -> {ok,title,url,text,links}
    import base64 as _b64
    import io as _io
    import time as _time

    _win = Gtk.Window()
    _view = WebKit2.WebView()
    _win.add(_view)
    _win.show_all()

    _load_state = {"finished": False}

    def _on_load(_v, event):
        if event == WebKit2.LoadEvent.FINISHED:
            _load_state["finished"] = True

    _view.connect("load-changed", _on_load)

    # Script dialogs (window.alert/confirm/prompt, onbeforeunload):
    # record, then settle immediately. The serve loop is synchronous
    # (one stdin command at a time, GLib pumped inside each op), so
    # holding a dialog open for a later renderer answer would
    # deadlock: the answer op cannot be read until the current eval
    # returns, and the eval cannot return until the dialog settles.
    # Settled synchronously instead: alert dismissed (nothing to
    # set), confirm/before-unload auto-cancelled
    # (confirm_set_confirmed(False) = Cancel/Stay button), prompt
    # left unset (JS receives null, the cancel result). Records are
    # drained into eval responses only ("dialogs" field; load/shot
    # responses do not drain, so a dialog fired during load waits
    # for the next eval instead of being drained into a response
    # the daemon does not forward); the daemon
    # forwards alert/confirm (before-unload mapped to confirm) as
    # browser:live-view-event dialog notices and drops prompt
    # records (preload dialog types are alert|confirm only).
    _pending_dialogs = []
    _DIALOG_KINDS = {
        WebKit2.ScriptDialogType.ALERT: "alert",
        WebKit2.ScriptDialogType.CONFIRM: "confirm",
        WebKit2.ScriptDialogType.PROMPT: "prompt",
        WebKit2.ScriptDialogType.BEFORE_UNLOAD_CONFIRM: "before-unload-confirm",
    }

    def _on_script_dialog(_v, dialog):
        try:
            dtype = dialog.get_dialog_type()
            kind = _DIALOG_KINDS.get(dtype, "confirm")
            _pending_dialogs.append({"kind": kind, "message": dialog.get_message() or ""})
            while len(_pending_dialogs) > 32:
                _pending_dialogs.pop(0)
            if dtype in (
                WebKit2.ScriptDialogType.CONFIRM,
                WebKit2.ScriptDialogType.BEFORE_UNLOAD_CONFIRM,
            ):
                dialog.confirm_set_confirmed(False)
            return True
        except Exception:
            return False

    _view.connect("script-dialog", _on_script_dialog)

    def _drain_dialogs():
        drained = list(_pending_dialogs)
        del _pending_dialogs[:]
        return drained

    def _set_clipboard_text(text):
        # Gtk3 clipboard (Gdk.Display.get_clipboard() is Gtk4-only;
        # verified absent on GdkX11 DISPLAY in Gtk 3.0 introspection).
        try:
            clip = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
            clip.set_text(text, -1)
            clip.store()
            return True
        except Exception:
            return False

    def _pump_until_loaded(timeout=20.0):
        _load_state["finished"] = False
        ctx = GLib.MainContext.default()
        start = _time.time()
        while _time.time() - start < timeout:
            while ctx.pending():
                ctx.iteration(False)
            ctx.iteration(True)
            if _load_state["finished"]:
                return True
            _time.sleep(0.05)
        return _load_state["finished"]

    def _shot(fmt):
        result = {}
        done = {"v": False}

        def _cb(_v, res, _d=None):
            try:
                surface = _view.get_snapshot_finish(res)
                result["width"] = surface.get_width()
                result["height"] = surface.get_height()
                if fmt == "jpeg":
                    tmp = "/tmp/photon-serve-shot.png"
                    surface.write_to_png(tmp)
                    from PIL import Image
                    buf = _io.BytesIO()
                    Image.open(tmp).convert("RGB").save(buf, "JPEG", quality=80)
                    result["dataB64"] = _b64.b64encode(buf.getvalue()).decode()
                else:
                    tmp = "/tmp/photon-serve-shot.png"
                    surface.write_to_png(tmp)
                    with open(tmp, "rb") as fh:
                        result["dataB64"] = _b64.b64encode(fh.read()).decode()
                result["ok"] = True
            except Exception as e:
                result["ok"] = False
                result["error"] = str(e)
            done["v"] = True

        _view.get_snapshot(WebKit2.SnapshotRegion.VISIBLE, WebKit2.SnapshotOptions.NONE, Gio.Cancellable(), _cb, None)
        ctx = GLib.MainContext.default()
        start = _time.time()
        while not done["v"] and _time.time() - start < 15:
            while ctx.pending():
                ctx.iteration(False)
            ctx.iteration(True)
            _time.sleep(0.03)
        if not done["v"]:
            return {"ok": False, "error": "snapshot timeout"}
        return result

    def _text():
        out = {}
        done = {"v": False}

        def _cb(_v, res, _d=None):
            try:
                val = _view.evaluate_javascript_finish(res)
                out.update(json.loads(val.to_string()))
                out["ok"] = True
            except Exception as e:
                out["ok"] = False
                out["error"] = str(e)
            done["v"] = True

        _view.evaluate_javascript(
            """JSON.stringify({title: document.title, text: (document.body ? document.body.innerText : '').slice(0, 60000), links: Array.from(document.querySelectorAll('a[href]')).slice(0, 100).map(a => ({text: (a.innerText || '').trim().slice(0, 120), href: a.href}))})""",
            -1, None, None, None, _cb, None,
        )
        ctx = GLib.MainContext.default()
        start = _time.time()
        while not done["v"] and _time.time() - start < 15:
            while ctx.pending():
                ctx.iteration(False)
            ctx.iteration(True)
            _time.sleep(0.03)
        return out

    def _eval(script):
        out = {}
        done = {"v": False}

        def _cb(_v, res, _d=None):
            try:
                val = _view.evaluate_javascript_finish(res)
                txt = val.to_string()
                try:
                    out["result"] = json.loads(txt)
                except Exception:
                    out["result"] = txt
                out["ok"] = True
            except Exception as e:
                out["ok"] = False
                out["error"] = str(e)
            done["v"] = True

        _view.evaluate_javascript(script, -1, None, None, None, _cb, None)
        ctx = GLib.MainContext.default()
        start = _time.time()
        while not done["v"] and _time.time() - start < 15:
            while ctx.pending():
                ctx.iteration(False)
            ctx.iteration(True)
            _time.sleep(0.03)
        if not done["v"]:
            return {"ok": False, "error": "eval timeout"}
        out["url"] = _view.get_uri()
        out["dialogs"] = _drain_dialogs()
        return out

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            cmd = json.loads(line)
        except Exception:
            print(json.dumps({"ok": False, "error": "bad json"}), flush=True)
            continue
        op = cmd.get("op")
        try:
            if op == "load":
                _view.load_uri(cmd["url"])
                ok = _pump_until_loaded()
                print(json.dumps({"ok": bool(ok), "url": _view.get_uri(), "title": _view.get_title() or ""}), flush=True)
            elif op == "shot":
                r = _shot(cmd.get("format", "png"))
                r["url"] = _view.get_uri()
                print(json.dumps(r), flush=True)
            elif op == "text":
                r = _text()
                r["url"] = _view.get_uri()
                print(json.dumps(r), flush=True)
            elif op == "eval":
                script = cmd.get("script") or ""
                if not script:
                    r = {"ok": False, "error": "eval: empty script"}
                else:
                    r = _eval(script)
                    if cmd.get("copy") is True and r.get("ok"):
                        copied_text = r.get("result")
                        if isinstance(copied_text, str) and len(copied_text) <= 100000:
                            r["clipboardSet"] = _set_clipboard_text(copied_text)
                print(json.dumps(r), flush=True)
            else:
                print(json.dumps({"ok": False, "error": f"unknown op {op}"}), flush=True)
        except Exception as e:
            print(json.dumps({"ok": False, "error": str(e)}), flush=True)
    sys.exit(0)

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
