![Photon](assets/logo-lockup.svg)

[![CI](https://github.com/oguntimehinolamide12-lgtm/photon/actions/workflows/ci.yml/badge.svg)](https://github.com/oguntimehinolamide12-lgtm/photon/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

# Photon

Photon is a desktop application framework written in Rust. One daemon handles app state, agent sessions, storage and scripts, and thin web UIs attach to it. A browser tab is the first shell; a Tauri window is planned.

The repo also contains **AlloyScript**, a small scripting language for Photon apps, plugins and workflows, with its own parser, interpreter and CLI written in Rust.

**Alloy** is the first app built on Photon. It runs coding agents (OpenCode, GitHub Copilot, Claude Code, Codex) in git worktrees and shows their state: working, blocked, done or idle.

## Quickstart

```sh
scripts/install.sh                  # builds release, installs photon + alloyscript to ~/.local/bin
photon --version && photon doctor   # check providers on PATH
photon serve                        # prints the Photon Console URL (token: data/daemon.json, mode 0600)
alloyscript run examples/loops.as   # run AlloyScript on its own
photon new myapp                    # scaffold an app under apps/
```

Requires Linux, a stable Rust toolchain, `python3` and `git`.

Apps run inside the daemon: `POST /api/apps/<name>/run` runs the app's `main.as` with the `photon.*` host API, and `/apps/<name>/` serves its static UI. See `apps/hello` and `apps/testdrive` for working examples.

## Layout

```
photon/
  crates/
    photon-core/      domain model: providers, sessions, detection
    alloyscript/      lexer, Pratt parser, tree-walk interpreter (zero deps)
    photon-daemon/    `photon` binary: loopback HTTP daemon, embedded console,
                      `/api/eval` endpoint for AlloyScript
    photon-store/     SQLite WAL persistence for sessions and transcripts
    photon-agent/     headless drivers for opencode, copilot, claude, codex
                      plus FakeAgent fixture and process supervision
    photon-protocol/  versioned DTOs and TS types
    alloyscript-cli/  `alloyscript` binary: run, check, REPL
  tests/              fake_agent.py, a deterministic agent fixture
  docs/               measurement contract and guides
```

## Build and run

```sh
cargo test --workspace
cargo run -p photon-daemon -- eval 'let fib = fn(x) { if (x < 2) { x } else { fib(x - 1) + fib(x - 2) } }; print(fib(10));'
cargo run -p photon-daemon          # daemon on http://127.0.0.1:7420
curl -s http://127.0.0.1:7420/api/status
```

## Measurements

Numbers come from `tools/measure.py`; raw results are in `docs/acceptance/`. Peak memory is measured as PSS from `/proc`, worst of three runs.

- S0, daemon idle: 2.88 MB peak PSS, 0.0% idle CPU
- S1, daemon plus headless Chromium UI: 379 MB peak PSS
- S2, daemon plus agent tree: 8.0 MB peak PSS
- S3, daemon plus real OpenCode: 82.8 MB peak PSS

Targets: under 600 MB total for the Photon-owned part, under 1% idle CPU, and no budget regressions between versions.

## Status

Working:
- daemon, SQLite store, token auth and SSE events
- AlloyScript parser, interpreter, CLI and a 300-case parser fuzz run
- headless, ACP and PTY provider drivers, proven against fixtures and live OpenCode
- session state machine, orphan cleanup, concurrency limit, app hosting and scaffolding
- release profile: daemon 2.8 MB, CLI 406 KB

Not done yet:
- live smoke runs for Copilot, Claude Code and Codex (CLIs not installed on the dev machine)
- crates.io publish (needs a registry token)
- Tauri shell spike
- bytecode VM and more AlloyScript features (lists, records, modules)

See `docs/` for guides and `docs/acceptance/` for the raw measurement files.

## How this was built

I build with AI coding agents. A model drafts code and commit messages; I review the result, fix what is broken, run the tests and measurements, and decide what ships. The public history is squashed because the repo was published after the first working version.

## License

MIT. See [LICENSE](LICENSE).
