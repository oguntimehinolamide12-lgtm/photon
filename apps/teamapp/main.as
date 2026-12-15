// Photon Team — minimal backend for the static web client.
//
// The browser client (index.html + app.js) talks directly to the
// daemon's Photon-native Team API (/api/team/v1/*) using the member
// sessionToken obtained from POST /join. It never uses the master
// token and never calls this script for chat operations.
//
// This entrypoint exists to follow the standard Photon app pattern
// (app.toml entry = "main.as", POST /api/apps/teamapp/run) and to
// offer a dependency-free health/ping action for diagnostics:
//
//   Payload (POST /api/apps/teamapp/run):
//     {"action":"ping"}   -> {ok:true, app:"teamapp", ...}
//     {"action":"health"} -> same as ping
//
// No host privileges are required: the ping branch touches no
// filesystem, network, or session host functions, so it also works
// for a scoped-token (unprivileged) caller.

let payload_text = photon.neon.payload() ?? "";
let req = if (payload_text == "") { {} } else { json_parse(payload_text) };
let action = get(req, "action") ?? "ping";

let out = if (action == "ping" || action == "health") {
    {ok: true, app: "teamapp", action: action, transport: "static client + /api/team/v1"}
} else {
    {error: "unknown action: " + action}
};

json_stringify(out)
