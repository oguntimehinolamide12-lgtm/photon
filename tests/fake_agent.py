#!/usr/bin/env python3
"""FakeAgent — deterministic stand-in for a coding-agent CLI.

Used by the Photon provider contract tests and live smokes so the
execution engine gets exercised end-to-end without any vendor CLI.

Usage: fake_agent.py <prompt...>
Env:   FAKE_AGENT_MODE = echo (default) | blocked | error
"""
import os
import sys
import time


def main() -> int:
    prompt = " ".join(sys.argv[1:])
    mode = os.environ.get("FAKE_AGENT_MODE", "echo")
    if mode == "error":
        print("fake-agent: about to fail", flush=True)
        print("fake-agent exploded", file=sys.stderr, flush=True)
        return 3
    print(f"fake-agent: received: {prompt}", flush=True)
    if mode == "blocked":
        print("fake-agent: waiting for input", flush=True)
        while True:
            time.sleep(0.2)
    time.sleep(0.15)
    print("fake-agent: working...", flush=True)
    time.sleep(0.15)
    print(f"fake-agent: done: {prompt}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
