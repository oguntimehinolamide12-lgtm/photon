# Remote Companion

The PC-side window for **Photon Remote**. It shows a scannable QR code, a
pairing code with a 10-minute countdown, the live-stream status (phones
connected, fps, Mbps, capture pipeline), the paired-phone list with
two-step revoke, and a one-click **Enable tailnet HTTPS** button when
`tailscale serve` isn't proxying the daemon yet.

```
photon remote            # prints the terminal QR and opens this window
photon remote --no-qr    # window only (used by the desktop launcher)
photon remote --no-window   # terminal only (SSH, headless)
```

Scan the QR with the phone camera: it opens
`https://<tailnet>/apps/remote/#code=<CODE>` in Chrome, the PWA pairs
itself and starts streaming — nothing to type on the phone.

- Window: `scripts/remote-companion.py` (GTK3 + WebKit2 4.1), installed to
  `~/.local/share/photon/remote-companion.py` by `scripts/install.sh`.
- Desktop entry: `apps/companion/photon-remote.desktop` (installed to
  `~/.local/share/applications/`), icon: `apps/companion/icon.svg`.
- This app is `trusted = true`, so the daemon injects the master token
  into `index.html` / `app.js` for the local companion window. It is only
  served on loopback (`host_allowed` rejects other Host headers) — the
  phone never loads this app.

## HTTP API used (master token, loopback)

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/api/remote/pairing` | live code, expiry, pair URL, QR SVG, tailnet host, serve state |
| POST | `/api/remote/pairing/rotate` | fresh code (same shape) |
| GET | `/api/remote/devices` | paired phones + `streaming` flag + live client count |
| POST | `/api/remote/devices/remove` | `{id}` → revoke device and close its sockets |
| POST | `/api/remote/serve` | run `tailscale serve --bg <port>` if not already proxying |
| GET | `/api/remote/stat` | `stream.frames` / `stream.bytes` / `stream.pipeline` for fps + Mbps |
