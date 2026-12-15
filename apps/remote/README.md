# Photon Remote

Live full-desktop remote control for the PC from a phone, over the tailnet,
as a Photon app. The backend is the daemon's `remote` module
(`crates/photon-daemon/src/remote.rs`); this folder is the PWA it serves.

- **Video**: X11 → GStreamer (`ximagesrc` → VAAPI or x264) → H.264 Annex-B
  access units → WebSocket (`/api/remote/ws`) → WebCodecs `VideoDecoder`.
  One shared capture pipeline for all connected clients (max 3).
- **Input**: JSON over the same WebSocket → `xdotool` (relative/absolute
  pointer, clicks, drag, two-finger scroll, key combos, IME text).
- **Pairing**: one-time code from the PC → `POST /api/remote/pair` → device
  token in an `HttpOnly; Secure; SameSite=Strict` cookie (`photon_remote`),
  stored hashed in `data/remote-devices.json` (0600). No master token ever
  reaches the page.
- **PC monitor** (`This PC` tab): CPU/GPU/NVMe temps, loads, RAM, network
  rates, top programs by CPU — read from `/proc`, hwmon and sysfs by
  `GET /api/remote/stat`.

## Use it

1. On the PC, run `photon remote`. It prints a terminal QR and opens the
   **Remote Companion** window (`apps/companion/`, desktop launcher
   "Photon Remote Companion"). If tailnet HTTPS isn't proxying the daemon
   port yet, the window offers a one-click **Enable tailnet HTTPS** button.
2. Point the phone camera at the QR code. It opens
   `https://<pc>.<tailnet>.ts.net/apps/remote/#code=ABC123`; the PWA pairs
   itself with that code and goes straight to the live desktop — nothing to
   type. A code learned from a link skips the install screen too.
3. The companion window shows the live stream (phones connected, fps, Mbps,
   capture pipeline) and the paired phones, each with a two-step **Revoke**
   that also drops its open stream. The code rotates after every pairing and
   expires after 10 minutes (the window auto-refreshes it); 8 wrong tries
   lock pairing for a minute. `photon remote --no-window` prints the code and
   QR in the terminal only.
4. In **Settings** pick capture (`xdamage`/`poll`), encoder (`auto`,
   `vaapi-ihd`, `x264`; unavailable ones are greyed with the reason),
   quality (540/720/768), fps (30/60/on change) and latency. Changes restart
   the pipeline live.

## Controls

| Mode | Gesture |
| --- | --- |
| Trackpad (default) | The whole screen is the pad: drag = relative move, tap = click, double-tap = double click, long-press = right click, two fingers = scroll |
| Direct | Tap = click at that spot, tap-then-tap = double click, drag = button-1 drag, pinch = zoom (CSS transform on the canvas, Reset zoom button) |
| Keys | Sticky Ctrl/Alt/Shift/Super latch onto the next key bar press (Tab, Esc, Enter, Backspace) |
| Typing | Keyboard button opens the composer; the phone IME types into the PC, Send types the text and presses Return |

## Preview mode

`?screen=<key>` opens the original design preview (canvas-drawn demo desktop,
mock readings, labelled **Demo**): `pair|install|connect|trackpad|direct|keyboard|landscape|pc|diagnostics|settings|reconnect|offline-pc|offline-daemon`.
On a real phone the preview dock is hidden; preview links are only for
design/screenshot work.

## Files

- `app.js` — UI, WebSocket transport, WebCodecs decoder, input, telemetry.
- `style.css` — palette in CSS variables at the top (warm charcoal, copper
  `#e59b6f`, dusty teal `#8fb8b0`).
- `index.html`, `manifest.json`, `icon-*.png` — app shell / PWA install.
- `sw.js` — network-first shell cache; `/api/*` is never cached.
- `main.as` — trivial `ping` action (the UI does not depend on it).

The PC companion lives in `apps/companion/` (UI) and
`scripts/remote-companion.py` (the GTK/WebKit window `photon remote` opens).
