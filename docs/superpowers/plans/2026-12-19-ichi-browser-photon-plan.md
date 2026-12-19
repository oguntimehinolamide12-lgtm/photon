# Ichi + Browser: Photon manifestations, MCP linking, manuals — implementation plan

Date: 2026-12-19 (Saturday) · Status: scheduled, starts 10:00
Predecessors: `2026-12-17-smartcal-design.md`, `2026-12-17-smartcal.md`,
`2026-12-17-smartcal-phase2.md` (photon repo). Published already:
`photon`, `alloyscript`, `kyoudai`, `ichi`, `kyoudai-browser`,
`kyoudai-vault`, `kyoudai-cas`, `kyoudai-ledger`, profile README —
all under github.com/oguntimehinolamide12-lgtm.

## Goal

Give **Ichi** (brain) and **Kyoudai Browser** their own manifestations
inside Photon (apps built with Photon + AlloyScript, like SmartCal),
make both **linkable to any AI agent** via MCP servers, ship
**instruction manuals**, and harden the Browser into a lightweight
daily driver. Push every update to its existing public repo.

## Locked decisions (from 2026-12-18 clarifications)

- **Self-update stays bundled with the harness** — no separate
  selfupdate repo; it lives in core Kyoudai (tiered, ledgered,
  CAS-pointer promotion).
- Browser pilot is **not a skill** — it's the tool adapter
  (`BrowserProxyPilot` → `browser_search/open/read/fill/click` tools).
  Skills are Skill Forge `SKILL.md` bundles.
- Ledger is **not a skill** — kernel-owned hash-chained journal
  infrastructure (already its own repo: `kyoudai-ledger`).
- CAS = content-addressed store: blobs named by SHA-256, write-once,
  integrity-verified on read (own repo: `kyoudai-cas`).
- Every major part keeps **its own manifestation**: own repo, own
  manifest (`pyproject.toml`), own README/manual.
- Out of scope tomorrow: fnf-launcher and openbot-tui (owner says not
  ready yet — do not publish), Dyad app (separate track, already done).

## Schedule — Saturday 2026-12-19

| Time | Block |
| --- | --- |
| 10:00–10:15 | Kickoff: restart Photon daemon (`photon serve` from photon root), re-clone/verify staging copies (below), confirm gh account/scopes |
| 10:15–11:45 | **Block A — Ichi MCP server** (ichi repo) |
| 11:45–12:00 | Break |
| 12:00–13:30 | **Block B — Browser MCP + daily-driver upgrades** (kyoudai-browser repo) |
| 13:30–14:15 | Lunch |
| 14:15–15:45 | **Block C — Photon Ichi app** (`photon/apps/ichi`) |
| 15:45–16:00 | Break |
| 16:00–17:30 | **Block D — Photon KyBrowser app** (`photon/apps/kybrowser`) |
| 17:30–18:15 | **Block E — Instruction manuals** (ichi + browser `MANUAL.md`, README links) |
| 18:15–18:45 | **Block F — Push + verify everything**, pin reminder, retro notes |
| 18:45+ | Buffer / overflow to Sunday morning — never borrow into the evening |

Slippage rule: if a block slips >30 min, drop its stretch items
(kept in each block below) and protect Block F.

## Block A — Ichi MCP server (`ichi` repo)

- [ ] Add `ichi/mcp_server.py`: stdlib-only MCP stdio server
      (JSON-RPC 2.0 newline framing; `initialize` →
      protocolVersion `2024-11-05`, `tools/list`, `tools/call`, `ping`;
      unknown methods → `-32601`). State dir from `--state-dir` arg or
      `ICHI_STATE_DIR` env (default `./data`).
- [ ] Tools wrapping `IchiStore`: `ichi_remember` (text, kind, tags,
      entities, pinned), `ichi_recall` (query, limit), `ichi_link`
      (from_id, to_id, relation, weight), `ichi_list` (kind, tag),
      `ichi_get` (entry_id), `ichi_pin` (entry_id, pinned),
      `ichi_forget` (entry_id), `ichi_stats` (custody + counts).
      Results as MCP `content: [{type:"text", text: <JSON>}]`;
      errors → `isError: true`, never crash the server loop.
- [ ] `pyproject.toml`: `[project.scripts] ichi-mcp = "ichi.mcp_server:main"`.
- [ ] Tests: `tests/test_mcp_server.py` — subprocess stdio round-trip
      (initialize → tools/list contains all 8 → remember → recall finds
      it → stats). Existing 32 tests must stay green.
- [ ] Commit + push ichi repo; update its README (MCP section + link to MANUAL).

## Block B — Browser MCP + daily-driver upgrades (`kyoudai-browser` repo)

- [ ] Add `mcp_server.py`: stdio MCP server wrapping
      `BrowserProxyPilot` (base URL from `KYOUDAI_BROWSER_URL`, default
      `http://127.0.0.1:7613`). Tools: `browser_search`, `browser_open`,
      `browser_read`, `browser_fill`, `browser_click` (via pilot
      `dispatch`), plus `browser_lease` (acquire/release/takeover).
      Structure as `handle_request(obj, pilot)` + `main()` loop so
      tests inject a fake pilot — no live server needed in unit tests.
- [ ] Tests: `tests/test_mcp_server.py` with a stub pilot (tools/list
      shape, dispatch passthrough, error envelope). Existing 11 pilot
      tests + server smoke (`curl /browser/index.html` → 200) stay green.
- [ ] Daily-driver audit of `app.js`/`index.html` (bookmarks, history,
      reader, session restore already exist — verify each works), then
      implement only what's missing from this list:
      keyboard shortcuts (`Ctrl/Cmd+T` new tab, `Ctrl/Cmd+W` close,
      `Ctrl/Cmd+L` omnibox focus, `Alt+←/→` back/forward history),
      omnibox URL-vs-search handling, per-tab back/forward stacks,
      loading progress affordance, focus-visible rings throughout.
      Keep it dependency-free and lightweight — no framework, no build step.
- [ ] `pyproject.toml`: `[project.scripts] kyoudai-browser-mcp = "mcp_server:main"`.
- [ ] Screenshot-verify the UI (desktop + narrow) via headless Chromium
      against `python3 server.py` (port 7613).
- [ ] Commit + push kyoudai-browser repo.

## Block C — Photon Ichi app (`photon/apps/ichi`)

Built with the Photon tool + AlloyScript (tools unchanged), following
the SmartCal pattern: `app.toml` (`trusted = true` — needed for
`photon.fs.write`), `index.html`, `style.css`, `app.js`, `main.as`.

- [ ] `main.as` actions: `ping`, `load` (read `apps/ichi/brain.json`
      via `photon.fs.read`; missing/corrupt → empty brain, never error),
      `save` (validate via `json_parse`, write via `photon.fs.write`).
      Brain format = Ichi's own: `{entries:[…], links:[…]}` with entry
      fields `id,text,kind,tags,entities,created_ms,updated_ms,source,pinned,redactions`
      and link fields `from,to,relation,weight` — interop with the
      Python store by construction. NOTE: `fs.*` paths are relative to
      the daemon cwd, so the daemon must be launched from the photon
      root (documented launch method); surface a clear error otherwise.
- [ ] UI (`app.js`): remember composer (text/kind/tags), recall search
      with ranked results, entries grouped by kind with pin/forget,
      link mode (pick source entry → relation → target entry),
      custody/stats line. State syncs: load from daemon on open →
      edit locally → debounced `save`. localStorage mirror as fallback
      if the daemon file is unreachable. Secret-shaped text is redacted
      client-side before save (mirror Python `_redact` semantics:
      `sk-…`, `Bearer …`, `api_key=…`).
- [ ] Verify on an isolated daemon (`PHOTON_PORT=7437` +
      `PHOTON_DATA_DIR=/tmp/...`): curl `ping`/`load`/`save` round-trip,
      then headless-Chromium pass (remember → reload → persists via
      daemon file; recall ranks; link persists). Zero console errors.
- [ ] Stretch (drop first if slipping): entry merge/dedupe hints,
      export/import brain JSON file download/upload.

## Block D — Photon KyBrowser app (`photon/apps/kybrowser`)

Built with Photon + AlloyScript (`trusted = false`, scoped token):
the daemon's `photon.browser.*` host API is the engine.

- [ ] `main.as` actions: `ping`, `open` (url → `photon.browser.read`
      text **and** `photon.browser.links`, returned together),
      `search` (→ `photon.browser.search`), `render` (→
      `photon.browser.render`), `shot` (→ `photon.browser.screenshot`
      base64). All host calls are SSRF-guarded daemon-side; surface
      their errors verbatim in the UI status line.
- [ ] UI: tabs (localStorage-persisted), omnibox (URL-or-search),
      per-tab back/forward, reader pane (title/text/links, links
      clickable into the tab), search-results pane, screenshot view,
      bookmarks in localStorage, daily-driver shortcuts (same set as
      Block B). Paper/ink visual language consistent with SmartCal.
- [ ] Verify on the isolated daemon + headless Chromium:
      search → open result → reader text renders; screenshot returns an
      image; blocked private URL surfaces a clean error. Zero console errors.
- [ ] Stretch: in-page find, tab groups — only if Block B's audit left
      time; daily-driver feel beats feature count.

## Block E — Instruction manuals

- [ ] `ichi/MANUAL.md`: concept (entries/links/graph), install,
      Python API table, **MCP setup for every major client** (Claude
      Code `.mcp.json`, Codex `config.toml` `[mcp_servers]`, OpenCode
      `opencode.json` `"mcp"` block, generic MCP client JSON — all
      pointing at `ichi-mcp`), tools reference, Photon app usage,
      custody/encryption notes, safety (redaction, never commit
      `data/`), troubleshooting (locked store, state-dir per client).
- [ ] `kyoudai-browser/MANUAL.md`: same structure — server run book,
      pilot/MCP tools reference, client configs (`kyoudai-browser-mcp`),
      Photon KyBrowser usage, lease/takeover etiquette, SSRF/egress
      model, daily-driver shortcuts list.
- [ ] Link manuals from both READMEs (and one line from core
      `kyoudai` README pointing at Ichi/Browser manuals).
- [ ] Proofread for accuracy against the shipped code (every command
      and tool name must exist).

## Block F — Push + verify

- [ ] Push: `ichi`, `kyoudai-browser`, `photon` (from the published
      clone — see Context), `kyoudai` (README manual links only, if touched).
- [ ] Verify: `gh repo view` per repo (pushedAt newer, license MIT),
      raw-file spot checks (manuals render, MCP files present),
      CI status on photon.
- [ ] Remind owner: manual pinning (no API exists) — profile →
      Customize your pins → Photon, AlloyScript, Kyoudai, Ichi
      (+ Browser/Vault/CAS/Ledger as slots allow).
- [ ] Retro: append 5-line outcome note to this plan file.

## Context for whoever executes (read first)

- GitHub account: `oguntimehinolamide12-lgtm` (gh active, scopes
  include `repo`, `workflow`, `user`). Manual pinning is UI-only.
- Published repos (all MIT, topics set): `photon`, `alloyscript`,
  `kyoudai`, `ichi`, `kyoudai-browser`, `kyoudai-vault`, `kyoudai-cas`,
  `kyoudai-ledger`, `oguntimehinolamide12-lgtm` (profile).
- Working copies: originals (dev trees, do not push from these):
  `~/Documents/Default Project/photon` (has uncommitted WIP incl.
  main.rs + untracked t7 files — leave untouched),
  `~/Documents/Default Project/kyoudai` (live tree with `data/`).
  Published clones (push from these; re-clone from GitHub if `/tmp`
  was cleaned): `/tmp/photon-public`, `/tmp/kyoudai-public`,
  `/tmp/ichi-public`, `/tmp/kyoudai-browser-public`,
  `/tmp/kyoudai-vault-public`, `/tmp/kyoudai-cas-public`,
  `/tmp/kyoudai-ledger-public`, `/tmp/alloyscript-public`.
- Photon daemon: not running (killed by restart 2026-12-18). Start
  with `photon serve` **from the photon root** (fs paths in Block C
  are relative to it). Default port 7420; use 7437 + temp data dir
  for isolated tests.
- Dyad (separate track, done): app at `~/dyad-apps/smartcal`,
  binary at `~/Downloads/Dyad-1.26.0-x86_64.AppImage`.
- Excluded tomorrow: fnf-launcher, openbot-tui (owner: not ready),
  sculta (upstream is another author's project).

## Definition of done

- [ ] `ichi-mcp` answers initialize/tools-list/tools-call over stdio;
      8 tools; tests green; pushed.
- [ ] `kyoudai-browser-mcp` answers the same for browser tools with a
      stub pilot in tests; real-server smoke green; pushed.
- [ ] Photon Ichi app: remember/recall/link/pin/forget persist via
      daemon brain file across reload; verified in Chromium.
- [ ] Photon KyBrowser: search/open/read/render/screenshot work
      through `photon.browser.*`; tabs/bookmarks persist; verified.
- [ ] Both manuals published and linked; every documented command/tool
      exists in the shipped code.
- [ ] All touched repos pushed and verified (license/topics/CI where applicable).

## Retro (2026-12-19, executed ahead of schedule same-day)

All blocks A-F completed: ichi-mcp + browser MCP servers shipped and
tested (39 ichi tests, 19 browser tests incl. live shortcut
verification); Photon Ichi app persists its brain to
apps/ichi/brain.json via trusted fs.write (curl round-trip + Chromium
remember/recall/reload verified); Photon KyBrowser opens real pages
through photon.browser.read (example.com verified in Chromium);
manuals published; all repos pushed. Notes: Chromium reserves
Ctrl+T/W at chrome level — Alt+T/W twins ship alongside; the plan
file itself lives in the original photon working tree, copied here
for the record. Manual pinning remains the owner's 30-second step.
