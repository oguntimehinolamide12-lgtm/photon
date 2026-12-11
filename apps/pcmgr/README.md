# PC Manager

The first real Photon app: an autonomous PC-management pass written in
AlloyScript, executing inside the daemon via the `photon.*` host API
(`sys.info/exec`, `fs.read/write`, `sessions.*`, `notify`,
`window.open_url/widget`).

Run it: open `/apps/pcmgr/` from the Photon Console and press
**Run management pass**, or `POST /api/apps/pcmgr/run`. Edit `main.as`
to extend the pass — it is plain AlloyScript, reviewed by you before
it runs. Host calls are capability-scoped to the daemon's list; shell
execution is time-bounded (30s) per call.
