# OpenCode GUI — Photon port

The OpenCode desktop workflow (parallel sessions, live chat stream,
stop control, provider/model awareness) rebuilt as a Photon app:
static page + daemon session APIs + SSE. No Electron/Chromium shell —
the daemon serving it is ~3 MB PSS.

## Run

```
photon serve
# open http://127.0.0.1:7420/apps/opencode/
```

Sessions run through Photon's existing drivers (`opencode` headless,
`opencode-acp`, `opencode-pty`, plus Copilot/Claude/Codex drivers).
The model catalog panel calls the app backend (`main.as`,
`action:"models"`), which reads your local OpenCode server's
`service.json` at call time and lists its LLM models.

RAM: compare OpenCode Desktop (Electron) vs this page in any browser
plus the Photon daemon (`grep PSS /proc/<daemon-pid>/smaps_rollup`).
