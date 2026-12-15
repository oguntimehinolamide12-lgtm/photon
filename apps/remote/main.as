// Photon Remote — AlloyScript entry.
// The app is the static PWA in this folder (index.html + app.js + style.css).
// Pairing, the H.264 stream, input injection and telemetry live in the
// daemon's `remote` module under /api/remote/*; nothing here is needed for
// the UI to work. This action only answers a liveness ping.
//
// POST /api/apps/remote/run  {"action":"ping"} -> {ok, app, version}

let payload_text = photon.neon.payload() ?? "";
let req = if (payload_text == "") { {} } else { json_parse(payload_text) };
let action = get(req, "action") ?? "ping";

let out = if (action == "ping") {
    {ok: true, app: "remote", version: "1.0.0"}
} else {
    {error: "unknown action: " + action}
};

json_stringify(out)
