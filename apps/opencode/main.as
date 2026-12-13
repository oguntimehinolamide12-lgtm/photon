// OpenCode GUI (Photon port) — backend actions for the web frontend.
// The frontend (index.html) talks to the daemon's session APIs
// directly (create/prompt/stop/events/SSE). This script backs the
// panels the daemon API does not cover: the OpenCode model catalog.
//
// Payload (POST /api/apps/opencode/run):
//   {"action":"ping"}    -> {providers, sessions} summary
//   {"action":"models"}  -> slim OpenCode catalog [{id, provider}, ...]
//                           fetched from the local OpenCode server
//                           (service.json credentials, read at call time)

let payload_text = photon.neon.payload() ?? "";
let req = if (payload_text == "") { {} } else { json_parse(payload_text) };
let action = get(req, "action") ?? "ping";

let out = if (action == "models") {
    // In-daemon catalog fetch (credentials never enter argv/scripts).
    photon.opencode.catalog()
} else if (action == "ping") {
    {providers: photon.providers(), sessions: photon.sessions.list()}
} else {
    {error: "unknown action: " + action}
};

json_stringify(out)
