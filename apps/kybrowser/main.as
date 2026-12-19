// Kyoudai Browser (Photon manifestation) — built with the Photon
// tool; AlloyScript backend over the daemon's photon.browser.* host
// API (SSRF-guarded fetch/search/render/screenshot). The browser
// surface stays DOM/text-first: no screenshots-to-the-model promise
// here — screenshot is a human viewing mode only.
//
// Actions (POST /api/apps/kybrowser/run):
//   {"action":"ping"}                  -> {ok, app}
//   {"action":"search","query":"..."}  -> {ok, results:[{title,url,snippet,source}]}
//   {"action":"open","url":"..."}      -> {ok, url, text, links:[{title,url}]}
//   {"action":"render","url":"..."}    -> {ok, page:{title,url,text,links}}
//   {"action":"shot","url":"..."}      -> {ok, png:<base64>}

let payload_text = photon.neon.payload() ?? "";
let req = if (payload_text == "") { {} } else { json_parse(payload_text) };
let action = get(req, "action") ?? "ping";

let out = {error: "unknown action: " + action};

if (action == "ping" || action == "health") {
    out = {ok: true, app: "kybrowser", action: action};
} else if (action == "search") {
    let q = get(req, "query") ?? "";
    out = {ok: true, results: photon.browser.search(q)};
} else if (action == "open") {
    let url = get(req, "url") ?? "";
    out = {
        ok: true,
        url: url,
        text: photon.browser.read(url),
        links: photon.browser.links(url),
    };
} else if (action == "render") {
    let url = get(req, "url") ?? "";
    out = {ok: true, page: photon.browser.render(url)};
} else if (action == "shot") {
    let url = get(req, "url") ?? "";
    out = {ok: true, png: photon.browser.screenshot(url)};
}

json_stringify(out)
