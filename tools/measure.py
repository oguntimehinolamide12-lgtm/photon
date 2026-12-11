#!/usr/bin/env python3
"""Photon measurement harness — the founding contract, executable.

Scenarios:
  S0  daemon only, cold start, idle sampling window.
  S2  daemon + one FakeAgent session alive (blocked mode), whole
      process tree sampled. Agent costs attributed separately:
      report carries daemon-only PSS and daemon+agent tree PSS.

Reports peak PSS (from /proc/<pid>/smaps_rollup), median PSS, and CPU
delta as % of one core. Run N times; the WORST run gates.

Usage:
  python3 tools/measure.py [--scenario s0|s2] [--seconds 5] [--runs 3]
                           [--bin target/debug/photon]
                           [--out docs/acceptance/measure-s0.json]

S1 (browser engine) needs a real browser harness and is measured
separately; S3 (real vendor CLIs) likewise, attributed per-vendor.
"""
import argparse, json, os, statistics, subprocess, sys, tempfile, time, urllib.request, urllib.error

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TICKS = os.sysconf("SC_CLK_TCK")
BASE = "http://127.0.0.1:7420"


def cpu_ticks(pid):
    with open(f"/proc/{pid}/stat") as f:
        parts = f.read().rsplit(")", 1)[1].split()
    return int(parts[11]) + int(parts[12])


def pss_kb(pid):
    with open(f"/proc/{pid}/smaps_rollup") as f:
        for line in f:
            if line.startswith("Pss:"):
                return int(line.split()[1])
    return 0


def tree_pids(root):
    children = {}
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            with open(f"/proc/{name}/stat") as f:
                parts = f.read().rsplit(")", 1)[1].split()
            ppid = int(parts[1])
        except Exception:
            continue
        children.setdefault(ppid, []).append(int(name))
    out, stack = [], [root]
    while stack:
        pid = stack.pop()
        out.append(pid)
        stack.extend(children.get(pid, []))
    return out


def tree_pss_kb(root):
    total = 0
    for pid in tree_pids(root):
        try:
            total += pss_kb(pid)
        except Exception:
            pass
    return total


def req(method, path, token=None, body=None):
    r = urllib.request.Request(BASE + path, method=method)
    if token:
        r.add_header("Authorization", f"Bearer {token}")
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        r.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(r, data=data, timeout=5) as resp:
        return json.loads(resp.read().decode() or "{}")


def wait_health(timeout=10):
    t0 = time.time()
    while time.time() - t0 < timeout:
        try:
            with urllib.request.urlopen(BASE + "/api/health", timeout=1):
                return True
        except Exception:
            time.sleep(0.1)
    return False


def spawn_daemon(binary):
    data = tempfile.mkdtemp(prefix="photon-measure-")
    env = dict(os.environ, PHOTON_DATA_DIR=data)
    proc = subprocess.Popen([binary, "serve"], cwd=ROOT, env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if not wait_health():
        proc.kill()
        raise RuntimeError("daemon did not become healthy")
    token = json.load(open(os.path.join(data, "daemon.json")))["token"]
    return proc, token


def run_s0(binary, seconds):
    proc, _token = spawn_daemon(binary)
    try:
        samples, start_cpu = [], cpu_ticks(proc.pid)
        start = time.time()
        while time.time() - start < seconds:
            samples.append(pss_kb(proc.pid))
            time.sleep(0.25)
        cpu_pct = (cpu_ticks(proc.pid) - start_cpu) / TICKS / seconds * 100
        return {
            "peak_pss_kb": max(samples) if samples else 0,
            "median_pss_kb": int(statistics.median(samples)) if samples else 0,
            "samples": len(samples),
            "cpu_pct_of_one_core": round(cpu_pct, 3),
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()


def run_s2(binary, seconds):
    proc, token = spawn_daemon(binary)
    try:
        session = req("POST", "/api/sessions", token,
                      {"provider": "fake", "cwd": "/tmp", "title": "measure-s2"})
        req("POST", f"/api/sessions/{session['id']}/prompts", token,
            {"text": "measure", "env_mode": "blocked"})
        time.sleep(1.0)  # let the fake agent settle into blocked state
        daemon_samples, tree_samples = [], []
        start_cpu = cpu_ticks(proc.pid)
        start = time.time()
        while time.time() - start < seconds:
            daemon_samples.append(pss_kb(proc.pid))
            tree_samples.append(tree_pss_kb(proc.pid))
            time.sleep(0.25)
        cpu_pct = (cpu_ticks(proc.pid) - start_cpu) / TICKS / seconds * 100
        req("POST", f"/api/sessions/{session['id']}/stop", token)
        return {
            "daemon_peak_pss_kb": max(daemon_samples) if daemon_samples else 0,
            "tree_peak_pss_kb": max(tree_samples) if tree_samples else 0,
            "tree_median_pss_kb": int(statistics.median(tree_samples)) if tree_samples else 0,
            "samples": len(tree_samples),
            "cpu_pct_of_one_core_daemon": round(cpu_pct, 3),
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()


def run_s3(binary, seconds):
    """Daemon + one REAL OpenCode headless session. The daemon tree is
    sampled; OpenCode's pre-existing shared background service (not a
    daemon descendant) is excluded and reported separately as vendor cost."""
    proc, token = spawn_daemon(binary)
    try:
        session = req("POST", "/api/sessions", token,
                      {"provider": "opencode", "cwd": "/tmp", "title": "measure-s3"})
        req("POST", f"/api/sessions/{session['id']}/prompts", token,
            {"text": "Reply with exactly: pong. Do not use any tools."})
        daemon_samples, tree_samples = [], []
        start_cpu = cpu_ticks(proc.pid)
        start = time.time()
        tick = 0
        while time.time() - start < seconds:
            daemon_samples.append(pss_kb(proc.pid))
            pids = tree_pids(proc.pid)
            tree_samples.append(tree_pss_kb(proc.pid))
            tick += 1
            if tick % 8 == 0:
                try:
                    sessions = req("GET", "/api/sessions", token)
                    mine = next((s for s in sessions if s["id"] == session["id"]), {})
                    if mine.get("state") in ("done", "error", "stopped"):
                        break
                except Exception:
                    pass
            if time.time() - start > 2 and len(pids) <= 1:
                break  # agent child exited; session finishing
            time.sleep(0.25)
        elapsed = max(time.time() - start, 0.001)
        cpu_pct = (cpu_ticks(proc.pid) - start_cpu) / TICKS / elapsed * 100
        sessions = req("GET", "/api/sessions", token)
        final = next((s for s in sessions if s["id"] == session["id"]), {})
        return {
            "daemon_peak_pss_kb": max(daemon_samples) if daemon_samples else 0,
            "tree_peak_pss_kb": max(tree_samples) if tree_samples else 0,
            "samples": len(tree_samples),
            "elapsed_s": round(elapsed, 1),
            "final_state": final.get("state"),
            "cpu_pct_of_one_core_daemon": round(cpu_pct, 3),
            "note": "shared opencode background service (pre-existing, not a daemon descendant) excluded; vendor cost",
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()


def run_s1(binary, seconds):
    """Daemon + headless Chromium rendering the Alloy UI (token via fragment)."""
    import shutil
    browser = shutil.which("chromium") or shutil.which("chromium-browser") or shutil.which("google-chrome")
    if not browser:
        return {"error": "no chromium/chrome binary on PATH"}
    proc, token = spawn_daemon(binary)
    profile = tempfile.mkdtemp(prefix="photon-s1-profile-")
    try:
        url = f"{BASE}/#token={token}"
        browser_proc = subprocess.Popen(
            [browser, "--headless=new", "--no-sandbox", "--disable-gpu",
             f"--user-data-dir={profile}",
             f"--virtual-time-budget={int(seconds * 1000)}",
             url],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        daemon_cpu = cpu_ticks(proc.pid)
        start = time.time()
        daemon_samples, tree_samples = [], []
        while time.time() - start < seconds + 5:
            if browser_proc.poll() is not None and tree_samples:
                break
            try:
                daemon_samples.append(pss_kb(proc.pid))
            except Exception:
                pass
            tree_samples.append(tree_pss_kb(proc.pid) + tree_pss_kb(browser_proc.pid))
            time.sleep(0.25)
        cpu_pct = (cpu_ticks(proc.pid) - daemon_cpu) / TICKS / max(seconds, 0.001) * 100
        if browser_proc.poll() is None:
            browser_proc.terminate()
        return {
            "daemon_peak_pss_kb": max(daemon_samples) if daemon_samples else 0,
            "tree_peak_pss_kb": max(tree_samples) if tree_samples else 0,
            "samples": len(tree_samples),
            "cpu_pct_of_one_core_daemon": round(cpu_pct, 3),
            "browser": browser,
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=float, default=5.0)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--bin", default=os.path.join(ROOT, "target/debug/photon"))
    ap.add_argument("--scenario", choices=["s0", "s1", "s2", "s3"], default="s0")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    out = args.out or os.path.join(ROOT, f"docs/acceptance/measure-{args.scenario}.json")

    if not os.path.exists(args.bin):
        print(f"binary not found: {args.bin} (cargo build -p photon-daemon)", file=sys.stderr)
        sys.exit(1)

    if args.scenario == "s0":
        runs = [run_s0(args.bin, args.seconds) for _ in range(args.runs)]
        worst = max(r["peak_pss_kb"] for r in runs)
        report = {
            "scenario": "S0",
            "description": "daemon only, cold start, idle sampling window (debug build unless --bin says otherwise)",
            "seconds_per_run": args.seconds,
            "runs": runs,
            "worst_peak_pss_mb": round(worst / 1024, 2),
            "gate_daemon_pss_mb": 60,
            "pass": (worst / 1024) < 60,
        }
    elif args.scenario == "s1":
        runs = [run_s1(args.bin, args.seconds) for _ in range(args.runs)]
        if any("error" in r for r in runs):
            report = {"scenario": "S1", "description": "daemon + headless Chromium rendering Alloy UI", "runs": runs, "pass": False, "error": "browser unavailable"}
        else:
            worst = max(r["tree_peak_pss_kb"] for r in runs)
            report = {
                "scenario": "S1",
                "description": "daemon + headless Chromium rendering Alloy UI, whole tree sampled (debug daemon build)",
                "seconds_per_run": args.seconds,
                "runs": runs,
                "worst_tree_peak_pss_mb": round(worst / 1024, 2),
                "gate_tree_pss_mb": 600,
                "pass": (worst / 1024) < 600,
            }
    elif args.scenario == "s3":
        runs = [run_s3(args.bin, args.seconds) for _ in range(args.runs)]
        worst = max(r["tree_peak_pss_kb"] for r in runs)
        report = {
            "scenario": "S3",
            "description": "daemon + one real OpenCode headless session, daemon tree sampled (shared opencode service excluded, vendor cost)",
            "seconds_per_run": args.seconds,
            "runs": runs,
            "worst_tree_peak_pss_mb": round(worst / 1024, 2),
            "gate_tree_pss_mb": 600,
            "pass": (worst / 1024) < 600 and all(r.get("final_state") == "done" for r in runs),
        }
    else:
        runs = [run_s2(args.bin, args.seconds) for _ in range(args.runs)]
        worst = max(r["tree_peak_pss_kb"] for r in runs)
        report = {
            "scenario": "S2",
            "description": "daemon + one blocked FakeAgent session alive, whole process tree sampled (debug build)",
            "seconds_per_run": args.seconds,
            "runs": runs,
            "worst_tree_peak_pss_mb": round(worst / 1024, 2),
            "gate_tree_pss_mb": 600,
            "pass": (worst / 1024) < 600,
        }
    report["timestamp"] = int(time.time())
    report["binary"] = args.bin
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w") as f:
        json.dump(report, f, indent=2)
    print(json.dumps(report, indent=2))
    print(f"report written: {out}")
    sys.exit(0 if report["pass"] else 1)


if __name__ == "__main__":
    main()
