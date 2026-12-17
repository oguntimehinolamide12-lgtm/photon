// SmartCal — AlloyScript backend for the SmartCal Photon app.
// Built with the Photon tool; this app's logic lives here, the tool is
// unchanged. The browser UI owns event storage (localStorage) and calls
// this entrypoint via POST /api/apps/smartcal/run; the request body
// arrives via photon.neon.payload().
//
// Actions:
//   {"action":"ping"}                          -> {ok, app, providers}
//   {"action":"briefing","today":"YYYY-MM-DD","events":[…]}
//                                              -> {ok, source, provider, briefing}
//   {"action":"briefing_start",…}              -> {ok, source:"pending", sessionId, fallback}
//   {"action":"briefing_poll","sessionId":…,…}   -> {ok, source:"pending"|"ai"|"fallback", …}
//   {"action":"intake_start","today":…,"text":…}  (or "url":…)
//                                              -> {ok, source:"pending", sessionId}
//   {"action":"ai_poll","sessionId":…}         -> {ok, source:"pending"|"ai"|"error", text}
//   {"action":"export_ics","stamp":"…Z","events":[…]}
//                                              -> {ok, ics}
//
// "briefing" asks a Photon AI session (photon.sessions.*) for a short
// morning briefing. Any failure (no provider, session error, empty
// reply, nothing scheduled) falls back to a rule-based summary built
// here from the same payload, so the UI is never blank.

let WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
let MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun",
              "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// Days-from-civil (Howard Hinnant's algorithm); modern dates only,
// but written to stay correct for any proleptic Gregorian date.
let days_from_civil = fn(y, m, d) {
    let yy = if (m <= 2) { y - 1 } else { y };
    let era = if (yy >= 0) { yy / 400 } else { (yy - 399) / 400 };
    let yoe = yy - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468;
};

// "2026-12-20" -> {y, m, d} ints, or null when malformed.
let parse_date = fn(s) {
    let parts = split(s ?? "", "-");
    if (len(parts) != 3) { null } else {
        {y: parse_int(parts[0]), m: parse_int(parts[1]), d: parse_int(parts[2])}
    }
};

// "2026-12-20" -> "Sun 20 Dec"
let fmt_date = fn(s) {
    let p = parse_date(s);
    if (p == null) { s ?? "" } else {
        let wd = WEEKDAYS[(days_from_civil(p.y, p.m, p.d) + 4) % 7];
        wd + " ${p.d} " + MONTHS[p.m - 1];
    }
};

let evt_date = fn(e) { get(e, "date") ?? "" };
let evt_time = fn(e) { get(e, "time") ?? "" };
let evt_title = fn(e) { get(e, "title") ?? "(untitled)" };
let evt_cat = fn(e) { get(e, "category") ?? "personal" };
let evt_id = fn(e) { get(e, "id") ?? "event" };

// One fallback line: "Sun 20 Dec, 23:59 — Hackathon X deadline [hackathon]"
let fmt_event_line = fn(e) {
    let when = fmt_date(evt_date(e));
    let tpart = if (evt_time(e) == "") { "" } else { ", " + evt_time(e) };
    "- " + when + tpart + " — " + evt_title(e) + " [" + evt_cat(e) + "]";
};

// Deterministic briefing from the payload alone (no AI involved).
let fallback_briefing = fn(today, overdue, upcoming) {
    if (len(overdue) == 0 && len(upcoming) == 0) {
        return "Nothing scheduled right now. A clear day — add a deadline when one lands.";
    }
    let text = "";
    if (len(overdue) > 0) {
        text = text + "Overdue (${len(overdue)}):\n";
        for (e in overdue) { text = text + fmt_event_line(e) + "\n"; }
        text = text + "\n";
    }
    let shown = take(upcoming, 8);
    if (len(upcoming) > 0) {
        text = text + "Coming up:\n";
        for (e in shown) { text = text + fmt_event_line(e) + "\n"; }
        if (len(upcoming) > len(shown)) {
            text = text + "…and ${len(upcoming) - len(shown)} more after that.\n";
        }
    }
    text;
};

// ICS TEXT escaping: backslash first, then , ; and newlines.
let ics_escape = fn(s) {
    let t = replace(s ?? "", "\\", "\\\\");
    t = replace(t, ",", "\\,");
    t = replace(t, ";", "\\;");
    t = replace(t, "\r\n", "\\n");
    t = replace(t, "\n", "\\n");
    replace(t, "\r", "");
};

let export_ics_text = fn(events, stamp) {
    let lines = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//SmartCal//EN\r\n";
    for (e in events) {
        let d = replace(evt_date(e), "-", "");
        let t = replace(evt_time(e), ":", "");
        let start = if (t == "") {
            "DTSTART;VALUE=DATE:" + d
        } else {
            "DTSTART:" + d + "T" + t + "00"
        };
        lines = lines + "BEGIN:VEVENT\r\n";
        lines = lines + "UID:" + evt_id(e) + "@smartcal\r\n";
        lines = lines + "DTSTAMP:" + stamp + "\r\n";
        lines = lines + start + "\r\n";
        lines = lines + "SUMMARY:" + ics_escape(evt_title(e)) + "\r\n";
        lines = lines + "CATEGORIES:" + upper(evt_cat(e)) + "\r\n";
        if ((get(e, "url") ?? "") != "") {
            lines = lines + "URL:" + (get(e, "url") ?? "") + "\r\n";
        }
        if ((get(e, "notes") ?? "") != "") {
            lines = lines + "DESCRIPTION:" + ics_escape(get(e, "notes") ?? "") + "\r\n";
        }
        lines = lines + "END:VEVENT\r\n";
    }
    lines + "END:VCALENDAR\r\n";
};

// First configured provider, preferring opencode; "" when none exist.
let choose_provider = fn() {
    let providers = photon.providers();
    if (len(providers) == 0) { "" } else {
        let preferred = find(providers, fn(p) => p == "opencode");
        preferred ?? providers[0]
    }
};

let build_prompt = fn(today, sorted) {
    "You are SmartCal, a personal assistant. Today is "
        + today + " (" + fmt_date(today) + ").\n"
        + "The user's events (JSON): " + json_stringify(sorted) + "\n"
        + "Write a short morning briefing in plain text: what is due "
        + "today, what is overdue, and what is coming in the next 7 "
        + "days, grouped by day. Mention times and categories "
        + "(anime, email, hackathon, personal). No markdown tables. "
        + "Under 180 words.";
};

// Concatenated assistant-text transcript parts for a session ("" if
// none). The daemon stores provider output under the "output:" kind
// (all drivers); "assistant:" is accepted too for any other driver.
let extract_assistant = fn(id) {
    let parts = "";
    for (line in photon.sessions.events(id)) {
        let text = if (starts_with(line, "output:")) {
            trim(slice(line, 8, len(line) - 8))
        } else if (starts_with(line, "assistant:")) {
            trim(slice(line, 11, len(line) - 11))
        } else { "" };
        if (text != "") {
            if (parts != "") { parts = parts + "\n"; }
            parts = parts + text;
        }
    }
    parts;
};

// POSIX single-quoting so values can be embedded in a shell command.
let shell_quote = fn(s) {
    "'" + replace(s ?? "", "'", "'" + char(92) + "''") + "'";
};

// Run curl and split its trailing "HTTP:<code>" marker (-w) from the
// body. Returns {status, body}; status 0 when curl produced no marker
// (e.g. network failure text from -sS lands in body instead).
let curl_run = fn(cmd) {
    let out = photon.sys.exec(cmd + " -w '\\nHTTP:%{http_code}'");
    let status = 0;
    let body = "";
    let found = false;
    for (line in split(out, "\n")) {
        if (starts_with(line, "HTTP:")) {
            status = parse_int(slice(line, 5, len(line) - 5));
            found = true;
        } else if (!found) {
            if (body != "") { body = body + "\n"; }
            body = body + line;
        }
    }
    {status: status, body: body}
};

let payload_text = photon.neon.payload() ?? "";
let req = if (payload_text == "") { {} } else { json_parse(payload_text) };
let action = get(req, "action") ?? "ping";
let events = get(req, "events") ?? [];
let today = get(req, "today") ?? "";

let sorted = sort_by(events, fn(e) => evt_date(e) + " " + evt_time(e));
let overdue = filter(sorted, fn(e) => evt_date(e) != "" && today != "" && evt_date(e) < today);
let upcoming = if (today == "") { sorted } else {
    filter(sorted, fn(e) => evt_date(e) >= today)
};

let out = {error: "unknown action: " + action};

if (action == "ping" || action == "health") {
    out = {ok: true, app: "smartcal", action: action, providers: photon.providers()};
} else if (action == "export_ics") {
    let stamp = get(req, "stamp") ?? "20260101T000000Z";
    out = {ok: true, ics: export_ics_text(sorted, stamp)};
} else if (action == "briefing") {
    // Single-shot variant: start and wait inside one eval (capped well
    // under the 30 s deadline). The UI uses briefing_start/_poll so a
    // slow provider never hits that cap.
    let fallback = fallback_briefing(today, overdue, upcoming);
    let briefing_text = "";
    let provider_used = "";
    try {
        if (len(upcoming) == 0 && len(overdue) == 0) {
            throw("nothing scheduled");
        }
        provider_used = choose_provider();
        if (provider_used == "") { throw("no AI providers configured"); }
        let id = photon.sessions.create(provider_used, "/tmp");
        photon.sessions.prompt(id, build_prompt(today, sorted));
        let state = photon.sessions.state(id);
        let n = 0;
        while (state != "done" && state != "error" && n < 210) {
            photon.sleep(100);
            state = photon.sessions.state(id);
            n = n + 1;
        }
        if (state != "done") { throw("assistant did not finish in time"); }
        briefing_text = extract_assistant(id);
        if (briefing_text == "") { throw("empty briefing"); }
    } catch (e) {
        briefing_text = "";
    }
    if (briefing_text == "") {
        out = {ok: true, source: "fallback", provider: provider_used, briefing: fallback};
    } else {
        out = {ok: true, source: "ai", provider: provider_used, briefing: briefing_text};
    }
} else if (action == "briefing_start") {
    // Start an assistant session and return immediately; the UI polls
    // briefing_poll until the provider answers (no eval-deadline cap).
    let fallback = fallback_briefing(today, overdue, upcoming);
    let provider_used = "";
    try {
        if (len(upcoming) == 0 && len(overdue) == 0) {
            throw("nothing scheduled");
        }
        provider_used = choose_provider();
        if (provider_used == "") { throw("no AI providers configured"); }
        let id = photon.sessions.create(provider_used, "/tmp");
        photon.sessions.prompt(id, build_prompt(today, sorted));
        out = {ok: true, source: "pending", sessionId: id,
               provider: provider_used, fallback: fallback};
    } catch (e) {
        out = {ok: true, source: "fallback", provider: provider_used, briefing: fallback};
    }
} else if (action == "briefing_poll") {
    let fallback = fallback_briefing(today, overdue, upcoming);
    let sid = get(req, "sessionId") ?? "";
    try {
        let state = photon.sessions.state(sid);
        if (state == "done") {
            let text = extract_assistant(sid);
            if (text == "") { throw("empty briefing"); }
            out = {ok: true, source: "ai", briefing: text};
        } else if (state == "error") {
            throw("session error");
        } else {
            out = {ok: true, source: "pending", state: state};
        }
    } catch (e) {
        out = {ok: true, source: "fallback", briefing: fallback};
    }
} else if (action == "ai_poll") {
    // Generic start/poll extraction for Smart Add: the UI polls until
    // the assistant's text (or an error) is ready.
    let sid = get(req, "sessionId") ?? "";
    try {
        let state = photon.sessions.state(sid);
        if (state == "done") {
            let text = extract_assistant(sid);
            if (text == "") { throw("empty reply"); }
            out = {ok: true, source: "ai", text: text};
        } else if (state == "error") {
            throw("session error");
        } else {
            out = {ok: true, source: "pending", state: state};
        }
    } catch (e) {
        out = {ok: false, source: "error", error: "assistant reply unavailable"};
    }
} else if (action == "intake_start") {
    // Smart Add: fetch a URL (SSRF-guarded host API) or take pasted
    // text, then start an assistant session that replies with one
    // JSON event object. The UI polls ai_poll and always shows the
    // extracted event in the normal dialog for human confirmation.
    let source_url = get(req, "url") ?? "";
    let source_text = get(req, "text") ?? "";
    try {
        if (source_url != "") { source_text = photon.browser.fetch(source_url); }
        if (trim(source_text) == "") { throw("no source text to extract from"); }
        if (len(source_text) > 6000) { source_text = slice(source_text, 0, 6000); }
        let provider_used = choose_provider();
        if (provider_used == "") { throw("no AI providers configured"); }
        let src_label = if (source_url == "") { "(pasted text)" } else { source_url };
        let prompt = "You extract one calendar event from source material.\n"
            + "Today is " + today + " (" + fmt_date(today) + ").\n"
            + "Source: " + src_label + "\n"
            + "Return ONLY one JSON object and no other text, in exactly this shape:\n"
            + "{\"title\":\"...\",\"date\":\"YYYY-MM-DD\",\"time\":\"HH:MM or null\","
            + "\"category\":\"anime|email|hackathon|personal\",\"notes\":\"...\"}\n"
            + "Interpret relative dates (tomorrow, next Friday) from today. "
            + "Category means: anime release, a deadline received by email, "
            + "a hackathon deadline, or personal for anything else.\n"
            + "Source material:\n" + source_text;
        let id = photon.sessions.create(provider_used, "/tmp");
        photon.sessions.prompt(id, prompt);
        out = {ok: true, source: "pending", sessionId: id, provider: provider_used};
    } catch (e) {
        out = {ok: false, source: "error", error: "intake failed: " + e};
    }
} else if (action == "google_token") {
    // OAuth token exchange/refresh relayed server-side: the app CSP
    // (connect-src 'self') forbids the browser calling Google directly,
    // so the trusted app kinds curl. Values are form-urlencoded and
    // shell-quoted; no client secret exists in this public-client flow.
    try {
        let client_id = get(req, "clientId") ?? "";
        let form = "";
        if ((get(req, "refreshToken") ?? "") != "") {
            form = "grant_type=refresh_token"
                + "&client_id=" + url_encode(client_id)
                + "&refresh_token=" + url_encode(get(req, "refreshToken") ?? "");
        } else {
            form = "grant_type=authorization_code"
                + "&client_id=" + url_encode(client_id)
                + "&code=" + url_encode(get(req, "code") ?? "")
                + "&code_verifier=" + url_encode(get(req, "verifier") ?? "")
                + "&redirect_uri=" + url_encode(get(req, "redirectUri") ?? "");
        }
        let cmd = "curl -sS -X POST 'https://oauth2.googleapis.com/token'"
            + " -H 'Content-Type: application/x-www-form-urlencoded'"
            + " --data " + shell_quote(form);
        let r = curl_run(cmd);
        if (r.status == 200) {
            out = {ok: true, token: json_parse(r.body)};
        } else {
            out = {ok: false, status: r.status,
                   error: "token endpoint HTTP ${r.status}"};
        }
    } catch (e) {
        out = {ok: false, status: 0, error: "token exchange failed"};
    }
} else if (action == "google_api") {
    // Calendar API relay: only /calendars/* paths, fixed Google host,
    // method allow-list. The bearer token arrives in the payload from
    // the app's own settings and is shell-quoted into the curl call.
    try {
        let method = upper(get(req, "method") ?? "GET");
        let path = get(req, "path") ?? "";
        let token = get(req, "accessToken") ?? "";
        if (!starts_with(path, "/calendars/")) { throw("path must start with /calendars/"); }
        if (!(method == "GET" || method == "POST" || method == "PATCH"
              || method == "PUT" || method == "DELETE")) {
            throw("method not allowed");
        }
        let url = "https://www.googleapis.com/calendar/v3" + path;
        let cmd = "curl -sS -X " + method + " " + shell_quote(url)
            + " -H " + shell_quote("Authorization: Bearer " + token)
            + " -H 'Content-Type: application/json'";
        let req_body = get(req, "body") ?? null;
        if (req_body != null) {
            cmd = cmd + " --data " + shell_quote(json_stringify(req_body));
        }
        let r = curl_run(cmd);
        let parsed = null;
        if (r.body != "") {
            try { parsed = json_parse(r.body); } catch (e2) { parsed = null; }
        }
        out = {ok: r.status >= 200 && r.status < 300, status: r.status,
               json: parsed, raw: slice(r.body, 0, 500)};
    } catch (e) {
        out = {ok: false, status: 0, error: "google proxy failed: " + e};
    }
}

json_stringify(out)
