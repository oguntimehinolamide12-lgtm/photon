# widget — floating Photon widget (proof of concept)

Open `/apps/widget/` in Chromium/Chrome and click **Pop out widget**:
a live agent-status panel floats over every other app via Document
Picture-in-Picture, updating from the daemon every 1.5 s.

Honest scope: true native overlays (always-on-top frameless windows,
click-through, tray) arrive with the Tauri shell — on this machine's
X11 session those work fully; on Wayland they are compositor-gated.
This PiP widget is the browser-mode proof that the *app model*
(daemon-fed live widget) works today.
