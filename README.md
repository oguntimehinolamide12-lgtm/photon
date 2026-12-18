![Photon — AlloyScript · Braid Engine](assets/logo-lockup.svg)

[![CI](https://github.com/oguntimehinolamide12-lgtm/photon/actions/workflows/ci.yml/badge.svg)](https://github.com/oguntimehinolamide12-lgtm/photon/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

# Photon — Alloy — AlloyScript

**Photon** is a desktop application framework in the same category as Electron/Tauri — the Rust-native counterpart class: web-tech UI, native shell — rebuilt on the **Braid** architecture: a *thick* Rust daemon core + *thin* web client. Electron ships a fat client (bundled Chromium + Node per app, ~2.5 GB shell in OpenBot's measured case). Photon keeps the heavy lifting in one small Rust process and lends it to any number of thin UIs: a browser tab today (v0), a Tauri window tomorrow (v1 — Tauri being the shell layer, `wry`/OS webview; we borrow the engine, we own the system).

**Alloy** is the first app built on Photon: a lightweight replacement for OpenBot's agent-orchestration core, driving **OpenCode, GitHub Copilot, Claude Code, and Codex** in git worktrees with live session states (working / blocked / done / idle).

**AlloyScript** is our own programming language, named for Alloy. Bootstrap like every serious language (Rust from C++, Go from C): interpreter/compiler written in Rust first; AlloyScript immediately writes Photon **apps, plugins and workflows** (dogfooded through `/api/eval`); growing DSL → general-purpose; self-hosting the Photon core in AlloyScript is the explicit endgame, not day one.

## Quickstart (test-drive it)

```sh
scripts/install.sh                 # builds release, installs photon + alloyscript to ~/.local/bin
photon --version && photon doctor  # sanity: providers detected on PATH
photon serve                       # prints the Photon Console URL — open it (token: data/daemon.json, mode 0600)
alloyscript run examples/loops.as  # the language, standalone
photon new myapp                   # scaffold a new Photon app under apps/
```

**Prerequisites:** Linux, a stable Rust toolchain, `python3`, and `git`.

Apps run inside the daemon: `POST /api/apps/<name>/run` executes the
app's AlloyScript `main.as` with the `photon.*` host API, and
`/apps/<name>/` serves its static UI. See `apps/hello` and
`apps/testdrive` for working examples (testdrive's `real.as` drives a
real OpenCode session — one model call).

## Layout

```
photon/
  crates/
    photon-core/      domain model: providers, sessions, detection (serde)
    alloyscript/      lexer + Pratt parser + tree-walk interpreter (zero deps)
    photon-daemon/    bin `photon`: loopback HTTP daemon + embedded Photon
                      Console reference client + `/api/eval` AlloyScript endpoint
                      (the console proves transport; it is NOT the Alloy app)
    photon-store/     SQLite WAL persistence: sessions + event transcripts
    photon-agent/     execution engine: headless drivers for opencode/
                      copilot/claude/codex + FakeAgent fixture, process-
                      group supervision, OpenCode JSON stream parsing
    photon-protocol/  versioned DTOs + TS types (single source of truth)
    alloyscript-cli/  bin `alloyscript`: run/check/REPL for the language
  tests/              fake_agent.py — deterministic agent fixture
  docs/               measurement contract + guides
```

The blueprint's roadmap crates — `photon-protocol` (versioned DTOs + TS types), `photon-store` (SQLite WAL + migrations), provider drivers (trait + ACP/headless/PTY), the session state machine, and the REPL/CLI — have landed behind the same traits. v0 deliberately starts lean (std HTTP, in-memory store) to prove the memory thesis; the axum API layer replaces the std-HTTP transport behind the same routes.

## Build & run

```sh
cargo test --workspace                 # core + AlloyScript conformance
cargo run -p photon-daemon -- eval 'let fib = fn(x) { if (x < 2) { x } else { fib(x - 1) + fib(x - 2) } }; print(fib(10));'
cargo run -p photon-daemon            # daemon on http://127.0.0.1:7420 — open Alloy in your browser
curl -s http://127.0.0.1:7420/api/status
```

## The founding gate (measurement contract)

No RAM claim counts unless measured: peak anonymous **PSS** (from `/proc`), worst of 3 runs, published artifacts. Scenarios: S0 daemon-only idle 60 s · S1 + browser UI + idle session · S2 + FakeAgent streaming · S3 + real OpenCode (vendor CLI costs attributed separately, never hidden).

Budgets: daemon ≤60 MB PSS · store cache ≤20 MB · interpreter ≤30 MB · browser UI ≤350 MB · **Photon-owned total <600 MB** (OpenBot measured: 3,290 MB). Idle CPU ≤1% of one core. Budgets only tighten across versions.

## Status

- [x] Workspace scaffold: photon-core, alloyscript (interpreter + tests), photon-daemon (`serve`/`eval`, embedded Alloy UI, provider detection for opencode/copilot/claude/codex, session records)
- [x] SQLite store (WAL, migrations) + token auth (0600 `daemon.json`, Bearer, fragment handoff in UI) — live smoke: 401 unauthenticated, sessions survive restart
- [x] Headless provider drivers for all four agents + FakeAgent contract suite (echo/error/blocked-kill, OpenCode JSON parsing); worktree-per-session execution with persisted transcript streaming (polling; WS next)
- [x] Foundation hardening (framework-first, app features frozen): `photon-protocol` crate (versioned DTOs, single source of truth), pure session state machine (`transition()` table-tested), ACP driver behind the `AgentDriver` trait proven against FakeACP fixture (initialize → session/new → prompt streaming), daemon single-instance lock + `photon doctor` + `PHOTON_PORT`, guarded worktree removal (dirty-tree refusal)
- [x] AlloyScript hardening: arrays + indexing, fuel + recursion-depth limits (runaway programs error cleanly, never hang/crash the daemon), `alloyscript` CLI (`run`/`check`/persistent REPL)
- [x] Measurement harness (`tools/measure.py`, S0): **worst-of-3 daemon peak PSS 3.3 MB, 0.0% idle CPU** — artifact in `docs/acceptance/measure-s0.json`
- [x] ACP wired into daemon (`<provider>-acp` dispatch: OpenCode `opencode acp`, Copilot `copilot --acp`, FakeACP fixture proven live end-to-end); PTY driver (`<provider>-pty`, portable-pty) proven by fixture test; SSE event streaming (`/events/stream`, browser EventSource in UI, polling fallback retained)
- [x] Concurrency guard: max 3 simultaneously `running` sessions (`PHOTON_MAX_WORKING`, HTTP 429 beyond)
- [x] AlloyScript growth: assignment expressions (undeclared-name errors), `while`/`for` loops, arrays + indexing; big-stack eval worker (host-language recursion can never overflow the daemon); examples in `examples/`
- [x] Measurement harness S2 (daemon + live agent tree): **worst tree peak PSS 8.0 MB** — artifact in `docs/acceptance/measure-s2.json`
- [x] Publishable-grade foundation: AlloyScript string escapes, frozen `SPEC.md` + crate README/tutorial, 300-case parser fuzz clean (no panics/hangs/signals), release profile (fat LTO, stripped: daemon 2.8 MB, CLI 406 KB), internal deps version-pinned, **`cargo publish --dry-run` passes for `photon-protocol` and `alloyscript`**
- [x] Daemon restart orphan sweep (Running/Blocked sessions from a dead lifetime transition to Error at startup; hard-kill proven in smoke)
- [x] Release-mode S0 measurement: worst peak PSS **2.88 MB**, 0.0% idle CPU (`docs/acceptance/measure-s0.json`)
- [x] **Ready to write apps on:** AlloyScript `photon.*` host API (providers/sessions/sleep, capability-scoped, daemon-injected, documented in SPEC), app hosting (`/apps/<name>/` static + `POST /api/apps/<name>/run`), `photon new <name>` scaffolding, reference app (`apps/hello`) + end-to-end workflow example (`examples/workflow.as`, also driven live in smoke)
- [x] **Real OpenCode proven through the daemon** (headless driver, session answered correctly, transcript persisted) and FakeACP/PTY drivers proven against fixtures
- [x] S1 measurement (daemon + headless Chromium tree): **worst peak PSS 379 MB, PASS** (`docs/acceptance/measure-s1.json`)
- [x] Hardening round: runtime errors carry innermost call context (`in fib(): ...`), daemon restart reaps orphan agent *processes* (pid persisted, pgid kill at startup — hard-kill proven in smoke), export/import endpoints (replace-all bundle roundtrip), HTTP body limit (1 MiB → 413) + read timeouts, multiline REPL, custom providers via `<data>/providers.toml` (any CLI becomes a provider), PTY interactive input endpoint, 30 s soak with **0 KB PSS growth**, S3 real-OpenCode tree measurement (**82.8 MB peak, done**, shared service excluded as vendor cost)
- [x] S3 measurement (real OpenCode): worst tree peak PSS **82.8 MB, PASS** (`docs/acceptance/measure-s3.json`)
- [x] Finish-line round: runtime **statement-level error spans** (`in fib(): division by zero (line 3:5)`), `photon`/`alloyscript --version`, `scripts/install.sh` (release binaries installed + verified on the reference machine), `scripts/publish.sh` (ordered, token-gated), CI workflow (test + fuzz + S0 budget), test-drive app (`apps/testdrive`, deterministic fake-provider workflow proven live through the installed binary; `real.as` variant for a real OpenCode run). SPEC updated to the full v0 surface (try/catch, pipe, ranges, stdlib, host API, deadline)
- [x] Graphics & 3D round: floats + hex literals, records, canvas API (pixels/lines/rects/circles/ellipses/polygons), zero-dependency PNG encoder, mesh primitives + transforms + OBJ/STL export, `try/catch`, pipe operator, ranges, index assignment, stdlib (sin/cos/sqrt/floor/ceil/round/pow/str/code_at/index_of), wall-clock deadline — proven by `examples/pixel/heart.as`, `examples/pixel/anime.as` (programmatic chibi character), `examples/mesh/bot.as` (474-vert robot). Guide: `docs/graphics.md`
- [ ] Remaining (blocked on user accounts/installs, or spike-gated): Copilot/Claude/Codex live smokes (CLIs not installed on the reference machine — adapters are fixture/headless-proven), actual crates.io publishes (needs registry token), Tauri shell spike (measurement-gated; browser path stays)
- [ ] Tauri shell over the same daemon/UI (spike-gated by the measurement contract)
- [ ] AlloyScript growth: lists/records/modules/host capabilities (`photon.*`), then bytecode VM behind the same conformance corpus

## License

MIT — see [LICENSE](LICENSE).
