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
    let svc = json_parse(photon.fs.read("/home/ola/.local/state/opencode/service.json"));
    let auth = base64_encode("opencode:" + svc.password);
    let raw = photon.sys.exec(
        "curl -s -m 15 -H 'Authorization: Basic " + auth + "' '" + svc.url + "/api/model'"
    );
    let parsed = json_parse(raw);
    let models = if (type(parsed) == "ARRAY") { parsed } else { get(parsed, "data") ?? [] };
    map(models, fn(m) {
        let id = get(m, "modelID") ?? get(m, "id") ?? "?";
        {id: id, provider: get(m, "providerID") ?? "?"}
    })
} else if (action == "ping") {
    {providers: photon.providers(), sessions: photon.sessions.list()}
} else {
    {error: "unknown action: " + action}
};

json_stringify(out)
