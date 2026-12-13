# FNF Launcher — a Photon app

FNF mod launcher (GameBanana one-click installs, library, analyzer
ratings, Psych launch lifecycle) built as a Photon app on the
`fnf-launcher` workspace's Rust **fnf-core**.

## Architecture (peerless split)

| Layer | Where | Role |
|---|---|---|
| Shell / hosting | **Photon daemon** | Serves this app's static UI at `/apps/fnf/` (token placeholder `__PHOTON_TOKEN__` swapped in by the daemon) |
| App logic | **fnf-core sidecar** (`fnf serve`, loopback HTTP `127.0.0.1:7421`) | SQLite library, sniffing installer, CAS store, engine manager + preflight, resumable downloader, GameBanana/GitHub clients, analyzer, play lifecycle |
| Script glue | `main.as` (AlloyScript) | Thin guard/log only — AlloyScript (ints-only, no objects) is the wrong tool for mod management; logic stays in Rust |
| UI | `index.html` (single file, no build) | Mod grid + badges (co-op/perf/script), GameBanana search/files/install, local-zip import, Play/Analyze/Enable |

The same `index.html` is also served by `fnf serve` itself at
`http://127.0.0.1:7421/` for development without the daemon.
Single source, two names: this app's `index.html` is a **hardlink** to
the master at `fnf-launcher/apps/fnf-web/index.html` (same inode —
edit either path, both update). A symlink does NOT work here:
`serve_app_static` canonicalizes and rejects targets escaping the app
root (verified live 2026-12-12: symlink → 404, hardlink → 200).

## Run

```sh
# 1. fnf-core sidecar (in fnf-launcher/)
cargo run -p fnf-cli -- serve            # :7421, or FNF_LIBRARY/FNF_ENGINES env

# 2. Photon daemon (in photon/)
cargo run -p photon-daemon -- serve      # or scripts/install.sh binary
# open the Photon Console URL → Apps → FNF Launcher
```

Or skip the daemon: open `http://127.0.0.1:7421/` directly (identical UI).

## API (sidecar, loopback)

`GET /api/mods` · `GET /api/engines` · `POST /api/play {slug}` ·
`POST /api/analyze {slug}` · `POST /api/enable|disable {slug}` ·
`POST /api/import {path}` (async job → poll `GET /api/jobs/<id>` for download/install progress) · `POST /api/gb/search {query}` ·
`POST /api/gb/files {mod_id}` · `POST /api/gb/install {mod_id, file_id}`

Play lifecycle: resolve pinned engine → `ldd` preflight (422 +
`missing_libs` on failure) → symlink mod into `<engine>/mods/<slug>` →
write `modsList.txt` → spawn engine binary. Full-engine mods launch
their own pinned binary directly.
