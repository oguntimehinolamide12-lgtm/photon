#!/usr/bin/env python3
"""Parser robustness fuzz: random token soup through `alloyscript check`.

Contract: every input exits 0 (parses) or 1 (clean parse error).
Never a panic (101), never a signal (negative return code), never a hang.
"""
import os, random, subprocess, sys, tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target/debug/alloyscript")
SEED = 20261211
CASES = 300

TOKENS = [
    "let", "fn", "if", "else", "while", "for", "in", "return", "true", "false",
    "x", "foo", "print", "len", "42", "0", '"str"', '"esc\\n"', "(", ")", "{", "}",
    "[", "]", "=", "==", "!=", "<", ">", "<=", ">=", "+", "-", "*", "/", "%", "!",
    ",", ";", "// comment\n", "\\", "\n",
]


def main():
    if not os.path.exists(BIN):
        print(f"binary not found: {BIN} (cargo build -p alloyscript-cli)", file=sys.stderr)
        sys.exit(1)
    rng = random.Random(SEED)
    failures = 0
    with tempfile.TemporaryDirectory() as td:
        path = os.path.join(td, "fuzz.as")
        for i in range(CASES):
            n = rng.randint(3, 90)
            source = " ".join(rng.choice(TOKENS) for _ in range(n))
            with open(path, "w") as f:
                f.write(source)
            try:
                r = subprocess.run([BIN, "check", path], capture_output=True,
                                   text=True, timeout=5)
            except subprocess.TimeoutExpired:
                print(f"FAIL case {i}: timeout on {source!r}")
                failures += 1
                continue
            bad = (
                r.returncode not in (0, 1)
                or "panicked" in r.stderr
                or "overflow" in r.stderr
            )
            if bad:
                print(f"FAIL case {i}: rc={r.returncode} source={source!r}")
                print(f"  stderr: {r.stderr.strip()[:200]}")
                failures += 1
    print(f"fuzz: {CASES} cases, seed={SEED}, failures={failures}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
