#!/usr/bin/env python3
"""Photon end-to-end smoke suite.

Spawns the debug daemon on a throwaway data dir and proves, in order:
auth, worktree execution, FakeACP, custom providers, PTY input, host
workflows, app hosting, PC Manager, Neon workflows (CRUD/manual/
webhook/schedule), chunked request decoding, real OpenCode (unless
PHOTON_SKIP_REAL=1), blocked-stop, export/import, orphan sweep +
process reaping, and restart persistence.

Usage: cargo build -p photon-daemon && python3 tests/smoke.py
"""
import json, os, shutil, socket, subprocess, sys, time, urllib.request, urllib.error

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target/debug/photon")
DATA = "/tmp/opencode/photon-smoke-data"
REPO = "/tmp/opencode/photon-smoke-repo"
BASE = "http://127.0.0.1:7420"


def req(method, path, token=None, body=None, raw=False):
    r = urllib.request.Request(BASE + path, method=method)
    if token:
        r.add_header("Authorization", f"Bearer {token}")
    data = None
    if body is not None:
        data = body if raw else json.dumps(body).encode()
        if not raw:
            r.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(r, data=data, timeout=10) as resp:
            text = resp.read().decode()
            return resp.status, (text if raw else json.loads(text or "{}"))
    except urllib.error.HTTPError as e:
        text = e.read().decode()
        return e.code, (text if raw else json.loads(text or "{}"))


def wait_health(proc, timeout=15):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if proc.poll() is not None:
            raise RuntimeError(f"daemon exited early rc={proc.returncode} (log: /tmp/opencode/photon-smoke-daemon.log)")
        try:
            req("GET", "/api/health")
            return
        except Exception:
            time.sleep(0.2)
    raise RuntimeError("daemon did not become healthy")


def start_daemon():
    env = dict(os.environ, PHOTON_DATA_DIR=DATA)
    proc = subprocess.Popen([BIN, "serve"], cwd=ROOT, env=env,
                            stdout=open("/tmp/opencode/photon-smoke-daemon.log", "w"),
                            stderr=subprocess.STDOUT)
    wait_health(proc)
    token = json.load(open(os.path.join(DATA, "daemon.json")))["token"]
    return proc, token


def poll_until(fn, timeout=20, interval=0.3):
    t0 = time.time()
    last = None
    while time.time() - t0 < timeout:
        last = fn()
        if last:
            return last
        time.sleep(interval)
    raise RuntimeError(f"poll timed out; last={last!r}")


def get_session(token, sid):
    _, sessions = req("GET", "/api/sessions", token)
    return next((s for s in sessions if s["id"] == sid), None)


def events_text(token, sid):
    _, events = req("GET", f"/api/sessions/{sid}/events?after=0", token)
    return "\n".join(e["content"] for e in events)


def scan_strays():
    found = set()
    for pid in os.listdir("/proc"):
        if not pid.isdigit():
            continue
        try:
            with open(f"/proc/{pid}/cmdline", "rb") as fh:
                cmd = fh.read().decode(errors="ignore")
        except Exception:
            continue
        if "fake_agent.py" in cmd and "never finishes" in cmd:
            found.add(pid)
    return found


def main():
    for d in (DATA, REPO):
        shutil.rmtree(d, ignore_errors=True)
    os.makedirs(REPO)
    for args in (["git", "init", "-q"], ["git", "config", "user.email", "smoke@photon.test"],
                 ["git", "config", "user.name", "Photon Smoke"]):
        subprocess.run(args, cwd=REPO, check=True)
    open(os.path.join(REPO, "README.md"), "w").write("smoke repo\n")
    subprocess.run(["git", "add", "."], cwd=REPO, check=True)
    subprocess.run(["git", "commit", "-qm", "init"], cwd=REPO, check=True)

    os.makedirs(DATA, exist_ok=True)
    fake_script = os.path.join(ROOT, "tests/fake_agent.py")
    with open(os.path.join(DATA, "providers.toml"), "w") as f:
        f.write(
            '[[providers]]\nid = "fake2"\ndisplay_name = "Fake Two"\ncommand = "python3"\n'
            'kind = "headless"\nargs = ["' + fake_script + '", "{prompt}"]\n\n'
            '[[providers]]\nid = "catpty"\ndisplay_name = "Cat PTY"\ncommand = "cat"\n'
            'kind = "pty"\nargs = []\n'
        )

    proc, token = start_daemon()
    try:
        code, _ = req("GET", "/api/status")
        assert code == 401, f"unauthenticated must be 401, got {code}"
        print("PASS auth: unauthenticated -> 401")

        code, status = req("GET", "/api/v1/status", token)
        assert code == 200 and any(p["id"] == "fake" for p in status["providers"]), status
        print("PASS auth: bearer token -> 200 (v1 route alias)")

        code, session = req("POST", "/api/sessions", token,
                            {"provider": "fake", "cwd": REPO, "title": "wt session", "worktree": True})
        assert code == 201 and session["worktree_path"] and os.path.isdir(session["worktree_path"]), session
        req("POST", f"/api/sessions/{session['id']}/prompts", token, {"text": "hello photon"})
        poll_until(lambda: (lambda s: s if s and s["state"] == "done" else None)(get_session(token, session["id"])))
        assert "received: hello photon" in events_text(token, session["id"])
        print("PASS worktree execution: fake echo streamed to done")

        code, acp = req("POST", "/api/sessions", token, {"provider": "fake-acp", "cwd": REPO, "title": "acp session"})
        assert code == 201, (code, acp)
        req("POST", f"/api/sessions/{acp['id']}/prompts", token, {"text": "hello acp"})
        poll_until(lambda: (lambda s: s if s and s["state"] == "done" else None)(get_session(token, acp["id"])))
        assert "hello from fake acp" in " ".join(events_text(token, acp["id"]).split())
        print("PASS acp: fake-acp handshake + streamed chunks -> done")

        code, custom = req("POST", "/api/sessions", token, {"provider": "fake2", "cwd": REPO, "title": "custom provider"})
        assert code == 201, (code, custom)
        req("POST", f"/api/sessions/{custom['id']}/prompts", token, {"text": "custom works"})
        poll_until(lambda: (lambda s: s if s and s["state"] == "done" else None)(get_session(token, custom["id"])))
        assert "received: custom works" in events_text(token, custom["id"])
        print("PASS custom provider: providers.toml fake2 -> done")

        code, cat = req("POST", "/api/sessions", token, {"provider": "catpty", "cwd": REPO, "title": "cat pty"})
        assert code == 201, (code, cat)
        req("POST", f"/api/sessions/{cat['id']}/prompts", token, {"text": "hello-input"})
        def seen(needle):
            return lambda: True if needle in events_text(token, cat["id"]) else None
        poll_until(seen("hello-input"))
        code, _ = req("POST", f"/api/sessions/{cat['id']}/input", token, {"text": "second-line"})
        assert code == 202, code
        poll_until(seen("second-line"))
        code, stopped_cat = req("POST", f"/api/sessions/{cat['id']}/stop", token)
        assert stopped_cat["state"] == "stopped"
        print("PASS pty input: catpty echoed prompt + interactive line, then stopped")

        with open(os.path.join(ROOT, "examples/workflow.as")) as f:
            workflow_src = f.read()
        code, wf = req("POST", "/api/eval", token, {"source": workflow_src})
        assert code == 200 and "workflow done" in "\n".join(wf.get("output", [])), (code, wf)
        print("PASS host workflow: AlloyScript photon.sessions.* to done")

        code, app_run = req("POST", "/api/apps/hello/run", token, {})
        assert code == 200 and "hello-app workflow done" in "\n".join(app_run.get("output", [])), (code, app_run)
        code, html = req("GET", "/apps/hello/", raw=True)
        assert code == 200 and "<title>hello" in html
        print("PASS app hosting: run + static serving")

        code, pc = req("POST", "/api/apps/pcmgr/run", token, {})
        pc_out = "\n".join(pc.get("output", []))
        assert code == 200 and "pc-manager pass done" in pc_out and "uptime" in pc_out, (code, pc_out[:600])
        print("PASS pc manager: management pass via photon.sys.*")

        # Kyoudai-Lite harness app (AlloyScript loop, fake provider)
        code, harness = req("POST", "/api/apps/harness/run", token, {})
        hout = "\n".join(harness.get("output", []))
        assert code == 200 and "HARNESS PASS" in hout and "ledger verified=true" in hout, (code, hout[:800])
        ledger_text = open("/tmp/photon-harness-ledger.txt").read()
        assert "genesis" in ledger_text and "verdict" in ledger_text, ledger_text[:400]
        print("PASS harness: Kyoudai-Lite loop passed, ledger chained + verified")

        code, wf = req("POST", "/api/workflows", token,
                       {"name": "smoke-wf", "source": "print(photon.neon.payload()); print(photon.sys.info());", "schedule": "manual"})
        assert code == 201, (code, wf)
        wid = wf["id"]
        code, run = req("POST", f"/api/workflows/{wid}/run", token, {"payload": "hello-hook"})
        assert code == 200 and run["status"] == "ok" and "hello-hook" in run["output"], (code, run)
        code, hookrun = req("POST", f"/api/hooks/{wid}", token, "hook-payload-123", raw=False)
        assert code == 200 and "hook-payload-123" in hookrun.get("output", ""), (code, hookrun)
        code, tick = req("POST", "/api/workflows", token,
                         {"name": "smoke-tick", "source": "photon.log(\"tick\");", "schedule": "every 2s"})
        assert code == 201, (code, tick)
        def tick_ran():
            _, runs = req("GET", f"/api/workflows/{tick['id']}/runs", token)
            return runs if runs else None
        poll_until(tick_ran, timeout=12)
        req("DELETE", f"/api/workflows/{tick['id']}", token)
        req("DELETE", f"/api/workflows/{wid}", token)
        print("PASS neon: CRUD + manual/webhook runs + schedule tick")

        payload = json.dumps({"source": "print(40 + 2);"}).encode()
        chunks = [payload[i:i + 7] for i in range(0, len(payload), 7)]
        body = b"".join(b"%x\r\n%s\r\n" % (len(c), c) for c in chunks) + b"0\r\n\r\n"
        sock = socket.create_connection(("127.0.0.1", 7420), timeout=5)
        sock.sendall(b"POST /api/eval HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer " + token.encode()
                     + b"\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n" + body)
        resp = b""
        while True:
            data = sock.recv(4096)
            if not data:
                break
            resp += data
        sock.close()
        assert b"42" in resp, resp[:400]
        print("PASS chunked: chunked POST /api/eval decoded")

        if os.environ.get("PHOTON_SKIP_REAL") != "1":
            realdir = "/tmp/opencode/photon-real-cwd"
            os.makedirs(realdir, exist_ok=True)
            code, real = req("POST", "/api/sessions", token, {"provider": "opencode", "cwd": realdir, "title": "real smoke"})
            assert code == 201, (code, real)
            req("POST", f"/api/sessions/{real['id']}/prompts", token, {"text": "Reply with exactly: pong. Do not use any tools."})
            def real_done():
                s = get_session(token, real["id"])
                return s if s and s["state"] in ("done", "error") else None
            final = poll_until(real_done, timeout=180)
            assert final["state"] == "done" and "pong" in events_text(token, real["id"]).lower()
            print("PASS real opencode: headless session answered pong")
        else:
            print("SKIP real opencode (PHOTON_SKIP_REAL=1)")

        code, blocked = req("POST", "/api/sessions", token, {"provider": "fake", "cwd": REPO, "title": "blocked session"})
        req("POST", f"/api/sessions/{blocked['id']}/prompts", token, {"text": "wait here", "env_mode": "blocked"})
        time.sleep(1.0)
        assert get_session(token, blocked["id"])["state"] == "running"
        code, stopped = req("POST", f"/api/sessions/{blocked['id']}/stop", token)
        assert stopped["state"] == "stopped"
        print("PASS stop: blocked agent killed via process group")

        code, bundle = req("GET", "/api/export", token)
        assert code == 200 and len(bundle["sessions"]) >= 2, (code, bundle.keys())
        code, imp = req("POST", "/api/import", token, bundle)
        assert code == 200 and imp["sessions"] == len(bundle["sessions"]), (code, imp)
        print("PASS export/import: bundle roundtripped")

        pre_strays = scan_strays()
        code, orphan = req("POST", "/api/sessions", token, {"provider": "fake", "cwd": REPO, "title": "orphan session"})
        req("POST", f"/api/sessions/{orphan['id']}/prompts", token, {"text": "never finishes", "env_mode": "blocked"})
        time.sleep(1.0)
        assert get_session(token, orphan["id"])["state"] == "running"
        proc.kill()
        proc.wait(timeout=5)
        proc, token = start_daemon()
        poll_until(lambda: (lambda s: s if s and s["state"] == "error" else None)(get_session(token, orphan["id"])), timeout=10)
        print("PASS orphan sweep: hard-killed session -> error on restart")
        time.sleep(0.5)
        assert scan_strays() <= pre_strays, f"new strays survived: {scan_strays() - pre_strays}"
        print("PASS orphan reaped: no stray blocked agent process after restart")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()

    proc, token2 = start_daemon()
    try:
        assert token2 == token, "token must persist across restarts"
        _, sessions = req("GET", "/api/sessions", token2)
        assert len(sessions) >= 2, sessions
        with open(f"/proc/{proc.pid}/smaps_rollup") as f:
            pss = [l.strip() for l in f if l.startswith("Pss:")][0]
        print(f"PASS persistence: {len(sessions)} sessions survived restart; daemon {pss} (debug build, no agents attached)")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()

    print("SMOKE PASS")


if __name__ == "__main__":
    main()
