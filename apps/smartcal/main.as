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
}

json_stringify(out)
