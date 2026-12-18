# OpenBot on Photon (Electron → Photon port)

The real OpenBot 0.84.0 renderer, **rehosted** on the Photon daemon —
not redrawn. Same UI, same data, no Electron.

## How it works

```
Browser ──GET /apps/openbot/──► Photon daemon (static bundle, byte-safe + CSP)
                                      │
  photon-bridge.js (ours)             │  POST /api/apps/openbot/run
  electron.ipcRenderer stub           │  {channel, args}  (app-scoped token)
        │                             ▼
  photon-preload.js (THEIRS,           main.as bridge dispatch
   verbatim incl. ~430 decoders)  ──►  ├─ photon.sqlite.query (read-only)
        │                              ├─ config preference files
  window.openbot (real API)            └─ (writes: pending, see Limitations)
```

- The preload is OpenBot's own `out/preload/index.cjs` with the single
  `require("electron")` swapped for our shim global — every validating
  decoder runs for real, so shape drift fails loudly instead of
  silently dropping rows.
- `main.as` answers bridge channels with decoder-exact shapes.
  Implemented: the full startup + workspace read path (~55 channels:
  app info/setup/preferences from your real config files, servers,
  agent status/list from `projection_agents`, real routines joined
  with triggers, real conversation pages from
  `projection_thread_messages`, queues/waits/pins empties, connector
  statuses, storage, presence snapshots).
- Events: daemon SSE at `/api/apps/openbot/events/stream` delivers
  `servers:presence` snapshots, full agent `status` events on connect
  and on DB sequence advance.
- Attachments: `openbot-attachment://file/<id>` URLs (stored messages,
  previews) are rewritten by the bridge to
  `/api/apps/openbot/attachment/<id>?token=<scoped>`; the daemon
  serves bytes confined to `~/OpenBot` (parameterized SQL, 401 without
  token). DB content itself is never rewritten.
- Config discovery + schema pin: `photon.openbot.paths()` resolves
  DB/config/home (env overrides `PHOTON_OPENBOT_DB/_CONFIG/_HOME`)
  and the schema version; `main.as` refuses to serve unless the DB
  is at the pinned OpenBot 0.84.0 schema (73). The extractor likewise
  refuses mismatched bundle versions.
- Security: hosted pages receive an **app-scoped token** (derived from
  the master token, accepted only for this app's run/attachment/event
  endpoints — never `/api/eval` or generic host APIs), CSP headers on
  app statics, byte-identical binary serving (no lossy UTF-8), no
  token in stdout.

## Launching

- **Photon Shell (recommended):** `openbot-photon` (desktop launcher
  "OpenBot (Photon)") starts `tools/photon-shell.py` — a native
  GTK/WebKitGTK window hosting this UI. The browser panel is a
  **real embedded WebKit view** overlaid exactly on the panel
  surface: fully interactive (click/type/scroll in-page), no
  screenshots, no Chromium, no Snap (system WebKitGTK library).
  Chat stays usable beside it; tab ownership badges come from the
  same display-state the Electron app used.
- **Browser tab:** `http://127.0.0.1:7420/apps/openbot/` in any
  browser. The panel there shows streamed frames from the daemon's
  WebKit render session (best-effort surface; the Shell is the
  real live browser).

## Regenerate the bundle

The 54 MB renderer bundle is gitignored (upstream PolyForm-Noncommercial
assets; local rehost only). See `UPSTREAM_NOTICE.txt` for attribution; upstream assets are not redistributed in this repository. Regenerate from your installed AppImage:

```
python3 scripts/extract-openbot-bundle.py
photon serve   # then open http://127.0.0.1:7420/apps/openbot/
```

## RAM (measured PSS, this machine)

| Bucket | PSS |
| --- | --- |
| OpenBot Electron tree (idle, another measurement peaked 691 MB) | ~509 MB |
| Electron main process alone | 256 MB |
| Photon daemon serving this app | 29 MB (7.6 MB debug idle in smoke harness) |
| WebKitGTK web process rendering this app (verification harness) | 368 MB |
| Photon agent-browser fetch/search tasks (daemon-only) | ~0 extra |

The renderer itself is most of the cost in any engine; the win is
killing Electron's main/GPU/zygote processes and — for agent browsing —
never launching Chromium at all. `photon.browser.search/fetch/read/links`
(daemon host functions) cover agent research at daemon-only cost;
Brave Search activates when `data/brave.key` (or
`PHOTON_BRAVE_API_KEY`) is present, DuckDuckGo/Mojeek/Bing scraping
otherwise. Live JS rendering escalation (WebKitGTK helper) is the
next step behind the same API.

## Limitations (honest, tracked)

- **Write-back implemented (stopped-app dispatch).**
  `photon.openbot.send(agentId, text, clientMessageId?)` replicates
  OpenBot's `DatabaseCore.dispatch` for a text-only user send:
  receipt-idempotent mailbox enqueue + conversation snapshot-updated
  in one `BEGIN IMMEDIATE` transaction (events, pruning, projections,
  group refresh, usage activity — spec extracted from main-process
  code and proven on backup copies). **Single-writer gate:** the
  daemon refuses writes to the live DB while Electron is running
  (stop OpenBot first; lab copies via `PHOTON_OPENBOT_DB` always
  allowed). Verified: SQL coherence on copies (quick_check, FK,
  FTS MATCH, single retained mailbox event, idempotent replay) and
  a stock Electron 0.84.0 boot against a mutated copy (message
  intact once, delivery picked up `queued→starting`). Text-only:
  attachments/replies/tasks and sends during an active turn are
  rejected visibly, never faked. The Team API path (loopback :38313)
  remains a future alternative — protocol is trivial but no usable
  credential exists on disk (0 persisted sessions).
- Live agent events: presence + full-status events stream on DB
  changes; granular turn/message delta translation
  (`conversation.snapshot-updated` etc.) is partial — views refresh
  on status nudges and navigation, not per-token.
- `openbot-avatar://` / server-logo custom-scheme URLs have no
  endpoint yet (avatars render via seed fallback in most views).
- Cua-driver computer-use is untouched (separate later build).
- Version-locked to OpenBot 0.84.0 / DB schema 73 (enforced at
  runtime); an upstream update requires re-extraction, decoder
  re-verification, and a pin bump.
