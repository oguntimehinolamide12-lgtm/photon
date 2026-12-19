// Ichi — Photon manifestation of the Kyoudai brain store.
// Built with the Photon tool; AlloyScript backend persists the brain
// to apps/ichi/brain.json via photon.fs (trusted app), in exactly the
// Python IchiStore shape: {"entries":[...], "links":[...]}.
// The daemon must be launched from the photon root so the relative
// brain path resolves (documented launch method).
//
// Actions (POST /api/apps/ichi/run, body via photon.neon.payload()):
//   {"action":"ping"}                       -> {ok, app, brainPath}
//   {"action":"load"}                       -> {ok, exists, entries, links}
//   {"action":"save","brain":{...}}         -> {ok, brainPath, entries, links}

let BRAIN_PATH = "apps/ichi/brain.json";

let payload_text = photon.neon.payload() ?? "";
let req = if (payload_text == "") { {} } else { json_parse(payload_text) };
let action = get(req, "action") ?? "ping";

let out = {error: "unknown action: " + action};

if (action == "ping" || action == "health") {
    out = {ok: true, app: "ichi", action: action, brainPath: BRAIN_PATH};
} else if (action == "load") {
    try {
        let raw = photon.fs.read(BRAIN_PATH);
        let parsed = json_parse(raw);
        out = {
            ok: true,
            exists: true,
            entries: get(parsed, "entries") ?? [],
            links: get(parsed, "links") ?? [],
        };
    } catch (e) {
        out = {ok: true, exists: false, entries: [], links: []};
    }
} else if (action == "save") {
    try {
        let brain = get(req, "brain") ?? {};
        let entries = get(brain, "entries") ?? [];
        let links = get(brain, "links") ?? [];
        photon.fs.write(BRAIN_PATH, json_stringify({entries: entries, links: links}));
        out = {
            ok: true,
            brainPath: BRAIN_PATH,
            entries: len(entries),
            links: len(links),
        };
    } catch (e) {
        out = {
            ok: false,
            error: "save failed (is the daemon running from the photon root?): " + e,
        };
    }
}

json_stringify(out)
