// Remote Companion — the PC-side window for Photon Remote.
// Everything you see lives in index.html / style.css / app.js, served by the
// daemon at /apps/companion/ and opened in a native GTK window by
// `photon remote` (scripts/remote-companion.py). This entrypoint only logs
// a line so the app has a valid AlloyScript program like every other app.
photon.log("remote-companion");
print("Remote Companion: run `photon remote` to open the window and show the pairing QR.");
