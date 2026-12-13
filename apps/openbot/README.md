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
  `servers:presence` snapshots and DB-sequence heartbeats.
- Security: hosted pages receive an **app-scoped token** (derived from
  the master token, accepted only for this app's run/attachment/event
  endpoints — never `/api/eval` or generic host APIs), CSP headers on
  app statics, byte-identical binary serving (no lossy UTF-8), no
  token in stdout.

## Regenerate the bundle

The 54 MB renderer bundle is gitignored (upstream PolyForm-Noncommercial
assets; local rehost only). Regenerate from your installed AppImage:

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

- **Write-back not yet implemented.** DB analysis proved direct-SQL
  writes are coherent only with OpenBot stopped (event-sourced
  dispatch: receipt + events + projections atomically), or via
  OpenBot's own Team API (loopback :38313, keypair/session auth —
  replication spike pending). Sending messages from the port is the
  next gate; until then the port is a faithful read mirror.
- Attachment/custom-scheme URLs (`openbot-attachment://…`,
  `openbot-avatar://…`) in stored messages are not yet rewritten to
  Photon routes — affected previews render broken until the
  attachment endpoint lands.
- Live agent events beyond presence/sequence heartbeats are not yet
  translated; refresh shows current DB state, streaming updates are
  partial.
- Cua-driver computer-use is untouched (separate later build).
- Hardcoded local paths (`~/.config/OpenBot/...`) in `main.as` —
  single-machine port, config discovery is future work.
- Version-locked to OpenBot 0.84.0 / DB schema 73; an upstream update
  requires re-extraction and decoder re-verification.
