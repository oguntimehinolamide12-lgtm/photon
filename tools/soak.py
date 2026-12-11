#!/usr/bin/env python3
"""Photon soak test: daemon + one blocked FakeAgent session, sampled PSS.

Tripwire (from the founding plan): daemon PSS growth < 5 MB over the
window. Exit 1 if exceeded. Usage: python3 tools/soak.py [--seconds 30]
"""
import argparse, json, os, subprocess, sys, tempfile, time, urllib.request, urllib.error

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASE = "http://127.0.0.1:7420"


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


def pss_kb(pid):
    with open(f"/proc/{pid}/smaps_rollup") as f:
        for line in f:
            if line.startswith("Pss:"):
                return int(line.split()[1])
    return 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=float, default=30.0)
    ap.add_argument("--bin", default=os.path.join(ROOT, "target/debug/photon"))
    args = ap.parse_args()

    data = tempfile.mkdtemp(prefix="photon-soak-")
    env = dict(os.environ, PHOTON_DATA_DIR=data)
    proc = subprocess.Popen([args.bin, "serve"], cwd=ROOT, env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.time() + 10
        while time.time() < deadline:
            try:
                req("GET", "/api/health")
                break
            except Exception:
                time.sleep(0.2)
        token = json.load(open(os.path.join(data, "daemon.json")))["token"]
        session = req("POST", "/api/sessions", token,
                      {"provider": "fake", "cwd": "/tmp", "title": "soak"})
        req("POST", f"/api/sessions/{session['id']}/prompts", token,
            {"text": "soak", "env_mode": "blocked"})
        time.sleep(1.0)
        baseline = pss_kb(proc.pid)
        start = time.time()
        peak = baseline
        while time.time() - start < args.seconds:
            peak = max(peak, pss_kb(proc.pid))
            req("GET", f"/api/sessions/{session['id']}/events?after=0", token)
            time.sleep(2.0)
        final = pss_kb(proc.pid)
        growth = peak - baseline
        report = {
            "seconds": args.seconds,
            "baseline_pss_kb": baseline,
            "peak_pss_kb": peak,
            "final_pss_kb": final,
            "growth_kb": growth,
            "tripwire_kb": 5120,
            "pass": growth < 5120,
        }
        print(json.dumps(report, indent=2))
        req("POST", f"/api/sessions/{session['id']}/stop", token)
        sys.exit(0 if report["pass"] else 1)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()


if __name__ == "__main__":
    main()
