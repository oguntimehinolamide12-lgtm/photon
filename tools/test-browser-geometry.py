#!/usr/bin/env python3
"""Regression test: Photon shell browser-overlay geometry clamping.

Serves a probe page that posts fake `visible` bridge messages
(kind:"visible") through window.webkit.messageHandlers.photonShell,
runs tools/photon-shell.py against it under Xvfb, and asserts the
"[photon-shell] browser overlay shown at X,Y WxH" lines are clamped
to the 1600x950 window and never degenerate.

Cases:
  CASE1  bounds 0,0 6800x6540   (historical crash bug: huge bounds)
  CASE2  bounds -500,0 0x0      (invalid bounds -> shell must hide)
  CASE3  bounds 10,20 660x800   (normal bounds)

Exit 0 = all pass, 1 = any fail. Creates no files outside a tempdir;
modifies no repo files; kills only processes it started itself.
"""
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHELL = os.path.join(REPO, "tools", "photon-shell.py")
WINDOW_W, WINDOW_H = 1600, 950

INDEX_HTML = """<!doctype html>
<html><head><meta charset="utf-8"><title>geometry probe</title></head>
<body><script>
function post(o) {
  try { window.webkit.messageHandlers.photonShell.postMessage(JSON.stringify(o)); } catch (e) {}
}
document.addEventListener("DOMContentLoaded", function () {
  setTimeout(function () {
    post({kind:"visible", visible:true, bounds:{x:0, y:0, width:6800, height:6540}});
  }, 1000);
  setTimeout(function () { post({kind:"debug", text:"CASE1-DONE"}); }, 2500);
  setTimeout(function () {
    post({kind:"visible", visible:true, bounds:{x:-500, y:0, width:0, height:0}});
  }, 4000);
  setTimeout(function () { post({kind:"debug", text:"CASE2-DONE"}); }, 5500);
  setTimeout(function () {
    post({kind:"visible", visible:true, bounds:{x:10, y:20, width:660, height:800}});
  }, 7000);
  setTimeout(function () { post({kind:"debug", text:"CASE3-DONE"}); }, 8500);
});
</script></body></html>
"""

SHOWN_RE = re.compile(
    r"\[photon-shell\] browser overlay shown at (-?\d+),(-?\d+) (\d+)x(\d+)")
MARKER_RE = re.compile(r"\[photon-shell\] page: (CASE\d)-DONE")
STARTUP_RE = re.compile(r"\[photon-shell\] app ->")


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def pick_xvfb():
    """Return (display, xvfb_proc_or_None). Prefers a fresh Xvfb :98."""
    if shutil.which("Xvfb"):
        for d in (":98", ":99"):
            lock = "/tmp/.X%d-lock" % int(d[1:])
            if os.path.exists(lock):
                continue
            try:
                proc = subprocess.Popen(
                    ["Xvfb", d, "-screen", "0", "1600x1000x24"],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                # wait for the display to come up
                for _ in range(50):
                    if os.path.exists(lock):
                        return d, proc
                    if proc.poll() is not None:
                        break
                    time.sleep(0.1)
            except Exception:
                pass
    # fallback: existing display
    for d in (os.environ.get("DISPLAY"), ":97"):
        if d and os.system("DISPLAY=%s xdpyinfo >/dev/null 2>&1" % d) == 0:
            return d, None
    return None, None


def main():
    results = []  # (name, ok, detail)
    tmp = tempfile.mkdtemp(prefix="photon-geom-")
    http_proc = shell_proc = xvfb_proc = None
    out_path = os.path.join(tmp, "shell-out.txt")
    try:
        with open(os.path.join(tmp, "index.html"), "w") as fh:
            fh.write(INDEX_HTML)

        port = free_port()
        http_proc = subprocess.Popen(
            [sys.executable, "-m", "http.server", str(port),
             "--bind", "127.0.0.1", "--directory", tmp],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.7)

        display, xvfb_proc = pick_xvfb()
        if display is None:
            print("FAIL: no X display available (no Xvfb, no $DISPLAY, :97)")
            return 1

        out = open(out_path, "w")
        env = dict(os.environ)
        env["DISPLAY"] = display
        env["PHOTON_SHELL_URL"] = "http://127.0.0.1:%d/" % port
        env.pop("PHOTON_SHELL_EVAL", None)
        shell_proc = subprocess.Popen(
            [sys.executable, SHELL], stdout=out, stderr=subprocess.STDOUT,
            env=env, cwd=REPO)

        # wait for startup line, up to 20s
        deadline = time.time() + 20
        while time.time() < deadline:
            with open(out_path) as fh:
                if STARTUP_RE.search(fh.read()):
                    break
            if shell_proc.poll() is not None:
                break
            time.sleep(0.2)
        else:
            results.append(("shell-startup", False,
                            "startup line not seen in 20s"))

        # wait for CASE3-DONE marker, up to 30s total
        deadline = time.time() + 30
        while time.time() < deadline:
            with open(out_path) as fh:
                text = fh.read()
            if "CASE3-DONE" in text:
                break
            if shell_proc.poll() is not None:
                break
            time.sleep(0.3)
        time.sleep(1.0)  # let any trailing shown lines land

        with open(out_path) as fh:
            lines = fh.readlines()
    finally:
        for proc in (shell_proc, http_proc, xvfb_proc):
            if proc is not None and proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)

    # --- correlate shown lines with cases via markers -------------------
    shown_lines = []   # (case_index or None, raw, x, y, w, h)
    case = None        # lines after marker CASE<n> belong to case <n+? >
    # A shown line belongs to the case whose message preceded it, i.e.
    # the case bucket is closed by its DONE marker. Lines before the
    # first marker -> CASE1; between markers -> next case; after the
    # last marker -> CASE3 (nothing else posts "visible").
    bucket = 1
    for raw in lines:
        m = MARKER_RE.search(raw)
        if m:
            bucket = min(int(m.group(1)[4:]) + 1, 3)
            continue
        m = SHOWN_RE.search(raw)
        if m:
            x, y, w, h = map(int, m.groups())
            shown_lines.append((bucket, raw.strip(), x, y, w, h))

    # --- assertions ------------------------------------------------------
    def check(name, ok, detail):
        results.append((name, ok, detail))

    s1 = [sl for sl in shown_lines if sl[0] == 1]
    s2 = [sl for sl in shown_lines if sl[0] == 2]
    s3 = [sl for sl in shown_lines if sl[0] == 3]

    check("CASE1 shown line exists", len(s1) >= 1,
          "%d shown line(s)" % len(s1))
    check("CASE3 shown line exists", len(s3) >= 1,
          "%d shown line(s)" % len(s3))

    crash = [sl for sl in shown_lines
             if sl[4] == 6800 and sl[5] == 6540]
    check("CASE1 no 6800x6540 shown line", not crash,
          ("raw: " + crash[0][1]) if crash else "no crash line")

    bad = [sl for sl in shown_lines
           if not (10 <= sl[4] <= WINDOW_W and 10 <= sl[5] <= WINDOW_H)]
    check("all shown lines within 10..%dx10..%d" % (WINDOW_W, WINDOW_H),
          not bad,
          ("raw: " + bad[0][1]) if bad else "%d line(s) ok" % len(shown_lines))

    bad2 = [sl for sl in s2 if sl[4] < 10 or sl[5] < 10]
    check("CASE2 no shown line with W<10 or H<10", not bad2,
          ("%d CASE2 shown line(s), all >=10x10" % len(s2)) if not bad2
          else "raw: " + bad2[0][1])

    # --- summary table ----------------------------------------------------
    print()
    print("%-45s %-6s %s" % ("ASSERTION", "RESULT", "DETAIL"))
    print("-" * 90)
    for name, ok, detail in results:
        print("%-45s %-6s %s" % (name, "PASS" if ok else "FAIL", detail))
    print()
    for sl in shown_lines:
        print("  shown[CASE%d] %s" % (sl[0], sl[1]))
    all_ok = all(ok for _, ok, _ in results)
    print("\n%s" % ("PASS" if all_ok else "FAIL"))
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())