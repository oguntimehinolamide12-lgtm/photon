// OpenBot on Photon — bridge backend.
//
// The rehosted OpenBot renderer runs its REAL preload (all decoders)
// in the page; photon-bridge.js forwards every ipcRenderer.invoke to
// this script as {channel, args}. We answer {value: ...} (transport
// unwraps) or {error: ...} for unimplemented channels — errors are
// recorded by the shim in window.__photonMissingChannels and iterate
// into implementations. No silent fake successes.
//
// Startup read path (33 channels) implemented against the real
// decoders in out/preload/index.cjs; preference values come from the
// user's real OpenBot config files where they exist. Write-back is
// NOT here yet: DB analysis proved direct-SQL writes are coherent
// only with the app stopped (or via OpenBot's Team API) — the
// copy-lab gate decides before any write code lands.

// Config discovery + schema pin (critic gate): paths come from the
// daemon (env PHOTON_OPENBOT_DB/_CONFIG/_HOME overrides, else
// ~/.config/OpenBot + ~/OpenBot). The port is pinned to the OpenBot
// 0.84.0 schema (73); other versions refuse rather than guess.
let PATHS = photon.openbot.paths();
let DB = PATHS.db;
let CFG = PATHS.configDir + "/";
let PINNED_SCHEMA = 73;

let read_json_file = fn(path) {
    let v = {};
    try { v = json_parse(photon.fs.read(path)); } catch (e) { v = {}; }
    v
};

let read_own = fn(name) { read_json_file(CFG + "photon-pref-" + name + ".json") };
let write_own = fn(name, value) { photon.fs.write(CFG + "photon-pref-" + name + ".json", json_stringify(value)); };
let write_pref = fn(path, value) { photon.fs.write(path, json_stringify(value)); };
let arg_payload = fn(raw) {
    if (type(raw) == "RECORD" && has(raw, "payload")) { raw.payload ?? {} } else { raw }
};

let sanitize_id = fn(s) {
    let out = "";
    for (ch in s) {
        if (contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_:", ch)) {
            out = out + ch;
        }
    }
    out
};

let sql_str = fn(s) { "'" + replace(s, "'", "''") + "'" };

// MCP server configs (renderer McpServerConfig shape), persisted as
// photon-pref-mcp-servers.json. No process is started and no server is contacted.
let mcp_str = fn(v) { if (type(v) == "STRING") { v } else { "" } };
let mcp_list_load = fn() {
    let own = read_own("mcp-servers");
    let raw = if (type(own) == "RECORD") { get(own, "servers") ?? [] } else { [] };
    if (type(raw) == "ARRAY") { raw } else { [] }
};
let mcp_list_save = fn(list) { write_own("mcp-servers", {servers: list}); list };
let mcp_strs = fn(raw, each) {
    if (type(raw) != "ARRAY") { [] } else {
        filter(map(raw, fn(s) { mcp_str(s) }), fn(s) { len(trim(s)) > 0 && len(s) <= each })
    }
};
let mcp_pairs = fn(raw, each) {
    if (type(raw) != "ARRAY") { [] } else {
        filter(map(raw, fn(p) { if (type(p) == "RECORD") { {key: trim(mcp_str(get(p, "key"))), value: mcp_str(get(p, "value"))} } else { {key: "", value: ""} } }), fn(p) { len(p.key) > 0 && len(p.key) <= 255 && len(p.value) <= each })
    }
};
let mcp_clean = fn(c, id, en) {
    let stdio = get(c, "transport") == "stdio";
    {
        id: id,
        name: trim(mcp_str(get(c, "name"))),
        transport: get(c, "transport"),
        enabled: en,
        command: if (stdio) { trim(mcp_str(get(c, "command"))) } else { "" },
        args: if (stdio) { mcp_strs(get(c, "args"), 4096) } else { [] },
        env: if (stdio) { mcp_pairs(get(c, "env"), 8192) } else { [] },
        envPassthrough: if (stdio) { mcp_strs(get(c, "envPassthrough"), 255) } else { [] },
        workingDirectory: if (stdio) { trim(mcp_str(get(c, "workingDirectory"))) } else { "" },
        url: if (stdio) { "" } else { trim(mcp_str(get(c, "url"))) },
        headers: if (stdio) { [] } else { mcp_pairs(get(c, "headers"), 8192) }
    }
};
let mcp_check = fn(c) {
    if (type(c) != "RECORD") { return "Invalid MCP server config." }
    let name = trim(mcp_str(get(c, "name")));
    let lname = lower(name);
    let transport = get(c, "transport");
    let url = lower(trim(mcp_str(get(c, "url"))));
    if (len(name) == 0 || len(name) > 80) { "Enter a name for this MCP server." }
    else if (lname == "openbot" || lname == "openbot_browser" || lname == "computer_use") { "OpenBot already uses the name " + name + "." }
    else if (transport != "stdio" && transport != "http") { "Unknown MCP transport." }
    else if (transport == "stdio" && len(trim(mcp_str(get(c, "command")))) == 0) { "Enter the command that launches this server." }
    else if (transport == "http" && !(starts_with(url, "http://") || starts_with(url, "https://"))) { "Enter an http or https address." }
    else { "" }
};

// HELPERS — insert after sql_str (line 49). Uses DB, sanitize_id, sql_str.
// ---------------------------------------------------------------------

let wf_is_num = fn(v) { type(v) == "INTEGER" || type(v) == "FLOAT" };
let wf_is_int = fn(v) {
    if (type(v) == "INTEGER") { true } else if (type(v) == "FLOAT") { v == floor(v) } else { false }
};
// Preload isTitle: bounded string <=160 and trim().length > 0.
let wf_valid_title = fn(t) { type(t) == "STRING" && len(t) >= 1 && len(t) <= 160 && len(trim(t)) > 0 };
// Identifier-safe generated ids (<=28 chars, charset [A-Za-z0-9-]).
let wf_new_id = fn(prefix) { prefix + "-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) };

let wf_map_summary = fn(row) {
    // row: workflow_id, title, updated_at, paused, step_count, last_status, last_at
    // Preload isWorkflowSummary: steps = revision-style int (renderer stepCount:
    // nodes excluding text/note/shape), lastRun null | {status, at},
    // paused undefined | true ONLY (false is rejected -> omit the key).
    let s = {id: row.workflow_id, title: row.title, steps: row.step_count ?? 0, updatedAt: row.updated_at, lastRun: null};
    if (row.last_status != null) { s.lastRun = {status: row.last_status, at: row.last_at}; }
    if (row.paused == 1) { s.paused = true; }
    s
};

let wf_summaries = fn(where_sql) {
    let rows = photon.sqlite.query(DB, "SELECT w.workflow_id, w.title, w.updated_at, w.paused, (SELECT COUNT(*) FROM workflow_nodes n WHERE n.workflow_id = w.workflow_id AND n.kind NOT IN ('text', 'note', 'shape')) AS step_count, (SELECT r.status FROM workflow_runs r WHERE r.workflow_id = w.workflow_id ORDER BY r.started_at DESC, r.number DESC LIMIT 1) AS last_status, (SELECT r.started_at FROM workflow_runs r WHERE r.workflow_id = w.workflow_id ORDER BY r.started_at DESC, r.number DESC LIMIT 1) AS last_at FROM workflows w" + where_sql + " ORDER BY w.updated_at DESC, w.workflow_id ASC");
    map(rows, fn(row) { wf_map_summary(row); })
};

let wf_summary_for = fn(wid) {
    let list = wf_summaries(" WHERE w.workflow_id = " + sql_str(wid));
    if (len(list) > 0) { list[0] } else { null }
};

let wf_node_from_row = fn(row) {
    // Preload isWorkflowNode: {id, kind, at{x,y}, fields, size?, locked?, schedule?}
    // size subfields and locked/schedule keys must be OMITTED when absent
    // (explicit nulls fail isNodeSize/isBoolean guards).
    let n = {id: row.node_id, kind: row.kind, at: {x: row.x, y: row.y}, fields: json_parse(row.fields_json ?? "{}")};
    let size = {};
    if (row.width != null) { size.width = row.width; }
    if (row.height != null) { size.height = row.height; }
    if (row.font != null) { size.font = row.font; }
    if (len(size) > 0) { n.size = size; }
    if (row.locked == 1) { n.locked = true; }
    if (row.schedule_json != null) { n.schedule = json_parse(row.schedule_json); }
    n
};

let wf_edge_from_row = fn(row) {
    // Preload isWorkflowEdge: branch undefined | yes | no (omit when NULL).
    let e = {id: row.edge_id, from: row.from_node_id, to: row.to_node_id, type: row.port_type};
    if (row.branch != null) { e.branch = row.branch; }
    e
};

let wf_graph_for = fn(wid, strokes_json) {
    let nrows = photon.sqlite.query(DB, "SELECT node_id, kind, agent_id, x, y, width, height, font, locked, fields_json, schedule_json FROM workflow_nodes WHERE workflow_id = " + sql_str(wid) + " ORDER BY position ASC, node_id ASC");
    let erows = photon.sqlite.query(DB, "SELECT edge_id, from_node_id, to_node_id, port_type, branch FROM workflow_edges WHERE workflow_id = " + sql_str(wid) + " ORDER BY position ASC, edge_id ASC");
    let strokes = json_parse(strokes_json ?? "[]");
    let nodes = map(nrows, fn(r) { wf_node_from_row(r); });
    let edges = map(erows, fn(r) { wf_edge_from_row(r); });
    {nodes: nodes, edges: edges, strokes: strokes}
};

let wf_detail_for = fn(wid) {
    // Preload isWorkflowDetail: {summary, graph, revision, triggers[]};
    // needsNewerApp/format/hostFormat omitted (all optional in the guard).
    let rows = photon.sqlite.query(DB, "SELECT workflow_id, title, graph_revision, strokes_json, created_at, updated_at, paused FROM workflows WHERE workflow_id = " + sql_str(wid));
    if (len(rows) == 0) {
        null
    } else {
        let w = rows[0];
        let summaries = wf_summaries(" WHERE w.workflow_id = " + sql_str(wid));
        let trows = photon.sqlite.query(DB, "SELECT t.node_id AS node_id, t.kind AS kind, t.next_due_at AS next_due_at, h.url AS url FROM workflow_triggers t LEFT JOIN workflow_trigger_webhooks h ON h.workflow_id = t.workflow_id AND h.node_id = t.node_id WHERE t.workflow_id = " + sql_str(wid) + " ORDER BY t.node_id ASC");
        let triggers = map(trows, fn(r) { {nodeId: r.node_id, type: r.kind, nextDueAt: r.next_due_at, webhookUrl: r.url} });
        {summary: summaries[0], graph: wf_graph_for(wid, w.strokes_json), revision: w.graph_revision, triggers: triggers}
    }
};

let wf_time_ok = fn(s) {
    // Preload isRoutineTime: /^([01]\d|2[0-3]):[0-5]\d$/
    let ok = type(s) == "STRING" && len(s) == 5 && slice(s, 2, 1) == ":";
    if (ok) {
        let hh = slice(s, 0, 2);
        let mm = slice(s, 3, 2);
        let digits = "0123456789";
        ok = contains(digits, slice(hh, 0, 1)) && contains(digits, slice(hh, 1, 1)) && contains(digits, slice(mm, 0, 1)) && contains(digits, slice(mm, 1, 1));
        if (ok) {
            let h = parse_int(hh);
            let m = parse_int(mm);
            ok = h >= 0 && h <= 23 && m >= 0 && m <= 59;
        }
    }
    ok
};

let wf_date_ok = fn(s) {
    // isRoutineDate shape (YYYY-MM-DD, month 1-12, day 1-31, digits/dashes).
    // Full calendar validity (e.g. Feb 30) is NOT checked here; the stored
    // schedule only reaches the renderer guard, which also cannot be
    // reproduced exactly without a date engine. See B-report.md.
    let ok = type(s) == "STRING" && len(s) == 10 && slice(s, 4, 1) == "-" && slice(s, 7, 1) == "-";
    if (ok) {
        let digits = "0123456789";
        let parts = [slice(s, 0, 4), slice(s, 5, 2), slice(s, 8, 2)];
        for (part in parts) {
            let i = 0;
            while (i < len(part)) {
                if (!contains(digits, slice(part, i, 1))) { ok = false; }
                i = i + 1;
            }
        }
        if (ok) {
            let mo = parse_int(slice(s, 5, 2));
            let dy = parse_int(slice(s, 8, 2));
            ok = mo >= 1 && mo <= 12 && dy >= 1 && dy <= 31;
        }
    }
    ok
};

let wf_schedule_ok = fn(s) {
    // Preload isRoutineSchedule (only kinds/fields the guard inspects).
    // "interval" anchorAt Date.parse validity cannot be checked in
    // AlloyScript; any non-empty string passes here (documented gap).
    let ok = type(s) == "RECORD";
    if (ok) {
        let k = get(s, "kind");
        if (k == "hourly") {
            ok = wf_is_int(get(s, "minute")) && get(s, "minute") >= 0 && get(s, "minute") <= 59;
        } else if (k == "daily" || k == "weekdays") {
            ok = wf_time_ok(get(s, "time"));
        } else if (k == "weekly") {
            ok = wf_is_int(get(s, "weekday")) && get(s, "weekday") >= 0 && get(s, "weekday") <= 6 && wf_time_ok(get(s, "time"));
        } else if (k == "monthly") {
            ok = wf_is_int(get(s, "day")) && get(s, "day") >= 1 && get(s, "day") <= 31 && wf_time_ok(get(s, "time"));
        } else if (k == "interval") {
            ok = wf_is_int(get(s, "amount")) && get(s, "amount") >= 1 && get(s, "amount") <= 100000 && (get(s, "unit") == "minutes" || get(s, "unit") == "hours" || get(s, "unit") == "days") && type(get(s, "anchorAt")) == "STRING" && len(get(s, "anchorAt")) > 0;
        } else if (k == "custom") {
            ok = type(get(s, "expression")) == "STRING" && len(get(s, "expression")) > 0 && len(get(s, "expression")) <= 255;
        } else if (k == "once") {
            ok = wf_date_ok(get(s, "date")) && wf_time_ok(get(s, "time"));
        } else if (k == "advanced") {
            let months = get(s, "months");
            ok = type(months) == "ARRAY" && len(months) > 0;
            if (ok) {
                for (mo in months) {
                    if (!wf_is_int(mo) || mo < 1 || mo > 12) { ok = false; }
                }
            }
            if (ok) {
                let days = get(s, "days");
                let dok = false;
                if (type(days) == "RECORD") {
                    let dk = get(days, "kind");
                    if (dk == "every-day") {
                        dok = true;
                    } else if (dk == "days-of-week" || dk == "days-of-month") {
                        let lo = if (dk == "days-of-week") { 0 } else { 1 };
                        let hi = if (dk == "days-of-week") { 6 } else { 31 };
                        let dlist = get(days, "days");
                        dok = type(dlist) == "ARRAY";
                        if (dok) {
                            for (d in dlist) {
                                if (!wf_is_int(d) || d < lo || d > hi) { dok = false; }
                            }
                        }
                    }
                }
                let tsel = get(s, "time");
                let tok = false;
                if (type(tsel) == "RECORD") {
                    let tk = get(tsel, "kind");
                    if (tk == "at-time") {
                        tok = wf_time_ok(get(tsel, "time"));
                    } else if (tk == "every") {
                        tok = wf_is_int(get(tsel, "amount")) && get(tsel, "amount") >= 1 && get(tsel, "amount") <= 100000 && (get(tsel, "unit") == "minutes" || get(tsel, "unit") == "hours");
                    }
                }
                ok = dok && tok;
            }
        } else {
            ok = false;
        }
    }
    ok
};

let wf_graph_ok = fn(g) {
    // Preload isWorkflowGraph + isWorkflowNode/isWorkflowEdge/isStroke/isFields.
    // Limits: nodes<=200 edges<=400 strokes<=500 strokePoints<=2000
    // fields<=32 fieldName<=64 fieldText<=20000 coords |x|,|y|<=1e6 sizes (0,1e5].
    let ok = type(g) == "RECORD" && type(get(g, "nodes")) == "ARRAY" && type(get(g, "edges")) == "ARRAY" && type(get(g, "strokes")) == "ARRAY";
    if (ok) {
        let nodes = g.nodes;
        let edges = g.edges;
        let strokes = g.strokes;
        ok = len(nodes) <= 200 && len(edges) <= 400 && len(strokes) <= 500;
        if (ok) {
            let node_ids = [];
            for (n in nodes) {
                if (ok) {
                    if (type(n) != "RECORD") {
                        ok = false;
                    } else {
                        let nid = get(n, "id");
                        ok = type(nid) == "STRING" && len(nid) > 0 && len(nid) <= 128 && !(nid in node_ids);
                        if (ok) { node_ids = push(node_ids, nid); }
                        ok = ok && get(n, "kind") in ["text", "prompt", "asset", "llm", "agent", "image", "trigger", "condition", "approval", "output", "note", "shape"];
                        let at = get(n, "at");
                        ok = ok && type(at) == "RECORD" && wf_is_num(get(at, "x")) && abs(get(at, "x")) <= 1000000 && wf_is_num(get(at, "y")) && abs(get(at, "y")) <= 1000000;
                        if (ok && has(n, "size")) {
                            let sz = get(n, "size");
                            ok = type(sz) == "RECORD";
                            if (ok) {
                                for (sk in ["width", "height", "font"]) {
                                    if (has(sz, sk)) {
                                        let sv = get(sz, sk);
                                        if (!wf_is_num(sv) || sv <= 0 || sv > 100000) { ok = false; }
                                    }
                                }
                            }
                        }
                        if (ok && has(n, "locked")) {
                            ok = type(get(n, "locked")) == "BOOLEAN";
                        }
                        if (ok) {
                            let fields = get(n, "fields");
                            ok = type(fields) == "RECORD" && len(fields) <= 32;
                            if (ok) {
                                for (fk in fields) {
                                    let fv = get(fields, fk);
                                    let vok = type(fv) == "BOOLEAN" || wf_is_num(fv) || (type(fv) == "STRING" && len(fv) <= 20000);
                                    if (len(fk) == 0 || len(fk) > 64 || !vok) { ok = false; }
                                }
                            }
                        }
                        if (ok && has(n, "schedule")) {
                            ok = get(n, "kind") == "trigger" && wf_schedule_ok(get(n, "schedule"));
                        }
                    }
                }
            }
            if (ok) {
                let edge_ids = [];
                for (e in edges) {
                    if (ok) {
                        if (type(e) != "RECORD") {
                            ok = false;
                        } else {
                            let eid = get(e, "id");
                            ok = type(eid) == "STRING" && len(eid) > 0 && len(eid) <= 128 && !(eid in edge_ids);
                            if (ok) { edge_ids = push(edge_ids, eid); }
                            ok = ok && type(get(e, "from")) == "STRING" && get(e, "from") in node_ids;
                            ok = ok && type(get(e, "to")) == "STRING" && get(e, "to") in node_ids;
                            ok = ok && get(e, "from") != get(e, "to");
                            ok = ok && get(e, "type") in ["text", "image", "file"];
                            if (ok && has(e, "branch")) {
                                ok = get(e, "branch") in ["yes", "no"];
                            }
                        }
                    }
                }
            }
            if (ok) {
                let stroke_ids = [];
                for (st in strokes) {
                    if (ok) {
                        if (type(st) != "RECORD") {
                            ok = false;
                        } else {
                            let sid = get(st, "id");
                            ok = type(sid) == "STRING" && len(sid) > 0 && len(sid) <= 128 && !(sid in stroke_ids);
                            if (ok) { stroke_ids = push(stroke_ids, sid); }
                            ok = ok && type(get(st, "brush")) == "STRING" && len(get(st, "brush")) > 0 && len(get(st, "brush")) <= 128;
                            ok = ok && type(get(st, "color")) == "STRING" && len(get(st, "color")) > 0 && len(get(st, "color")) <= 128;
                            ok = ok && wf_is_num(get(st, "width")) && get(st, "width") > 0 && get(st, "width") <= 100000;
                            let pts = get(st, "points");
                            ok = ok && type(pts) == "ARRAY" && len(pts) <= 2000;
                            if (ok) {
                                for (pt in pts) {
                                    if (type(pt) != "RECORD" || !wf_is_num(get(pt, "x")) || abs(get(pt, "x")) > 1000000 || !wf_is_num(get(pt, "y")) || abs(get(pt, "y")) > 1000000) { ok = false; }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    ok
};

let wf_write_graph = fn(wid, g) {
    // Replace nodes/edges for wid (positions = array indices) and upsert
    // workflow_triggers rows for manual/schedule/webhook trigger nodes
    // (next_due_at preserved on conflict; webhook rows untouched).
    // Caller must have validated g with wf_graph_ok. Deletes run
    // edges-first so FK references never dangle mid-sequence.
    photon.sqlite.write(DB, "DELETE FROM workflow_edges WHERE workflow_id = ?", [wid]);
    photon.sqlite.write(DB, "DELETE FROM workflow_nodes WHERE workflow_id = ?", [wid]);
    let pos = 0;
    for (n in g.nodes) {
        let size = get(n, "size");
        let has_size = type(size) == "RECORD";
        let fields = get(n, "fields");
        let agent_id = if (type(get(fields, "agentId")) == "STRING") { get(fields, "agentId") } else { null };
        photon.sqlite.write(DB, "INSERT INTO workflow_nodes(workflow_id, node_id, position, kind, agent_id, x, y, width, height, font, locked, fields_json, schedule_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            [wid, n.id, pos, n.kind, agent_id, get(get(n, "at"), "x"), get(get(n, "at"), "y"),
             if (has_size) { get(size, "width") } else { null },
             if (has_size) { get(size, "height") } else { null },
             if (has_size) { get(size, "font") } else { null },
             if (get(n, "locked") == true) { 1 } else { 0 },
             json_stringify(fields),
             if (has(n, "schedule")) { json_stringify(get(n, "schedule")) } else { null }]);
        if (n.kind == "trigger") {
            let ttype = get(fields, "trigger");
            if (ttype == "manual" || ttype == "schedule" || ttype == "webhook") {
                let tz = if (type(get(fields, "timezone")) == "STRING") { get(fields, "timezone") } else { null };
                photon.sqlite.write(DB, "INSERT INTO workflow_triggers(workflow_id, node_id, kind, timezone, schedule_json, next_due_at, updated_at) VALUES (?, ?, ?, ?, ?, NULL, strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(workflow_id, node_id) DO UPDATE SET kind = excluded.kind, timezone = excluded.timezone, schedule_json = excluded.schedule_json, updated_at = excluded.updated_at",
                    [wid, n.id, ttype, tz, if (has(n, "schedule")) { json_stringify(get(n, "schedule")) } else { null }]);
            }
        }
        pos = pos + 1;
    }
    pos = 0;
    for (e in g.edges) {
        photon.sqlite.write(DB, "INSERT INTO workflow_edges(workflow_id, edge_id, position, from_node_id, to_node_id, port_type, branch) VALUES (?, ?, ?, ?, ?, ?, ?)",
            [wid, e.id, pos, e.from, e.to, e.type, get(e, "branch")]);
        pos = pos + 1;
    }
    true
};

let wf_insert_version = fn(wid, revision, kind) {
    // Snapshot the graph as re-read from the normalized tables so the
    // stored graph_json round-trips isWorkflowGraph exactly.
    let rows = photon.sqlite.query(DB, "SELECT strokes_json FROM workflows WHERE workflow_id = " + sql_str(wid));
    let graph = if (len(rows) > 0) { wf_graph_for(wid, rows[0].strokes_json) } else { {nodes: [], edges: [], strokes: []} };
    photon.sqlite.write(DB, "INSERT INTO workflow_versions(version_id, workflow_id, graph_revision, kind, graph_json, created_at) VALUES (?, ?, ?, ?, ?, strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
        [wf_new_id("ver"), wid, revision, kind, json_stringify(graph)]);
    true
};

let wf_run_from_row = fn(row) {
    // Preload isWorkflowRun: {id, workflowId, number, triggerNodeId, source, status, error, startedAt, endedAt}
    {id: row.run_id, workflowId: row.workflow_id, number: row.number, triggerNodeId: row.trigger_node_id, source: row.source, status: row.status, error: row.error, startedAt: row.started_at, endedAt: row.ended_at}
};

let wf_step_from_row = fn(row) {
    // Preload isWorkflowStep: waiting omitted (guard: undefined | boolean).
    {id: row.step_id, workflowId: row.workflow_id, runId: row.run_id, nodeId: row.node_id, attempt: row.attempt, agentId: row.agent_id, status: row.status, output: row.output, branch: row.branch, error: row.error, startedAt: row.started_at, endedAt: row.ended_at}
};

let wf_steps_for_run = fn(run_id) {
    let rows = photon.sqlite.query(DB, "SELECT step_id, workflow_id, run_id, node_id, attempt, agent_id, status, output, branch, error, started_at, ended_at FROM workflow_steps WHERE run_id = " + sql_str(run_id) + " ORDER BY created_at ASC, attempt ASC, step_id ASC");
    map(rows, fn(r) { wf_step_from_row(r); })
};

// === END HELPERS ===

// ---------------------------------------------------------------------
// BRANCHES — each block replaces the cited current stub branch.
// ---------------------------------------------------------------------

// REPLACE (main.as ~501):
// } else if (channel == "workflows:list") {
//     []
// } else if  -- keep the following "} else if" tail of the next branch.

// Mirrors preload isAgentModel: /^[A-Za-z0-9][A-Za-z0-9._:/[\],=-]*$/, len<=160.
let valid_model_id = fn(s) {
    if (type(s) != "STRING" || len(s) == 0 || len(s) > 160) {
        false
    } else {
        let ok = true;
        let i = 0;
        for (ch in s) {
            let good = contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._:/[],=-", ch);
            if (i == 0 && !contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789", ch)) {
                good = false;
            }
            if (!good) { ok = false; }
            i = i + 1;
        }
        ok
    }
};

let b64url_encode = fn(text) {
    let b = replace(replace(base64_encode(text), "+", "-"), "/", "_");
    let end = len(b);
    while (end > 0 && slice(b, end - 1, 1) == "=") { end = end - 1; }
    slice(b, 0, end)
};

let b64url_decode = fn(text) {
    let b = replace(replace(text, "-", "+"), "_", "/");
    let pad = (4 - (len(b) % 4)) % 4;
    base64_decode(b + repeat("=", pad))
};

let payload_text = photon.neon.payload() ?? "{}";
let req = json_parse(payload_text);
let channel = req.channel ?? "";
let args = req.args ?? [];

let runtime_ready = {phase: "ready", progress: null, message: null, version: null};

let out = if (PATHS.schemaVersion != PINNED_SCHEMA) {
    {error: "unsupported OpenBot schema version " + PATHS.schemaVersion + " (port pinned to " + PINNED_SCHEMA + ")"}
} else if (channel == "app:get-info") {
    {name: "OpenBot", version: "0.84.0", platform: "linux", variant: "production"}
} else if (channel == "app:get-setup-state") {
    let setup = read_json_file(CFG + "openbot-setup-v2.json");
    {
        completed: has(setup, "completedAt"),
        preferredProvider: get(setup, "preferredProvider") ?? null,
        preferredModel: get(setup, "preferredModel") ?? null
    }
} else if (channel == "auth:get-state") {
    // Local-mode signed-in identity (workspace gate requires a
    // visible signed-in account; real central-auth state lives in
    // main's keyring-backed store — local user is the honest
    // placeholder for the Photon port, no network account involved).
    {status: "signed_in", user: {id: "local-user", email: "local@photon", name: null, avatarUrl: null}}
} else if (channel == "servers:list") {
    [{
        notificationsMuted: false,
        notificationsMutedUntil: null,
        notificationLevel: "all",
        id: "local",
        name: "This Computer",
        kind: "local",
        state: "online",
        apiUrl: null,
        remoteDesktopAvailable: false,
        logoUrl: null,
        role: null,
        active: true
    }]
} else if (channel == "agent:get-status") {
    let cu_probe = {};
    try { cu_probe = photon.computer.probe(); } catch (e) { cu_probe = {}; }
    let cu_cap = if (get(cu_probe, "display") == true && get(cu_probe, "xdotool") == true && get(cu_probe, "screenshot") == true) { "ready" } else { "unavailable" };
    {
        phase: "ready",
        cliVersion: null,
        message: null,
        auth: {kind: "photon"},
        capabilities: {chat: "ready", browser: "ready", computerUse: cu_cap},
        providers: [],
        fullAccess: true
    }
} else if (channel == "agent:list") {
    let rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents ORDER BY sort_order");
    map(rows, fn(row) { json_parse(row.agent_json ?? "{}"); })
} else if (channel == "agent:channels:list") {
    // REAL read: ChannelStore.list (Electron main 191591-191626) ported:
    // channel_json + unreadCount (UNREAD_COUNT_SQL, member/excluded "local"),
    // activeTasks/openTasks (TASK_COUNTS_SQL), lastMessage preview
    // (CHANNEL_SUMMARY_ROWS_SQL latest shown), threads (contexts filtered
    // to members). Preview text is trimmed+clamped (no markdown stripper in
    // AlloyScript — cosmetic deviation only, guard needs <=160 chars).
    let ch_rows = photon.sqlite.query(DB, "SELECT channel_id, channel_json FROM projection_channels ORDER BY rowid");
    let ch_out = [];
    for (ch_row in ch_rows) {
        let ch_rec = json_parse(ch_row.channel_json ?? "{}");
        if (type(ch_rec) == "RECORD") {
            let ch_cid = sanitize_id(ch_row.channel_id ?? "");
            let ch_unread_rows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_channel_messages AS m WHERE m.channel_id = " + sql_str(ch_cid) + " AND m.sequence > COALESCE((SELECT through_sequence FROM projection_channel_reads AS r WHERE r.channel_id = " + sql_str(ch_cid) + " AND r.member_id = 'local'), 0) AND COALESCE(json_extract(m.message_json, '$.deleted'), 0) != 1 AND json_extract(m.message_json, '$.author.id') IS NOT 'local' AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') NOT IN ('plan', 'subagents', 'channel-change', 'context-reset', 'commentary') AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') NOT LIKE 'channel-routing-event:%' AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') NOT LIKE 'mcp-sign-in:%' AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') NOT LIKE 'setting-link:%'");
            let ch_unread = if (len(ch_unread_rows) > 0 && type(ch_unread_rows[0].c) == "INTEGER") { ch_unread_rows[0].c } else { 0 };
            let ch_tc_rows = photon.sqlite.query(DB, "SELECT COALESCE(SUM(json_extract(task_json, '$.state') = 'running'), 0) AS running, COALESCE(SUM(json_extract(task_json, '$.state') IN ('queued', 'waiting', 'running')), 0) AS open FROM projection_channel_tasks WHERE channel_id = " + sql_str(ch_cid));
            let ch_running = if (len(ch_tc_rows) > 0 && type(ch_tc_rows[0].running) == "INTEGER") { ch_tc_rows[0].running } else { 0 };
            let ch_open = if (len(ch_tc_rows) > 0 && type(ch_tc_rows[0].open) == "INTEGER") { ch_tc_rows[0].open } else { 0 };
            let ch_lm_rows = photon.sqlite.query(DB, "SELECT message_json FROM projection_channel_messages AS m WHERE m.channel_id = " + sql_str(ch_cid) + " AND COALESCE(json_extract(m.message_json, '$.deleted'), 0) != 1 AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') != 'plan' AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') != 'subagents' AND COALESCE(json_extract(m.message_json, '$.message.itemType'), '') != 'commentary' ORDER BY m.sequence DESC, m.message_id DESC LIMIT 1");
            let ch_last = null;
            if (len(ch_lm_rows) > 0) {
                let ch_entry = json_parse(ch_lm_rows[0].message_json ?? "{}");
                if (type(ch_entry) == "RECORD") {
                    let ch_msg = get(ch_entry, "message");
                    let ch_author = get(ch_entry, "author");
                    if (type(ch_msg) == "RECORD" && type(ch_author) == "RECORD") {
                        let ch_text0 = get(ch_msg, "text");
                        let ch_text = if (is_string(ch_text0)) { slice(trim(ch_text0), 0, 160) } else { "" };
                        let ch_qp = get(ch_msg, "questionPrompt");
                        let ch_atts = get(ch_msg, "attachments");
                        if (ch_text == "" && ch_qp != null && ch_qp != false) { ch_text = "Asked a question"; }
                        if (ch_text == "" && is_array(ch_atts) && len(ch_atts) > 0) { ch_text = "Sent an attachment"; }
                        if (ch_text == "" && is_string(ch_text0)) { ch_text = "Sent a message"; }
                        let ch_aname = get(ch_author, "name");
                        let ch_akind = get(ch_author, "kind");
                        let ch_aid = get(ch_author, "id");
                        let ch_at = get(ch_msg, "createdAt");
                        let ch_status = get(ch_msg, "status");
                        if (is_string(ch_aname) && len(ch_aname) > 0 && (ch_akind == "member" || ch_akind == "agent" || ch_akind == "coordinator") && is_string(ch_aid) && len(ch_aid) > 0 && is_string(ch_at) && len(ch_at) > 0 && len(ch_text) > 0) {
                            ch_last = {authorName: slice(ch_aname, 0, 120), author: {kind: ch_akind, id: ch_aid}, text: ch_text, at: slice(ch_at, 0, 80)};
                            if (ch_status == "streaming" || ch_status == "completed" || ch_status == "failed" || ch_status == "interrupted") { ch_last["status"] = ch_status; }
                        }
                    }
                }
            }
            let ch_threads = [];
            let ch_ctx_rows = photon.sqlite.query(DB, "SELECT agent_id, thread_id FROM projection_channel_contexts WHERE channel_id = " + sql_str(ch_cid) + " ORDER BY agent_id");
            for (ch_ctx in ch_ctx_rows) {
                let ch_is_member = false;
                let ch_mems = get(ch_rec, "members");
                if (is_array(ch_mems)) {
                    for (ch_mm in ch_mems) {
                        if (type(ch_mm) == "RECORD" && get(ch_mm, "agentId") == ch_ctx.agent_id) { ch_is_member = true; }
                    }
                }
                if (ch_is_member) { ch_threads = push(ch_threads, {agentId: ch_ctx.agent_id, threadId: ch_ctx.thread_id}); }
            }
            ch_rec["unreadCount"] = ch_unread;
            ch_rec["activeTasks"] = ch_running;
            ch_rec["openTasks"] = ch_open;
            ch_rec["lastMessage"] = ch_last;
            ch_rec["threads"] = ch_threads;
            ch_out = push(ch_out, ch_rec);
        }
    }
    ch_out
// @@ agent:channels:read  REPLACE honest stub (main.as:6319-6320)
} else if (channel == "app:get-appearance-preference") {
    let p = read_json_file(CFG + "openbot-appearance-preference-v1.json");
    {
        appearance: get(p, "appearance") ?? "dark",
        transparentWindow: get(p, "transparentWindow") ?? false,
        palette: get(p, "palette") ?? null,
        palettes: get(p, "palettes") ?? [],
        chatBackgroundLight: get(p, "chatBackgroundLight") ?? null,
        chatBackgroundDark: get(p, "chatBackgroundDark") ?? null,
        interfaceFont: get(p, "interfaceFont") ?? null,
        codeFont: get(p, "codeFont") ?? null
    }
} else if (channel == "app:get-logo-color-preference") {
    let p = read_json_file(CFG + "openbot-logo-color-preference-v1.json");
    {color: get(p, "color") ?? "white"}
} else if (channel == "app:get-language-preference") {
    let pref = read_json_file(CFG + "openbot-language-preference-v1.json");
    let lang = if ((get(pref, "version") ?? 0) == 1) { get(pref, "language") ?? "system" } else { "system" };
    let langs = ["system", "en", "ar", "de", "es", "fr", "he", "it", "ja", "ko", "nl", "pl", "pt", "ru", "th", "tr", "zh", "zh-Hant"];
    {language: if (lang in langs) { lang } else { "system" }}
} else if (channel == "app:set-language-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let lang = get(p, "language") ?? "system";
    let langs = ["system", "en", "ar", "de", "es", "fr", "he", "it", "ja", "ko", "nl", "pl", "pt", "ru", "th", "tr", "zh", "zh-Hant"];
    if (!(lang in langs)) {
        {error: "invalid language: " + lang}
    } else {
        write_pref(CFG + "openbot-language-preference-v1.json", {version: 1, language: lang});
        {language: lang}
    }
} else if (channel == "app:get-interface-size-preference") {
    let pref = read_own("interface-size");
    {percent: get(pref, "percent") ?? 100}
} else if (channel == "app:set-interface-size-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let pct = get(p, "percent") ?? 100;
    let allowed = [67, 75, 80, 90, 100, 110, 125, 150, 175, 200];
    if (!(pct in allowed)) {
        {error: "invalid interface size percent: " + pct}
    } else {
        write_own("interface-size", {percent: pct});
        {percent: pct}
    }
} else if (channel == "app:get-analytics-preference" || channel == "app:get-analytics-default") {
    let p = read_json_file(CFG + "openbot-analytics-preference-v1.json");
    {enabled: get(p, "enabled") ?? false}
} else if (channel == "app:get-busy-message-mode") {
    let gbm_stored = read_own("agent-defaults");
    let gbm_mode = "queue";
    if (type(gbm_stored) == "RECORD") {
        let gbm_raw = get(gbm_stored, "busyMessageMode");
        if (gbm_raw == "queue" || gbm_raw == "steer") { gbm_mode = gbm_raw; }
    }
    {mode: gbm_mode}
// @@ agent:tasks:list  REPLACE honest stub {tasks: [], limit: 16}
// Real snapshot over projection_agent_threads (schema 73) joined to
// projection_threads for active_turn_id, mirroring upstream
// AgentTasks.snapshot/#publicTask + store.list(): id =
// COALESCE(legacy_task_id, thread_id), ORDER BY archived last,
// updated_at DESC, thread_id, LIMIT 50 (INPUT_LIMITS.agentTasks);
// state closed (archived_at) | running (active turn) | idle;
// outcome/error gated like upstream (error only when failed);
// title capped 120, error capped 2000 (guard bounds). queuedMessages
// stays [] (mailbox queue projection is not read here — queued state
// therefore never reported; documented residual). limit = host task
// limit from host-agent-limit clamped to the snapshot guard
// 1..64 (isHostAgentTaskLimit), default 16 (prior stub value).
} else if (channel == "app:get-agent-defaults") {
    let gad_stored = read_own("agent-defaults");
    if (type(gad_stored) != "RECORD") { gad_stored = {}; }
    let gad_def_raw = get(gad_stored, "defaults");
    let gad_def_rec = if (type(gad_def_raw) == "RECORD") { gad_def_raw } else { {} };
    let gad_aa = false;
    if (type(get(gad_def_rec, "allowAutomation")) == "BOOLEAN") { gad_aa = get(gad_def_rec, "allowAutomation"); }
    let gad_nc = false;
    if (type(get(gad_def_rec, "allowNewChat")) == "BOOLEAN") { gad_nc = get(gad_def_rec, "allowNewChat"); }
    let gad_qa = false;
    if (type(get(gad_def_rec, "quickAcknowledgement")) == "BOOLEAN") { gad_qa = get(gad_def_rec, "quickAcknowledgement"); }
    let gad_plan_raw = get(gad_def_rec, "planStartAfterMs");
    let gad_plan = 10000;
    if (gad_plan_raw == null && has(gad_def_rec, "planStartAfterMs")) {
        gad_plan = null;
    } else if (type(gad_plan_raw) == "INTEGER" && gad_plan_raw % 1000 == 0 && gad_plan_raw >= 5000 && gad_plan_raw <= 2147483647) {
        gad_plan = gad_plan_raw;
    }
    let gad_runs_raw = get(gad_def_rec, "automationRunsPerHour");
    let gad_runs = 30;
    if (type(gad_runs_raw) == "INTEGER" && gad_runs_raw >= 1 && gad_runs_raw <= 10000) { gad_runs = gad_runs_raw; }
    let gad_commit = true;
    if (type(get(gad_def_rec, "commitCoAuthor")) == "BOOLEAN") { gad_commit = get(gad_def_rec, "commitCoAuthor"); }
    {allowAutomation: gad_aa, allowNewChat: gad_nc, quickAcknowledgement: gad_qa, planStartAfterMs: gad_plan, automationRunsPerHour: gad_runs, commitCoAuthor: gad_commit}
// @@ app:get-busy-message-mode  REPLACE hardcoded {mode: "queue"}
// decodeBusyMessageModePreference: mode queue|steer. Reads the same
// top-level busyMessageMode field agent:admin:update-agent-defaults
// persists (default "queue").
} else if (channel == "app:get-agent-memory-limit") {
    let ml_pref = read_own("host-agent-memory-limit");
    let ml_limit = 64;
    let ml_raw = get(ml_pref, "limit");
    if (ml_raw == 64 || ml_raw == 128 || ml_raw == 256 || ml_raw == 512) { ml_limit = ml_raw; }
    {limit: ml_limit}
// @@ host-admin:set-agent-memory-limit  REPLACE accept-any-int>0 storage
// Snap to AGENT_MEMORY_LIMITS so stored values stay coherent with
// app:get-agent-memory-limit above and with the bridge
// app:agent-memory-limit event dispatch (in-set only). Previously
// any int>0 was stored (e.g. 100), which the app preference decoder
// would then reject forever.
} else if (channel == "app:get-behavior-preference") {
    let p = read_json_file(CFG + "openbot-app-behavior-preference-v1.json");
    {
        launchAtLogin: get(p, "launchAtLogin") ?? null,
        keepRunningInBackground: get(p, "keepRunningInBackground") ?? null,
        keepAwake: get(p, "keepAwake") ?? null,
        keepAwakeOnBattery: get(p, "keepAwakeOnBattery") ?? null,
        quitGuard: get(p, "quitGuard") ?? null
    }
} else if (channel == "app:get-external-link-preference") {
    let pref = read_own("external-link");
    {target: get(pref, "target") ?? {kind: "default"}}
} else if (channel == "app:set-external-link-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let target = get(p, "target") ?? {kind: "default"};
    write_own("external-link", {target: target});
    {target: target}
} else if (channel == "app:get-remote-session-reuse") {
    let pref = read_own("remote-session-reuse");
    {keepBetweenRuns: get(pref, "keepBetweenRuns") ?? false}
} else if (channel == "app:set-remote-session-reuse") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "keepBetweenRuns") ?? false;
    write_own("remote-session-reuse", {keepBetweenRuns: v});
    {keepBetweenRuns: v}
} else if (channel == "app:get-approval-automation") {
    let p = read_json_file(CFG + "openbot-approval-automation-v3.json");
    {
        defaultAutoApprove: get(p, "defaultAutoApprove") ?? false,
        autoApproveOverrides: get(p, "autoApproveOverrides") ?? {}
    }
} else if (channel == "notifications:get-preference") {
    let pref = read_own("notifications");
    {desktopNotifications: get(pref, "desktopNotifications") ?? true, messagePreview: get(pref, "messagePreview") ?? true}
} else if (channel == "notifications:set-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cur = read_own("notifications");
    let merged = merge({desktopNotifications: true, messagePreview: true}, cur, p);
    write_own("notifications", merged);
    {desktopNotifications: get(merged, "desktopNotifications") ?? true, messagePreview: get(merged, "messagePreview") ?? true}
} else if (channel == "dynamic-island:get-preference") {
    let p = read_json_file(CFG + "openbot-dynamic-island-preference-v1.json");
    {
        enabled: get(p, "enabled") ?? false,
        hapticsEnabled: get(p, "hapticsEnabled") ?? true,
        idleVisible: get(p, "idleVisible") ?? true,
        additionalDisplaysEnabled: get(p, "additionalDisplaysEnabled") ?? true,
        widthPercent: get(p, "widthPercent") ?? 100,
        heightPercent: get(p, "heightPercent") ?? 100,
        serverVisibility: get(p, "serverVisibility") ?? {},
        newServersVisible: get(p, "newServersVisible") ?? true
    }
} else if (channel == "dynamic-island:get-built-in-display-geometry") {
    null
} else if (channel == "update:get-preference") {
    let pref = read_own("update");
    {
        autoDownload: get(pref, "autoDownload") ?? false,
        allowRemoteUpdates: get(pref, "allowRemoteUpdates") ?? false,
        autoInstall: get(pref, "autoInstall") ?? false,
        earlyAccess: get(pref, "earlyAccess") ?? false
    }
} else if (channel == "update:set-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cur = read_own("update");
    let merged = merge({autoDownload: false, allowRemoteUpdates: false, autoInstall: false, earlyAccess: false}, cur, p);
    write_own("update", merged);
    {
        autoDownload: get(merged, "autoDownload") ?? false,
        allowRemoteUpdates: get(merged, "allowRemoteUpdates") ?? false,
        autoInstall: get(merged, "autoInstall") ?? false,
        earlyAccess: get(merged, "earlyAccess") ?? false
    }
} else if (channel == "update:get-status") {
    {
        phase: "unsupported",
        currentVersion: "0.84.0",
        availableVersion: null,
        progress: null,
        checkedAt: null,
        message: null,
        errorCode: null
    }
} else if (channel == "provider-runtimes:get-status") {
    {
        revision: 0,
        providers: {
            codex: runtime_ready,
            claude: runtime_ready,
            grok: runtime_ready,
            opencode: runtime_ready,
            antigravity: runtime_ready,
            cursor: runtime_ready,
            cline: runtime_ready,
            kimi: runtime_ready,
            pi: runtime_ready,
            muse: runtime_ready,
            devin: runtime_ready,
            copilot: runtime_ready,
            mistral: runtime_ready
        },
        toolRuntimes: {bun: runtime_ready}
    }
} else if (channel == "custom-providers:list") {
    []
} else if (channel == "custom-agents:list") {
    []
} else if (channel == "host:get-status") {
    {
        phase: "unconfigured",
        configured: false,
        enabledOnLaunch: false,
        serverId: null,
        serverName: null,
        apiUrl: null,
        logoUrl: null,
        appearance: null,
        apiOnline: false,
        remoteDesktopReady: false,
        remoteDesktopScreenRecordingDenied: false,
        remoteDesktopNeedsX11Session: false,
        remoteDesktopUnattended: false,
        remoteDesktopActiveSessions: 0,
        remoteDesktopMaxSessions: 0,
        message: null
    }
} else if (channel == "hosted-servers:list") {
    {available: false, lifecycleAvailable: false, servers: [], maxServers: null}
} else if (channel == "servers:take-pending-invite") {
    null
} else if (channel == "plugins:take-pending-listing") {
    null
} else if (channel == "marketplace:take-pending-listing") {
    null
} else if (channel == "agent-templates:take-pending-link") {
    null
} else if (channel == "remote-desktop:list") {
    []
} else if (channel == "agent:list-models") {
    // Real catalog: local OpenCode server (/api/model), text-output
    // models only, mapped to OpenBot's provider/model id convention
    // ("opencode/<modelID>" as stored in agent records). Falls back
    // to the static trio when the catalog is unreachable.
    let fallback = [
        {provider: "opencode", id: "opencode/muse-ember-1.1-free", name: "Muse Ember 1.1 Free", description: "OpenCode free-tier model (current roster default)", defaultReasoningEffort: "medium", supportedReasoningEfforts: ["low", "medium", "high"]},
        {provider: "opencode", id: "auto", name: "OpenCode Auto", description: "OpenCode automatic model selection", defaultReasoningEffort: "medium", supportedReasoningEfforts: ["medium"]},
        {provider: "copilot", id: "auto", name: "Copilot Auto", description: "GitHub Copilot automatic model selection", defaultReasoningEffort: "medium", supportedReasoningEfforts: ["medium"]}
    ];
    let catalog = [];
    try {
        let all = photon.opencode.catalog();
        catalog = filter(unique(map(slice(all, 0, 40), fn(m) {
            let mid = get(m, "id") ?? "unknown";
            let prov = get(m, "provider") ?? "opencode";
            {
                provider: prov,
                id: prov + "/" + mid,
                name: slice(mid, 0, 100),
                description: "OpenCode catalog",
                defaultReasoningEffort: "medium",
                supportedReasoningEfforts: ["low", "medium", "high"]
            }
        })), fn(o) { valid_model_id(o.id); });
    } catch (e) { catalog = []; }
    if (len(catalog) > 0) { catalog } else { fallback }
} else if (channel == "agent:list-conversation-reads") {
    let rows = photon.openbot.read_states();
    let states = {};
    for (row in rows) {
        states[row.agentId] = {
            unreadCount: row.unreadCount,
            firstUnreadMessageId: row.firstUnreadMessageId,
            throughMessageId: row.throughMessageId
        };
    }
    states
} else if (channel == "agent:mark-conversation-read") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.openbot.mark_read(sanitize_id(get(p, "agentId") ?? ""), get(p, "throughMessageId") ?? null)
} else if (channel == "agent:mark-conversation-unread") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.openbot.mark_unread(sanitize_id(get(p, "agentId") ?? ""), sanitize_id(get(p, "fromMessageId") ?? ""))
} else if (channel == "agent:get-sidebar-layout") {
    {revision: 0, sections: [], order: ["people", "unassigned"], agentAssignments: {}, agentOrder: []}
} else if (channel == "browser:open") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let url = get(p, "url") ?? "about:blank";
    let tab = photon.browser.tab_open(url, get(p, "ownerThreadId") ?? null, get(p, "ownerAgentId") ?? null);
    if ((get(p, "focus") ?? true) == true) {
        photon.browser.tab_activate(tab.id);
    }
    tab
} else if (channel == "browser:list-tabs") {
    photon.browser.tab_list()
} else if (channel == "browser:activate") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.browser.tab_activate(get(p, "tabId") ?? "");
    null
} else if (channel == "browser:close") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.browser.tab_close(get(p, "tabId") ?? "");
    null
} else if (channel == "browser:navigate") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.browser.tab_navigate(get(p, "tabId") ?? "", get(p, "url") ?? "about:blank");
    null
} else if (channel == "browser:reload") {
    null
} else if (channel == "browser:stop") {
    null
} else if (channel == "browser:take-control") {
    null
} else if (channel == "browser:release-control") {
    null
} else if (channel == "browser:start-live-view") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let tid = if (type(p) == "STRING") { p } else { get(p, "tabId") ?? "" };
    photon.browser.live_start(tid);
    null
} else if (channel == "browser:stop-live-view") {
    photon.browser.live_stop();
    null
} else if (channel == "browser:teach-start") {
    null
} else if (channel == "browser:teach-stop") {
    []
} else if (channel == "browser:capture-preview") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let tid = if (type(p) == "STRING") { p } else { get(p, "tabId") ?? "" };
    photon.browser.capture_preview(tid)
} else if (channel == "browser:open-picture-in-picture" || channel == "browser:window-open") {
    {x: 0, y: 0, width: 960, height: 600}
} else if (channel == "browser:local-sign-in-finish") {
    null
} else if (channel == "browser:element-notes-take") {
    []
} else if (channel == "browser:get-display-state") {
    {tabs: photon.browser.tab_list(), activeTabId: photon.browser.tab_active()}
} else if (channel == "browser:get-control-state") {
    {sessions: []}
} else if (channel == "agent:get-runtime-snapshot") {
    null
} else if (channel == "servers:list-direct-threads") {
    []
} else if (channel == "credits:get-state") {
    {available: false, currency: "eur", balance: 0, servers: [], currencies: []}
} else if (channel == "github-connector:status") {
    let gh_st = {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null};
    let gh_ok = false;
    try {
        let gh_r = photon.github_status();
        if (type(gh_r) == "RECORD" && (get(gh_r, "state") == "connected" || get(gh_r, "state") == "disconnected" || get(gh_r, "state") == "pending" || get(gh_r, "state") == "expired") && type(get(gh_r, "available")) == "BOOLEAN") { gh_st = gh_r; gh_ok = true; }
    } catch (e) { gh_ok = false; }
    gh_st
// @@ github-connector:connect  REPLACE disconnected stub shape (idempotent re-check, see status note)
} else if (channel == "onepassword-connector:status") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "bitwarden-connector:status") {
    {connected: false, connecting: false, serverUrl: null, error: null}
} else if (channel == "password-managers:list") {
    []
} else if (channel == "app:get-chat-windows") {
    []
} else if (channel == "auth:list-owner-transfers") {
    []
} else if (channel == "auth:list-extension-sign-in-requests") {
    {requests: [], snoozedUntil: null}
} else if (channel == "storage:get-disk") {
    let sd_out = null;
    let sd_ok = false;
    try {
        let sd_r = photon.storage_disk();
        if (type(sd_r) == "RECORD") {
            let sd_free = get(sd_r, "freeBytes");
            let sd_total = get(sd_r, "totalBytes");
            if ((type(sd_free) == "INTEGER" || type(sd_free) == "FLOAT") && (type(sd_total) == "INTEGER" || type(sd_total) == "FLOAT") && sd_free >= 0 && sd_total >= 0) { sd_out = {freeBytes: sd_free, totalBytes: sd_total}; sd_ok = true; }
        }
    } catch (e) { sd_ok = false; }
    sd_out
// @@ storage:get-usage  REPLACE null stub
// Shape: decodeOptionalStorageUsage — {scope,agentId,conversationId
// [,channelId],scannedAt,freeBytes,breakdown[],agents[],conversations[],
// files[],truncated}; null overall valid. Input echoes the renderer's
// {scope,agentId?,conversationId?,channelId?} (files-port/storage-usage).
// freeBytes is the REAL statvfs value over photon.storage_disk(); the
// category/agent/conversation/file lists are NOT scanned in this port and
// are reported empty with truncated:true (the decoder's incomplete flag)
// rather than as measured zeroes. Returns null (prior stub) when the
// scope/ids are invalid or the disk host fn is unavailable.
} else if (channel == "storage:get-usage") {
    let su_raw = args[0] ?? {};
    let su_p = arg_payload(su_raw);
    let su_scope = if (type(su_p) == "RECORD") { get(su_p, "scope") ?? "" } else { "" };
    let su_agent = if (type(su_p) == "RECORD") { get(su_p, "agentId") ?? null } else { null };
    let su_conv = if (type(su_p) == "RECORD") { get(su_p, "conversationId") ?? null } else { null };
    let su_chan = if (type(su_p) == "RECORD") { get(su_p, "channelId") ?? null } else { null };
    let su_ok = su_scope in ["host", "agent", "conversation", "channel"] && (su_agent == null || (is_string(su_agent) && len(su_agent) <= 128)) && (su_conv == null || (is_string(su_conv) && len(su_conv) <= 128)) && (su_chan == null || (is_string(su_chan) && len(su_chan) <= 128));
    let su_out = null;
    if (su_ok) {
        let su_free = null;
        let su_disk_ok = false;
        try {
            let su_r = photon.storage_disk();
            if (type(su_r) == "RECORD") {
                let su_f = get(su_r, "freeBytes");
                if ((type(su_f) == "INTEGER" || type(su_f) == "FLOAT") && su_f >= 0) { su_free = su_f; su_disk_ok = true; }
            }
        } catch (e) { su_disk_ok = false; }
        if (su_disk_ok) {
            let su_now_rows = photon.sqlite.query(DB, "SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now') AS now_iso");
            let su_now = if (len(su_now_rows) > 0) { su_now_rows[0].now_iso ?? "" } else { "" };
            su_out = {scope: su_scope, agentId: su_agent, conversationId: su_conv, scannedAt: su_now, freeBytes: su_free, breakdown: [], agents: [], conversations: [], files: [], truncated: true};
            if (is_string(su_chan)) { su_out["channelId"] = su_chan; }
        }
    }
    su_out
// @@ crm:overview  REPLACE all-empty stub
// Shape: isCrmOverview — {statuses:[{id,label|null,tone}],tags:[{id,
// label}],privateFields:[],agentIds:[],proposals:[],sources:[]} with
// tone in CRM_TONES, label<=80 trimmed, tag label<=40 trimmed (isStatus/
// isTag/isLabel). REAL reads over the OpenBot DB via photon.sqlite.query
// (no daemon change needed): crm_statuses verified 3 seeded rows
// (lead/customer/former) on 2026-12-15 while the stub returned [].
// proposals/sources stay []: crm_proposals/crm_sources verified 0 rows;
// their change-object/source mappers are deferred (unexercised paths),
// so re-audit before trusting non-empty tables there.
} else if (channel == "browser:set-visible") {
    null
} else if (channel == "browser:picture-in-picture-close") {
    null
} else if (channel == "dynamic-island:publish-presentation") {
    null
} else if (channel == "agent-dock:publish-presentation") {
    null
} else if (channel == "app:report-renderer-timing") {
    null
} else if (channel == "crm:settings") {
    let pref = read_own("crm");
    {enabled: get(pref, "enabled") ?? false}
} else if (channel == "crm:set-settings") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "enabled") ?? false;
    write_own("crm", {enabled: v});
    {enabled: v}
} else if (channel == "email:settings") {
    let pref = read_own("email");
    {enabled: get(pref, "enabled") ?? false}
} else if (channel == "email:set-settings") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "enabled") ?? false;
    write_own("email", {enabled: v});
    {enabled: v}
} else if (channel == "workflows:list") {
    wf_summaries("")
// -> next branch follows unchanged (workflows:list consumed no payload)

// REPLACE (main.as ~1299-1302):
// } else if (channel == "workflows:delete") {
//     null
// } else if (channel == "workflows:versions") {
//     []
} else if (channel == "storage:get-dashboard") {
    null
} else if (channel == "agent:routine-calendar") {
    {routines: [], runs: []}
} else if (channel == "messaging:get-slack-overview" || channel == "messaging:get-discord-overview" || channel == "messaging:get-telegram-overview" || channel == "messaging:get-whatsapp-overview") {
    {connections: [], accounts: []}
} else if (channel == "servers:get-presence-for") {
    {
        serverId: "local",
        members: [{id: "local-user", username: "you", name: null, email: null, role: "owner", createdAt: "2026-01-01T00:00:00.000Z", disabled: false, online: true, typingAgentId: null}],
        updatedAt: "2026-12-13T00:00:00.000Z"
    }
} else if (channel == "agent:list-active-queues") {
    null
} else if (channel == "agent:list-routines") {
    let rows = photon.sqlite.query(DB, "SELECT r.routine_id, r.agent_id, r.name, r.instruction, r.active, r.timezone, r.created_at, r.updated_at, r.limit_policy, r.missed_policy, r.run_in, t.trigger_id, t.schedule_json, t.next_run_at, t.created_at AS t_created, t.updated_at AS t_updated FROM projection_agent_routines r LEFT JOIN projection_routine_triggers t ON t.routine_id = r.routine_id ORDER BY r.created_at");
    map(rows, fn(row) {
        let trigger = if ((row.trigger_id ?? "") == "") {
            {id: row.routine_id, routineId: row.routine_id, schedule: {kind: "daily", time: "09:00"}, nextRunAt: row.updated_at, createdAt: row.created_at, updatedAt: row.updated_at}
        } else {
            {id: row.trigger_id, routineId: row.routine_id, schedule: json_parse(row.schedule_json ?? "{}"), nextRunAt: row.next_run_at, createdAt: row.t_created, updatedAt: row.t_updated}
        };
        {
            id: row.routine_id,
            agentId: row.agent_id,
            name: row.name,
            instruction: row.instruction,
            active: row.active == 1,
            timezone: row.timezone,
            trigger: trigger,
            limitPolicy: row.limit_policy ?? null,
            missedPolicy: row.missed_policy ?? null,
            runIn: row.run_in ?? null,
            createdAt: row.created_at,
            updatedAt: row.updated_at
        }
    })
} else if (channel == "agent:tasks:list") {
    let scoped0 = args[0] ?? {};
    let p0 = scoped0.payload ?? {};
    let aid0 = if (type(p0) == "STRING") { sanitize_id(p0) } else { sanitize_id(get(p0, "agentId") ?? "") };
    let tk_pref = read_own("host-agent-limit");
    let tk_limit = 16;
    let tk_lim_raw = get(tk_pref, "limit");
    if (type(tk_lim_raw) == "INTEGER" && tk_lim_raw >= 1 && tk_lim_raw <= 64) { tk_limit = tk_lim_raw; }
    let tk_rows = [];
    try { tk_rows = photon.sqlite.query(DB, "SELECT COALESCE(a.legacy_task_id, a.thread_id) AS task_id, a.thread_id, a.origin, a.title, a.outcome, a.error, a.created_at, a.updated_at, a.archived_at, a.routine_id, t.active_turn_id FROM projection_agent_threads a LEFT JOIN projection_threads t ON t.thread_id = a.thread_id WHERE a.agent_id = " + sql_str(aid0) + " ORDER BY a.archived_at IS NOT NULL, a.updated_at DESC, a.thread_id LIMIT 50"); } catch (e) { tk_rows = []; }
    let tk_tasks = map(tk_rows, fn(row) {
        let tk_closed = row.archived_at != null;
        let tk_active = null;
        if (!tk_closed && (row.active_turn_id ?? "") != "") { tk_active = row.active_turn_id; }
        let tk_state = "idle";
        if (tk_closed) { tk_state = "closed"; } else if (tk_active != null) { tk_state = "running"; }
        {
            id: row.task_id ?? row.thread_id,
            agentId: aid0,
            threadId: row.thread_id,
            origin: if (row.origin == "agent") { "agent" } else { "user" },
            title: slice(row.title ?? "", 0, 120),
            state: tk_state,
            outcome: row.outcome ?? null,
            hold: null,
            activeTurnId: tk_active,
            progress: null,
            error: if (row.outcome == "failed") { slice(row.error ?? "", 0, 2000) } else { null },
            queuedMessages: [],
            createdAt: row.created_at ?? "",
            updatedAt: row.updated_at ?? "",
            closedAt: row.archived_at ?? null,
            routineId: row.routine_id ?? null
        }
    });
    {agentId: aid0, tasks: tk_tasks, limit: tk_limit}
} else if (channel == "agent:read-conversation-page") {
    // Real paging with the app's own cursor format: base64url(JSON
    // {version,groupStart,groupFirst,groupId,turnRank,createdAt,
    // ordinal,messageId}); anchors: latest | before(cursor) |
    // around(messageId). Order key = the six ORDER_KEY_COLUMNS.
    let scoped = args[0] ?? {};
    let p = scoped.payload ?? {};
    let agent_id = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let limit_raw = get(p, "limit") ?? 50;
    let limit = if (type(limit_raw) == "INTEGER" && limit_raw >= 1 && limit_raw <= 100) { limit_raw } else { 50 };
    let anchor = get(p, "anchor") ?? {};
    let atype = get(anchor, "type") ?? "latest";
    let trows = photon.sqlite.query(DB, "SELECT thread_id, active_turn_id, last_event_sequence FROM projection_threads WHERE agent_id = '" + agent_id + "' ORDER BY (thread_id = 'openbot-thread-' || '" + agent_id + "') DESC LIMIT 1");
    let thread_id = "";
    let active_turn = null;
    let revision = 0;
    if (len(trows) > 0) {
        thread_id = trows[0].thread_id ?? "";
        active_turn = trows[0].active_turn_id;
        revision = trows[0].last_event_sequence ?? 0;
    }
    let col_list = "group_start, group_first, group_id, turn_rank, created_at, ordinal, message_id, message_json";
    let order_desc = "ORDER BY group_start DESC, group_first DESC, group_id DESC, turn_rank DESC, created_at DESC, ordinal DESC, message_id DESC";
    let key_tuple = fn(c) {
        "(" + sql_str(c.groupStart ?? "") + ", " + str(c.groupFirst ?? 0) + ", " + sql_str(c.groupId ?? "") + ", " + str(c.turnRank ?? 0) + ", " + sql_str(c.createdAt ?? "") + ", " + str(c.ordinal ?? 0) + ", " + sql_str(c.messageId ?? "") + ")"
    };
    let where_key = "thread_id = " + sql_str(thread_id);
    let page_error = "";
    if (atype == "before") {
        let cur = {};
        try { cur = json_parse(b64url_decode(get(anchor, "cursor") ?? "")); } catch (e) { cur = {}; }
        let nums_ok = type(get(cur, "groupFirst")) == "INTEGER" && type(get(cur, "turnRank")) == "INTEGER" && type(get(cur, "ordinal")) == "INTEGER" && type(get(cur, "groupStart")) == "STRING" && type(get(cur, "groupId")) == "STRING" && type(get(cur, "createdAt")) == "STRING";
        if (has(cur, "messageId") && nums_ok) {
            where_key = where_key + " AND (group_start, group_first, group_id, turn_rank, created_at, ordinal, message_id) < " + key_tuple(cur);
        }
    } else if (atype == "around") {
        let amid = sanitize_id(get(anchor, "messageId") ?? "");
        let arows = photon.sqlite.query(DB, "SELECT group_start, group_first, group_id, turn_rank, created_at, ordinal, message_id FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id) + " AND message_id = " + sql_str(amid) + " LIMIT 1");
        if (len(arows) > 0) {
            let arow = arows[0];
            let acur = {
                groupStart: arow.group_start, groupFirst: arow.group_first, groupId: arow.group_id,
                turnRank: arow.turn_rank, createdAt: arow.created_at, ordinal: arow.ordinal, messageId: arow.message_id
            };
            where_key = where_key + " AND (group_start, group_first, group_id, turn_rank, created_at, ordinal, message_id) <= " + key_tuple(acur);
        }
    }
    let rows = photon.sqlite.query(DB, "SELECT " + col_list + " FROM projection_thread_messages WHERE " + where_key + " " + order_desc + " LIMIT " + str(limit + 1));
    let has_older = len(rows) > limit;
    let take_rows = if (has_older) { slice(rows, 0, limit) } else { rows };
    let asc_rows = reverse(take_rows);
    let msgs = map(asc_rows, fn(r) { json_parse(r.message_json ?? "{}"); });
    // References: reply targets outside the page (main does the same).
    let page_ids = map(msgs, fn(m) { get(m, "id") ?? ""; });
    let ref_ids = [];
    for (m in msgs) {
        let rid = get(m, "replyToMessageId") ?? null;
        if (rid != null && !(rid in page_ids) && !(rid in ref_ids)) {
            ref_ids = push(ref_ids, sanitize_id(rid));
        }
    }
    let references = {};
    if (len(ref_ids) > 0) {
        let in_list = join(map(ref_ids, fn(x) { sql_str(x); }), ", ");
        let refrows = photon.sqlite.query(DB, "SELECT message_id, message_json FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id) + " AND message_id IN (" + in_list + ")");
        for (rr in refrows) {
            references[rr.message_id] = json_parse(rr.message_json ?? "{}");
        }
    }
    let older_cursor = null;
    if (has_older && len(asc_rows) > 0) {
        let first = asc_rows[0];
        let cursor_rec = {
            version: 2,
            groupStart: first.group_start,
            groupFirst: first.group_first,
            groupId: first.group_id,
            turnRank: first.turn_rank,
            createdAt: first.created_at,
            ordinal: first.ordinal,
            messageId: first.message_id
        };
        older_cursor = b64url_encode(json_stringify(cursor_rec));
    }
    {
        agentId: agent_id,
        threadId: if (thread_id == "") { null } else { thread_id },
        activeTurnId: active_turn,
        revision: revision,
        messages: msgs,
        references: references,
        pageInfo: {hasOlder: has_older, olderCursor: older_cursor}
    }
} else if (channel == "agent:get-usage") {
    {limits: []}
} else if (channel == "agent:list-waits") {
    let scoped1 = args[0] ?? {};
    let p1 = scoped1.payload ?? {};
    let aid1 = if (type(p1) == "STRING") { sanitize_id(p1) } else { sanitize_id(get(p1, "agentId") ?? "") };
    {agentId: aid1, waits: []}
} else if (channel == "agent:list-queue") {
    let scoped2 = args[0] ?? {};
    let p2 = scoped2.payload ?? {};
    let aid2 = if (type(p2) == "STRING") { sanitize_id(p2) } else { sanitize_id(get(p2, "agentId") ?? "") };
    {agentId: aid2, deliveries: []}
} else if (channel == "agent:list-pinned-messages") {
    let scoped3 = args[0] ?? {};
    let p3 = scoped3.payload ?? {};
    let aid3 = if (type(p3) == "STRING") { sanitize_id(p3) } else { sanitize_id(get(p3, "agentId") ?? "") };
    {agentId: aid3, pins: photon.openbot.pinned(aid3)}
} else if (channel == "agent:set-message-reaction") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.openbot.react(sanitize_id(get(p, "agentId") ?? ""), sanitize_id(get(p, "messageId") ?? ""), get(p, "emoji") ?? null);
    null
} else if (channel == "agent:delete-conversation-message") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.openbot.delete_message(sanitize_id(get(p, "agentId") ?? ""), sanitize_id(get(p, "messageId") ?? ""));
    null
} else if (channel == "agent:set-message-pinned") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = sanitize_id(get(p, "agentId") ?? "");
    let mid = sanitize_id(get(p, "messageId") ?? "");
    let pinned = get(p, "pinned") ?? true;
    photon.openbot.set_pinned(aid, mid, pinned);
    {agentId: aid, pins: photon.openbot.pinned(aid)}
} else if (channel == "host-admin:get-personality") {
    let pref = read_own("personality");
    let style = get(pref, "responseStyle") ?? "natural";
    {responseStyle: if (style == "classic") { "classic" } else { "natural" }}
} else if (channel == "host-admin:set-personality") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let style = get(p, "responseStyle") ?? "natural";
    if (!(style == "natural" || style == "classic")) {
        {error: "invalid responseStyle: " + style}
    } else {
        write_own("personality", {responseStyle: style});
        {responseStyle: style}
    }
} else if (channel == "host-admin:get-turn-limits") {
    let pref = read_own("turn-limits");
    {
        turnLimit: get(pref, "turnLimit") ?? null,
        automaticTurnLimit: get(pref, "automaticTurnLimit") ?? null,
        agentTaskLimit: get(pref, "agentTaskLimit") ?? null,
        defaultAgentTaskLimit: get(pref, "defaultAgentTaskLimit") ?? 4
    }
} else if (channel == "host-admin:set-turn-limits") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cur = read_own("turn-limits");
    let merged = merge({turnLimit: null, automaticTurnLimit: null, agentTaskLimit: null, defaultAgentTaskLimit: 4}, cur, p);
    write_own("turn-limits", merged);
    {
        turnLimit: get(merged, "turnLimit") ?? null,
        automaticTurnLimit: get(merged, "automaticTurnLimit") ?? null,
        agentTaskLimit: get(merged, "agentTaskLimit") ?? null,
        defaultAgentTaskLimit: get(merged, "defaultAgentTaskLimit") ?? 4
    }
} else if (channel == "agent:list-installed-skills") {
    []
} else if (channel == "servers:mcp:list") {
    mcp_list_load()
} else if (channel == "agent:tasks:reads") {
    []
} else if (channel == "host-admin:get-remote-chat-content") {
    let pref = read_own("host-remote-chat-content");
    {enabled: get(pref, "enabled") ?? false}
} else if (channel == "agent:send-message") {
    // Stopped-app dispatch write-back (photon.openbot.send). Text-only:
    // attachments/replies/tasks are rejected visibly, never faked.
    let scoped_s = args[0] ?? {};
    let sp = scoped_s.payload ?? {};
    let s_agent = sanitize_id(get(sp, "agentId") ?? "");
    let s_text = get(sp, "text") ?? "";
    let s_client = get(sp, "clientMessageId") ?? null;
    let s_attach = get(sp, "attachmentDraftIds") ?? [];
    let s_reply = get(sp, "replyToMessageId") ?? null;
    if (len(s_attach) > 0 || s_reply != null || get(sp, "taskId") != null) {
        {error: "photon port send supports text only (attachments/replies/tasks pending)"}
    } else if (s_agent == "" || s_text == "") {
        {error: "agent:send-message requires agentId and text"}
    } else {
        photon.openbot.send(s_agent, s_text, s_client)
    }
} else if (channel == "near-wallet:status") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "app:set-appearance-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let path = CFG + "openbot-appearance-preference-v1.json";
    let cur = read_json_file(path);
    let merged = merge(cur, p);
    write_pref(path, merged);
    {
        appearance: get(merged, "appearance") ?? "dark",
        transparentWindow: get(merged, "transparentWindow") ?? false,
        palette: get(merged, "palette") ?? null,
        palettes: get(merged, "palettes") ?? [],
        chatBackgroundLight: get(merged, "chatBackgroundLight") ?? null,
        chatBackgroundDark: get(merged, "chatBackgroundDark") ?? null,
        interfaceFont: get(merged, "interfaceFont") ?? null,
        codeFont: get(merged, "codeFont") ?? null
    }
} else if (channel == "app:set-logo-color-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let path = CFG + "openbot-logo-color-preference-v1.json";
    let cur = read_json_file(path);
    let merged = merge(cur, p);
    write_pref(path, merged);
    {color: get(merged, "color") ?? "white"}
} else if (channel == "app:set-analytics-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let path = CFG + "openbot-analytics-preference-v1.json";
    let cur = read_json_file(path);
    let merged = merge(cur, p);
    write_pref(path, merged);
    {enabled: get(merged, "enabled") ?? false}
} else if (channel == "app:set-behavior-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let path = CFG + "openbot-app-behavior-preference-v1.json";
    let cur = read_json_file(path);
    let merged = merge(cur, p);
    write_pref(path, merged);
    {
        launchAtLogin: get(merged, "launchAtLogin") ?? null,
        keepRunningInBackground: get(merged, "keepRunningInBackground") ?? null,
        keepAwake: get(merged, "keepAwake") ?? null,
        keepAwakeOnBattery: get(merged, "keepAwakeOnBattery") ?? null,
        quitGuard: get(merged, "quitGuard") ?? null
    }
} else if (channel == "dynamic-island:set-preference") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let path = CFG + "openbot-dynamic-island-preference-v1.json";
    let cur = read_json_file(path);
    let merged = merge(cur, p);
    write_pref(path, merged);
    {
        enabled: get(merged, "enabled") ?? false,
        hapticsEnabled: get(merged, "hapticsEnabled") ?? true,
        idleVisible: get(merged, "idleVisible") ?? true,
        additionalDisplaysEnabled: get(merged, "additionalDisplaysEnabled") ?? true,
        widthPercent: get(merged, "widthPercent") ?? 100,
        heightPercent: get(merged, "heightPercent") ?? 100,
        serverVisibility: get(merged, "serverVisibility") ?? {},
        newServersVisible: get(merged, "newServersVisible") ?? true
    }
} else if (channel == "terminal:open") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = sanitize_id(get(p, "agentId") ?? "");
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let cwd = if (len(wrows) > 0) { wrows[0].wp ?? "" } else { "" };
    photon.terminal.open(aid, cwd)
} else if (channel == "terminal:write") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.terminal.write(sanitize_id(get(p, "agentId") ?? ""), get(p, "data") ?? "");
    null
} else if (channel == "terminal:resize") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    photon.terminal.resize(sanitize_id(get(p, "agentId") ?? ""), get(p, "cols") ?? 80, get(p, "rows") ?? 24);
    null
} else if (channel == "billing:get-state") {
    {available: false, hasCustomer: false, servers: []}
} else if (channel == "skills:local-list") {
    []
} else if (channel == "skills:list-installed") {
    []
} else if (channel == "crm:overview") {
    let co_statuses = [];
    let co_srows = photon.sqlite.query(DB, "SELECT status_id, label, tone FROM crm_statuses ORDER BY position ASC, status_id ASC LIMIT 50");
    for (co_row in co_srows) {
        let co_id = co_row.status_id ?? "";
        let co_label = co_row.label ?? null;
        let co_tone = co_row.tone ?? "";
        if (is_string(co_id) && len(co_id) > 0 && len(co_id) <= 128 && (co_label == null || (is_string(co_label) && len(co_label) <= 80 && len(trim(co_label)) > 0 && trim(co_label) == co_label)) && co_tone in ["info-light", "secondary", "outline", "warning-light", "success-light", "primary-light"]) {
            co_statuses = push(co_statuses, {id: co_id, label: co_label, tone: co_tone});
        }
    }
    let co_tags = [];
    let co_trows = photon.sqlite.query(DB, "SELECT tag_id, label FROM crm_tags ORDER BY tag_id ASC LIMIT 500");
    for (co_trow in co_trows) {
        let co_tid = co_trow.tag_id ?? "";
        let co_tlabel = co_trow.label ?? "";
        if (is_string(co_tid) && len(co_tid) > 0 && len(co_tid) <= 128 && is_string(co_tlabel) && len(co_tlabel) <= 40 && len(trim(co_tlabel)) > 0 && trim(co_tlabel) == co_tlabel) {
            co_tags = push(co_tags, {id: co_tid, label: co_tlabel});
        }
    }
    let co_pfields = [];
    let co_pf_ok = ["name", "contactName", "contactEmail", "phone", "billingEmail", "domain", "taxId", "address", "stripeCustomerId", "notes", "amounts", "dates", "status", "tags", "plans", "method", "owner"];
    let co_pfrows = photon.sqlite.query(DB, "SELECT field FROM crm_private_fields ORDER BY field ASC LIMIT 17");
    for (co_pfrow in co_pfrows) {
        let co_field = co_pfrow.field ?? "";
        if (co_field in co_pf_ok && !(co_field in co_pfields)) { co_pfields = push(co_pfields, co_field); }
    }
    let co_agents = [];
    let co_arows = photon.sqlite.query(DB, "SELECT agent_id FROM crm_agent_access ORDER BY agent_id ASC LIMIT 500");
    for (co_arow in co_arows) {
        let co_aid = co_arow.agent_id ?? "";
        if (is_string(co_aid) && len(co_aid) > 0 && len(co_aid) <= 128 && !(co_aid in co_agents)) { co_agents = push(co_agents, co_aid); }
    }
    {statuses: co_statuses, tags: co_tags, privateFields: co_pfields, agentIds: co_agents, proposals: [], sources: []}
} else if (channel == "crm:customers") {
    {customers: [], next: null}
} else if (channel == "email:overview") {
    {accounts: [], folders: [], tags: [], rules: []}
} else if (channel == "email:list") {
    {threads: [], next: null}
} else if (channel == "email:thread") {
    {messages: []}
} else if (channel == "messaging:get-discord-access") {
    {allowedRoles: []}
} else if (channel == "messaging:start-whatsapp-link") {
    {status: "idle", qr: null, code: null, workspaceId: null, error: null}
} else if (channel == "storage:change-dashboard") {
    {error: "storage:change-dashboard not available in the Photon port (local mode)"}
} else if (channel == "remote-desktop:check-setup") {
    {
        platform: "linux",
        hostName: "This Computer",
        username: "you",
        checkedAt: null,
        screenRecording: "unavailable",
        accessibility: "unavailable",
        service: "unavailable",
        displays: "unavailable",
        guiSession: "unavailable",
        restartRequired: false,
        activeSessions: 0,
        message: "Remote desktop is not available in the Photon port"
    }
} else if (channel == "app:set-provider-on" || channel == "app:set-provider-api-key" || channel == "app:set-provider-account-pool" || channel == "app:set-live-voice-account") {
    {error: "app:set-provider-on not available in the Photon port (local mode)"}
} else if (channel == "agent:interrupt") {
    // Payload {agentId, turnId?} (parseInterrupt). decodeVoid. Daemon host
    // kills the Photon turn provider pid; the turn loop then settles the
    // turn/delivery/assistant as `interrupted`. No active turn = truthful
    // no-op. A live Electron-owned turn stays the honest error (host gate).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let turn_raw = get(prec, "turnId");
    let turn_s = if (type(turn_raw) == "STRING") { sanitize_id(turn_raw) } else { "" };
    let trows2 = if (turn_s == "" && aid != "") { photon.sqlite.query(DB, "SELECT active_turn_id FROM projection_threads WHERE agent_id = '" + aid + "' ORDER BY (thread_id = 'openbot-thread-' || '" + aid + "') DESC LIMIT 1") } else { [] };
    let turn_id = if (turn_s != "") { turn_s } else if (len(trows2) > 0) { sanitize_id(trows2[0].active_turn_id ?? "") } else { "" };
    if (aid == "" || turn_id == "") {
        null
    } else {
        let failed = false;
        try { photon.openbot.turn_interrupt(aid, turn_id); } catch (e) { failed = true; }
        if (failed) { {error: "agent:interrupt cannot interrupt a live Electron turn from the Photon port (stopped-app model)"} } else { null }
    }
} else if (channel == "app:list-installed-fonts") {
    []
} else if (channel == "app:open-settings") {
    null
} else if (channel == "app:open-update-settings") {
    null
} else if (channel == "app:open-external") {
    null
} else if (channel == "app:open-url") {
    null
} else if (channel == "app:list-external-link-browsers") {
    []
} else if (channel == "app:choose-external-link-app") {
    null
} else if (channel == "app:open-chat-window") {
    null
} else if (channel == "app:chat-windows") {
    []
} else if (channel == "app:open-email-window") {
    null
} else if (channel == "app:open-dashboard-window") {
    null
} else if (channel == "app:quit-shortcut-hint") {
    null
} else if (channel == "app:provider-usage-resets") {
    []
} else if (channel == "voice:append-stream") {
    null
} else if (channel == "voice:cancel-stream") {
    null
} else if (channel == "voice:warm-speech") {
    null
} else if (channel == "voice:get-server") {
    null
} else if (channel == "voice:set-server") {
    null
} else if (channel == "voice:server-settings") {
    null
} else if (channel == "voice:stop-live") {
    null
} else if (channel == "dynamic-island:geometry") {
    null
} else if (channel == "dynamic-island:perform-action") {
    null
} else if (channel == "dynamic-island:perform-haptic") {
    null
} else if (channel == "dynamic-island:open-browser-takeover") {
    null
} else if (channel == "dynamic-island:set-interactive") {
    null
} else if (channel == "dynamic-island:set-input-region") {
    null
} else if (channel == "dynamic-island:set-xwayland") {
    null
} else if (channel == "browser-dock:publish-presentation") {
    null
} else if (channel == "browser-dock:get-presentation") {
    null
} else if (channel == "browser-dock:presentation") {
    null
} else if (channel == "browser-dock:perform-action") {
    null
} else if (channel == "browser-dock:set-frame") {
    null
} else if (channel == "agent-dock:get-presentation") {
    null
} else if (channel == "agent-dock:presentation") {
    null
} else if (channel == "agent-dock:perform-action") {
    null
} else if (channel == "agent-dock:set-interactive") {
    null
} else if (channel == "agent-dock:set-input-region") {
    null
} else if (channel == "agent-dock:set-extent") {
    null
} else if (channel == "agent-dock:set-xwayland") {
    null
} else if (channel == "agent-dock:close-chat") {
    null
} else if (channel == "agent-dock:drag") {
    null
// --- computer-use:* (X11 Photon-native driver; daemon: photon.computer.*) ---
} else if (channel == "computer-use:get-state") {
    let cu_probe = {};
    try { cu_probe = photon.computer.probe(); } catch (e) { cu_probe = {}; }
    let cu_ready = type(cu_probe) == "RECORD" && get(cu_probe, "display") == true && get(cu_probe, "xdotool") == true && get(cu_probe, "screenshot") == true;
    if (cu_ready) {
        {status: "ready", permissions: [], message: null}
    } else {
        {status: "driver-missing", permissions: [], message: "Computer use driver is not available (requires an X11 DISPLAY, xdotool, and gnome-screenshot)"}
    }
} else if (channel == "computer-use:open-permission-pane") {
    // Decoder is decodeComputerUseState; Linux has no permission pane and
    // permissions is always [] — returning fresh state is the truthful
    // no-op (never xdg-open an x-apple.* URL).
    let cu_probe2 = {};
    try { cu_probe2 = photon.computer.probe(); } catch (e) { cu_probe2 = {}; }
    let cu_ready2 = type(cu_probe2) == "RECORD" && get(cu_probe2, "display") == true && get(cu_probe2, "xdotool") == true && get(cu_probe2, "screenshot") == true;
    if (cu_ready2) {
        {status: "ready", permissions: [], message: null}
    } else {
        {status: "driver-missing", permissions: [], message: "Computer use driver is not available (requires an X11 DISPLAY, xdotool, and gnome-screenshot)"}
    }
} else if (channel == "computer-use:close-permission-help") {
    // Vacuous no-op: this port never opens a permission-help window.
    // decodeVoid accepts null.
    null
} else if (channel == "computer-use:get-permission-app") {
    // No permission app on Linux; decodeComputerUsePermissionApp allows null.
    null
} else if (channel == "computer-use:start-permission-app-drag") {
    {error: "computer-use:start-permission-app-drag not available in the Photon port (Linux has no permission app to drag)"}
} else if (channel == "computer-use:reveal-permission-app") {
    {error: "computer-use:reveal-permission-app not available in the Photon port (Linux has no permission app to reveal)"}
} else if (channel == "mac-automation:request") {
    let cu_raw = args[0] ?? [];
    let cu_targs = arg_payload(cu_raw);
    let cu_list = if (type(cu_targs) == "ARRAY") { cu_targs } else if (type(cu_raw) == "ARRAY") { cu_raw } else { [] };
    let cu_known = ["calendar", "contacts", "mail", "notes", "reminders", "messages", "safari"];
    map(filter(cu_list, fn(t) { type(t) == "STRING" && t in cu_known }), fn(t) { {target: t, status: "failed"} })
} else if (channel == "background-processes:list") {
} else if (channel == "background-processes:list") {
    null
} else if (channel == "background-processes:stop") {
    null
} else if (channel == "skills:local-get") {
    []
} else if (channel == "skills:local-create") {
    []
} else if (channel == "skills:local-revise") {
    []
} else if (channel == "skills:list") {
    []
} else if (channel == "skills:get") {
    []
} else if (channel == "skills:get-by-slug") {
    []
} else if (channel == "skills:plugin-catalog") {
    null
} else if (channel == "skills:list-mine") {
    []
} else if (channel == "skills:choose-package") {
    null
} else if (channel == "skills:uninstall") {
    null
} else if (channel == "provider-detection:scan-model-servers") {
    []
} else if (channel == "provider-detection:scan-agents") {
    []
} else if (channel == "acp-registry:search") {
    []
} else if (channel == "acp-registry:installed") {
    []
} else if (channel == "acp-registry:status") {
    []
} else if (channel == "acp-registry:cancel") {
    null
} else if (channel == "acp-registry:remove") {
    null
} else if (channel == "custom-agents:usage") {
    []
} else if (channel == "provider-admin:start-host-sign-in") {
    {error: "provider-admin:start-host-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:accounts") {
    []
} else if (channel == "provider-admin:start-account-sign-in") {
    {error: "provider-admin:start-account-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:cancel-account-sign-in") {
    {error: "provider-admin:cancel-account-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:connect-account-key") {
    {error: "provider-admin:connect-account-key not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:submit-account-code-login") {
    {error: "provider-admin:submit-account-code-login not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:cancel-account-code-login") {
    {error: "provider-admin:cancel-account-code-login not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:rename-account") {
    {error: "provider-admin:rename-account not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:remove-account") {
    {error: "provider-admin:remove-account not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:set-account-pool") {
    {error: "provider-admin:set-account-pool not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:set-live-voice-account") {
    {error: "provider-admin:set-live-voice-account not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:usage-resets") {
    []
} else if (channel == "provider-admin:sign-out") {
    {error: "provider-admin:sign-out not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:start-relay-sign-in") {
    {error: "provider-admin:start-relay-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:start-account-relay-sign-in") {
    {error: "provider-admin:start-account-relay-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:open-relay-sign-in") {
    {error: "provider-admin:open-relay-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:paste-relay-sign-in") {
    {error: "provider-admin:paste-relay-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:list-custom-providers") {
    []
} else if (channel == "provider-admin:provider-use") {
    []
} else if (channel == "provider-admin:set-provider-use") {
    []
} else if (channel == "messaging:connect-slack-workspace") {
    {error: "messaging:connect-slack-workspace not available in the Photon port (local mode)"}
} else if (channel == "messaging:disconnect-slack-workspace") {
    {error: "messaging:disconnect-slack-workspace not available in the Photon port (local mode)"}
} else if (channel == "messaging:reconnect-slack-workspace") {
    {error: "messaging:reconnect-slack-workspace not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-slack-enabled") {
    {error: "messaging:set-slack-enabled not available in the Photon port (local mode)"}
} else if (channel == "messaging:connect-discord-guild") {
    {error: "messaging:connect-discord-guild not available in the Photon port (local mode)"}
} else if (channel == "messaging:disconnect-discord-guild") {
    {error: "messaging:disconnect-discord-guild not available in the Photon port (local mode)"}
} else if (channel == "messaging:reconnect-discord-guild") {
    {error: "messaging:reconnect-discord-guild not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-discord-enabled") {
    {error: "messaging:set-discord-enabled not available in the Photon port (local mode)"}
} else if (channel == "messaging:connect-telegram-chat") {
    {error: "messaging:connect-telegram-chat not available in the Photon port (local mode)"}
} else if (channel == "messaging:disconnect-telegram-chat") {
    {error: "messaging:disconnect-telegram-chat not available in the Photon port (local mode)"}
} else if (channel == "messaging:reconnect-telegram-chat") {
    {error: "messaging:reconnect-telegram-chat not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-telegram-enabled") {
    {error: "messaging:set-telegram-enabled not available in the Photon port (local mode)"}
} else if (channel == "messaging:cancel-whatsapp-link") {
    {error: "messaging:cancel-whatsapp-link not available in the Photon port (local mode)"}
} else if (channel == "messaging:disconnect-whatsapp-number") {
    {error: "messaging:disconnect-whatsapp-number not available in the Photon port (local mode)"}
} else if (channel == "messaging:reconnect-whatsapp-number") {
    {error: "messaging:reconnect-whatsapp-number not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-whatsapp-enabled") {
    {error: "messaging:set-whatsapp-enabled not available in the Photon port (local mode)"}
} else if (channel == "messaging:add-whatsapp-sender") {
    {error: "messaging:add-whatsapp-sender not available in the Photon port (local mode)"}
} else if (channel == "messaging:remove-whatsapp-sender") {
    {error: "messaging:remove-whatsapp-sender not available in the Photon port (local mode)"}
} else if (channel == "messaging:answer-whatsapp-request") {
    {error: "messaging:answer-whatsapp-request not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-whatsapp-own-number") {
    {error: "messaging:set-whatsapp-own-number not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-whatsapp-working-message") {
    {error: "messaging:set-whatsapp-working-message not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-whatsapp-status-reactions") {
    {error: "messaging:set-whatsapp-status-reactions not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-whatsapp-sender-read-only") {
    {error: "messaging:set-whatsapp-sender-read-only not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-connect") {
    {error: "messaging:host-connect not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-disconnect") {
    {error: "messaging:host-disconnect not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-reconnect") {
    {error: "messaging:host-reconnect not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-enabled") {
    {error: "messaging:host-set-enabled not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-cancel-whatsapp-link") {
    {error: "messaging:host-cancel-whatsapp-link not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-disconnect-whatsapp-number") {
    {error: "messaging:host-disconnect-whatsapp-number not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-reconnect-whatsapp-number") {
    {error: "messaging:host-reconnect-whatsapp-number not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-whatsapp-enabled") {
    {error: "messaging:host-set-whatsapp-enabled not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-add-whatsapp-sender") {
    {error: "messaging:host-add-whatsapp-sender not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-remove-whatsapp-sender") {
    {error: "messaging:host-remove-whatsapp-sender not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-answer-whatsapp-request") {
    {error: "messaging:host-answer-whatsapp-request not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-whatsapp-own-number") {
    {error: "messaging:host-set-whatsapp-own-number not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-whatsapp-working-message") {
    {error: "messaging:host-set-whatsapp-working-message not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-whatsapp-status-reactions") {
    {error: "messaging:host-set-whatsapp-status-reactions not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-whatsapp-sender-read-only") {
    {error: "messaging:host-set-whatsapp-sender-read-only not available in the Photon port (local mode)"}
} else if (channel == "host-admin:rotate-host-key") {
    null
} else if (channel == "host-admin:restart-host") {
    null
} else if (channel == "host-admin:get-update-status") {
    null
} else if (channel == "host-admin:check-for-update") {
    null
} else if (channel == "host-admin:start-update") {
    null
} else if (channel == "host-admin:cancel-update") {
    null
} else if (channel == "host-admin:set-update-settings") {
    null
} else if (channel == "host-admin:get-voice-model") {
    []
} else if (channel == "host-admin:change-voice-model") {
    []
} else if (channel == "host-admin:get-skill-learning") {
    []
} else if (channel == "host-admin:set-skill-learning") {
    []
} else if (channel == "host-admin:get-provider-environment") {
    []
} else if (channel == "host-admin:set-provider-environment") {
    []
} else if (channel == "host-admin:get-model-visibility") {
    []
} else if (channel == "host-admin:set-model-visibility") {
    []
} else if (channel == "host-admin:get-audit-log") {
    null
} else if (channel == "github-connector:open-verification") {
    null
} else if (channel == "github-connector:open-install") {
    null
} else if (channel == "github-connector:host-open-verification") {
    null
} else if (channel == "github-connector:host-open-install") {
    null
} else if (channel == "password-managers:open-sign-in") {
    {error: "password-managers:open-sign-in not available in the Photon port (local mode)"}
} else if (channel == "password-managers:host-list") {
    []
} else if (channel == "password-managers:host-open-sign-in") {
    {error: "password-managers:host-open-sign-in not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:open-signing") {
    {error: "near-wallet:open-signing not available in the Photon port (local mode)"}
} else if (channel == "vault:copy") {
    {error: "vault:copy not available in the Photon port (local mode)"}
} else if (channel == "vault:import-csv") {
    {error: "vault:import-csv not available in the Photon port (local mode)"}
} else if (channel == "vault:host-copy") {
    {error: "vault:host-copy not available in the Photon port (local mode)"}
} else if (channel == "vault:host-import-csv") {
    {error: "vault:host-import-csv not available in the Photon port (local mode)"}
} else if (channel == "onepassword-connector:open-app") {
    {error: "onepassword-connector:open-app not available in the Photon port (local mode)"}
} else if (channel == "hosted-sites:delete") {
    null
} else if (channel == "billing:open-portal") {
    {error: "billing:open-portal not available in the Photon port (local mode)"}
} else if (channel == "credits:open-checkout") {
    {error: "credits:open-checkout not available in the Photon port (local mode)"}
} else if (channel == "license:open-checkout") {
    {error: "license:open-checkout not available in the Photon port (local mode)"}
} else if (channel == "hosted-servers:delete") {
    null
} else if (channel == "hosted-servers:lifecycle") {
    null
} else if (channel == "local-servers:restart") {
    null
} else if (channel == "local-servers:delete") {
    null
} else if (channel == "marketplace-agents:list") {
    []
} else if (channel == "marketplace-agents:get") {
    []
} else if (channel == "marketplace-agents:get-listing") {
    []
} else if (channel == "marketplace-agents:list-mine") {
    []
} else if (channel == "agent-templates:preview") {
    null
} else if (channel == "agent-templates:unpublish") {
    null
} else if (channel == "auth:cancel-mobile-connect") {
    null
} else if (channel == "auth:revoke-mobile-connect-link") {
    null
} else if (channel == "auth:revoke-account-session") {
    null
} else if (channel == "auth:revoke-mobile-connected-device") {
    null
} else if (channel == "auth:decline-owner-transfer") {
    null
} else if (channel == "auth:unsnooze-extension-sign-in") {
    null
} else if (channel == "auth:owner-transfers-changed") {
    null
} else if (channel == "auth:extension-sign-in-requests-changed") {
    null
} else if (channel == "notifications:test") {
    null
} else if (channel == "notifications:open-settings") {
    null
} else if (channel == "agent:set-voices") {
    null
} else if (channel == "agent:delete") {
    null
} else if (channel == "agent:search-conversation-messages") {
    []
} else if (channel == "agent:open-message-link") {
    null
} else if (channel == "agent:paste-message-link") {
    null
} else if (channel == "agent:cancel-message-link") {
    null
} else if (channel == "agent:search-conversation-files") {
    []
} else if (channel == "agent:set-message-reaction") {
    null
} else if (channel == "agent:delete-conversation-message") {
    null
} else if (channel == "agent:cancel-wait") {
    null
} else if (channel == "agent:acknowledge-failed-turn") {
    null
} else if (channel == "agent:cancel-queued-message") {
    null
} else if (channel == "agent:steer-queued-message") {
    null
} else if (channel == "agent:update-queued-message") {
    null
} else if (channel == "agent:reorder-queue") {
    null
} else if (channel == "agent:clear-context") {
    null
} else if (channel == "agent:delete-history") {
    null
} else if (channel == "agent:compact-context") {
    // Payload agentId STRING or {agentId}. decodeVoid. Daemon host with
    // task_id="" (main thread): reserve + background provider
    // summarization; see agent:tasks:compact-context. (Was a fake null.)
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    if (aid == "") {
        {error: "agent:compact-context requires agentId"}
    } else {
        let failed = false;
        try { photon.openbot.task_compact(aid); } catch (e) { failed = true; }
        if (failed) { {error: "agent:compact-context failed: " + aid} } else { null }
    }
} else if (channel == "agent:respond-to-prompt") {
    null
} else if (channel == "agent:respond-to-approval") {
    null
} else if (channel == "agent:respond-to-media-approval") {
    null
} else if (channel == "agent:respond-to-credits-hold") {
    null
} else if (channel == "agent:set-credits-ask-muted") {
    null
} else if (channel == "agent:list-pending-prompts") {
    []
} else if (channel == "agent:respond-to-browser-secret") {
    null
} else if (channel == "agent:respond-to-browser-takeover") {
    null
} else if (channel == "agent:get-memory-selection") {
    // Real read: selections joined from agent_memory_selections (payload =
    // agentId string). decodeOptionalMemorySelection allows null; we return
    // the real state. usedBytes = sum of essential memory text lengths,
    // budgetBytes is pinned to 8192 by isAgentMemorySelectionState.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let em_srows = if (aid == "") { [] } else { photon.sqlite.query(DB, "SELECT m.memory_id AS mid, COALESCE(s.inclusion, 'searchable') AS inc, COALESCE(s.user_controlled, 0) AS uc, COALESCE(s.revision, 0) AS rev FROM projection_agent_memories m LEFT JOIN agent_memory_selections s ON s.memory_id = m.memory_id WHERE m.agent_id = " + sql_str(aid) + " ORDER BY m.created_at, m.memory_id") };
    let em_sel = [];
    for (em_srow in em_srows) {
        em_sel = push(em_sel, {memoryId: em_srow.mid, inclusion: em_srow.inc, userControlled: em_srow.uc == 1, revision: em_srow.rev});
    }
    let em_urows = if (aid == "") { [] } else { photon.sqlite.query(DB, "SELECT COALESCE(SUM(LENGTH(m.text)), 0) AS used_bytes FROM projection_agent_memories m JOIN agent_memory_selections s ON s.memory_id = m.memory_id WHERE m.agent_id = " + sql_str(aid) + " AND s.inclusion = 'essential'") };
    let em_used = if (len(em_urows) > 0) { em_urows[0].used_bytes ?? 0 } else { 0 };
    {selections: em_sel, usedBytes: em_used, budgetBytes: 8192}
// @@ agent:create-memory  REPLACE honest stub (main.as:1725-1726)
} else if (channel == "agent:list-memories") {
    // Real read: projection_agent_memories for the agent (payload = agentId
    // string, renderer agentMemoriesPort.list). decodeMemories/isAgentMemory:
    // site must be OMITTED when null (guard allows undefined, not null).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let em_rows = if (aid == "") { [] } else { photon.sqlite.query(DB, "SELECT memory_id, agent_id, text, origin, source_turn_id, created_at, updated_at, site FROM projection_agent_memories WHERE agent_id = " + sql_str(aid) + " ORDER BY updated_at DESC, memory_id") };
    let em_out = [];
    for (em_row in em_rows) {
        let em_rec = {id: em_row.memory_id, agentId: em_row.agent_id, text: em_row.text, origin: em_row.origin, sourceTurnId: em_row.source_turn_id, createdAt: em_row.created_at, updatedAt: em_row.updated_at};
        if (em_row.site != null) { em_rec["site"] = em_row.site; }
        em_out = push(em_out, em_rec);
    }
    em_out
// @@ agent:get-memory-selection  REPLACE fake-null stub (main.as:1283-1284)
} else if (channel == "agent:delete-memory") {
    // Payload {agentId, memoryId}; decoder is decodeVoid (null). Idempotent:
    // deleting an already-gone memory is the desired end state, still null.
    // Selection row cascades via FK; FTS cleaned by agent_memory_delete trigger.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let mid = if (type(p) == "RECORD") { sanitize_id(get(p, "memoryId") ?? "") } else { "" };
    let em_err = "";
    if (aid == "") { em_err = "agent:delete-memory requires agentId"; }
    if (em_err == "") {
        if (mid == "") { em_err = "agent:delete-memory requires memoryId"; }
    }
    if (em_err == "") {
        try {
            photon.openbot.db_write("DELETE FROM projection_agent_memories WHERE memory_id = ?1 AND agent_id = ?2", [mid, aid]);
        } catch (e) { em_err = "agent:delete-memory write failed in the Photon port"; }
    }
    if (em_err != "") {
        {error: em_err}
    } else {
        null
    }
// @@ agent:clear-memories  REPLACE fake-null stub (main.as:1289-1290)
} else if (channel == "agent:clear-memories") {
    // Payload = agentId string (renderer agentMemoriesPort.clear calls it
    // only behind the Clear-all ConfirmDialog). Decoder is decodeVoid.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let em_err = "";
    if (aid == "") { em_err = "agent:clear-memories requires agentId"; }
    if (em_err == "") {
        try {
            photon.openbot.db_write("DELETE FROM projection_agent_memories WHERE agent_id = ?1", [aid]);
        } catch (e) { em_err = "agent:clear-memories write failed in the Photon port"; }
    }
    if (em_err != "") {
        {error: em_err}
    } else {
        null
    }
// @@ agent:channel-memories:list  REPLACE fake-empty stub (main.as:5140-5141) [BONUS]
} else if (channel == "shared:list-tables") {
    []
} else if (channel == "shared:delete-table") {
    null
} else if (channel == "agent:delete-routine") {
    null
} else if (channel == "agent:list-routine-runs") {
    []
} else if (channel == "workflows:delete") {
    // Payload: workflowId STRING (renderer api().delete(workflowId, serverId)).
    // Guard: decodeVoid (null). FK cascades clear nodes/edges/versions/runs/steps.
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let wid = "";
    if (type(p) == "STRING") { wid = sanitize_id(p); } else if (type(p) == "RECORD") { wid = sanitize_id(get(p, "workflowId") ?? ""); }
    if (len(wid) == 0 || len(wid) > 128) {
        {error: "workflows:delete invalid workflowId"}
    } else {
        let affected = -1;
        try { affected = photon.sqlite.write(DB, "DELETE FROM workflows WHERE workflow_id = ?", [wid]); } catch (e) { affected = -1; }
        if (affected == 1) { null } else { {error: "workflows:delete workflow not found: " + wid} }
    }
} else if (channel == "workflows:versions") {
    // Payload: workflowId STRING. Guard: [{id, at, kind(auto|restore|run), revision}]
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let wid = "";
    if (type(p) == "STRING") { wid = sanitize_id(p); } else if (type(p) == "RECORD") { wid = sanitize_id(get(p, "workflowId") ?? ""); }
    if (len(wid) == 0) {
        []
    } else {
        let rows = photon.sqlite.query(DB, "SELECT version_id, kind, graph_revision, created_at FROM workflow_versions WHERE workflow_id = " + sql_str(wid) + " ORDER BY created_at DESC, version_id DESC");
        map(rows, fn(r) { {id: r.version_id, at: r.created_at, kind: r.kind, revision: r.graph_revision} })
    }

// REPLACE (main.as ~1303-1308) OPTIONAL honesty fix (currently fake-success null;
// execution engine out of scope -> honest error instead):
// } else if (channel == "workflows:stop-step") {
//     null
// } else if (channel == "workflows:stop-run") {
//     null
// } else if (channel == "workflows:decide") {
//     null
} else if (channel == "workflows:stop-step") {
    // Payload: stepId STRING (bare) or {stepId}. Guard: decodeVoid.
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let sid = "";
    if (type(p) == "STRING") { sid = sanitize_id(p); } else if (type(p) == "RECORD") { sid = sanitize_id(get(p, "stepId") ?? ""); }
    if (len(sid) == 0) {
        {error: "workflows:stop-step requires stepId"}
    } else {
        let failed = false;
        try { photon.openbot.workflow_stop_step(sid); } catch (e) { failed = true; }
        if (failed) { {error: "workflows:stop-step failed: " + sid} } else { null }
    }
} else if (channel == "workflows:stop-run") {
    // Payload: runId STRING (bare) or {runId}. Guard: decodeVoid.
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let rid = "";
    if (type(p) == "STRING") { rid = sanitize_id(p); } else if (type(p) == "RECORD") { rid = sanitize_id(get(p, "runId") ?? ""); }
    if (len(rid) == 0) {
        {error: "workflows:stop-run requires runId"}
    } else {
        let failed = false;
        try { photon.openbot.workflow_stop_run(rid); } catch (e) { failed = true; }
        if (failed) { {error: "workflows:stop-run failed: " + rid} } else { null }
    }
} else if (channel == "workflows:decide") {
    // Payload: {stepId, approved}. Guard: decodeVoid.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let sid = sanitize_id(get(prec, "stepId") ?? "");
    let appr_raw = get(prec, "approved");
    if (len(sid) == 0 || type(appr_raw) != "BOOLEAN") {
        {error: "workflows:decide requires stepId and boolean approved"}
    } else {
        let failed = false;
        try { photon.openbot.workflow_decide(sid, appr_raw); } catch (e) { failed = true; }
        if (failed) { {error: "workflows:decide failed: " + sid} } else { null }
    }
// NOTE: workflows:set-spot stub (null) intentionally left unchanged.

// REPLACE (main.as ~1737-1776 block). New implementations first...
} else if (channel == "workflows:set-spot") {
    null
} else if (channel == "routine-results:resend") {
    null
} else if (channel == "agent:import-attachment-data") {
    []
} else if (channel == "agent:choose-attachments") {
    []
} else if (channel == "agent:discard-draft-attachment") {
    null
} else if (channel == "agent:download-attachments") {
    null
} else if (channel == "agent:open-attachment") {
    null
} else if (channel == "agent:stop-attachment-download") {
    null
} else if (channel == "agent:open-shared-file") {
    null
} else if (channel == "agent:open-workspace-file") {
    null
} else if (channel == "agent:release-file-preview") {
    null
} else if (channel == "agent:add-preview-page") {
    null
} else if (channel == "browser:answer-permission") {
    null
} else if (channel == "browser:picture-in-picture-dock") {
    null
} else if (channel == "browser:picture-in-picture-hide") {
    null
} else if (channel == "browser:window-close") {
    null
} else if (channel == "browser:window-focus") {
    null
} else if (channel == "browser:window-dock") {
    null
} else if (channel == "browser:window-model-publish") {
    null
} else if (channel == "browser:window-model-get") {
    null
} else if (channel == "browser:window-action") {
    null
} else if (channel == "browser:local-sign-in-open") {
    null
} else if (channel == "browser:http-sign-in-answer") {
    null
} else if (channel == "browser:element-notes-change") {
    null
} else if (channel == "servers:remove") {
    null
} else if (channel == "servers:remove-member") {
    null
} else if (channel == "servers:revoke-invite") {
    null
} else if (channel == "servers:get-owner-transfer") {
    null
} else if (channel == "servers:cancel-owner-transfer") {
    null
} else if (channel == "servers:set-typing") {
    null
} else if (channel == "servers:set-direct-typing") {
    null
} else if (channel == "storage:get-machine-metrics") {
    null
} else if (channel == "storage:delete-file") {
    {error: "storage:delete-file not available in the Photon port (local mode)"}
} else if (channel == "storage:clear") {
    {error: "storage:clear not available in the Photon port (local mode)"}
} else if (channel == "storage:open-file") {
    {error: "storage:open-file not available in the Photon port (local mode)"}
} else if (channel == "storage:open-location") {
    {error: "storage:open-location not available in the Photon port (local mode)"}
} else if (channel == "storage:get-library-folders") {
    null
} else if (channel == "storage:get-removable-runtimes") {
    {error: "storage:get-removable-runtimes not available in the Photon port (local mode)"}
} else if (channel == "storage:remove-removable-runtimes") {
    {error: "storage:remove-removable-runtimes not available in the Photon port (local mode)"}
} else if (channel == "agent-import:choose") {
    null
} else if (channel == "agent-import:apply") {
    []
} else if (channel == "agent-import:discard") {
    null
} else if (channel == "agent-import:read-hermes") {
    null
} else if (channel == "agent-import:choose-hermes") {
    null
} else if (channel == "agent-import:apply-hermes") {
    []
} else if (channel == "agent-import:discard-hermes") {
    null
} else if (channel == "instance-transfer:summary") {
    // Pure read. The old [] stub FAILED decodeInstanceTransferSummary
    // (expects {agents:[...]}). Agents/counts from projection_agents +
    // per-agent routine/memory counts in the DB; skillCount counts entries
    // in <workspacePath>/skills (fs.list, 0 when unavailable). fileCount/
    // fileBytes are 0: the transfer-scoped file set definition lives in the
    // unavailable main process (shallow fs.list cannot walk workspaces
    // truthfully) — export itself stays honest-error, so no silent loss.
    let it_rows = photon.sqlite.query(DB, "SELECT agent_id, agent_json FROM projection_agents ORDER BY sort_order LIMIT 500");
    let it_out = [];
    for (it_row in it_rows) {
        let aj = {};
        try { aj = json_parse(it_row.agent_json ?? "{}"); } catch (e) { aj = {}; }
        if (!(type(aj) == "RECORD")) { aj = {}; }
        let aid2 = it_row.agent_id ?? "";
        let rc_rows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_agent_routines WHERE agent_id = " + sql_str(aid2));
        let rc = if (len(rc_rows) > 0) { rc_rows[0].c ?? 0 } else { 0 };
        let mc_rows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_agent_memories WHERE agent_id = " + sql_str(aid2));
        let mc = if (len(mc_rows) > 0) { mc_rows[0].c ?? 0 } else { 0 };
        let wp = get(aj, "workspacePath") ?? "";
        let sc = 0;
        if (is_string(wp) && len(wp) > 0) {
            let sk_entries = [];
            try { sk_entries = photon.fs.list(wp + "/skills"); } catch (e) { sk_entries = []; }
            sc = len(sk_entries);
        }
        it_out = push(it_out, {id: aid2, name: slice(get(aj, "name") ?? "", 0, 80), title: slice(get(aj, "title") ?? "", 0, 120), avatarSeed: get(aj, "avatarSeed") ?? "", avatarHue: get(aj, "avatarHue") ?? null, avatarUrl: get(aj, "avatarUrl") ?? null, skillCount: sc, routineCount: rc, memoryCount: mc, fileCount: 0, fileBytes: 0});
    }
    {agents: it_out}
// @@ instance-transfer:export  REPLACE honest stub
} else if (channel == "instance-transfer:show-export") {
    // decodeVoid. No file-manager reveal in the port, and the request
    // carries no fileName/state, so main.as cannot know which export to
    // reveal. Retained as null (renderer fire-and-forgets with .catch).
    null
// @@ instance-transfer:choose  REPLACE fake-null stub
} else if (channel == "instance-transfer:choose") {
    // Import side: Electron opens a file dialog and parses a transfer
    // archive into a preview token. No dialog/archive parser in the port;
    // honest error (not null/cancelled) so the UI toasts import-open-failed
    // instead of silently doing nothing when the user clicks Import.
    {error: "instance-transfer:choose not available in the Photon port (local mode)"}
// @@ instance-transfer:apply  REPLACE fake-empty stub (was [])
} else if (channel == "instance-transfer:apply") {
    // Needs a preview token from choose (never minted in the port) plus the
    // import/apply engine. Old [] also failed decodeInstanceTransferResult.
    {error: "instance-transfer:apply not available in the Photon port (local mode)"}
// @@ instance-transfer:discard  REPLACE fake-null stub (retained)
} else if (channel == "instance-transfer:discard") {
    // decodeVoid. No preview token is ever created in the port, so
    // discarding is a genuine no-op.
    null
// @@ instance-transfer:copy  REPLACE fake-empty stub (was [])
} else if (channel == "instance-transfer:copy") {
    // Remote instance copy: upload progress + server-side apply engine.
    // Old [] also failed decodeInstanceTransferResult.
    {error: "instance-transfer:copy not available in the Photon port (local mode)"}
} else if (channel == "host:revoke-invite") {
    null
} else if (channel == "host:remove-member") {
    null
} else if (channel == "host:revoke-session") {
    null
} else if (channel == "events:delete-routine") {
    null
} else if (channel == "events:test-routine") {
    null
} else if (channel == "events:set-secret") {
    null
} else if (channel == "remote-desktop:open-setup") {
    null
} else if (channel == "remote-desktop:select-display") {
    null
} else if (channel == "remote-desktop:disconnect") {
    null
} else if (channel == "voice:get-model-statuses") {
    []
} else if (channel == "app:save-setup") {
    // Real local equivalent: merge into CFG openbot-setup-v2.json (the file
    // app:get-setup-state already reads) and return its decoded shape
    // (decodeAppSetupState: completed/preferredProvider/preferredModel).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cur = read_json_file(CFG + "openbot-setup-v2.json");
    let provider = if (type(p) == "RECORD" && has(p, "preferredProvider")) { get(p, "preferredProvider") } else { get(cur, "preferredProvider") ?? null };
    let model = if (type(p) == "RECORD" && has(p, "preferredModel")) { get(p, "preferredModel") } else { get(cur, "preferredModel") ?? null };
    let providers = ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"];
    let su_err = "";
    if (provider != null) {
        if (!(provider in providers)) { su_err = "app:save-setup invalid preferredProvider"; }
    }
    if (su_err == "") {
        if (model != null) {
            if (!(is_string(model) && valid_model_id(model))) { su_err = "app:save-setup invalid preferredModel"; }
        }
    }
    if (su_err != "") {
        {error: su_err}
    } else {
        let completed_at = get(cur, "completedAt") ?? null;
        if (completed_at == null) {
            if (provider != null) {
                let nrows = photon.sqlite.query(DB, "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now') AS now_iso");
                completed_at = if (len(nrows) > 0) { nrows[0].now_iso ?? null } else { null };
            }
        }
        let rec = {version: 2};
        if (provider != null) { rec["preferredProvider"] = provider; }
        if (model != null) { rec["preferredModel"] = model; }
        if (completed_at != null) { rec["completedAt"] = completed_at; }
        write_pref(CFG + "openbot-setup-v2.json", rec);
        {completed: completed_at != null, preferredProvider: provider, preferredModel: model}
    }
// @@ agent:list-memories  REPLACE fake-empty stub (main.as:1285-1286, was [])
} else if (channel == "app:set-remote-network-route") {
    // Payload {route:"openbot"|"private"} (renderer onSetRemoteNetworkRoute).
    // Pure-local preference (port-local own-pref, like other settings here);
    // tailscaleConnected stays false — the port does no Tailscale routing.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let route = if (type(p) == "RECORD") { get(p, "route") ?? "" } else { "" };
    if (!(route == "openbot" || route == "private")) {
        {error: "app:set-remote-network-route invalid route: " + str(route)}
    } else {
        write_own("remote-network-route", {route: route});
        {route: route, tailscaleConnected: false}
    }
// @@ app:get-remote-network-route  REPLACE hardcoded stub (main.as:1851-1852)
} else if (channel == "app:connect-provider") {
    {error: "app:connect-provider not available in the Photon port (local mode)"}
} else if (channel == "app:connect-provider-mainland-china") {
    {error: "app:connect-provider-mainland-china not available in the Photon port (local mode)"}
} else if (channel == "app:cancel-provider-sign-in") {
    {error: "app:cancel-provider-sign-in not available in the Photon port (local mode)"}
} else if (channel == "app:refresh-agent-providers") {
    {error: "app:refresh-agent-providers not available in the Photon port (local mode)"}
} else if (channel == "app:restart-provider") {
    {error: "app:restart-provider not available in the Photon port (local mode)"}
} else if (channel == "app:cancel-provider-restart") {
    {error: "app:cancel-provider-restart not available in the Photon port (local mode)"}
} else if (channel == "app:choose-installed-cli") {
    {error: "app:choose-installed-cli not available in the Photon port (local mode)"}
} else if (channel == "app:update-provider-cli") {
    {error: "app:update-provider-cli not available in the Photon port (local mode)"}
} else if (channel == "app:clear-provider-api-key") {
    {error: "app:clear-provider-api-key not available in the Photon port (local mode)"}
} else if (channel == "app:get-provider-api-key-state") {
    {error: "app:get-provider-api-key-state not available in the Photon port (local mode)"}
} else if (channel == "app:start-provider-code-login") {
    {error: "app:start-provider-code-login not available in the Photon port (local mode)"}
} else if (channel == "app:cancel-provider-code-login") {
    {error: "app:cancel-provider-code-login not available in the Photon port (local mode)"}
} else if (channel == "app:connect-provider-account") {
    {error: "app:connect-provider-account not available in the Photon port (local mode)"}
} else if (channel == "app:connect-provider-account-key") {
    {error: "app:connect-provider-account-key not available in the Photon port (local mode)"}
} else if (channel == "app:cancel-provider-account-sign-in") {
    {error: "app:cancel-provider-account-sign-in not available in the Photon port (local mode)"}
} else if (channel == "app:rename-provider-account") {
    {error: "app:rename-provider-account not available in the Photon port (local mode)"}
} else if (channel == "app:remove-provider-account") {
    {error: "app:remove-provider-account not available in the Photon port (local mode)"}
} else if (channel == "app:sign-out-provider") {
    {error: "app:sign-out-provider not available in the Photon port (local mode)"}
} else if (channel == "app:reset-provider-usage") {
    {error: "app:reset-provider-usage not available in the Photon port (local mode)"}
} else if (channel == "provider-runtimes:download") {
    {error: "provider-runtimes:download not available in the Photon port (local mode)"}
} else if (channel == "provider-runtimes:cancel") {
    {error: "provider-runtimes:cancel not available in the Photon port (local mode)"}
} else if (channel == "provider-runtimes:measure-download") {
    {error: "provider-runtimes:measure-download not available in the Photon port (local mode)"}
} else if (channel == "provider-runtimes:remove-download") {
    {error: "provider-runtimes:remove-download not available in the Photon port (local mode)"}
} else if (channel == "voice:download-model") {
    {error: "voice:download-model not available in the Photon port (local mode)"}
} else if (channel == "voice:cancel-model-download") {
    {error: "voice:cancel-model-download not available in the Photon port (local mode)"}
} else if (channel == "voice:remove-model") {
    {error: "voice:remove-model not available in the Photon port (local mode)"}
} else if (channel == "voice:set-settings") {
    {error: "voice:set-settings not available in the Photon port (local mode)"}
} else if (channel == "voice:transcribe") {
    {error: "voice:transcribe not available in the Photon port (local mode)"}
} else if (channel == "voice:set-api-key") {
    {error: "voice:set-api-key not available in the Photon port (local mode)"}
} else if (channel == "voice:finish-stream") {
    {error: "voice:finish-stream not available in the Photon port (local mode)"}
} else if (channel == "voice:set-speech-settings") {
    {error: "voice:set-speech-settings not available in the Photon port (local mode)"}
} else if (channel == "voice:set-speech-api-key") {
    {error: "voice:set-speech-api-key not available in the Photon port (local mode)"}
} else if (channel == "voice:speak") {
    {error: "voice:speak not available in the Photon port (local mode)"}
} else if (channel == "voice:keep-recording") {
    {error: "voice:keep-recording not available in the Photon port (local mode)"}
} else if (channel == "voice:probe-server") {
    {error: "voice:probe-server not available in the Photon port (local mode)"}
} else if (channel == "voice:start-live") {
    {error: "voice:start-live not available in the Photon port (local mode)"}
} else if (channel == "skills:local-install") {
    {error: "skills:local-install not available in the Photon port (local mode)"}
} else if (channel == "skills:submit") {
    {error: "skills:submit not available in the Photon port (local mode)"}
} else if (channel == "skills:install") {
    {error: "skills:install not available in the Photon port (local mode)"}
} else if (channel == "skills:set-enabled") {
    {error: "skills:set-enabled not available in the Photon port (local mode)"}
} else if (channel == "custom-providers:save") {
    {error: "custom-providers:save not available in the Photon port (local mode)"}
} else if (channel == "custom-providers:delete") {
    {error: "custom-providers:delete not available in the Photon port (local mode)"}
} else if (channel == "custom-providers:update") {
    {error: "custom-providers:update not available in the Photon port (local mode)"}
} else if (channel == "provider-detection:discover-models") {
    {error: "provider-detection:discover-models not available in the Photon port (local mode)"}
} else if (channel == "provider-detection:set-settings") {
    // Payload = full settings record (renderer desktopProviderDetectionCalls
    // .setSettings). Port-local own-pref; discover-models itself stays
    // honest-error (network scan), so this only persists the settings.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let p_rec = if (type(p) == "RECORD") { p } else { {} };
    let cur = read_own("provider-detection");
    let merged = merge({enabled: true, addresses: [], folders: [], hiddenIds: []}, cur, p_rec);
    let en_raw = get(merged, "enabled");
    let en = if (type(en_raw) == "BOOLEAN") { en_raw } else { true };
    let addrs = get(merged, "addresses") ?? [];
    let folds = get(merged, "folders") ?? [];
    let hids = get(merged, "hiddenIds") ?? [];
    let cleaned = {enabled: en, addresses: if (is_array(addrs)) { slice(map(filter(addrs, fn(x) { is_string(x); }), fn(x) { slice(x, 0, 2048); }), 0, 16) } else { [] }, folders: if (is_array(folds)) { slice(map(filter(folds, fn(x) { is_string(x); }), fn(x) { slice(x, 0, 2048); }), 0, 16) } else { [] }, hiddenIds: if (is_array(hids)) { slice(map(filter(hids, fn(x) { is_string(x); }), fn(x) { slice(x, 0, 2048); }), 0, 64) } else { [] }};
    write_own("provider-detection", cleaned);
    cleaned
// @@ provider-admin:set-host-default-provider  REPLACE honest stub (main.as:1553-1554)
} else if (channel == "acp-registry:install") {
    {error: "acp-registry:install not available in the Photon port (local mode)"}
} else if (channel == "custom-agents:save") {
    {error: "custom-agents:save not available in the Photon port (local mode)"}
} else if (channel == "custom-agents:delete") {
    {error: "custom-agents:delete not available in the Photon port (local mode)"}
} else if (channel == "custom-agents:check") {
    {error: "custom-agents:check not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:start-code-login") {
    {error: "provider-admin:start-code-login not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:submit-code-login") {
    {error: "provider-admin:submit-code-login not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:cancel-code-login") {
    {error: "provider-admin:cancel-code-login not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:host-sign-in-status") {
    {error: "provider-admin:host-sign-in-status not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:cancel-host-sign-in") {
    {error: "provider-admin:cancel-host-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:account-usage") {
    {error: "provider-admin:account-usage not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:account-sign-in-status") {
    {error: "provider-admin:account-sign-in-status not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:start-account-code-login") {
    {error: "provider-admin:start-account-code-login not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:account-code-login-status") {
    {error: "provider-admin:account-code-login-status not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:set-host-default-provider") {
    // Payload {preferredProvider, preferredModel} (scoped; renderer
    // hostDefaultProvider.save). The existing host-default GET already reads
    // preferredProvider/preferredModel from openbot-setup-v2.json, so this
    // writes those two keys there (preserving version/completedAt) and
    // returns decodeHostDefaultProviderFromMain's exact two-key shape.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let provider = if (type(p) == "RECORD" && has(p, "preferredProvider")) { get(p, "preferredProvider") } else { null };
    let model = if (type(p) == "RECORD" && has(p, "preferredModel")) { get(p, "preferredModel") } else { null };
    let providers = ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"];
    let hd_err = "";
    if (provider != null) {
        if (!(provider in providers)) { hd_err = "provider-admin:set-host-default-provider invalid preferredProvider"; }
    }
    if (hd_err == "") {
        if (model != null) {
            if (!(is_string(model) && valid_model_id(model))) { hd_err = "provider-admin:set-host-default-provider invalid preferredModel"; }
        }
    }
    if (hd_err != "") {
        {error: hd_err}
    } else {
        let cur = read_json_file(CFG + "openbot-setup-v2.json");
        let rec = {};
        for (hd_k in cur) {
            if (hd_k != "preferredProvider" && hd_k != "preferredModel") { rec[hd_k] = get(cur, hd_k); }
        }
        if (provider != null) { rec["preferredProvider"] = provider; }
        if (model != null) { rec["preferredModel"] = model; }
        if (!(has(rec, "version"))) { rec["version"] = 2; }
        write_pref(CFG + "openbot-setup-v2.json", rec);
        {preferredProvider: provider, preferredModel: model}
    }
} else if (channel == "provider-admin:reset-usage") {
    {error: "provider-admin:reset-usage not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:relay-sign-in-status") {
    {error: "provider-admin:relay-sign-in-status not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:cancel-relay-sign-in") {
    {error: "provider-admin:cancel-relay-sign-in not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:get-api-key-state") {
    {error: "provider-admin:get-api-key-state not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:set-api-key") {
    {error: "provider-admin:set-api-key not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:clear-api-key") {
    {error: "provider-admin:clear-api-key not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:download-runtime") {
    {error: "provider-admin:download-runtime not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:cancel-runtime") {
    {error: "provider-admin:cancel-runtime not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:save-custom-provider") {
    {error: "provider-admin:save-custom-provider not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:update-custom-provider") {
    {error: "provider-admin:update-custom-provider not available in the Photon port (local mode)"}
} else if (channel == "provider-admin:delete-custom-provider") {
    {error: "provider-admin:delete-custom-provider not available in the Photon port (local mode)"}
} else if (channel == "messaging:add-slack-orchestrator") {
    {error: "messaging:add-slack-orchestrator not available in the Photon port (local mode)"}
} else if (channel == "messaging:add-discord-orchestrator") {
    {error: "messaging:add-discord-orchestrator not available in the Photon port (local mode)"}
} else if (channel == "messaging:list-discord-roles") {
    {error: "messaging:list-discord-roles not available in the Photon port (local mode)"}
} else if (channel == "messaging:set-discord-access") {
    {error: "messaging:set-discord-access not available in the Photon port (local mode)"}
} else if (channel == "messaging:add-telegram-orchestrator") {
    {error: "messaging:add-telegram-orchestrator not available in the Photon port (local mode)"}
} else if (channel == "messaging:add-whatsapp-orchestrator") {
    {error: "messaging:add-whatsapp-orchestrator not available in the Photon port (local mode)"}
} else if (channel == "messaging:list-whatsapp-groups") {
    {error: "messaging:list-whatsapp-groups not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-overview") {
    {error: "messaging:host-overview not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-add-orchestrator") {
    {error: "messaging:host-add-orchestrator not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-get-discord-access") {
    {error: "messaging:host-get-discord-access not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-list-discord-roles") {
    {error: "messaging:host-list-discord-roles not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-set-discord-access") {
    {error: "messaging:host-set-discord-access not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-start-whatsapp-link") {
    {error: "messaging:host-start-whatsapp-link not available in the Photon port (local mode)"}
} else if (channel == "messaging:host-list-whatsapp-groups") {
    {error: "messaging:host-list-whatsapp-groups not available in the Photon port (local mode)"}
} else if (channel == "bitwarden-connector:connect") {
    {error: "bitwarden-connector:connect not available in the Photon port (local mode)"}
} else if (channel == "bitwarden-connector:host-connect") {
    {error: "bitwarden-connector:host-connect not available in the Photon port (local mode)"}
} else if (channel == "password-managers:connect") {
    {error: "password-managers:connect not available in the Photon port (local mode)"}
} else if (channel == "password-managers:cancel") {
    {error: "password-managers:cancel not available in the Photon port (local mode)"}
} else if (channel == "password-managers:disconnect") {
    {error: "password-managers:disconnect not available in the Photon port (local mode)"}
} else if (channel == "password-managers:host-connect") {
    {error: "password-managers:host-connect not available in the Photon port (local mode)"}
} else if (channel == "password-managers:host-cancel") {
    {error: "password-managers:host-cancel not available in the Photon port (local mode)"}
} else if (channel == "password-managers:host-disconnect") {
    {error: "password-managers:host-disconnect not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:create") {
    {error: "near-wallet:create not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:set-budget") {
    {error: "near-wallet:set-budget not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:set-agents") {
    {error: "near-wallet:set-agents not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:deposit") {
    {error: "near-wallet:deposit not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:save-rule") {
    {error: "near-wallet:save-rule not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:remove-rule") {
    {error: "near-wallet:remove-rule not available in the Photon port (local mode)"}
} else if (channel == "near-wallet:allow-payment") {
    {error: "near-wallet:allow-payment not available in the Photon port (local mode)"}
} else if (channel == "vault:save") {
    {error: "vault:save not available in the Photon port (local mode)"}
} else if (channel == "vault:delete") {
    {error: "vault:delete not available in the Photon port (local mode)"}
} else if (channel == "vault:reveal") {
    {error: "vault:reveal not available in the Photon port (local mode)"}
} else if (channel == "vault:host-save") {
    {error: "vault:host-save not available in the Photon port (local mode)"}
} else if (channel == "vault:host-delete") {
    {error: "vault:host-delete not available in the Photon port (local mode)"}
} else if (channel == "vault:host-reveal") {
    {error: "vault:host-reveal not available in the Photon port (local mode)"}
} else if (channel == "onepassword-connector:connect") {
    {error: "onepassword-connector:connect not available in the Photon port (local mode)"}
} else if (channel == "onepassword-connector:connect-with-token") {
    {error: "onepassword-connector:connect-with-token not available in the Photon port (local mode)"}
} else if (channel == "onepassword-connector:host-connect-with-token") {
    {error: "onepassword-connector:host-connect-with-token not available in the Photon port (local mode)"}
} else if (channel == "hosted-sites:publish") {
    {error: "hosted-sites:publish not available in the Photon port (local mode)"}
} else if (channel == "hosted-sites:replace") {
    {error: "hosted-sites:replace not available in the Photon port (local mode)"}
} else if (channel == "billing:buy-storage") {
    {error: "billing:buy-storage not available in the Photon port (local mode)"}
} else if (channel == "billing:preview-plan-change") {
    {error: "billing:preview-plan-change not available in the Photon port (local mode)"}
} else if (channel == "billing:change-plan") {
    {error: "billing:change-plan not available in the Photon port (local mode)"}
} else if (channel == "billing:request-plan-move") {
    {error: "billing:request-plan-move not available in the Photon port (local mode)"}
} else if (channel == "billing:set-details") {
    {error: "billing:set-details not available in the Photon port (local mode)"}
} else if (channel == "referral:get-state") {
    {error: "referral:get-state not available in the Photon port (local mode)"}
} else if (channel == "credits:transfer") {
    {error: "credits:transfer not available in the Photon port (local mode)"}
} else if (channel == "credits:redeem") {
    {error: "credits:redeem not available in the Photon port (local mode)"}
} else if (channel == "license:set-users") {
    {error: "license:set-users not available in the Photon port (local mode)"}
} else if (channel == "license:change-plan") {
    {error: "license:change-plan not available in the Photon port (local mode)"}
} else if (channel == "license:set-renewal") {
    {error: "license:set-renewal not available in the Photon port (local mode)"}
} else if (channel == "marketplace-agents:preview") {
    {error: "marketplace-agents:preview not available in the Photon port (local mode)"}
} else if (channel == "marketplace-agents:submit") {
    {error: "marketplace-agents:submit not available in the Photon port (local mode)"}
} else if (channel == "marketplace-agents:install") {
    {error: "marketplace-agents:install not available in the Photon port (local mode)"}
} else if (channel == "agent-templates:publish") {
    {error: "agent-templates:publish not available in the Photon port (local mode)"}
} else if (channel == "agent-templates:get") {
    {error: "agent-templates:get not available in the Photon port (local mode)"}
} else if (channel == "agent-templates:install") {
    {error: "agent-templates:install not available in the Photon port (local mode)"}
} else if (channel == "agent:get-analytics") {
    {error: "agent:get-analytics not available in the Photon port (local mode)"}
} else if (channel == "agent:mutate-sidebar-layout") {
    {error: "agent:mutate-sidebar-layout not available in the Photon port (local mode)"}
} else if (channel == "agent:generate-profile") {
    {error: "agent:generate-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:save-profile") {
    {error: "agent:save-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:ask-side-question") {
    {error: "agent:ask-side-question not available in the Photon port (local mode)"}
} else if (channel == "agent:save-skill-suggestion") {
    {error: "agent:save-skill-suggestion not available in the Photon port (local mode)"}
} else if (channel == "agent:create") {
    // REAL via photon.openbot.agent_create (Electron IPC agent:create ->
    // parseCreateAgent -> AgentService.createAgent -> AgentStore
    // .createAgent -> replaceAgents dispatch: command
    // agents:agent.created:<uuid>, aggregate agents/agents, event
    // agent.created, payload {agents:[full roster]}, projection
    // writeChangedAgents + roster prune; workspace mkdir 0700).
    // Payload = agent fields (renderer agents-context createAgent);
    // unknown fields are dropped here like agent:update. name is
    // required and must be unique (trimmed, case-sensitive). The
    // daemon host fn re-validates strictly, generates the agentId,
    // applies #createRecord defaults (preview/avatarSeed/avatarHue/
    // avatarUrl) and unshifts the new agent. Returns decodeAgent
    // shape read back from projection_agents. initialMessage is
    // type-checked then dropped (Photon v1 does not send it).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let ac_err = "";
    let ac_patch = {};
    if (type(p) != "RECORD") {
        ac_err = "agent:create requires name";
    }
    if (ac_err == "" && type(get(p, "name")) != "STRING") {
        ac_err = "agent:create requires name";
    }
    if (ac_err == "" && has(p, "role")) { ac_err = "agent:create invalid role"; }
    if (ac_err == "" && has(p, "initialMessage") && type(get(p, "initialMessage")) != "STRING") {
        ac_err = "agent:create invalid initialMessage";
    }
    if (ac_err == "" && trim(get(p, "name")) == "") { ac_err = "agent:create requires name"; }
    if (ac_err == "") {
        for (ac_sf in ["name", "title", "description", "provider", "model", "reasoningEffort", "access", "avatarSeed"]) {
            if (has(p, ac_sf) && type(get(p, ac_sf)) == "STRING") { ac_patch[ac_sf] = get(p, ac_sf); }
        }
        for (ac_bf in ["notifications", "computerUse", "memory", "fastMode", "ultrafast", "leaveUsageLimit"]) {
            if (has(p, ac_bf) && type(get(p, ac_bf)) == "BOOLEAN") { ac_patch[ac_bf] = get(p, ac_bf); }
        }
        for (ac_nb in ["allowAutomation", "allowNewChat", "quickAcknowledgement"]) {
            let ac_nbv = get(p, ac_nb);
            if (has(p, ac_nb) && (ac_nbv == null || type(ac_nbv) == "BOOLEAN")) { ac_patch[ac_nb] = ac_nbv; }
        }
        for (ac_ns in ["providerAccountId", "busyMessageMode", "chatColor", "liveVoice", "spokenVoice", "avatarColor"]) {
            let ac_nsv = get(p, ac_ns);
            if (has(p, ac_ns) && (ac_nsv == null || type(ac_nsv) == "STRING")) { ac_patch[ac_ns] = ac_nsv; }
        }
        if (has(p, "avatarHue")) {
            let ac_hv = get(p, "avatarHue");
            if (ac_hv == null || wf_is_int(ac_hv)) { ac_patch["avatarHue"] = ac_hv; }
        }
        if (has(p, "taskLimit")) {
            let ac_tv = get(p, "taskLimit");
            if (ac_tv == null || wf_is_int(ac_tv)) { ac_patch["taskLimit"] = ac_tv; }
        }
        if (has(p, "backupModels")) {
            let ac_bmv = get(p, "backupModels");
            if (ac_bmv == null || type(ac_bmv) == "RECORD") { ac_patch["backupModels"] = ac_bmv; }
        }
        if (get(ac_patch, "provider") != null && !(get(ac_patch, "provider") in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"])) {
            ac_err = "agent:create invalid provider";
        }
        if (ac_err == "" && get(ac_patch, "model") != null && !valid_model_id(get(ac_patch, "model"))) {
            ac_err = "agent:create invalid model";
        }
    }
    if (ac_err == "") {
        let ac_want = trim(get(ac_patch, "name"));
        let ac_all = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents");
        for (ac_row in ac_all) {
            let ac_ex = json_parse(ac_row.agent_json ?? "{}");
            if (type(ac_ex) == "RECORD" && trim(ac_ex.name ?? "") == ac_want) { ac_err = "agent:create duplicate name: " + ac_want; }
        }
    }
    let ac_rec = null;
    if (ac_err == "") {
        let ac_op_in = if (type(get(p, "operationId")) == "STRING") { sanitize_id(get(p, "operationId")) } else { "" };
        let ac_op = "";
        if (ac_op_in != "") {
            ac_op = ac_op_in;
        } else {
            seed_random(now_ms());
            ac_op = sanitize_id("agentcreate-" + str(now_ms()) + "-" + str(random_int(100000, 999999)));
        }
        let ac_made = null;
        try { ac_made = photon.openbot.agent_create(json_stringify(ac_patch), ac_op); } catch (e) { ac_err = "agent:create write failed in the Photon port"; }
        if (ac_err == "" && type(ac_made) != "RECORD") { ac_err = "agent:create write failed in the Photon port"; }
        if (ac_err == "") {
            let ac_rr = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(get(ac_made, "id") ?? "") + " LIMIT 1");
            if (len(ac_rr) > 0) { ac_rec = json_parse(ac_rr[0].agent_json ?? "{}"); }
            if (type(ac_rec) != "RECORD") { ac_err = "agent:create write failed in the Photon port"; }
        }
    }
    if (ac_err != "") {
        {error: ac_err}
    } else {
        ac_rec
    }

// ── [2] agent:duplicate ──────────────────────────────────────────────
} else if (channel == "agent:duplicate") {
    // REAL via photon.openbot.agent_duplicate (Electron IPC
    // agent:duplicate -> parseAgentId -> duplicateAgentIntoLayout ->
    // AgentStore.duplicateAgent: "<name> copy" naming, full recursive
    // workspace copy to a staged dir then rename, avatar file copied
    // with the same version, roster persist "agent.duplicated"
    // (replaceAgents), then commitAgentDuplication receipt
    // "agent-duplication:<operationId>"). Payload is the bare agentId
    // string (scopedRequest wraps it as {serverId, payload}).
    // Returns decodeDuplicateAgentResultFromMain shape {agent, layout}
    // directly from the daemon (layout synthesized Photon-side: the
    // sidebar-layout store is not ported; get-sidebar-layout already
    // returns the same empty-sections snapshot). Memories/routines
    // copying (DuplicationGate) is NOT in Photon v1.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let du_err = "";
    let du_aid = if (type(p) == "STRING") { sanitize_id(p) } else if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    if (du_aid == "") { du_err = "agent:duplicate requires agentId"; }
    if (du_err == "") {
        let du_arows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents WHERE agent_id = " + sql_str(du_aid) + " LIMIT 1");
        if (len(du_arows) == 0) { du_err = "agent:duplicate unknown agent: " + du_aid; }
    }
    let du_result = null;
    if (du_err == "") {
        seed_random(now_ms());
        let du_op = sanitize_id("agentdup-" + str(now_ms()) + "-" + str(random_int(100000, 999999)));
        let du_made = null;
        try { du_made = photon.openbot.agent_duplicate(du_aid, du_op); } catch (e) { du_err = "agent:duplicate failed in the Photon port"; }
        if (du_err == "" && type(du_made) != "RECORD") { du_err = "agent:duplicate failed in the Photon port"; }
        if (du_err == "") { du_result = du_made; }
    }
    if (du_err != "") {
        {error: du_err}
    } else {
        du_result
    }

// ── [3] agent:set-avatar ─────────────────────────────────────────────
} else if (channel == "agent:update") {
    // REAL via photon.openbot.agent_update (Electron IPC agent:update ->
    // parseUpdateAgent -> AgentStore.updateAgent -> replaceAgents dispatch:
    // command agents:agent.updated:<uuid>, aggregate agents/agents, payload
    // {agents:[full roster]}, projection writeChangedAgents + roster prune.
    // Payload {agentId, ...patch} (renderer agents-context updateAgent);
    // unknown fields are dropped here (Electron parseUpdateAgent parity —
    // except `role`, which Electron rejects); the daemon host fn re-validates
    // strictly. Returns decodeAgent shape (isClientAgentSummary) read back
    // from projection_agents.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let au_err = "";
    let au_aid = "";
    let au_patch = {};
    if (type(p) != "RECORD") {
        au_err = "agent:update requires agentId";
    }
    if (au_err == "" && type(get(p, "agentId")) == "STRING") {
        au_aid = sanitize_id(get(p, "agentId"));
    }
    if (au_err == "" && au_aid == "") { au_err = "agent:update requires agentId"; }
    if (au_err == "" && has(p, "role")) { au_err = "agent:update invalid role"; }
    if (au_err == "") {
        for (au_sf in ["name", "title", "description", "provider", "model", "reasoningEffort", "access", "avatarSeed"]) {
            if (has(p, au_sf) && type(get(p, au_sf)) == "STRING") { au_patch[au_sf] = get(p, au_sf); }
        }
        for (au_bf in ["notifications", "computerUse", "memory", "fastMode", "ultrafast", "leaveUsageLimit"]) {
            if (has(p, au_bf) && type(get(p, au_bf)) == "BOOLEAN") { au_patch[au_bf] = get(p, au_bf); }
        }
        for (au_nb in ["allowAutomation", "allowNewChat", "quickAcknowledgement"]) {
            let au_nbv = get(p, au_nb);
            if (has(p, au_nb) && (au_nbv == null || type(au_nbv) == "BOOLEAN")) { au_patch[au_nb] = au_nbv; }
        }
        for (au_ns in ["providerAccountId", "busyMessageMode", "chatColor", "liveVoice", "spokenVoice", "avatarColor"]) {
            let au_nsv = get(p, au_ns);
            if (has(p, au_ns) && (au_nsv == null || type(au_nsv) == "STRING")) { au_patch[au_ns] = au_nsv; }
        }
        if (has(p, "avatarHue")) {
            let au_hv = get(p, "avatarHue");
            if (au_hv == null || wf_is_int(au_hv)) { au_patch["avatarHue"] = au_hv; }
        }
        if (has(p, "taskLimit")) {
            let au_tv = get(p, "taskLimit");
            if (au_tv == null || wf_is_int(au_tv)) { au_patch["taskLimit"] = au_tv; }
        }
        if (has(p, "backupModels")) {
            let au_bmv = get(p, "backupModels");
            if (au_bmv == null || type(au_bmv) == "RECORD") { au_patch["backupModels"] = au_bmv; }
        }
        if (get(au_patch, "provider") != null && !(get(au_patch, "provider") in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"])) {
            au_err = "agent:update invalid provider";
        }
        if (au_err == "" && get(au_patch, "model") != null && !valid_model_id(get(au_patch, "model"))) {
            au_err = "agent:update invalid model";
        }
    }
    if (au_err == "") {
        let au_arows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents WHERE agent_id = " + sql_str(au_aid) + " LIMIT 1");
        if (len(au_arows) == 0) { au_err = "agent:update unknown agent: " + au_aid; }
    }
    let au_rec = null;
    if (au_err == "") {
        seed_random(now_ms());
        let au_op = sanitize_id("agentupdate-" + str(now_ms()) + "-" + str(random_int(100000, 999999)));
        try { photon.openbot.agent_update(au_aid, json_stringify(au_patch), au_op); } catch (e) { au_err = "agent:update write failed in the Photon port"; }
        if (au_err == "") {
            let au_rr = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(au_aid) + " LIMIT 1");
            if (len(au_rr) > 0) { au_rec = json_parse(au_rr[0].agent_json ?? "{}"); }
            if (type(au_rec) != "RECORD") { au_err = "agent:update write failed in the Photon port"; }
        }
    }
    if (au_err != "") {
        {error: au_err}
    } else {
        au_rec
    }
} else if (channel == "agent:set-avatar") {
    // REAL via photon.openbot.agent_set_avatar (Electron IPC
    // agent:set-avatar -> parseSetAgentAvatar {agentId, image} ->
    // AgentStore.setAvatar: image null removes the avatar (persist
    // "agent.avatar-removed"); otherwise mime/magic/size validated
    // (png/jpeg/webp, <=512KiB stored), file written to
    // avatars/agents/<agentId>/<uuid>.<ext>, avatarUrl set to
    // openbot-avatar://agent/<agentId>?v=<uuid>&type=<mime>, persist
    // "agent.avatar-updated", previous file deleted. Renderer input
    // is {mimeType, bytes: Uint8Array} (already downscaled to <=512KiB
    // webp/png by normalizeAvatarFile); the bridge serializes bytes
    // as {__u8b64: "<base64>"}. A raw base64 string and a
    // data:<mime>;base64,... URL are also tolerated. Returns
    // decodeAgent shape read back from projection_agents.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let sa_err = "";
    let sa_aid = "";
    let sa_mime = "";
    let sa_b64 = "";
    if (type(p) != "RECORD") {
        sa_err = "agent:set-avatar requires agentId";
    }
    if (sa_err == "" && type(get(p, "agentId")) == "STRING") {
        sa_aid = sanitize_id(get(p, "agentId"));
    }
    if (sa_err == "" && sa_aid == "") { sa_err = "agent:set-avatar requires agentId"; }
    if (sa_err == "" && !has(p, "image")) { sa_err = "agent:set-avatar invalid avatar image"; }
    let sa_img = if (type(p) == "RECORD") { get(p, "image") } else { null };
    if (sa_err == "" && sa_img != null) {
        if (type(sa_img) != "RECORD") {
            sa_err = "agent:set-avatar invalid avatar image";
        }
        let sa_bytes = if (type(sa_img) == "RECORD") { get(sa_img, "bytes") } else { null };
        if (sa_err == "" && type(sa_bytes) == "RECORD") {
            sa_b64 = get(sa_bytes, "__u8b64") ?? "";
            if (type(get(sa_img, "mimeType")) == "STRING") { sa_mime = get(sa_img, "mimeType"); }
        } else if (sa_err == "" && type(sa_bytes) == "STRING" && starts_with(sa_bytes, "data:")) {
            let sa_comma = index_of(sa_bytes, ",") ?? -1;
            if (sa_comma > 5) {
                let sa_head = slice(sa_bytes, 5, sa_comma - 5);
                let sa_parts = split(sa_head, ";");
                if (len(sa_parts) > 0) { sa_mime = sa_parts[0]; }
                sa_b64 = slice(sa_bytes, sa_comma + 1, len(sa_bytes));
            }
        } else if (sa_err == "" && type(sa_bytes) == "STRING") {
            sa_b64 = sa_bytes;
            if (type(get(sa_img, "mimeType")) == "STRING") { sa_mime = get(sa_img, "mimeType"); }
        }
        if (sa_err == "" && !(sa_mime in ["image/png", "image/jpeg", "image/webp"])) {
            sa_err = "agent:set-avatar invalid avatar image";
        }
        if (sa_err == "" && (type(sa_b64) != "STRING" || len(sa_b64) == 0 || len(sa_b64) > 720000)) {
            sa_err = "agent:set-avatar invalid avatar image";
        }
    }
    let sa_rec = null;
    if (sa_err == "") {
        let sa_arows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents WHERE agent_id = " + sql_str(sa_aid) + " LIMIT 1");
        if (len(sa_arows) == 0) { sa_err = "agent:set-avatar unknown agent: " + sa_aid; }
    }
    if (sa_err == "") {
        seed_random(now_ms());
        let sa_op = sanitize_id("agentsetavatar-" + str(now_ms()) + "-" + str(random_int(100000, 999999)));
        let sa_made = null;
        try { sa_made = photon.openbot.agent_set_avatar(sa_aid, sa_mime, sa_b64, sa_op); } catch (e) { sa_err = "agent:set-avatar write failed in the Photon port"; }
        if (sa_err == "" && type(sa_made) != "RECORD") { sa_err = "agent:set-avatar write failed in the Photon port"; }
        if (sa_err == "") {
            let sa_rr = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(sa_aid) + " LIMIT 1");
            if (len(sa_rr) > 0) { sa_rec = json_parse(sa_rr[0].agent_json ?? "{}"); }
            if (type(sa_rec) != "RECORD") { sa_err = "agent:set-avatar write failed in the Photon port"; }
        }
    }
    if (sa_err != "") {
        {error: sa_err}
    } else {
        sa_rec
    }
} else if (channel == "agent:read-conversation") {
    {error: "agent:read-conversation not available in the Photon port (local mode)"}
} else if (channel == "agent:withdraw-feedback") {
    {error: "agent:withdraw-feedback not available in the Photon port (local mode)"}
} else if (channel == "agent:set-message-pinned") {
    {error: "agent:set-message-pinned not available in the Photon port (local mode)"}
} else if (channel == "agent:edit-queued-message") {
    {error: "agent:edit-queued-message not available in the Photon port (local mode)"}
} else if (channel == "agent:read-pending-approval") {
    {error: "agent:read-pending-approval not available in the Photon port (local mode)"}
} else if (channel == "agent:read-media-approval") {
    {error: "agent:read-media-approval not available in the Photon port (local mode)"}
} else if (channel == "agent:set-memory-inclusion") {
    // Payload {agentId, changes:[{memoryId, inclusion, expectedRevision}]}
    // (renderer agentMemoriesPort.selection.set). inclusion "automatic" is
    // the renderer's let-agent-decide action: back to searchable +
    // user_controlled=0. Revision is optimistic-concurrency checked against
    // a pre-read; the UPSERT also guards on revision in its WHERE clause.
    // Returns the refreshed decodeMemorySelection state.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let changes_raw = if (type(p) == "RECORD") { get(p, "changes") ?? [] } else { [] };
    let changes = if (is_array(changes_raw)) { changes_raw } else { [] };
    let em_err = "";
    if (aid == "") { em_err = "agent:set-memory-inclusion requires agentId"; }
    for (em_chg in changes) {
        if (em_err == "") {
            let mid = if (type(em_chg) == "RECORD") { sanitize_id(get(em_chg, "memoryId") ?? "") } else { "" };
            let inc_raw = if (type(em_chg) == "RECORD") { get(em_chg, "inclusion") ?? "" } else { "" };
            let exp_rev = if (type(em_chg) == "RECORD") { get(em_chg, "expectedRevision") ?? -1 } else { -1 };
            let crows = photon.sqlite.query(DB, "SELECT m.memory_id AS mid, m.text AS txt, COALESCE(s.inclusion, 'searchable') AS inc, COALESCE(s.revision, 0) AS rev FROM projection_agent_memories m LEFT JOIN agent_memory_selections s ON s.memory_id = m.memory_id WHERE m.memory_id = " + sql_str(mid) + " AND m.agent_id = " + sql_str(aid) + " LIMIT 1");
            if (len(crows) == 0) {
                em_err = "agent:set-memory-inclusion unknown memory for this agent: " + mid;
            } else if (!(inc_raw == "essential" || inc_raw == "searchable" || inc_raw == "automatic")) {
                em_err = "agent:set-memory-inclusion invalid inclusion: " + str(inc_raw);
            } else if (!(type(exp_rev) == "INTEGER" && exp_rev == crows[0].rev)) {
                em_err = "agent:set-memory-inclusion revision conflict for memory " + mid;
            } else {
                let inc = if (inc_raw == "automatic") { "searchable" } else { inc_raw };
                let uc = if (inc_raw == "automatic") { 0 } else { 1 };
                let budget_err = "";
                if (inc == "essential") {
                    if (crows[0].inc != "essential") {
                        let urows = photon.sqlite.query(DB, "SELECT COALESCE(SUM(LENGTH(m.text)), 0) AS used_bytes FROM projection_agent_memories m JOIN agent_memory_selections s ON s.memory_id = m.memory_id WHERE m.agent_id = " + sql_str(aid) + " AND s.inclusion = 'essential'");
                        let used_now = if (len(urows) > 0) { urows[0].used_bytes ?? 0 } else { 0 };
                        if (used_now + len(crows[0].txt ?? "") > 8192) { budget_err = "agent:set-memory-inclusion essential memory budget exceeded (8192 bytes)"; }
                    }
                }
                if (budget_err != "") {
                    em_err = budget_err;
                } else {
                    try {
                        photon.openbot.db_write("INSERT INTO agent_memory_selections(memory_id,inclusion,user_controlled,revision) VALUES (?1,?2,?3,?4+1) ON CONFLICT(memory_id) DO UPDATE SET inclusion = excluded.inclusion, user_controlled = ?3, revision = agent_memory_selections.revision + 1 WHERE agent_memory_selections.revision = ?4", [mid, inc, uc, exp_rev]);
                    } catch (e) { em_err = "agent:set-memory-inclusion write failed in the Photon port"; }
                }
            }
        }
    }
    if (em_err != "") {
        {error: em_err}
    } else {
        let em_srows = photon.sqlite.query(DB, "SELECT m.memory_id AS mid, COALESCE(s.inclusion, 'searchable') AS inc, COALESCE(s.user_controlled, 0) AS uc, COALESCE(s.revision, 0) AS rev FROM projection_agent_memories m LEFT JOIN agent_memory_selections s ON s.memory_id = m.memory_id WHERE m.agent_id = " + sql_str(aid) + " ORDER BY m.created_at, m.memory_id");
        let em_sel = [];
        for (em_srow in em_srows) {
            em_sel = push(em_sel, {memoryId: em_srow.mid, inclusion: em_srow.inc, userControlled: em_srow.uc == 1, revision: em_srow.rev});
        }
        let em_urows = photon.sqlite.query(DB, "SELECT COALESCE(SUM(LENGTH(m.text)), 0) AS used_bytes FROM projection_agent_memories m JOIN agent_memory_selections s ON s.memory_id = m.memory_id WHERE m.agent_id = " + sql_str(aid) + " AND s.inclusion = 'essential'");
        let em_used = if (len(em_urows) > 0) { em_urows[0].used_bytes ?? 0 } else { 0 };
        {selections: em_sel, usedBytes: em_used, budgetBytes: 8192}
    }
// @@ agent:delete-memory  REPLACE fake-null stub (main.as:1287-1288)
} else if (channel == "agent:create-memory") {
    // Payload {agentId, text} (renderer agentMemoriesPort.create). One
    // INSERT; DB triggers create the selection row (searchable/0/0) and the
    // FTS entry. Returns decodeMemory shape read back from the DB.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let text_raw = if (type(p) == "RECORD") { get(p, "text") } else { null };
    let text = if (is_string(text_raw)) { trim(text_raw) } else { "" };
    let em_err = "";
    if (aid == "") { em_err = "agent:create-memory requires agentId"; }
    if (em_err == "") {
        if (text == "") { em_err = "agent:create-memory requires text"; }
    }
    if (em_err == "") {
        if (len(text) > 500) { em_err = "agent:create-memory text too long (max 500)"; }
    }
    if (em_err == "") {
        let arows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents WHERE agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(arows) == 0) { em_err = "agent:create-memory unknown agent: " + aid; }
    }
    if (em_err == "") {
        let drows = photon.sqlite.query(DB, "SELECT memory_id FROM projection_agent_memories WHERE agent_id = " + sql_str(aid) + " AND normalized_text = " + sql_str(text) + " LIMIT 1");
        if (len(drows) > 0) { em_err = "agent:create-memory duplicate memory text for this agent"; }
    }
    let mid = "";
    if (em_err == "") {
        seed_random(now_ms());
        mid = sanitize_id("manual-" + str(now_ms()) + "-" + str(random_int(100000, 999999)) + "-" + str(random_int(100000, 999999)));
        try {
            photon.openbot.db_write("INSERT INTO projection_agent_memories(memory_id,agent_id,text,normalized_text,origin,source_turn_id,created_at,updated_at,last_event_sequence,site) VALUES (?1,?2,?3,?3,'manual',NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),(SELECT COALESCE(MAX(sequence),0) FROM orchestration_events),NULL)", [mid, aid, text]);
        } catch (e) { em_err = "agent:create-memory write failed in the Photon port"; }
    }
    if (em_err != "") {
        {error: em_err}
    } else {
        let rrows = photon.sqlite.query(DB, "SELECT memory_id, agent_id, text, origin, source_turn_id, created_at, updated_at, site FROM projection_agent_memories WHERE memory_id = " + sql_str(mid) + " LIMIT 1");
        let rrow = rrows[0];
        let em_rec = {id: rrow.memory_id, agentId: rrow.agent_id, text: rrow.text, origin: rrow.origin, sourceTurnId: rrow.source_turn_id, createdAt: rrow.created_at, updatedAt: rrow.updated_at};
        if (rrow.site != null) { em_rec["site"] = rrow.site; }
        em_rec
    }
// @@ agent:update-memory  REPLACE honest stub (main.as:1727-1728)
} else if (channel == "agent:update-memory") {
    // Payload {agentId, memoryId, text} (renderer agentMemoriesPort.update).
    // UPDATE fires agent_memory_update trigger (FTS refresh + selection
    // revision+1), matching app behaviour.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let mid = if (type(p) == "RECORD") { sanitize_id(get(p, "memoryId") ?? "") } else { "" };
    let text_raw = if (type(p) == "RECORD") { get(p, "text") } else { null };
    let text = if (is_string(text_raw)) { trim(text_raw) } else { "" };
    let em_err = "";
    if (aid == "") { em_err = "agent:update-memory requires agentId"; }
    if (em_err == "") {
        if (mid == "") { em_err = "agent:update-memory requires memoryId"; }
    }
    if (em_err == "") {
        if (text == "") { em_err = "agent:update-memory requires text"; }
    }
    if (em_err == "") {
        if (len(text) > 500) { em_err = "agent:update-memory text too long (max 500)"; }
    }
    if (em_err == "") {
        let erows = photon.sqlite.query(DB, "SELECT memory_id FROM projection_agent_memories WHERE memory_id = " + sql_str(mid) + " AND agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(erows) == 0) { em_err = "agent:update-memory unknown memory for this agent: " + mid; }
    }
    if (em_err == "") {
        let drows = photon.sqlite.query(DB, "SELECT memory_id FROM projection_agent_memories WHERE agent_id = " + sql_str(aid) + " AND normalized_text = " + sql_str(text) + " AND memory_id <> " + sql_str(mid) + " LIMIT 1");
        if (len(drows) > 0) { em_err = "agent:update-memory duplicate memory text for this agent"; }
    }
    if (em_err == "") {
        try {
            photon.openbot.db_write("UPDATE projection_agent_memories SET text = ?1, normalized_text = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'), last_event_sequence = (SELECT COALESCE(MAX(sequence),0) FROM orchestration_events) WHERE memory_id = ?2 AND agent_id = ?3", [text, mid, aid]);
        } catch (e) { em_err = "agent:update-memory write failed in the Photon port"; }
    }
    if (em_err != "") {
        {error: em_err}
    } else {
        let rrows = photon.sqlite.query(DB, "SELECT memory_id, agent_id, text, origin, source_turn_id, created_at, updated_at, site FROM projection_agent_memories WHERE memory_id = " + sql_str(mid) + " LIMIT 1");
        let rrow = rrows[0];
        let em_rec = {id: rrow.memory_id, agentId: rrow.agent_id, text: rrow.text, origin: rrow.origin, sourceTurnId: rrow.source_turn_id, createdAt: rrow.created_at, updatedAt: rrow.updated_at};
        if (rrow.site != null) { em_rec["site"] = rrow.site; }
        em_rec
    }
// @@ agent:set-memory-inclusion  REPLACE honest stub (main.as:1723-1724)
} else if (channel == "agent:create-routine") {
    {error: "agent:create-routine not available in the Photon port (local mode)"}
} else if (channel == "agent:update-routine") {
    {error: "agent:update-routine not available in the Photon port (local mode)"}
} else if (channel == "agent:test-routine") {
    {error: "agent:test-routine not available in the Photon port (local mode)"}
} else if (channel == "agent:automation-run-command") {
    {error: "agent:automation-run-command not available in the Photon port (local mode)"}
} else if (channel == "workflows:get") {
    // Payload: workflowId STRING. Guard: isWorkflowDetail.
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let wid = "";
    if (type(p) == "STRING") { wid = sanitize_id(p); } else if (type(p) == "RECORD") { wid = sanitize_id(get(p, "workflowId") ?? ""); }
    let detail = null;
    if (len(wid) > 0 && len(wid) <= 128) { detail = wf_detail_for(wid); }
    if (detail == null) { {error: "workflows:get workflow not found: " + wid} } else { detail }
} else if (channel == "workflows:create") {
    // Payload: {title, graph?, paused?} (renderer: new {title}; duplicate
    // {title, graph, paused:true}; import {title, graph, paused:true}).
    // Guard: isWorkflowDetail. New revision 0; no initial version row.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let title = get(prec, "title");
    if (!wf_valid_title(title)) {
        {error: "workflows:create invalid title"}
    } else {
        let has_graph = has(prec, "graph") && get(prec, "graph") != null;
        let graph = if (has_graph) { get(prec, "graph") } else { {nodes: [], edges: [], strokes: []} };
        if (type(graph) != "RECORD" || !wf_graph_ok(graph)) {
            {error: "workflows:create invalid graph"}
        } else {
            let wid = wf_new_id("wf");
            let paused_flag = if (get(prec, "paused") == true) { 1 } else { 0 };
            let created = null;
            try {
                photon.sqlite.write(DB, "INSERT INTO workflows(workflow_id, title, graph_revision, strokes_json, next_run_number, created_at, updated_at, paused) VALUES (?, ?, 0, ?, 1, strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ','now'), ?)",
                    [wid, title, json_stringify(graph.strokes), paused_flag]);
                if (len(graph.nodes) > 0 || len(graph.edges) > 0) { wf_write_graph(wid, graph); }
                created = wf_detail_for(wid);
            } catch (e) { created = null; }
            if (created == null) { {error: "workflows:create failed"} } else { created }
        }
    }
} else if (channel == "workflows:rename") {
    // Payload: {workflowId, title}. Guard: isWorkflowSummary.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let title = get(prec, "title");
    if (len(wid) == 0 || len(wid) > 128 || !wf_valid_title(title)) {
        {error: "workflows:rename invalid workflowId or title"}
    } else {
        let affected = -1;
        try { affected = photon.sqlite.write(DB, "UPDATE workflows SET title = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE workflow_id = ?", [title, wid]); } catch (e) { affected = -1; }
        let summary = if (affected == 1) { wf_summary_for(wid) } else { null };
        if (summary == null) { {error: "workflows:rename workflow not found: " + wid} } else { summary }
    }
} else if (channel == "workflows:export-file") {
    // Payload = workflowId string (renderer desktopWorkflowHost.exportFile).
    // Builds the portable envelope decodeWorkflowFile accepts (format
    // openbot.workflow v1): graph from workflows/workflow_nodes/workflow_edges,
    // agent/channel references resolved by display name from the DB. No save
    // dialog in the Photon port: writes CFG photon-workflow-export-<id>.json
    // (config-confined photon.fs.write works unprivileged) and returns the
    // decodeWorkflowFileSaveResult shape {saved, problem}. Problems that the
    // guard cannot express (connection/place/account remapping) stay honest
    // errors instead of writing an unimportable file.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let wid_raw = if (type(p) == "STRING") { p } else if (type(p) == "RECORD") { get(p, "workflowId") ?? get(p, "id") ?? "" } else { "" };
    let wid = if (is_string(wid_raw)) { sanitize_id(wid_raw) } else { "" };
    if (wid == "") {
        {error: "workflows:export-file requires a workflowId"}
    } else {
        let wf_rows = photon.sqlite.query(DB, "SELECT workflow_id, title, strokes_json FROM workflows WHERE workflow_id = " + sql_str(wid) + " LIMIT 1");
        if (len(wf_rows) == 0) {
            {error: "workflows:export-file workflow not found: " + wid}
        } else {
            let wf = wf_rows[0];
            let title = if (is_string(wf.title)) { wf.title } else { "" };
            let ex_err = "";
            let strokes = [];
            try { strokes = json_parse(wf.strokes_json ?? "[]"); } catch (e) { ex_err = "workflows:export-file invalid strokes_json"; }
            if (!(is_array(strokes))) { strokes = []; }
            let node_rows = photon.sqlite.query(DB, "SELECT node_id, kind, agent_id, x, y, width, height, font, locked, fields_json, schedule_json FROM workflow_nodes WHERE workflow_id = " + sql_str(wid) + " ORDER BY position LIMIT 200");
            let ex_nodes = [];
            for (nr in node_rows) {
                let fields = {};
                try { fields = json_parse(nr.fields_json ?? "{}"); } catch (e) { fields = {}; }
                if (!(type(fields) == "RECORD")) { fields = {}; }
                if (nr.kind == "agent") {
                    if (is_string(nr.agent_id)) {
                        if (len(nr.agent_id) > 0) {
                            let fa = get(fields, "agentId");
                            if (!(is_string(fa) && len(fa) > 0)) { fields["agentId"] = nr.agent_id; }
                        }
                    }
                }
                let node = {id: nr.node_id, kind: nr.kind, at: {x: nr.x ?? 0, y: nr.y ?? 0}, fields: fields};
                if (nr.locked == 1) { node["locked"] = true; }
                let size = {};
                if (nr.width != null) {
                    if (nr.width > 0) { size["width"] = nr.width; }
                }
                if (nr.height != null) {
                    if (nr.height > 0) { size["height"] = nr.height; }
                }
                if (nr.font != null) {
                    if (nr.font > 0) { size["font"] = nr.font; }
                }
                if (len(size) > 0) { node["size"] = size; }
                if (nr.kind == "trigger") {
                    if (nr.schedule_json != null) {
                        let sched = {};
                        try { sched = json_parse(nr.schedule_json); } catch (e) { sched = {}; }
                        node["schedule"] = sched;
                    }
                }
                ex_nodes = push(ex_nodes, node);
            }
            let edge_rows = photon.sqlite.query(DB, "SELECT edge_id, from_node_id, to_node_id, port_type, branch FROM workflow_edges WHERE workflow_id = " + sql_str(wid) + " ORDER BY position LIMIT 400");
            let ex_edges = [];
            for (er in edge_rows) {
                let edge = {id: er.edge_id, from: er.from_node_id, to: er.to_node_id, type: er.port_type};
                if (er.branch != null) { edge["branch"] = er.branch; }
                ex_edges = push(ex_edges, edge);
            }
            let references = {};
            let secret_fields = [];
            let ex_problem = null;
            for (nd in ex_nodes) {
                if (ex_err == "") {
                    if (ex_problem == null) {
                        let f = nd.fields;
                        let step_name = get(f, "stepName") ?? "";
                        let step = if (is_string(step_name) && len(trim(step_name)) > 0) { slice(trim(step_name), 0, 255) } else { slice(nd.kind ?? "", 0, 255) };
                        for (fk in f) {
                            let fv = get(f, fk);
                            if (is_string(fv)) {
                                if (len(fv) > 0) {
                                    if (contains(fk, "secret") || contains(fk, "password") || contains(fk, "token") || contains(fk, "apiKey")) {
                                        secret_fields = push(secret_fields, {node: slice(nd.id ?? "", 0, 255), step: step, field: slice(fk, 0, 255)});
                                    }
                                }
                            }
                        }
                        let file_id = get(f, "fileId");
                        let conn_id = get(f, "connectionId");
                        let place_id = get(f, "placeId");
                        let acct = get(f, "account");
                        let has_conn = (is_string(conn_id) && len(conn_id) > 0 && conn_id != "trigger") || (is_string(place_id) && len(place_id) > 0 && place_id != "trigger") || (is_string(acct) && len(acct) > 0 && acct != "trigger");
                        if (is_string(file_id) && len(file_id) > 0) {
                            ex_problem = {kind: "asset-missing", node: slice(nd.id ?? "", 0, 255), step: step};
                        } else if (has_conn) {
                            ex_err = "workflows:export-file node " + str(nd.id ?? "") + " uses a connection/place/account this port cannot remap on export";
                        } else {
                            let aid_ref = get(f, "agentId");
                            if (is_string(aid_ref) && len(aid_ref) > 0 && aid_ref != "trigger") {
                                if (!(aid_ref in references)) {
                                    let arows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.name') AS nm, json_extract(agent_json, '$.title') AS ti FROM projection_agents WHERE agent_id = " + sql_str(aid_ref) + " LIMIT 1");
                                    let anm = if (len(arows) > 0 && is_string(arows[0].nm)) { trim(arows[0].nm) } else { "" };
                                    if (anm == "") {
                                        ex_err = "workflows:export-file unknown agent reference " + aid_ref;
                                    } else {
                                        let ref_rec = {kind: "agent", name: slice(anm, 0, 255)};
                                        if (is_string(arows[0].ti)) {
                                            if (len(trim(arows[0].ti)) > 0) { ref_rec["title"] = slice(trim(arows[0].ti), 0, 255); }
                                        }
                                        references[aid_ref] = ref_rec;
                                    }
                                }
                            }
                            let cid_ref = get(f, "channelId");
                            if (ex_err == "") {
                                if (is_string(cid_ref) && len(cid_ref) > 0 && cid_ref != "trigger") {
                                    if (!(cid_ref in references)) {
                                        let crows = photon.sqlite.query(DB, "SELECT json_extract(channel_json, '$.name') AS nm FROM projection_channels WHERE channel_id = " + sql_str(cid_ref) + " LIMIT 1");
                                        let cnm = if (len(crows) > 0 && is_string(crows[0].nm)) { trim(crows[0].nm) } else { "" };
                                        if (cnm == "") {
                                            ex_err = "workflows:export-file unknown channel reference " + cid_ref;
                                        } else {
                                            references[cid_ref] = {kind: "channel", name: slice(cnm, 0, 255)};
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if (len(secret_fields) > 0) {
                if (ex_problem == null) {
                    if (ex_err == "") { ex_problem = {kind: "secret", fields: secret_fields}; }
                }
            }
            let graph = {nodes: ex_nodes, edges: ex_edges, strokes: strokes};
            if (ex_err != "") {
                {error: ex_err}
            } else if (ex_problem != null) {
                {saved: false, problem: ex_problem}
            } else if (!(is_string(title) && len(trim(title)) > 0)) {
                {error: "workflows:export-file workflow has no title"}
            } else if (len(json_stringify(graph)) > 1048576) {
                {saved: false, problem: {kind: "too-large"}}
            } else {
                let envelope = {format: "openbot.workflow", version: 1, graphFormat: 1, minAppVersion: "0.84.0", title: slice(trim(title), 0, 160), graph: graph, references: references, links: [], assets: {}};
                let ex_werr = "";
                try { photon.fs.write(CFG + "photon-workflow-export-" + wid + ".json", json_stringify(envelope)); } catch (e) { ex_werr = "workflows:export-file cannot write export file in the Photon port"; }
                if (ex_werr != "") {
                    {error: ex_werr}
                } else {
                    {saved: true, problem: null}
                }
            }
        }
    }
// @@ routine-results:destination  REPLACE honest stub (main.as:1830-1831)
} else if (channel == "workflows:save-graph") {
    // Payload: {workflowId, baseRevision, graph}.
    // Guard: {ok:true, revision} | {ok:false, conflict: detail}.
    // CAS: revision bump is conditional on graph_revision = baseRevision;
    // a lost race returns the current detail as conflict (renderer merges).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let base_raw = get(prec, "baseRevision");
    let graph = get(prec, "graph");
    if (len(wid) == 0 || len(wid) > 128) {
        {error: "workflows:save-graph invalid workflowId"}
    } else if (!wf_is_int(base_raw) || base_raw < 0) {
        {error: "workflows:save-graph invalid baseRevision"}
    } else if (!wf_graph_ok(graph)) {
        {error: "workflows:save-graph invalid graph"}
    } else {
        let base_rev = int(base_raw);
        let rows = photon.sqlite.query(DB, "SELECT graph_revision FROM workflows WHERE workflow_id = " + sql_str(wid));
        if (len(rows) == 0) {
            {error: "workflows:save-graph workflow not found: " + wid}
        } else if (rows[0].graph_revision != base_rev) {
            {ok: false, conflict: wf_detail_for(wid)}
        } else {
            let new_rev = base_rev + 1;
            let done = false;
            try {
                let affected = photon.sqlite.write(DB, "UPDATE workflows SET graph_revision = ?, strokes_json = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE workflow_id = ? AND graph_revision = ?",
                    [new_rev, json_stringify(graph.strokes), wid, base_rev]);
                if (affected == 1) {
                    wf_write_graph(wid, graph);
                    wf_insert_version(wid, new_rev, "auto");
                    done = true;
                }
            } catch (e) { done = false; }
            if (done) {
                {ok: true, revision: new_rev}
            } else {
                let conflict = wf_detail_for(wid);
                if (conflict == null) { {error: "workflows:save-graph failed"} } else { {ok: false, conflict: conflict} }
            }
        }
    }
} else if (channel == "workflows:version-graph") {
    // Payload: {workflowId, versionId}. Guard: isWorkflowGraph (stored graph_json).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let vid = sanitize_id(get(prec, "versionId") ?? "");
    let rows = if (len(wid) > 0 && len(vid) > 0) { photon.sqlite.query(DB, "SELECT graph_json FROM workflow_versions WHERE workflow_id = " + sql_str(wid) + " AND version_id = " + sql_str(vid) + " LIMIT 1") } else { [] };
    if (len(rows) == 0) {
        {error: "workflows:version-graph version not found: " + vid}
    } else {
        json_parse(rows[0].graph_json)
    }
} else if (channel == "workflows:restore-version") {
    // Payload: {workflowId, versionId}. Guard: isWorkflowDetail.
    // Restores the version graph as a new revision + 'restore' version row.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let vid = sanitize_id(get(prec, "versionId") ?? "");
    let wrows = if (len(wid) > 0) { photon.sqlite.query(DB, "SELECT graph_revision FROM workflows WHERE workflow_id = " + sql_str(wid)) } else { [] };
    let vrows = if (len(wid) > 0 && len(vid) > 0) { photon.sqlite.query(DB, "SELECT graph_json FROM workflow_versions WHERE workflow_id = " + sql_str(wid) + " AND version_id = " + sql_str(vid) + " LIMIT 1") } else { [] };
    if (len(wrows) == 0) {
        {error: "workflows:restore-version workflow not found: " + wid}
    } else if (len(vrows) == 0) {
        {error: "workflows:restore-version version not found: " + vid}
    } else {
        let graph = null;
        try { graph = json_parse(vrows[0].graph_json); } catch (e) { graph = null; }
        if (!wf_graph_ok(graph)) {
            {error: "workflows:restore-version invalid stored graph"}
        } else {
            let cur_rev = wrows[0].graph_revision;
            let new_rev = cur_rev + 1;
            let done = false;
            try {
                let affected = photon.sqlite.write(DB, "UPDATE workflows SET graph_revision = ?, strokes_json = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE workflow_id = ? AND graph_revision = ?",
                    [new_rev, json_stringify(graph.strokes), wid, cur_rev]);
                if (affected == 1) {
                    wf_write_graph(wid, graph);
                    wf_insert_version(wid, new_rev, "restore");
                    done = true;
                }
            } catch (e) { done = false; }
            if (done) {
                let detail = wf_detail_for(wid);
                if (detail == null) { {error: "workflows:restore-version failed"} } else { detail }
            } else {
                {error: "workflows:restore-version failed"}
            }
        }
    }
} else if (channel == "workflows:start-run") {
    // Payload: {workflowId, requestId, fromNodeId?} record (bare string
    // workflowId tolerated; fromNodeId ignored in v1). Guard:
    // isWorkflowRunDetail. requestId is the idempotency key: a repeat
    // start replays the existing run detail. The daemon host fn creates
    // the run row (status running) and executes the graph sequentially
    // in a background thread; it returns {run, steps: []} at start time.
    // Completion is read back via workflows:run / workflows:runs.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let wid = "";
    if (type(p) == "STRING") { wid = sanitize_id(p); } else if (type(p) == "RECORD") { wid = sanitize_id(get(p, "workflowId") ?? ""); }
    let rid = if (type(p) == "RECORD") { sanitize_id(get(p, "requestId") ?? "") } else { "" };
    if (len(wid) == 0) {
        {error: "workflows:start-run invalid workflowId"}
    } else {
        let result = null;
        let failed = false;
        try { result = if (len(rid) > 0) { photon.openbot.workflow_start(wid, rid) } else { photon.openbot.workflow_start(wid) }; } catch (e) { failed = true; }
        if (failed) { {error: "workflows:start-run failed: " + wid} } else { result }
    }
} else if (channel == "workflows:run-step") {
    // Payload: {workflowId, nodeId, requestId}. Guard: decodeWorkflowStep.
    // Solo step (run_id NULL) via daemon host; agent kinds return the
    // running step and settle async (observed via workflows:runs).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let nid = sanitize_id(get(prec, "nodeId") ?? "");
    let rid = sanitize_id(get(prec, "requestId") ?? "");
    if (len(wid) == 0 || len(nid) == 0 || len(rid) == 0) {
        {error: "workflows:run-step requires workflowId, nodeId and requestId"}
    } else {
        let result = null;
        let failed = false;
        try { result = photon.openbot.workflow_step_run(wid, nid, rid); } catch (e) { failed = true; }
        if (failed) { {error: "workflows:run-step failed: " + nid} } else { result }
    }
} else if (channel == "workflows:retry-step") {
    // Payload: {stepId, requestId}. Guard: decodeWorkflowStep.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let sid = sanitize_id(get(prec, "stepId") ?? "");
    let rid = sanitize_id(get(prec, "requestId") ?? "");
    if (len(sid) == 0 || len(rid) == 0) {
        {error: "workflows:retry-step requires stepId and requestId"}
    } else {
        let result = null;
        let failed = false;
        try { result = photon.openbot.workflow_step_retry(sid, rid); } catch (e) { failed = true; }
        if (failed) { {error: "workflows:retry-step failed: " + sid} } else { result }
    }
} else if (channel == "workflows:runs") {
    // Payload: {workflowId, limit} (renderer sends cumulative limit
    // 20/40/60...; no cursor parameter exists). Guard: isWorkflowRunPage.
    // nextBefore = started_at of the oldest returned run when more exist
    // (renderer only null-checks it). Solo steps capped at 50 (runs-page limit).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let lim_raw = get(prec, "limit");
    let lim = if (wf_is_int(lim_raw) && lim_raw >= 1 && lim_raw <= 1000) { int(lim_raw) } else { 20 };
    let rows = if (len(wid) > 0) { photon.sqlite.query(DB, "SELECT run_id, workflow_id, number, trigger_node_id, source, status, error, started_at, ended_at FROM workflow_runs WHERE workflow_id = " + sql_str(wid) + " ORDER BY started_at DESC, number DESC LIMIT " + str(lim + 1)) } else { [] };
    let has_more = len(rows) > lim;
    let runs = [];
    let ri = 0;
    while (ri < lim && ri < len(rows)) {
        runs = push(runs, {run: wf_run_from_row(rows[ri]), steps: wf_steps_for_run(rows[ri].run_id)});
        ri = ri + 1;
    }
    let solo_rows = if (len(wid) > 0) { photon.sqlite.query(DB, "SELECT step_id, workflow_id, run_id, node_id, attempt, agent_id, status, output, branch, error, started_at, ended_at FROM workflow_steps WHERE workflow_id = " + sql_str(wid) + " AND run_id IS NULL ORDER BY created_at DESC, step_id ASC LIMIT 50") } else { [] };
    let next_before = if (has_more && lim > 0) { rows[lim - 1].started_at } else { null };
    {runs: runs, soloSteps: map(solo_rows, fn(r) { wf_step_from_row(r); }), nextBefore: next_before}
} else if (channel == "workflows:run") {
    // Payload: runId STRING. Guard: isWorkflowRunDetail.
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let rid = "";
    if (type(p) == "STRING") { rid = sanitize_id(p); } else if (type(p) == "RECORD") { rid = sanitize_id(get(p, "runId") ?? ""); }
    let rows = if (len(rid) > 0) { photon.sqlite.query(DB, "SELECT run_id, workflow_id, number, trigger_node_id, source, status, error, started_at, ended_at FROM workflow_runs WHERE run_id = " + sql_str(rid) + " LIMIT 1") } else { [] };
    if (len(rows) == 0) {
        {error: "workflows:run run not found: " + rid}
    } else {
        {run: wf_run_from_row(rows[0]), steps: wf_steps_for_run(rid)}
    }
} else if (channel == "workflows:step-settings") {
    // Payload: stepId STRING. Guard: {settings: null|fields, sources: null|[...]}
    // Direct projection of workflow_steps.settings_json / sources_json.
    let raw = args[0] ?? null;
    let p = arg_payload(raw);
    let sid = "";
    if (type(p) == "STRING") { sid = sanitize_id(p); } else if (type(p) == "RECORD") { sid = sanitize_id(get(p, "stepId") ?? ""); }
    let rows = if (len(sid) > 0) { photon.sqlite.query(DB, "SELECT settings_json, sources_json FROM workflow_steps WHERE step_id = " + sql_str(sid) + " LIMIT 1") } else { [] };
    if (len(rows) == 0) {
        {error: "workflows:step-settings step not found: " + sid}
    } else {
        let settings_raw = rows[0].settings_json;
        let sources_raw = rows[0].sources_json;
        {settings: if (settings_raw == null) { null } else { json_parse(settings_raw) },
         sources: if (sources_raw == null) { null } else { json_parse(sources_raw) }}
    }
} else if (channel == "workflows:rotate-webhook-secret") {
    {error: "workflows:rotate-webhook-secret not available in the Photon port (local mode)"}
} else if (channel == "workflows:github-options") {
    {error: "workflows:github-options not available in the Photon port (local mode)"}
} else if (channel == "workflows:github-history") {
    {error: "workflows:github-history not available in the Photon port (local mode)"}
} else if (channel == "workflows:github-run-last-event") {
    {error: "workflows:github-run-last-event not available in the Photon port (local mode)"}
} else if (channel == "workflows:keep-picture") {
    {error: "workflows:keep-picture not available in the Photon port (local mode)"}
} else if (channel == "workflows:media-price") {
    {error: "workflows:media-price not available in the Photon port (local mode)"}
} else if (channel == "workflows:folder-action") {
    {error: "workflows:folder-action not available in the Photon port (local mode)"}
} else if (channel == "crm:payments") {
    {error: "crm:payments not available in the Photon port (local mode)"}
} else if (channel == "crm:activity") {
    {error: "crm:activity not available in the Photon port (local mode)"}
} else if (channel == "crm:apply") {
    {error: "crm:apply not available in the Photon port (local mode)"}
} else if (channel == "crm:source-connect") {
    {error: "crm:source-connect not available in the Photon port (local mode)"}
} else if (channel == "crm:source-disconnect") {
    {error: "crm:source-disconnect not available in the Photon port (local mode)"}
} else if (channel == "crm:source-sync") {
    {error: "crm:source-sync not available in the Photon port (local mode)"}
} else if (channel == "email:detect") {
    {error: "email:detect not available in the Photon port (local mode)"}
} else if (channel == "email:add-account") {
    {error: "email:add-account not available in the Photon port (local mode)"}
} else if (channel == "email:update-account") {
    {error: "email:update-account not available in the Photon port (local mode)"}
} else if (channel == "email:remove-account") {
    {error: "email:remove-account not available in the Photon port (local mode)"}
} else if (channel == "email:apply") {
    {error: "email:apply not available in the Photon port (local mode)"}
} else if (channel == "email:send") {
    {error: "email:send not available in the Photon port (local mode)"}
} else if (channel == "email:save-attachment") {
    {error: "email:save-attachment not available in the Photon port (local mode)"}
} else if (channel == "email:inline-picture") {
    {error: "email:inline-picture not available in the Photon port (local mode)"}
} else if (channel == "email:save-draft") {
    {error: "email:save-draft not available in the Photon port (local mode)"}
} else if (channel == "email:delete-draft") {
    {error: "email:delete-draft not available in the Photon port (local mode)"}
} else if (channel == "email:enhance") {
    {error: "email:enhance not available in the Photon port (local mode)"}
} else if (channel == "email:save-template") {
    {error: "email:save-template not available in the Photon port (local mode)"}
} else if (channel == "email:remove-template") {
    {error: "email:remove-template not available in the Photon port (local mode)"}
} else if (channel == "email:save-signature") {
    {error: "email:save-signature not available in the Photon port (local mode)"}
} else if (channel == "email:remove-signature") {
    {error: "email:remove-signature not available in the Photon port (local mode)"}
} else if (channel == "email:set-default-signature") {
    {error: "email:set-default-signature not available in the Photon port (local mode)"}
} else if (channel == "email:save-signature-card") {
    {error: "email:save-signature-card not available in the Photon port (local mode)"}
} else if (channel == "email:add-picture") {
    {error: "email:add-picture not available in the Photon port (local mode)"}
} else if (channel == "email:picture") {
    {error: "email:picture not available in the Photon port (local mode)"}
} else if (channel == "email:suggest") {
    {error: "email:suggest not available in the Photon port (local mode)"}
} else if (channel == "routine-results:destination") {
    // Payload {agentId, routineId}; decoder is nullable destination.
    // Real read from routine_result_destinations joined to its routine.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let rid = if (type(p) == "RECORD") { sanitize_id(get(p, "routineId") ?? "") } else { "" };
    if (aid == "" || rid == "") {
        null
    } else {
        let drows = photon.sqlite.query(DB, "SELECT d.connection_id, d.platform, d.connection_name, d.place_id, d.place_name FROM routine_result_destinations d JOIN projection_agent_routines r ON r.routine_id = d.routine_id WHERE d.routine_id = " + sql_str(rid) + " AND r.agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(drows) == 0) {
            null
        } else {
            let drow = drows[0];
            {connectionId: drow.connection_id, platform: drow.platform, connectionName: drow.connection_name, placeId: drow.place_id, placeName: drow.place_name}
        }
    }
// @@ routine-results:set-destination  REPLACE honest stub (main.as:1832-1833)
} else if (channel == "routine-results:set-destination") {
    // Payload {agentId, routineId, destination|null}; decoder returns the
    // nullable destination. Null clears the row. FK to
    // projection_messaging_connections is enforced by the DB write.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let rid = if (type(p) == "RECORD") { sanitize_id(get(p, "routineId") ?? "") } else { "" };
    let dest = if (type(p) == "RECORD") { get(p, "destination") ?? null } else { null };
    let rt_err = "";
    if (aid == "") { rt_err = "routine-results:set-destination requires agentId"; }
    if (rt_err == "") {
        if (rid == "") { rt_err = "routine-results:set-destination requires routineId"; }
    }
    if (rt_err == "") {
        let rrows = photon.sqlite.query(DB, "SELECT routine_id FROM projection_agent_routines WHERE routine_id = " + sql_str(rid) + " AND agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(rrows) == 0) { rt_err = "routine-results:set-destination unknown routine for this agent: " + rid; }
    }
    if (rt_err != "") {
        {error: rt_err}
    } else if (dest == null) {
        let rt_werr = "";
        try {
            photon.openbot.db_write("DELETE FROM routine_result_destinations WHERE routine_id = ?1", [rid]);
        } catch (e) { rt_werr = "routine-results:set-destination write failed in the Photon port"; }
        if (rt_werr != "") {
            {error: rt_werr}
        } else {
            null
        }
    } else if (!(type(dest) == "RECORD")) {
        {error: "routine-results:set-destination destination must be a record or null"}
    } else {
        let cid = get(dest, "connectionId") ?? "";
        let platform = get(dest, "platform") ?? "";
        let cname = get(dest, "connectionName") ?? "";
        let pid = get(dest, "placeId") ?? "";
        let pname = get(dest, "placeName") ?? "";
        let platforms = ["slack", "discord", "telegram", "whatsapp"];
        let rt_verr = "";
        if (!(is_string(cid) && len(cid) > 0 && len(cid) <= 128)) { rt_verr = "routine-results:set-destination invalid connectionId"; }
        if (rt_verr == "") {
            if (!(is_string(platform) && platform in platforms)) { rt_verr = "routine-results:set-destination invalid platform"; }
        }
        if (rt_verr == "") {
            if (!(is_string(cname) && len(cname) <= 256)) { rt_verr = "routine-results:set-destination invalid connectionName"; }
        }
        if (rt_verr == "") {
            if (!(is_string(pid) && len(pid) > 0 && len(pid) <= 128)) { rt_verr = "routine-results:set-destination invalid placeId"; }
        }
        if (rt_verr == "") {
            if (!(is_string(pname) && len(pname) <= 256)) { rt_verr = "routine-results:set-destination invalid placeName"; }
        }
        if (rt_verr != "") {
            {error: rt_verr}
        } else {
            let rt_werr2 = "";
            try {
                photon.openbot.db_write("INSERT INTO routine_result_destinations(routine_id,connection_id,platform,connection_name,place_id,place_name,updated_at) VALUES (?1,?2,?3,?4,?5,?6,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(routine_id) DO UPDATE SET connection_id = excluded.connection_id, platform = excluded.platform, connection_name = excluded.connection_name, place_id = excluded.place_id, place_name = excluded.place_name, updated_at = excluded.updated_at", [rid, cid, platform, cname, pid, pname]);
            } catch (e) { rt_werr2 = "routine-results:set-destination write failed in the Photon port (unknown connection?)"; }
            if (rt_werr2 != "") {
                {error: rt_werr2}
            } else {
                {connectionId: cid, platform: platform, connectionName: cname, placeId: pid, placeName: pname}
            }
        }
    }
// @@ routine-results:deliveries  REPLACE honest stub (main.as:1834-1835)
} else if (channel == "routine-results:deliveries") {
    // Payload {agentId, routineId} (unscoped request). Real read from
    // routine_result_deliveries; DB-only status 'quiet' and non-guard
    // reasons are excluded/coerced so decodeRoutineResultDeliveries holds.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let rid = if (type(p) == "RECORD") { sanitize_id(get(p, "routineId") ?? "") } else { "" };
    let rt_rows = if (aid == "" || rid == "") { [] } else { photon.sqlite.query(DB, "SELECT run_id, status, reason, attempts, connection_id, platform, connection_name, place_id, place_name, updated_at, sent_at FROM routine_result_deliveries WHERE routine_id = " + sql_str(rid) + " AND agent_id = " + sql_str(aid) + " AND status IN ('pending','sending','sent','failed','uncertain') ORDER BY updated_at DESC, run_id DESC LIMIT 50") };
    let rt_out = [];
    let rt_reasons = ["expired", "connection-gone", "refused", "send-failed", "restart", "stopped"];
    for (rt_row in rt_rows) {
        let rt_reason = if (rt_row.reason in rt_reasons) { rt_row.reason } else { null };
        rt_out = push(rt_out, {runId: rt_row.run_id, status: rt_row.status, reason: rt_reason, attempts: rt_row.attempts, destination: {connectionId: rt_row.connection_id, platform: rt_row.platform, connectionName: rt_row.connection_name, placeId: rt_row.place_id, placeName: rt_row.place_name}, updatedAt: rt_row.updated_at, sentAt: rt_row.sent_at});
    }
    rt_out
// @@ instance-transfer:summary  REPLACE fake-empty stub (main.as:1401-1402, was [])
} else if (channel == "agent:import-attachments") {
    {error: "agent:import-attachments not available in the Photon port (local mode)"}
} else if (channel == "browser:picture-in-picture-open") {
    {error: "browser:picture-in-picture-open not available in the Photon port (local mode)"}
} else if (channel == "storage:change-library-folders") {
    {error: "storage:change-library-folders not available in the Photon port (local mode)"}
} else if (channel == "agent-import:read-skill") {
    {error: "agent-import:read-skill not available in the Photon port (local mode)"}
} else if (channel == "agent-import:save-skill") {
    {error: "agent-import:save-skill not available in the Photon port (local mode)"}
} else if (channel == "instance-transfer:export") {
    // Payload (scopedRequest): {agentIds, includeFiles, includeSettings,
    // includeHistory?, includeChannelMessages?, includeServerPreferences?}
    // — renderer ServerSettingsModal onExport. Delegates archive building
    // to daemon photon.openbot.instance_export(requestJson), which returns
    // exactly decodeInstanceExportResult's shape {saved,fileName,warnings[]}
    // (daemon re-validates: 1..500 unique existing agentIds, bool flags,
    // 50k files / 2GiB-1 caps). Honest caveat lives in daemon warnings:
    // the zip is a Photon backup export, not Electron-importable.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let ids_raw = if (type(p) == "RECORD") { get(p, "agentIds") ?? [] } else { [] };
    let ids = [];
    if (is_array(ids_raw)) {
        for (ex_id in ids_raw) {
            if (is_string(ex_id)) {
                let sid = sanitize_id(ex_id);
                if (len(sid) > 0) {
                    if (!(sid in ids)) { ids = push(ids, sid); }
                }
            }
        }
    }
    if (len(ids) == 0) {
        {error: "instance-transfer:export requires at least one agentId"}
    } else {
        let req = merge(p, {agentIds: ids});
        let ex_err = "";
        let ex_result = {saved: false, fileName: null, warnings: []};
        try { ex_result = photon.openbot.instance_export(json_stringify(req)); } catch (e) { ex_err = "instance-transfer:export failed in the Photon port"; }
        if (ex_err != "") {
            {error: ex_err}
        } else {
            ex_result
        }
    }
// @@ instance-transfer:show-export  REPLACE fake-null stub (retained)
} else if (channel == "remote-desktop:test") {
    {error: "remote-desktop:test not available in the Photon port (local mode)"}
} else if (channel == "remote-desktop:connect") {
    {error: "remote-desktop:connect not available in the Photon port (local mode)"}
} else if (channel == "app:get-remote-network-route") {
    // Pair of the set above (was hardcoded {route:"openbot"}).
    let pref = read_own("remote-network-route");
    let route = get(pref, "route") ?? "openbot";
    {route: if (route == "private") { "private" } else { "openbot" }, tailscaleConnected: false}
// @@ provider-detection:get-settings  REPLACE hardcoded stub (main.as:1871-1872)
} else if (channel == "provider-runtimes:check-for-updates") {
    {revision: 0, providers: {codex: runtime_ready, claude: runtime_ready, grok: runtime_ready, opencode: runtime_ready, antigravity: runtime_ready, cursor: runtime_ready, cline: runtime_ready, kimi: runtime_ready, pi: runtime_ready, muse: runtime_ready, devin: runtime_ready, copilot: runtime_ready, mistral: runtime_ready}, toolRuntimes: {bun: runtime_ready}}
} else if (channel == "voice:get-model-status") {
    {modelId: "parakeet-tdt-0.6b-v3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:prepare-model") {
    {modelId: "parakeet-tdt-0.6b-v3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:get-speech-model-status") {
    {modelId: "supertonic-3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:download-speech-model") {
    {error: "voice:download-speech-model not available in the Photon port (local mode)"}
} else if (channel == "voice:cancel-speech-model-download") {
    {error: "voice:cancel-speech-model-download not available in the Photon port (local mode)"}
} else if (channel == "voice:remove-speech-model") {
    {error: "voice:remove-speech-model not available in the Photon port (local mode)"}
} else if (channel == "dynamic-island:get-presentation") {
    {serverId: "local", mode: "idle"}
} else if (channel == "agent-dock:list-displays") {
    []
} else if (channel == "provider-detection:get-settings") {
    // Pair of the set below (was hardcoded {enabled:true,...}). Defaults
    // preserve the previous hardcoded behaviour when nothing is stored.
    // Limits from PROVIDER_DETECTION_LIMITS: entries 16, entryLength 2048,
    // hidden 64 (isProviderDetectionSettings).
    let pref = read_own("provider-detection");
    let en_raw = get(pref, "enabled");
    let en = if (type(en_raw) == "BOOLEAN") { en_raw } else { true };
    let addrs = get(pref, "addresses") ?? [];
    let folds = get(pref, "folders") ?? [];
    let hids = get(pref, "hiddenIds") ?? [];
    {enabled: en, addresses: if (is_array(addrs)) { slice(map(filter(addrs, fn(x) { is_string(x); }), fn(x) { slice(x, 0, 2048); }), 0, 16) } else { [] }, folders: if (is_array(folds)) { slice(map(filter(folds, fn(x) { is_string(x); }), fn(x) { slice(x, 0, 2048); }), 0, 16) } else { [] }, hiddenIds: if (is_array(hids)) { slice(map(filter(hids, fn(x) { is_string(x); }), fn(x) { slice(x, 0, 2048); }), 0, 64) } else { [] }}
// @@ provider-detection:set-settings  REPLACE honest stub (main.as:1526-1527)
} else if (channel == "provider-admin:get-runtimes") {
    {revision: 0, providers: {codex: runtime_ready, claude: runtime_ready, grok: runtime_ready, opencode: runtime_ready, antigravity: runtime_ready, cursor: runtime_ready, cline: runtime_ready, kimi: runtime_ready, pi: runtime_ready, muse: runtime_ready, devin: runtime_ready, copilot: runtime_ready, mistral: runtime_ready}, toolRuntimes: {bun: runtime_ready}}
} else if (channel == "provider-admin:check-runtime-updates") {
    {revision: 0, providers: {codex: runtime_ready, claude: runtime_ready, grok: runtime_ready, opencode: runtime_ready, antigravity: runtime_ready, cursor: runtime_ready, cline: runtime_ready, kimi: runtime_ready, pi: runtime_ready, muse: runtime_ready, devin: runtime_ready, copilot: runtime_ready, mistral: runtime_ready}, toolRuntimes: {bun: runtime_ready}}
} else if (channel == "messaging:get-whatsapp-link-state") {
    {status: "idle", qr: null, code: null, workspaceId: null, error: null}
} else if (channel == "messaging:host-get-whatsapp-overview") {
    {connections: [], accounts: []}
} else if (channel == "messaging:host-get-whatsapp-link-state") {
    {status: "idle", qr: null, code: null, workspaceId: null, error: null}
} else if (channel == "github-connector:connect") {
    let gh_st = {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null};
    let gh_ok = false;
    try {
        let gh_r = photon.github_status();
        if (type(gh_r) == "RECORD" && (get(gh_r, "state") == "connected" || get(gh_r, "state") == "disconnected" || get(gh_r, "state") == "pending" || get(gh_r, "state") == "expired") && type(get(gh_r, "available")) == "BOOLEAN") { gh_st = gh_r; gh_ok = true; }
    } catch (e) { gh_ok = false; }
    gh_st
// @@ github-connector:cancel  REPLACE disconnected stub shape (no pending Photon flow to cancel)
} else if (channel == "github-connector:cancel") {
    let gh_st = {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null};
    let gh_ok = false;
    try {
        let gh_r = photon.github_status();
        if (type(gh_r) == "RECORD" && (get(gh_r, "state") == "connected" || get(gh_r, "state") == "disconnected" || get(gh_r, "state") == "pending" || get(gh_r, "state") == "expired") && type(get(gh_r, "available")) == "BOOLEAN") { gh_st = gh_r; gh_ok = true; }
    } catch (e) { gh_ok = false; }
    gh_st
// @@ github-connector:host-status  REPLACE disconnected stub shape (local host == this machine)
} else if (channel == "github-connector:disconnect") {
    {error: "github-connector:disconnect not available in the Photon port (local mode)"}
} else if (channel == "github-connector:host-status") {
    let gh_st = {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null};
    let gh_ok = false;
    try {
        let gh_r = photon.github_status();
        if (type(gh_r) == "RECORD" && (get(gh_r, "state") == "connected" || get(gh_r, "state") == "disconnected" || get(gh_r, "state") == "pending" || get(gh_r, "state") == "expired") && type(get(gh_r, "available")) == "BOOLEAN") { gh_st = gh_r; gh_ok = true; }
    } catch (e) { gh_ok = false; }
    gh_st
// @@ github-connector:host-connect  REPLACE disconnected stub shape (idempotent re-check)
} else if (channel == "github-connector:host-connect") {
    let gh_st = {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null};
    let gh_ok = false;
    try {
        let gh_r = photon.github_status();
        if (type(gh_r) == "RECORD" && (get(gh_r, "state") == "connected" || get(gh_r, "state") == "disconnected" || get(gh_r, "state") == "pending" || get(gh_r, "state") == "expired") && type(get(gh_r, "available")) == "BOOLEAN") { gh_st = gh_r; gh_ok = true; }
    } catch (e) { gh_ok = false; }
    gh_st
// @@ github-connector:host-cancel  REPLACE disconnected stub shape (no pending Photon flow to cancel)
} else if (channel == "github-connector:host-cancel") {
    let gh_st = {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null};
    let gh_ok = false;
    try {
        let gh_r = photon.github_status();
        if (type(gh_r) == "RECORD" && (get(gh_r, "state") == "connected" || get(gh_r, "state") == "disconnected" || get(gh_r, "state") == "pending" || get(gh_r, "state") == "expired") && type(get(gh_r, "available")) == "BOOLEAN") { gh_st = gh_r; gh_ok = true; }
    } catch (e) { gh_ok = false; }
    gh_st
// @@ github-connector:repositories  REPLACE {repositories: [], total: 0} stub
// Shape: parseGitHubConnectorRepositories — {repositories:[{fullName,
// private}], total}. REAL source: daemon photon.github_repositories()
// wrapping `gh repo list --json nameWithOwner,isPrivate` for the active
// gh account (verified locally 2026-12-15: succeeds, 1 repo returned at
// --limit 100; daemon validates every item before returning it).
} else if (channel == "github-connector:host-disconnect") {
    {error: "github-connector:host-disconnect not available in the Photon port (local mode)"}
} else if (channel == "bitwarden-connector:disconnect") {
    {connected: false, connecting: false, serverUrl: null, error: null}
} else if (channel == "bitwarden-connector:host-status") {
    {connected: false, connecting: false, serverUrl: null, error: null}
} else if (channel == "bitwarden-connector:host-disconnect") {
    {connected: false, connecting: false, serverUrl: null, error: null}
} else if (channel == "near-wallet:renew-grant") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "near-wallet:freeze") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "near-wallet:unfreeze") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "near-wallet:cancel-signing") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "near-wallet:check-backup") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "near-wallet:disconnect") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "onepassword-connector:check-setup") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "onepassword-connector:install-cli") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "onepassword-connector:cancel") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "onepassword-connector:disconnect") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "onepassword-connector:host-status") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "onepassword-connector:host-disconnect") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "voice:get-settings") {
    {modelId: "parakeet-tdt-0.6b-v3", language: "automatic", preferredLanguages: null, saved: false}
} else if (channel == "voice:get-speech-settings") {
    {readReplies: false, modelId: "supertonic-3", voice: "F1", elevenLabsVoice: "alice", xaiVoice: "eve", speed: 1, codexLive: false, codexLiveVoice: null, turnPauseMs: 1500}
} else if (channel == "github-connector:repositories") {
    let gh_repos = {repositories: [], total: 0};
    let gh_rok = false;
    try {
        let gh_rr = photon.github_repositories();
        if (type(gh_rr) == "RECORD" && is_array(get(gh_rr, "repositories")) && type(get(gh_rr, "total")) == "INTEGER") { gh_repos = gh_rr; gh_rok = true; }
    } catch (e) { gh_rok = false; }
    gh_repos
// @@ github-connector:host-repositories  REPLACE {repositories: [], total: 0} stub
} else if (channel == "github-connector:host-repositories") {
    let gh_repos = {repositories: [], total: 0};
    let gh_rok = false;
    try {
        let gh_rr = photon.github_repositories();
        if (type(gh_rr) == "RECORD" && is_array(get(gh_rr, "repositories")) && type(get(gh_rr, "total")) == "INTEGER") { gh_repos = gh_rr; gh_rok = true; }
    } catch (e) { gh_rok = false; }
    gh_repos
// @@ storage:get-disk  REPLACE null stub
// Shape: decodeOptionalStorageDisk — {freeBytes,totalBytes[,userBytes]}
// each byteCount or null; null overall is also valid. REAL source: daemon
// photon.storage_disk() = statvfs(configDir) (f_blocks*f_frsize total,
// f_bavail*f_frsize free; both verified against df/statvfs on this
// machine 2026-12-15). Falls back to null when the host fn is absent.
} else if (channel == "link-account:status") {
    {state: "disconnected", email: null, error: null}
} else if (channel == "link-account:connect") {
    {state: "disconnected", email: null, error: null}
} else if (channel == "link-account:cancel") {
    {state: "disconnected", email: null, error: null}
} else if (channel == "link-account:disconnect") {
    {state: "disconnected", email: null, error: null}
} else if (channel == "vault:list") {
    {status: "unavailable", items: []}
} else if (channel == "vault:reset") {
    {status: "unavailable", items: []}
} else if (channel == "vault:codes") {
    {codes: []}
} else if (channel == "vault:host-list") {
    {status: "unavailable", items: []}
} else if (channel == "vault:host-reset") {
    {status: "unavailable", items: []}
} else if (channel == "vault:host-codes") {
    {codes: []}
} else if (channel == "hosted-sites:list") {
    {sites: [], limit: 0, used: 0}
} else if (channel == "routine-feed:get") {
    {url: null}
} else if (channel == "routine-feed:create") {
    {url: null}
} else if (channel == "routine-feed:remove") {
    {url: null}
} else if (channel == "billing:get-details") {
    {country: null, vatId: null}
} else if (channel == "credits:get-activity") {
    {entries: []}
} else if (channel == "credits:get-catalog") {
    {models: []}
} else if (channel == "license:get-state") {
    {available: false, currency: null, license: null, used: 0, users: [], coveredBy: []}
} else if (channel == "agent:read-credits-ask-muted") {
    {muted: false}
} else if (channel == "workflows:github-catalog") {
    {connected: false, repositories: []}
} else if (channel == "workflows:media-providers") {
    {sunra: false, higgsfield: false, accounts: []}
} else if (channel == "workflows:media-credits") {
    {sunra: null, higgsfield: null, accounts: []}
} else if (channel == "workflows:media-catalog") {
    {models: []}
} else if (channel == "workflows:folders") {
    {revision: 0, folders: [], placement: {}}
} else if (channel == "email:templates") {
    {templates: [], signatures: [], defaults: []}
} else if (channel == "email:signature-cards") {
    {cards: []}
} else if (channel == "routine-results:options") {
    []
} else if (channel == "app:get-sent-message-stats") {
    let r = photon.sqlite.query(DB, "SELECT COUNT(*) AS c, MIN(created_at) AS first_at FROM projection_thread_messages WHERE author = 'user'");
    let row = if (len(r) > 0) { r[0] } else { {c: 0, first_at: null} };
    {firstSentAt: row.first_at ?? null, sentCount: row.c ?? 0}
} else if (channel == "voice:start-stream") {
    {error: "voice streaming not available in the Photon port"}
} else if (channel == "provider-admin:host-default-provider") {
    let setup = read_json_file(CFG + "openbot-setup-v2.json");
    let provs = ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"];
    let pp = get(setup, "preferredProvider") ?? null;
    {preferredProvider: if (pp in provs) { pp } else { null }, preferredModel: get(setup, "preferredModel") ?? null}
} else if (channel == "messaging:host-add-whatsapp-orchestrator") {
    {error: "messaging:host-add-whatsapp-orchestrator not available in the Photon port (local mode)"}
} else if (channel == "hosted-sites:choose-directory") {
    // Dialog-only leftover: no native directory dialog in the Photon port.
    // decodeNullablePath accepts null, which is exactly the dialog-cancel
    // result in the real app — truthful cancelled pattern (Phase-1 B style).
    null
// @@ app:set-remote-network-route  REPLACE honest stub (main.as:1436-1437)
} else if (channel == "voice:model-status") {
    {modelId: "parakeet-tdt-0.6b-v3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:stream-transcript") {
    {streamId: "local-stream", text: ""}
} else if (channel == "voice:speech-model-status") {
    {modelId: "supertonic-3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:live-event") {
    {type: "ended", sessionId: "local-session", error: null}
} else if (channel == "github-connector:changed") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "bitwarden-connector:changed") {
    {connected: false, connecting: false, serverUrl: null, error: null}
} else if (channel == "password-managers:changed") {
    {manager: "onepassword", state: "disconnected", step: null, methods: [], signInUrl: null, vaultNames: [], loginCount: null, expiresAt: null, error: null, errorCode: null}
} else if (channel == "link-account:changed") {
    {state: "disconnected", email: null, error: null}
} else if (channel == "near-wallet:changed") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else if (channel == "vault:changed") {
    {status: "unavailable", items: []}
} else if (channel == "onepassword-connector:changed") {
    {state: "disconnected", setup: {cli: "missing", cliVersion: null, canInstall: false, appIntegration: null}, accounts: [], vaultNames: [], loginCount: null, error: null}
} else if (channel == "maintenance:export-data") {
    {error: "maintenance:export-data not available in Photon port (local mode)"}
} else if (channel == "maintenance:export-diagnostics") {
    {error: "maintenance:export-diagnostics not available in Photon port (local mode)"}
} else if (channel == "host-admin:update-identity") {
    {error: "host-admin:update-identity not available in Photon port (local mode)"}
} else if (channel == "host-admin:get-release-status") {
    null
} else if (channel == "host-admin:check-release") {
    {currentVersion: "0.84.0", latestVersion: null, phase: "unavailable", method: "unavailable"}
} else if (channel == "host-admin:get-update-early-access") {
    let pref = read_own("host-update-early-access");
    {earlyAccess: get(pref, "earlyAccess") ?? false, stagedRollout: get(pref, "stagedRollout") ?? false}
} else if (channel == "host-admin:set-update-early-access") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let ea = get(p, "earlyAccess") ?? false;
    let sr = get(p, "stagedRollout") ?? false;
    write_own("host-update-early-access", {earlyAccess: ea, stagedRollout: sr});
    {earlyAccess: ea, stagedRollout: sr}
} else if (channel == "host-admin:get-timezone") {
    let pref = read_own("host-timezone");
    {timezone: get(pref, "timezone") ?? null, systemTimezone: "UTC"}
} else if (channel == "host-admin:set-timezone") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let tz = get(p, "timezone") ?? null;
    let stored = if (type(tz) == "STRING") { tz } else { null };
    write_own("host-timezone", {timezone: stored});
    {timezone: stored, systemTimezone: "UTC"}
} else if (channel == "host-admin:get-signal-home") {
    let pref = read_own("host-signal-home");
    {preferred: get(pref, "preferred") ?? null, current: get(pref, "current") ?? null, homes: []}
} else if (channel == "host-admin:set-signal-home") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let pref_v = get(p, "preferred") ?? null;
    let cur_v = get(p, "current") ?? null;
    let stored_pref = if (type(pref_v) == "STRING" || pref_v == null) { pref_v } else { null };
    let stored_cur = if (type(cur_v) == "STRING" || cur_v == null) { cur_v } else { null };
    write_own("host-signal-home", {preferred: stored_pref, current: stored_cur});
    {preferred: stored_pref, current: stored_cur, homes: []}
} else if (channel == "host-admin:get-agent-limit") {
    let pref = read_own("host-agent-limit");
    {limit: get(pref, "limit") ?? null, defaultLimit: 100, agentCount: 0}
} else if (channel == "host-admin:set-agent-limit") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let lim = get(p, "limit") ?? null;
    let stored = null;
    if (type(lim) == "INTEGER") {
        if (lim >= 1 && lim <= 500) { stored = lim; }
    }
    write_own("host-agent-limit", {limit: stored});
    {limit: stored, defaultLimit: 100, agentCount: 0}
} else if (channel == "host-admin:get-agent-memory-limit") {
    let pref = read_own("host-agent-memory-limit");
    {limit: get(pref, "limit") ?? 64, choices: [16, 32, 64, 128]}
} else if (channel == "host-admin:set-agent-memory-limit") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let lim = get(p, "limit") ?? 64;
    let stored = 64;
    if (lim == 64 || lim == 128 || lim == 256 || lim == 512) { stored = lim; }
    write_own("host-agent-memory-limit", {limit: stored});
    {limit: stored, choices: [64, 128, 256, 512]}
// @@ app:get-agent-defaults  REPLACE hardcoded defaults record
// Same normalization as agent:admin:get-agent-defaults (decodeAgentDefaults
// guards: bool keys, planStartAfterMs null|int%1000==0 in
// 5000..2147483647, automationRunsPerHour int 1..10000, commitCoAuthor
// bool; defaults false/false/false/10000/30/true). busyMessageMode is
// NOT part of this record (separate preference, next block).
} else if (channel == "host-admin:get-memory-review") {
    let pref = read_own("host-memory-review");
    {interval: get(pref, "interval") ?? 0, choices: [0, 7, 14, 30]}
} else if (channel == "host-admin:set-memory-review") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let iv = get(p, "interval") ?? 0;
    let stored = 0;
    if (type(iv) == "INTEGER") {
        if (iv >= 0) { stored = iv; }
    }
    write_own("host-memory-review", {interval: stored});
    {interval: stored, choices: [0, 7, 14, 30]}
} else if (channel == "host-admin:get-browsing-memory") {
    let pref = read_own("host-browsing-memory");
    {enabled: get(pref, "enabled") ?? false}
} else if (channel == "host-admin:set-browsing-memory") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "enabled") ?? false;
    write_own("host-browsing-memory", {enabled: v});
    {enabled: v}
} else if (channel == "host-admin:set-remote-chat-content") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "enabled") ?? false;
    write_own("host-remote-chat-content", {enabled: v});
    {enabled: v}
} else if (channel == "host-admin:get-machine-alerts") {
    let pref = read_own("host-machine-alerts");
    {
        diskPercent: get(pref, "diskPercent") ?? 90,
        memoryPercent: get(pref, "memoryPercent") ?? 90,
        cpuPercent: get(pref, "cpuPercent") ?? 90,
        responsibleMemberId: get(pref, "responsibleMemberId") ?? null
    }
} else if (channel == "host-admin:set-machine-alerts") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let disk = get(p, "diskPercent") ?? 90;
    let mem = get(p, "memoryPercent") ?? 90;
    let cpu = get(p, "cpuPercent") ?? 90;
    let resp = get(p, "responsibleMemberId") ?? null;
    let s_disk = 90;
    if (type(disk) == "INTEGER") {
        if (disk >= 50 && disk <= 99) { s_disk = disk; }
    }
    let s_mem = 90;
    if (type(mem) == "INTEGER") {
        if (mem >= 50 && mem <= 99) { s_mem = mem; }
    }
    let s_cpu = 90;
    if (type(cpu) == "INTEGER") {
        if (cpu >= 50 && cpu <= 99) { s_cpu = cpu; }
    }
    let s_resp = if (type(resp) == "STRING" || resp == null) { resp } else { null };
    write_own("host-machine-alerts", {diskPercent: s_disk, memoryPercent: s_mem, cpuPercent: s_cpu, responsibleMemberId: s_resp});
    {diskPercent: s_disk, memoryPercent: s_mem, cpuPercent: s_cpu, responsibleMemberId: s_resp}
} else if (channel == "host-admin:get-prompt-cache-ttl") {
    let pref = read_own("host-prompt-cache-ttl");
    {ttl: get(pref, "ttl") ?? "5m"}
} else if (channel == "host-admin:set-prompt-cache-ttl") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let ttl = get(p, "ttl") ?? "5m";
    let stored = if (ttl == "5m" || ttl == "1h") { ttl } else { "5m" };
    write_own("host-prompt-cache-ttl", {ttl: stored});
    {ttl: stored}
} else if (channel == "host-admin:get-cache-expiry-compaction") {
    let pref = read_own("host-cache-expiry-compaction");
    {enabled: get(pref, "enabled") ?? false}
} else if (channel == "host-admin:set-cache-expiry-compaction") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "enabled") ?? false;
    write_own("host-cache-expiry-compaction", {enabled: v});
    {enabled: v}
} else if (channel == "host-admin:get-media-approval-credits") {
    let pref = read_own("host-media-approval-credits");
    {
        agents: get(pref, "agents") ?? true,
        askWhenBlocked: get(pref, "askWhenBlocked") ?? true,
        credits: get(pref, "credits") ?? 0,
        imageModel: get(pref, "imageModel") ?? null,
        videoModel: get(pref, "videoModel") ?? null
    }
} else if (channel == "host-admin:set-media-approval-credits") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let credits = get(p, "credits") ?? 0;
    let s_credits = 0;
    if (type(credits) == "INTEGER") {
        if (credits >= 0 && credits <= 100000) { s_credits = credits; }
    }
    let agents = get(p, "agents") ?? true;
    let ask = get(p, "askWhenBlocked") ?? true;
    let im = get(p, "imageModel") ?? null;
    let vm = get(p, "videoModel") ?? null;
    let s_im = if (type(im) == "STRING" || im == null) { im } else { null };
    let s_vm = if (type(vm) == "STRING" || vm == null) { vm } else { null };
    write_own("host-media-approval-credits", {agents: agents, askWhenBlocked: ask, credits: s_credits, imageModel: s_im, videoModel: s_vm});
    {agents: agents, askWhenBlocked: ask, credits: s_credits, imageModel: s_im, videoModel: s_vm}
} else if (channel == "host-admin:get-claude-user-setup") {
    let pref = read_own("host-claude-user-setup");
    {enabled: get(pref, "enabled") ?? false}
} else if (channel == "host-admin:set-claude-user-setup") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let v = get(p, "enabled") ?? false;
    write_own("host-claude-user-setup", {enabled: v});
    {enabled: v}
} else if (channel == "host-admin:get-claude-compact-window") {
    let pref = read_own("host-claude-compact-window");
    {tokens: get(pref, "tokens") ?? null}
} else if (channel == "host-admin:set-claude-compact-window") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let tok = get(p, "tokens") ?? null;
    let stored = null;
    if (type(tok) == "INTEGER") {
        if (tok >= 100000 && tok <= 1000000) { stored = tok; }
    }
    write_own("host-claude-compact-window", {tokens: stored});
    {tokens: stored}
} else if (channel == "host-admin:get-agent-access") {
    let pref = read_own("host-agent-access");
    {revision: 0, mine: get(pref, "mine") ?? {}}
} else if (channel == "host-admin:set-agent-access") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let mine = get(p, "mine") ?? {};
    let stored = if (type(mine) == "RECORD") { mine } else { {} };
    write_own("host-agent-access", {mine: stored});
    {revision: 0, mine: stored}
} else if (channel == "hosted-servers:plans") {
    {plans: []}
} else if (channel == "hosted-servers:create") {
    {error: "hosted-servers:create not available in Photon port (local mode)"}
} else if (channel == "hosted-servers:open-checkout") {
    {error: "hosted-servers:open-checkout not available in Photon port (local mode)"}
} else if (channel == "hosted-servers:open-custom-checkout") {
    {error: "hosted-servers:open-custom-checkout not available in Photon port (local mode)"}
} else if (channel == "hosted-servers:wake") {
    {error: "hosted-servers:wake not available in Photon port (local mode)"}
} else if (channel == "hosted-servers:restart") {
    {error: "hosted-servers:restart not available in Photon port (local mode)"}
} else if (channel == "hosted-servers:create-server-claim") {
    {error: "hosted-servers:create-server-claim not available in Photon port (local mode)"}
} else if (channel == "local-servers:create") {
    {error: "local-servers:create not available in Photon port (local mode)"}
} else if (channel == "auth:retry") {
    {status: "signed_in", user: {id: "local-user", email: "local@photon", name: null, avatarUrl: null}}
} else if (channel == "auth:request-email-code") {
    {error: "auth:request-email-code not available in Photon port (local mode)"}
} else if (channel == "auth:verify-email-code") {
    {error: "auth:verify-email-code not available in Photon port (local mode)"}
} else if (channel == "auth:update-name") {
    {error: "auth:update-name not available in Photon port (local mode)"}
} else if (channel == "auth:update-avatar") {
    {error: "auth:update-avatar not available in Photon port (local mode)"}
} else if (channel == "auth:update-chat-color") {
    {error: "auth:update-chat-color not available in Photon port (local mode)"}
} else if (channel == "auth:create-mobile-connect") {
    {error: "auth:create-mobile-connect not available in Photon port (local mode)"}
} else if (channel == "auth:get-mobile-connect-link") {
    null
} else if (channel == "auth:create-mobile-connect-link") {
    {error: "auth:create-mobile-connect-link not available in Photon port (local mode)"}
} else if (channel == "auth:list-mobile-connected-devices") {
    []
} else if (channel == "auth:list-account-sessions") {
    []
} else if (channel == "auth:logout") {
    {error: "auth:logout not available in Photon port (local mode)"}
} else if (channel == "auth:open-company-sign-in") {
    {error: "auth:open-company-sign-in not available in Photon port (local mode)"}
} else if (channel == "auth:accept-owner-transfer") {
    {error: "auth:accept-owner-transfer not available in Photon port (local mode)"}
} else if (channel == "auth:answer-extension-sign-in-request") {
    {error: "auth:answer-extension-sign-in-request not available in Photon port (local mode)"}
} else if (channel == "auth:deny-extension-sign-in-request") {
    {error: "auth:deny-extension-sign-in-request not available in Photon port (local mode)"}
} else if (channel == "update:check") {
    {
        phase: "unsupported",
        currentVersion: "0.84.0",
        availableVersion: null,
        progress: null,
        checkedAt: null,
        message: null,
        errorCode: null
    }
} else if (channel == "update:download") {
    {error: "update:download not available in Photon port (local mode)"}
} else if (channel == "update:install") {
    {error: "update:install not available in Photon port (local mode)"}
} else if (channel == "update:cancel-scheduled-restart") {
    {
        phase: "unsupported",
        currentVersion: "0.84.0",
        availableVersion: null,
        progress: null,
        checkedAt: null,
        message: null,
        errorCode: null
    }
} else if (channel == "update:restart-when-idle") {
    {error: "update:restart-when-idle not available in Photon port (local mode)"}
} else if (channel == "update:cancel-idle-restart") {
    {
        phase: "unsupported",
        currentVersion: "0.84.0",
        availableVersion: null,
        progress: null,
        checkedAt: null,
        message: null,
        errorCode: null
    }
} else if (channel == "update:restart-now") {
    {error: "update:restart-now not available in Photon port (local mode)"}
} else if (channel == "host:get-analytics") {
    null
} else if (channel == "servers:select") {
    [{
        notificationsMuted: false,
        notificationsMutedUntil: null,
        notificationLevel: "all",
        id: "local",
        name: "This Computer",
        kind: "local",
        state: "online",
        apiUrl: null,
        remoteDesktopAvailable: false,
        logoUrl: null,
        role: null,
        active: true
    }]
} else if (channel == "servers:reorder") {
    [{
        notificationsMuted: false,
        notificationsMutedUntil: null,
        notificationLevel: "all",
        id: "local",
        name: "This Computer",
        kind: "local",
        state: "online",
        apiUrl: null,
        remoteDesktopAvailable: false,
        logoUrl: null,
        role: null,
        active: true
    }]
} else if (channel == "servers:set-muted") {
    {error: "servers:set-muted not available in Photon port (local mode)"}
} else if (channel == "servers:set-hidden") {
    {error: "servers:set-hidden not available in Photon port (local mode)"}
} else if (channel == "servers:set-notification-level") {
    {error: "servers:set-notification-level not available in Photon port (local mode)"}
} else if (channel == "servers:join") {
    {error: "servers:join not available in Photon port (local mode)"}
} else if (channel == "servers:preview-invite") {
    {error: "servers:preview-invite not available in Photon port (local mode)"}
} else if (channel == "servers:login") {
    {error: "servers:login not available in Photon port (local mode)"}
} else if (channel == "servers:retry-connection") {
    {error: "servers:retry-connection not available in Photon port (local mode)"}
} else if (channel == "servers:get-presence") {
    {
        serverId: "local",
        members: [{id: "local-user", username: "you", name: null, email: null, name: null, role: "owner", createdAt: "2026-01-01T00:00:00.000Z", disabled: false, online: true, typingAgentId: null}],
        updatedAt: "2026-12-13T00:00:00.000Z"
    }
} else if (channel == "servers:refresh-identity") {
    {
        notificationsMuted: false,
        notificationsMutedUntil: null,
        notificationLevel: "all",
        id: "local",
        name: "This Computer",
        kind: "local",
        state: "online",
        apiUrl: null,
        remoteDesktopAvailable: false,
        logoUrl: null,
        role: null,
        active: true
    }
} else if (channel == "servers:list-members") {
    [{id: "local-user", username: "you", name: null, email: null, name: null, role: "owner", createdAt: "2026-01-01T00:00:00.000Z", disabled: false}]
} else if (channel == "servers:update-member") {
    {error: "servers:update-member not available in Photon port (local mode)"}
} else if (channel == "servers:list-invites") {
    []
} else if (channel == "servers:create-invite") {
    {error: "servers:create-invite not available in Photon port (local mode)"}
} else if (channel == "servers:start-owner-transfer") {
    {error: "servers:start-owner-transfer not available in Photon port (local mode)"}
} else if (channel == "servers:read-direct-conversation") {
    {threadId: "local", otherMemberId: "local-user", messages: [], revision: 0}
} else if (channel == "servers:read-direct-conversation-page") {
    {threadId: "local", otherMemberId: "local-user", messages: [], revision: 0, pageInfo: {hasOlder: false, olderCursor: null}}
} else if (channel == "servers:send-direct-message") {
    {error: "servers:send-direct-message not available in Photon port (local mode)"}
} else if (channel == "servers:mark-direct-read") {
    {unreadCount: 0, firstUnreadMessageId: null, throughSequence: 0}
} else if (channel == "host:configure") {
    {error: "host:configure not available in Photon port (local mode)"}
} else if (channel == "host:update-identity") {
    {error: "host:update-identity not available in Photon port (local mode)"}
} else if (channel == "host:rotate-identity-key") {
    {error: "host:rotate-identity-key not available in Photon port (local mode)"}
} else if (channel == "host:get-presence") {
    {
        serverId: "local",
        members: [{id: "local-user", username: "you", name: null, email: null, name: null, role: "owner", createdAt: "2026-01-01T00:00:00.000Z", disabled: false, online: true, typingAgentId: null}],
        updatedAt: "2026-12-13T00:00:00.000Z"
    }
} else if (channel == "host:start") {
    {error: "host:start not available in Photon port (local mode)"}
} else if (channel == "host:stop") {
    {error: "host:stop not available in Photon port (local mode)"}
} else if (channel == "host:recheck-screen-recording") {
    {
        phase: "unconfigured",
        configured: false,
        enabledOnLaunch: false,
        serverId: null,
        serverName: null,
        apiUrl: null,
        logoUrl: null,
        appearance: null,
        apiOnline: false,
        remoteDesktopReady: false,
        remoteDesktopScreenRecordingDenied: false,
        remoteDesktopNeedsX11Session: false,
        remoteDesktopUnattended: false,
        remoteDesktopActiveSessions: 0,
        remoteDesktopMaxSessions: 0,
        message: null
    }
} else if (channel == "host:list-members") {
    [{id: "local-user", username: "you", name: null, email: null, name: null, role: "owner", createdAt: "2026-01-01T00:00:00.000Z", disabled: false}]
} else if (channel == "host:create-invite") {
    {error: "host:create-invite not available in Photon port (local mode)"}
} else if (channel == "host:list-invites") {
    []
} else if (channel == "host:update-member") {
    {error: "host:update-member not available in Photon port (local mode)"}
} else if (channel == "host:list-sessions") {
    []
} else if (channel == "host:get-remote-control-policy") {
    let pref = read_own("host-remote-control-policy");
    {access: get(pref, "access") ?? "owner", askOnHost: get(pref, "askOnHost") ?? false}
} else if (channel == "host:set-remote-control-policy") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let access = get(p, "access") ?? "owner";
    let s_access = access;
    if (!(access == "owner" || access == "admins" || access == "members")) { s_access = "owner"; }
    let ask = get(p, "askOnHost") ?? false;
    write_own("host-remote-control-policy", {access: s_access, askOnHost: ask});
    {access: s_access, askOnHost: ask}
} else if (channel == "host:stop-remote-control") {
    {error: "host:stop-remote-control not available in Photon port (local mode)"}
} else if (channel == "events:get-status") {
    {supported: false, connected: false}
} else if (channel == "events:list-routines") {
    []
} else if (channel == "events:save-routine") {
    {error: "events:save-routine not available in Photon port (local mode)"}
} else if (channel == "events:rotate-secret") {
    {error: "events:rotate-secret not available in Photon port (local mode)"}
} else if (channel == "events:give-secret-to-agent") {
    {error: "events:give-secret-to-agent not available in Photon port (local mode)"}
} else if (channel == "events:send-test-event") {
    {eventType: "test", status: "ignored", reason: "inactive", runId: null}
} else if (channel == "events:list-activity") {
    []
} else if (channel == "events:list-routine-runs") {
    []
} else if (channel == "agent:folders:list") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })}
// @@ agent:folders:choose
} else if (channel == "agent:folders:choose") {
    // No native folder dialog in the Photon port: honest cancelled
    // outcome with the current list (guard allows cancelled w/o path).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let cur = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })};
    {list: cur, outcome: "cancelled"}
// @@ agent:folders:add
} else if (channel == "agent:folders:add") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let cur = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })};
    let path_raw = if (type(p) == "RECORD") { get(p, "path") ?? get(p, "folderPath") ?? "" } else { "" };
    let fpath0 = if (is_string(path_raw)) { slice(path_raw, 0, 4096) } else { "" };
    let fpath = if (len(fpath0) > 1 && ends_with(fpath0, "/")) { slice(fpath0, 0, len(fpath0) - 1) } else { fpath0 };
    let repl_raw = if (type(p) == "RECORD") { get(p, "replace") ?? "" } else { "" };
    let repl = if (is_string(repl_raw)) { repl_raw } else { "" };
    let swapping = len(repl) > 0 && repl in fpaths;
    if (len(fpath) == 0) {
        {list: cur, outcome: "refused", path: fpath, refusal: "missing"}
    } else if (fpath in fpaths && !swapping) {
        {list: cur, outcome: "covered", path: fpath, coverage: {reason: "already-added", folder: fpath}}
    } else if (len(fpaths) >= 32 && !swapping) {
        {list: cur, outcome: "refused", path: fpath, refusal: "limit"}
    } else {
        let base = if (swapping) { filter(fpaths, fn(x) { x != repl; }) } else { fpaths };
        let new_folders = push(base, fpath);
        write_own("agent-folders-" + aid, {folders: new_folders, excluded: xpaths});
        let new_list = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(new_folders, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })};
        {list: new_list, outcome: "added", path: fpath, replaced: if (swapping) { [repl] } else { [] }}
    }
// @@ agent:folders:remove
} else if (channel == "agent:folders:remove") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let path_raw = if (type(p) == "RECORD") { get(p, "path") ?? get(p, "folderPath") ?? "" } else { "" };
    let fpath0 = if (is_string(path_raw)) { slice(path_raw, 0, 4096) } else { "" };
    let fpath = if (len(fpath0) > 1 && ends_with(fpath0, "/")) { slice(fpath0, 0, len(fpath0) - 1) } else { fpath0 };
    let new_folders = filter(fpaths, fn(x) { x != fpath; });
    write_own("agent-folders-" + aid, {folders: new_folders, excluded: xpaths});
    let new_list = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(new_folders, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })};
    {list: new_list, outcome: "removed", path: fpath}
// @@ agent:folders:exclusions:choose
} else if (channel == "agent:folders:exclusions:choose") {
    // No native folder dialog in the Photon port: honest cancelled.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let cur = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })};
    {list: cur, outcome: "cancelled"}
// @@ agent:folders:exclusions:add
} else if (channel == "agent:folders:exclusions:add") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let cur = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(xpaths, fn(x) { slice(x, 0, 4096); })};
    let path_raw = if (type(p) == "RECORD") { get(p, "path") ?? get(p, "folderPath") ?? "" } else { "" };
    let fpath0 = if (is_string(path_raw)) { slice(path_raw, 0, 4096) } else { "" };
    let fpath = if (len(fpath0) > 1 && ends_with(fpath0, "/")) { slice(fpath0, 0, len(fpath0) - 1) } else { fpath0 };
    if (len(fpath) == 0) {
        {list: cur, outcome: "refused", path: fpath, refusal: "missing"}
    } else if (fpath == slice(ws, 0, 4096) || fpath == slice(PATHS.homeDir, 0, 4096)) {
        {list: cur, outcome: "refused", path: fpath, refusal: "root"}
    } else if (fpath in xpaths) {
        {list: cur, outcome: "covered", path: fpath, folder: fpath}
    } else if (len(xpaths) >= 32) {
        {list: cur, outcome: "refused", path: fpath, refusal: "limit"}
    } else {
        let new_x = push(xpaths, fpath);
        write_own("agent-folders-" + aid, {folders: fpaths, excluded: new_x});
        let new_list = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(new_x, fn(x) { slice(x, 0, 4096); })};
        {list: new_list, outcome: "excluded", path: fpath, replaced: []}
    }
// @@ agent:folders:exclusions:remove
} else if (channel == "agent:folders:exclusions:remove") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let st = read_own("agent-folders-" + aid);
    let stored_f = get(st, "folders") ?? [];
    let stored_x = get(st, "excluded") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let xpaths = if (is_array(stored_x)) { slice(filter(stored_x, fn(x) { is_string(x) && len(x) > 0; }), 0, 32) } else { [] };
    let path_raw = if (type(p) == "RECORD") { get(p, "path") ?? get(p, "folderPath") ?? "" } else { "" };
    let fpath0 = if (is_string(path_raw)) { slice(path_raw, 0, 4096) } else { "" };
    let fpath = if (len(fpath0) > 1 && ends_with(fpath0, "/")) { slice(fpath0, 0, len(fpath0) - 1) } else { fpath0 };
    let new_x = filter(xpaths, fn(x) { x != fpath; });
    write_own("agent-folders-" + aid, {folders: fpaths, excluded: new_x});
    let new_list = {workspace: slice(ws, 0, 4096), shared: slice(PATHS.homeDir, 0, 4096), folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; }), excluded: map(new_x, fn(x) { slice(x, 0, 4096); })};
    {list: new_list, outcome: "included", path: fpath}
// @@ agent:folders:browse
} else if (channel == "agent:folders:browse") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { "" } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let want_raw = if (type(p) == "RECORD") { get(p, "path") ?? "" } else { "" };
    let want = if (is_string(want_raw)) { want_raw } else { "" };
    let dir0 = if (len(want) > 0) { want } else { ws };
    let dirpath = if (len(dir0) > 1 && ends_with(dir0, "/")) { slice(dir0, 0, len(dir0) - 1) } else { dir0 };
    let last = -1;
    let idx = 0;
    for (ch in dirpath) { if (ch == "/") { last = idx; } idx = idx + 1; }
    let parent = if (dirpath == PATHS.homeDir || last <= 0) { null } else { slice(dirpath, 0, last) };
    let raw_entries = [];
    let list_err = "";
    try { raw_entries = photon.fs.list(dirpath); } catch (e) { list_err = "agent:folders:browse cannot list " + dirpath + " in the Photon port (local mode)"; }
    if (list_err != "") {
        {error: list_err}
    } else {
        let dirs = filter(raw_entries, fn(en) { get(en, "isDirectory") ?? false; });
        {path: slice(dirpath, 0, 4096), parentPath: parent, entries: map(slice(dirs, 0, 500), fn(en) { {name: slice(get(en, "name") ?? "", 0, 4096), path: slice(get(en, "path") ?? "", 0, 4096)}; }), truncated: len(raw_entries) >= 500, home: slice(PATHS.homeDir, 0, 4096), volumes: []}
    }
// @@ agent:channel-folders:list
} else if (channel == "agent:channel-folders:list") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "channelId") ?? "") };
    let st = read_own("channel-folders-" + cid);
    let stored_f = get(st, "folders") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 8) } else { [] };
    {folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; })}
// @@ agent:channel-folders:choose
} else if (channel == "agent:channel-folders:choose") {
    // No native folder dialog in the Photon port: honest cancelled.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "channelId") ?? "") };
    let st = read_own("channel-folders-" + cid);
    let stored_f = get(st, "folders") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 8) } else { [] };
    let cur = {folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; })};
    {list: cur, outcome: "cancelled"}
// @@ agent:channel-folders:add
} else if (channel == "agent:channel-folders:add") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "channelId") ?? "") };
    let st = read_own("channel-folders-" + cid);
    let stored_f = get(st, "folders") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 8) } else { [] };
    let cur = {folders: map(fpaths, fn(x) { {path: slice(x, 0, 4096), found: true}; })};
    let path_raw = if (type(p) == "RECORD") { get(p, "path") ?? get(p, "folderPath") ?? "" } else { "" };
    let fpath0 = if (is_string(path_raw)) { slice(path_raw, 0, 4096) } else { "" };
    let fpath = if (len(fpath0) > 1 && ends_with(fpath0, "/")) { slice(fpath0, 0, len(fpath0) - 1) } else { fpath0 };
    if (len(fpath) == 0) {
        {list: cur, outcome: "refused", path: fpath, refusal: "missing"}
    } else if (fpath in fpaths) {
        {list: cur, outcome: "covered", path: fpath, folder: fpath}
    } else if (len(fpaths) >= 8) {
        {list: cur, outcome: "refused", path: fpath, refusal: "limit"}
    } else {
        let new_folders = push(fpaths, fpath);
        write_own("channel-folders-" + cid, {folders: new_folders});
        let new_list = {folders: map(new_folders, fn(x) { {path: slice(x, 0, 4096), found: true}; })};
        {list: new_list, outcome: "added", path: fpath, replaced: []}
    }
// @@ agent:channel-folders:remove
} else if (channel == "agent:channel-folders:remove") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "channelId") ?? "") };
    let st = read_own("channel-folders-" + cid);
    let stored_f = get(st, "folders") ?? [];
    let fpaths = if (is_array(stored_f)) { slice(filter(stored_f, fn(x) { is_string(x) && len(x) > 0; }), 0, 8) } else { [] };
    let path_raw = if (type(p) == "RECORD") { get(p, "path") ?? get(p, "folderPath") ?? "" } else { "" };
    let fpath0 = if (is_string(path_raw)) { slice(path_raw, 0, 4096) } else { "" };
    let fpath = if (len(fpath0) > 1 && ends_with(fpath0, "/")) { slice(fpath0, 0, len(fpath0) - 1) } else { fpath0 };
    let new_folders = filter(fpaths, fn(x) { x != fpath; });
    write_own("channel-folders-" + cid, {folders: new_folders});
    let new_list = {folders: map(new_folders, fn(x) { {path: slice(x, 0, 4096), found: true}; })};
    {list: new_list, outcome: "removed", path: fpath}
// @@ agent:channel-folders:browse
} else if (channel == "agent:channel-folders:browse") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let want_raw = if (type(p) == "RECORD") { get(p, "path") ?? "" } else { "" };
    let want = if (is_string(want_raw)) { want_raw } else { "" };
    let dir0 = if (len(want) > 0) { want } else { PATHS.homeDir };
    let dirpath = if (len(dir0) > 1 && ends_with(dir0, "/")) { slice(dir0, 0, len(dir0) - 1) } else { dir0 };
    let last = -1;
    let idx = 0;
    for (ch in dirpath) { if (ch == "/") { last = idx; } idx = idx + 1; }
    let parent = if (dirpath == PATHS.homeDir || last <= 0) { null } else { slice(dirpath, 0, last) };
    let raw_entries = [];
    let list_err = "";
    try { raw_entries = photon.fs.list(dirpath); } catch (e) { list_err = "agent:channel-folders:browse cannot list " + dirpath + " in the Photon port (local mode)"; }
    if (list_err != "") {
        {error: list_err}
    } else {
        let dirs = filter(raw_entries, fn(en) { get(en, "isDirectory") ?? false; });
        {path: slice(dirpath, 0, 4096), parentPath: parent, entries: map(slice(dirs, 0, 500), fn(en) { {name: slice(get(en, "name") ?? "", 0, 4096), path: slice(get(en, "path") ?? "", 0, 4096)}; }), truncated: len(raw_entries) >= 500, home: slice(PATHS.homeDir, 0, 4096), volumes: []}
    }
// @@ agent:instructions:read
} else if (channel == "agent:instructions:read") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    photon.openbot.read_instructions(aid)
// @@ agent:instructions:save
} else if (channel == "agent:instructions:save") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "RECORD") { sanitize_id(get(p, "agentId") ?? "") } else { "" };
    let text_raw = if (type(p) == "RECORD") { get(p, "text") ?? "" } else { "" };
    let text = if (is_string(text_raw)) { text_raw } else { "" };
    photon.openbot.write_instructions(aid, text)
// @@ agent:instructions:reveal
} else if (channel == "agent:instructions:reveal") {
    {error: "agent:instructions:reveal not available in the Photon port (local mode)"}
// @@ agent:list-workspace-directory
} else if (channel == "agent:list-workspace-directory") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let want_raw = if (type(p) == "RECORD") { get(p, "path") ?? "" } else { "" };
    let want = if (is_string(want_raw)) { want_raw } else { "" };
    let joined = if (len(want) == 0) { ws } else if (starts_with(want, "/")) { want } else { ws + "/" + want };
    let target0 = if (len(joined) > 1 && ends_with(joined, "/")) { slice(joined, 0, len(joined) - 1) } else { joined };
    let target = slice(target0, 0, 4096);
    let bad = false;
    for (sg in split(target, "/")) { if (sg == "..") { bad = true; } }
    let inside = target == ws || starts_with(target, ws + "/");
    if (bad || !inside) {
        {error: "agent:list-workspace-directory path outside workspace: " + target}
    } else {
        let last = -1;
        let idx = 0;
        for (ch in target) { if (ch == "/") { last = idx; } idx = idx + 1; }
        let base = if (last >= 0) { slice(target, last + 1, len(target)) } else { target };
        let parent = if (target == ws || last <= 0) { null } else { slice(target, 0, last) };
        let raw_entries = [];
        let list_err = "";
        try { raw_entries = photon.fs.list(target); } catch (e) { list_err = "agent:list-workspace-directory cannot list " + target + " in the Photon port (local mode)"; }
        if (list_err != "") {
            {error: list_err}
        } else {
            {name: slice(base, 0, 1024), path: slice(target, 0, 4096), root: slice(ws, 0, 4096), parentPath: parent, entries: map(slice(raw_entries, 0, 500), fn(en) { {name: slice(get(en, "name") ?? "", 0, 1024), path: slice(get(en, "path") ?? "", 0, 4096), kind: if (get(en, "isDirectory") ?? false) { "directory" } else { "file" }, size: get(en, "size") ?? 0, modifiedAt: get(en, "modifiedAt") ?? 0}; }), truncated: len(raw_entries) >= 500}
        }
    }
// @@ agent:preview-workspace-file
} else if (channel == "agent:preview-workspace-file") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let wrows = photon.sqlite.query(DB, "SELECT json_extract(agent_json, '$.workspacePath') AS wp FROM projection_agents WHERE agent_id = '" + aid + "' LIMIT 1");
    let ws = if (len(wrows) > 0 && type(wrows[0].wp) == "STRING" && len(wrows[0].wp) > 0) { wrows[0].wp } else { PATHS.homeDir + "/Agents/" + aid };
    let want_raw = if (type(p) == "RECORD") { get(p, "path") ?? "" } else { "" };
    let want = if (is_string(want_raw)) { want_raw } else { "" };
    let target = if (starts_with(want, "/")) { want } else { ws + "/" + want };
    let bad = false;
    for (sg in split(target, "/")) { if (sg == "..") { bad = true; } }
    let inside = target == ws || starts_with(target, ws + "/");
    if (bad || !inside || len(want) == 0) {
        {error: "agent:preview-workspace-file path outside workspace: " + target}
    } else {
        let last = -1;
        let idx = 0;
        for (ch in target) { if (ch == "/") { last = idx; } idx = idx + 1; }
        let base = if (last >= 0) { slice(target, last + 1, len(target)) } else { target };
        let dot = -1;
        let di = 0;
        for (ch in base) { if (ch == "." && di > 0) { dot = di; } di = di + 1; }
        let ext = if (dot >= 0) { lower(slice(base, dot + 1, len(base))) } else { "" };
        let kind = if (ext == "md" || ext == "markdown") { "markdown" } else if (ext in ["png", "jpg", "jpeg", "gif", "webp", "avif", "svg"]) { "image" } else if (ext == "pdf") { "pdf" } else if (ext in ["mp3", "wav", "m4a", "ogg", "oga", "opus", "flac"]) { "audio" } else if (ext in ["mp4", "webm", "mov"]) { "video" } else if (ext == "xlsx" || ext == "xls") { "spreadsheet" } else if (ext in ["docx", "odt", "rtf", "doc"]) { "document" } else if (ext in ["txt", "log", "json", "jsonl", "xml", "yaml", "yml", "toml", "ini", "csv", "js", "mjs", "cjs", "ts", "tsx", "jsx", "py", "rb", "rs", "go", "java", "c", "h", "cpp", "cc", "hpp", "cs", "php", "sh", "bash", "zsh", "ps1", "sql", "html", "htm", "css", "vue", "svelte", "swift", "kt", "kts", "tex", "conf", "env", "lock", "properties", "gradle", "eml"]) { "text" } else { "none" };
        let mime = if (ext == "svg") { "image/svg+xml" } else if (ext == "jpg" || ext == "jpeg") { "image/jpeg" } else if (ext == "gif") { "image/gif" } else if (ext == "webp") { "image/webp" } else if (ext == "avif") { "image/avif" } else if (kind == "markdown") { "text/markdown" } else if (kind == "text") { "text/plain" } else if (kind == "image") { "image/png" } else if (kind == "pdf") { "application/pdf" } else if (kind == "spreadsheet") { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" } else if (kind == "document") { "application/vnd.openxmlformats-officedocument.wordprocessingml.document" } else if (kind == "audio") { "audio/mpeg" } else if (kind == "video") { "video/mp4" } else { "application/octet-stream" };
        let maxb = if (type(p) == "RECORD" && type(get(p, "maxBytes")) == "INTEGER") { get(p, "maxBytes") } else { 5000000 };
        let rawb = {};
        let read_err = "";
        try { rawb = photon.fs.read_bytes(target, maxb); } catch (e) { read_err = "agent:preview-workspace-file cannot read " + target + " in the Photon port (local mode)"; }
        if (read_err != "") {
            {error: read_err}
        } else {
            {name: slice(base, 0, 1024), size: get(rawb, "size") ?? 0, mimeType: mime, previewKind: kind, bytes: {__u8b64: get(rawb, "base64") ?? ""}}
        }
    }
// @@ agent:preview-shared-file
} else if (channel == "agent:preview-shared-file") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let root = PATHS.homeDir;
    let want_raw = if (type(p) == "RECORD") { get(p, "path") ?? "" } else { "" };
    let want = if (is_string(want_raw)) { want_raw } else { "" };
    let target = if (starts_with(want, "/")) { want } else { root + "/" + want };
    let bad = false;
    for (sg in split(target, "/")) { if (sg == "..") { bad = true; } }
    let inside = target == root || starts_with(target, root + "/");
    if (bad || !inside || len(want) == 0) {
        {error: "agent:preview-shared-file path outside shared folder: " + target}
    } else {
        let last = -1;
        let idx = 0;
        for (ch in target) { if (ch == "/") { last = idx; } idx = idx + 1; }
        let base = if (last >= 0) { slice(target, last + 1, len(target)) } else { target };
        let dot = -1;
        let di = 0;
        for (ch in base) { if (ch == "." && di > 0) { dot = di; } di = di + 1; }
        let ext = if (dot >= 0) { lower(slice(base, dot + 1, len(base))) } else { "" };
        let kind = if (ext == "md" || ext == "markdown") { "markdown" } else if (ext in ["png", "jpg", "jpeg", "gif", "webp", "avif", "svg"]) { "image" } else if (ext == "pdf") { "pdf" } else if (ext in ["mp3", "wav", "m4a", "ogg", "oga", "opus", "flac"]) { "audio" } else if (ext in ["mp4", "webm", "mov"]) { "video" } else if (ext == "xlsx" || ext == "xls") { "spreadsheet" } else if (ext in ["docx", "odt", "rtf", "doc"]) { "document" } else if (ext in ["txt", "log", "json", "jsonl", "xml", "yaml", "yml", "toml", "ini", "csv", "js", "mjs", "cjs", "ts", "tsx", "jsx", "py", "rb", "rs", "go", "java", "c", "h", "cpp", "cc", "hpp", "cs", "php", "sh", "bash", "zsh", "ps1", "sql", "html", "htm", "css", "vue", "svelte", "swift", "kt", "kts", "tex", "conf", "env", "lock", "properties", "gradle", "eml"]) { "text" } else { "none" };
        let mime = if (ext == "svg") { "image/svg+xml" } else if (ext == "jpg" || ext == "jpeg") { "image/jpeg" } else if (ext == "gif") { "image/gif" } else if (ext == "webp") { "image/webp" } else if (ext == "avif") { "image/avif" } else if (kind == "markdown") { "text/markdown" } else if (kind == "text") { "text/plain" } else if (kind == "image") { "image/png" } else if (kind == "pdf") { "application/pdf" } else if (kind == "spreadsheet") { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" } else if (kind == "document") { "application/vnd.openxmlformats-officedocument.wordprocessingml.document" } else if (kind == "audio") { "audio/mpeg" } else if (kind == "video") { "video/mp4" } else { "application/octet-stream" };
        let maxb = if (type(p) == "RECORD" && type(get(p, "maxBytes")) == "INTEGER") { get(p, "maxBytes") } else { 5000000 };
        let rawb = {};
        let read_err = "";
        try { rawb = photon.fs.read_bytes(target, maxb); } catch (e) { read_err = "agent:preview-shared-file cannot read " + target + " in the Photon port (local mode)"; }
        if (read_err != "") {
            {error: read_err}
        } else {
            {name: slice(base, 0, 1024), size: get(rawb, "size") ?? 0, mimeType: mime, previewKind: kind, bytes: {__u8b64: get(rawb, "base64") ?? ""}}
        }
    }
} else if (channel == "agent:session-settings:read") {
    let sr_raw = args[0] ?? null;
    let sr_p0 = arg_payload(sr_raw);
    let sr_prec = if (type(sr_p0) == "RECORD") { sr_p0 } else { {} };
    let sr_aid = "local";
    if (type(sr_p0) == "STRING") {
        sr_aid = sanitize_id(sr_p0);
    } else if (type(get(sr_prec, "agentId")) == "STRING") {
        sr_aid = sanitize_id(get(sr_prec, "agentId"));
    }
    if (sr_aid == "") { sr_aid = "local"; }
    if (len(sr_aid) > 128) { sr_aid = slice(sr_aid, 0, 128); }
    let sr_stored = read_own("session-settings-" + sr_aid);
    if (type(sr_stored) != "RECORD") { sr_stored = {}; }
    let sr_ag = {};
    let sr_found = false;
    try {
        let sr_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(sr_aid) + " LIMIT 1");
        if (type(sr_rows) == "ARRAY" && len(sr_rows) > 0) {
            sr_found = true;
            sr_ag = json_parse(get(sr_rows[0], "agent_json") ?? "{}");
        }
    } catch (e) { sr_ag = {}; sr_found = false; }
    if (type(sr_ag) != "RECORD") { sr_ag = {}; }
    let sr_prov = get(sr_ag, "provider");
    if (!(type(sr_prov) == "STRING" && len(sr_prov) > 0)) { sr_prov = "opencode"; }
    let sr_model_part = sr_aid;
    let sr_model_raw = get(sr_ag, "model");
    if (type(sr_model_raw) == "STRING" && len(sr_model_raw) > 0) {
        let sr_last = "";
        for (sr_seg in split(sr_model_raw, "/")) { sr_last = sr_seg; }
        if (type(sr_last) == "STRING" && len(sr_last) > 0) { sr_model_part = sr_last; }
    }
    let sr_identity = slice(sr_prov + "/" + sr_model_part, 0, 160);
    if (!sr_found) { sr_identity = "opencode/local"; }
    let sr_stored_identity = get(sr_stored, "providerIdentity");
    if (type(sr_stored_identity) == "STRING" && len(sr_stored_identity) > 0 && len(sr_stored_identity) <= 160) {
        sr_identity = sr_stored_identity;
    }
    if (sr_identity == "") { sr_identity = "opencode/local"; }
    let sr_pending = get(sr_stored, "pending") == true;
    let sr_options = [];
    let sr_options_raw = get(sr_stored, "options");
    if (type(sr_options_raw) == "ARRAY") {
        for (sr_op in sr_options_raw) {
            if (len(sr_options) < 64 && type(sr_op) == "RECORD") {
                let sr_op_id = get(sr_op, "id");
                let sr_op_name = get(sr_op, "name");
                let sr_op_type = get(sr_op, "type");
                if (type(sr_op_id) == "STRING" && len(sr_op_id) > 0 && len(sr_op_id) <= 256 && type(sr_op_name) == "STRING" && len(sr_op_name) <= 4096) {
                    let sr_op_entry = {id: sr_op_id, name: sr_op_name, type: "boolean", currentValue: false};
                    let sr_op_ok = false;
                    if (sr_op_type == "boolean") {
                        let sr_cv = get(sr_op, "currentValue");
                        if (type(sr_cv) == "BOOLEAN") {
                            sr_op_entry = {id: sr_op_id, name: sr_op_name, type: "boolean", currentValue: sr_cv};
                            sr_op_ok = true;
                        }
                    } else if (sr_op_type == "select") {
                        let sr_cv2 = get(sr_op, "currentValue");
                        if (type(sr_cv2) == "STRING") {
                            let sr_choices = [];
                            let sr_choices_raw = get(sr_op, "options");
                            if (type(sr_choices_raw) == "ARRAY") {
                                for (sr_ch in sr_choices_raw) {
                                    if (len(sr_choices) < 4096 && type(sr_ch) == "RECORD") {
                                        let sr_ch_value = get(sr_ch, "value");
                                        let sr_ch_name = get(sr_ch, "name");
                                        if (type(sr_ch_value) == "STRING" && len(sr_ch_value) <= 4096 && type(sr_ch_name) == "STRING" && len(sr_ch_name) <= 4096) {
                                            let sr_choice = {value: sr_ch_value, name: sr_ch_name};
                                            let sr_ch_desc = get(sr_ch, "description");
                                            if (type(sr_ch_desc) == "STRING" && len(sr_ch_desc) <= 16384) { sr_choice.description = sr_ch_desc; }
                                            let sr_ch_group = get(sr_ch, "group");
                                            if (type(sr_ch_group) == "STRING" && len(sr_ch_group) <= 4096) { sr_choice.group = sr_ch_group; }
                                            sr_choices = push(sr_choices, sr_choice);
                                        }
                                    }
                                }
                            }
                            sr_op_entry = {id: sr_op_id, name: sr_op_name, type: "select", currentValue: slice(sr_cv2, 0, 4096), options: sr_choices};
                            sr_op_ok = true;
                        }
                    }
                    if (sr_op_ok) {
                        let sr_op_desc = get(sr_op, "description");
                        if (type(sr_op_desc) == "STRING" && len(sr_op_desc) <= 16384) { sr_op_entry.description = sr_op_desc; }
                        let sr_op_cat = get(sr_op, "category");
                        if (type(sr_op_cat) == "STRING" && len(sr_op_cat) <= 256) { sr_op_entry.category = sr_op_cat; }
                        sr_options = push(sr_options, sr_op_entry);
                    }
                }
            }
        }
    }
    let sr_overrides = {};
    let sr_overrides_raw = get(sr_stored, "overrides");
    if (type(sr_overrides_raw) == "RECORD") {
        for (sr_ov_key in sr_overrides_raw) {
            if (len(sr_overrides) < 64) {
                let sr_ov = get(sr_overrides_raw, sr_ov_key);
                if (len(sr_ov_key) > 0 && len(sr_ov_key) <= 256) {
                    if (type(sr_ov) == "BOOLEAN") {
                        sr_overrides[sr_ov_key] = sr_ov;
                    } else if (type(sr_ov) == "STRING") {
                        sr_overrides[sr_ov_key] = slice(sr_ov, 0, 4096);
                    }
                }
            }
        }
    }
    let sr_result = {agentId: sr_aid, providerIdentity: sr_identity, pending: sr_pending, options: sr_options, overrides: sr_overrides};
    sr_result
} else if (channel == "agent:session-settings:set") {
    let ss_raw = args[0] ?? null;
    let ss_p0 = arg_payload(ss_raw);
    let ss_prec = if (type(ss_p0) == "RECORD") { ss_p0 } else { {} };
    let ss_aid = "local";
    if (type(ss_p0) == "STRING") {
        ss_aid = sanitize_id(ss_p0);
    } else if (type(get(ss_prec, "agentId")) == "STRING") {
        ss_aid = sanitize_id(get(ss_prec, "agentId"));
    }
    if (ss_aid == "") { ss_aid = "local"; }
    if (len(ss_aid) > 128) { ss_aid = slice(ss_aid, 0, 128); }
    let ss_stored = read_own("session-settings-" + ss_aid);
    if (type(ss_stored) != "RECORD") { ss_stored = {}; }
    let ss_ag = {};
    let ss_found = false;
    try {
        let ss_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(ss_aid) + " LIMIT 1");
        if (type(ss_rows) == "ARRAY" && len(ss_rows) > 0) {
            ss_found = true;
            ss_ag = json_parse(get(ss_rows[0], "agent_json") ?? "{}");
        }
    } catch (e) { ss_ag = {}; ss_found = false; }
    if (type(ss_ag) != "RECORD") { ss_ag = {}; }
    let ss_prov = get(ss_ag, "provider");
    if (!(type(ss_prov) == "STRING" && len(ss_prov) > 0)) { ss_prov = "opencode"; }
    let ss_model_part = ss_aid;
    let ss_model_raw = get(ss_ag, "model");
    if (type(ss_model_raw) == "STRING" && len(ss_model_raw) > 0) {
        let ss_last = "";
        for (ss_seg in split(ss_model_raw, "/")) { ss_last = ss_seg; }
        if (type(ss_last) == "STRING" && len(ss_last) > 0) { ss_model_part = ss_last; }
    }
    let ss_identity = slice(ss_prov + "/" + ss_model_part, 0, 160);
    if (!ss_found) { ss_identity = "opencode/local"; }
    let ss_stored_identity = get(ss_stored, "providerIdentity");
    if (type(ss_stored_identity) == "STRING" && len(ss_stored_identity) > 0 && len(ss_stored_identity) <= 160) {
        ss_identity = ss_stored_identity;
    }
    if (ss_identity == "") { ss_identity = "opencode/local"; }
    let ss_pending = get(ss_stored, "pending") == true;
    let ss_options = [];
    let ss_options_raw = get(ss_stored, "options");
    if (type(ss_options_raw) == "ARRAY") {
        for (ss_op in ss_options_raw) {
            if (len(ss_options) < 64 && type(ss_op) == "RECORD") {
                let ss_op_id = get(ss_op, "id");
                let ss_op_name = get(ss_op, "name");
                let ss_op_type = get(ss_op, "type");
                if (type(ss_op_id) == "STRING" && len(ss_op_id) > 0 && len(ss_op_id) <= 256 && type(ss_op_name) == "STRING" && len(ss_op_name) <= 4096) {
                    let ss_op_entry = {id: ss_op_id, name: ss_op_name, type: "boolean", currentValue: false};
                    let ss_op_ok = false;
                    if (ss_op_type == "boolean") {
                        let ss_cv = get(ss_op, "currentValue");
                        if (type(ss_cv) == "BOOLEAN") {
                            ss_op_entry = {id: ss_op_id, name: ss_op_name, type: "boolean", currentValue: ss_cv};
                            ss_op_ok = true;
                        }
                    } else if (ss_op_type == "select") {
                        let ss_cv2 = get(ss_op, "currentValue");
                        if (type(ss_cv2) == "STRING") {
                            let ss_choices = [];
                            let ss_choices_raw = get(ss_op, "options");
                            if (type(ss_choices_raw) == "ARRAY") {
                                for (ss_ch in ss_choices_raw) {
                                    if (len(ss_choices) < 4096 && type(ss_ch) == "RECORD") {
                                        let ss_ch_value = get(ss_ch, "value");
                                        let ss_ch_name = get(ss_ch, "name");
                                        if (type(ss_ch_value) == "STRING" && len(ss_ch_value) <= 4096 && type(ss_ch_name) == "STRING" && len(ss_ch_name) <= 4096) {
                                            let ss_choice = {value: ss_ch_value, name: ss_ch_name};
                                            let ss_ch_desc = get(ss_ch, "description");
                                            if (type(ss_ch_desc) == "STRING" && len(ss_ch_desc) <= 16384) { ss_choice.description = ss_ch_desc; }
                                            let ss_ch_group = get(ss_ch, "group");
                                            if (type(ss_ch_group) == "STRING" && len(ss_ch_group) <= 4096) { ss_choice.group = ss_ch_group; }
                                            ss_choices = push(ss_choices, ss_choice);
                                        }
                                    }
                                }
                            }
                            ss_op_entry = {id: ss_op_id, name: ss_op_name, type: "select", currentValue: slice(ss_cv2, 0, 4096), options: ss_choices};
                            ss_op_ok = true;
                        }
                    }
                    if (ss_op_ok) {
                        let ss_op_desc = get(ss_op, "description");
                        if (type(ss_op_desc) == "STRING" && len(ss_op_desc) <= 16384) { ss_op_entry.description = ss_op_desc; }
                        let ss_op_cat = get(ss_op, "category");
                        if (type(ss_op_cat) == "STRING" && len(ss_op_cat) <= 256) { ss_op_entry.category = ss_op_cat; }
                        ss_options = push(ss_options, ss_op_entry);
                    }
                }
            }
        }
    }
    let ss_overrides = {};
    let ss_overrides_raw = get(ss_stored, "overrides");
    if (type(ss_overrides_raw) == "RECORD") {
        for (ss_ov_key in ss_overrides_raw) {
            if (len(ss_overrides) < 64) {
                let ss_ov = get(ss_overrides_raw, ss_ov_key);
                if (len(ss_ov_key) > 0 && len(ss_ov_key) <= 256) {
                    if (type(ss_ov) == "BOOLEAN") {
                        ss_overrides[ss_ov_key] = ss_ov;
                    } else if (type(ss_ov) == "STRING") {
                        ss_overrides[ss_ov_key] = slice(ss_ov, 0, 4096);
                    }
                }
            }
        }
    }
    let ss_sid = get(ss_prec, "settingId");
    if (!(type(ss_sid) == "STRING")) { ss_sid = get(ss_prec, "id"); }
    if (!(type(ss_sid) == "STRING")) { ss_sid = get(ss_prec, "key"); }
    if (type(ss_sid) == "STRING" && len(ss_sid) > 0 && len(ss_sid) <= 256 && has(ss_prec, "value")) {
        let ss_val = get(ss_prec, "value");
        if (ss_val == null) {
            let ss_ov_new = {};
            for (ss_k in ss_overrides) {
                if (ss_k != ss_sid) { ss_ov_new[ss_k] = get(ss_overrides, ss_k); }
            }
            ss_overrides = ss_ov_new;
        } else if (type(ss_val) == "BOOLEAN") {
            if ((ss_sid in ss_overrides) || len(ss_overrides) < 64) { ss_overrides[ss_sid] = ss_val; }
        } else if (type(ss_val) == "STRING") {
            if ((ss_sid in ss_overrides) || len(ss_overrides) < 64) { ss_overrides[ss_sid] = slice(ss_val, 0, 4096); }
        }
    }
    let ss_bulk = get(ss_prec, "overrides");
    if (type(ss_bulk) == "RECORD") {
        for (ss_bk in ss_bulk) {
            if (len(ss_bk) > 0 && len(ss_bk) <= 256) {
                let ss_bv = get(ss_bulk, ss_bk);
                if (type(ss_bv) == "BOOLEAN") {
                    if ((ss_bk in ss_overrides) || len(ss_overrides) < 64) { ss_overrides[ss_bk] = ss_bv; }
                } else if (type(ss_bv) == "STRING") {
                    if ((ss_bk in ss_overrides) || len(ss_overrides) < 64) { ss_overrides[ss_bk] = slice(ss_bv, 0, 4096); }
                }
            }
        }
    }
    if (has(ss_prec, "pending")) { ss_pending = get(ss_prec, "pending") == true; }
    let ss_new_identity = get(ss_prec, "providerIdentity");
    if (type(ss_new_identity) == "STRING" && len(ss_new_identity) > 0) { ss_identity = slice(ss_new_identity, 0, 160); }
    if (has(ss_prec, "options")) {
        let ss_popt = [];
        let ss_popt_raw = get(ss_prec, "options");
        if (type(ss_popt_raw) == "ARRAY") {
            for (ss_pop in ss_popt_raw) {
                if (len(ss_popt) < 64 && type(ss_pop) == "RECORD") {
                    let ss_pop_id = get(ss_pop, "id");
                    let ss_pop_name = get(ss_pop, "name");
                    let ss_pop_type = get(ss_pop, "type");
                    if (type(ss_pop_id) == "STRING" && len(ss_pop_id) > 0 && len(ss_pop_id) <= 256 && type(ss_pop_name) == "STRING" && len(ss_pop_name) <= 4096) {
                        let ss_pop_entry = {id: ss_pop_id, name: ss_pop_name, type: "boolean", currentValue: false};
                        let ss_pop_ok = false;
                        if (ss_pop_type == "boolean") {
                            let ss_pcv = get(ss_pop, "currentValue");
                            if (type(ss_pcv) == "BOOLEAN") {
                                ss_pop_entry = {id: ss_pop_id, name: ss_pop_name, type: "boolean", currentValue: ss_pcv};
                                ss_pop_ok = true;
                            }
                        } else if (ss_pop_type == "select") {
                            let ss_pcv2 = get(ss_pop, "currentValue");
                            if (type(ss_pcv2) == "STRING") {
                                let ss_pchoices = [];
                                let ss_pchoices_raw = get(ss_pop, "options");
                                if (type(ss_pchoices_raw) == "ARRAY") {
                                    for (ss_pch in ss_pchoices_raw) {
                                        if (len(ss_pchoices) < 4096 && type(ss_pch) == "RECORD") {
                                            let ss_pch_value = get(ss_pch, "value");
                                            let ss_pch_name = get(ss_pch, "name");
                                            if (type(ss_pch_value) == "STRING" && len(ss_pch_value) <= 4096 && type(ss_pch_name) == "STRING" && len(ss_pch_name) <= 4096) {
                                                let ss_pchoice = {value: ss_pch_value, name: ss_pch_name};
                                                let ss_pch_desc = get(ss_pch, "description");
                                                if (type(ss_pch_desc) == "STRING" && len(ss_pch_desc) <= 16384) { ss_pchoice.description = ss_pch_desc; }
                                                let ss_pch_group = get(ss_pch, "group");
                                                if (type(ss_pch_group) == "STRING" && len(ss_pch_group) <= 4096) { ss_pchoice.group = ss_pch_group; }
                                                ss_pchoices = push(ss_pchoices, ss_pchoice);
                                            }
                                        }
                                    }
                                }
                                ss_pop_entry = {id: ss_pop_id, name: ss_pop_name, type: "select", currentValue: slice(ss_pcv2, 0, 4096), options: ss_pchoices};
                                ss_pop_ok = true;
                            }
                        }
                        if (ss_pop_ok) {
                            let ss_pop_desc = get(ss_pop, "description");
                            if (type(ss_pop_desc) == "STRING" && len(ss_pop_desc) <= 16384) { ss_pop_entry.description = ss_pop_desc; }
                            let ss_pop_cat = get(ss_pop, "category");
                            if (type(ss_pop_cat) == "STRING" && len(ss_pop_cat) <= 256) { ss_pop_entry.category = ss_pop_cat; }
                            ss_popt = push(ss_popt, ss_pop_entry);
                        }
                    }
                }
            }
        }
        ss_options = ss_popt;
    }
    let ss_result = {agentId: ss_aid, providerIdentity: ss_identity, pending: ss_pending, options: ss_options, overrides: ss_overrides};
    write_own("session-settings-" + ss_aid, ss_result);
    ss_result
} else if (channel == "agent:session-settings:reset") {
    let sx_raw = args[0] ?? null;
    let sx_p0 = arg_payload(sx_raw);
    let sx_prec = if (type(sx_p0) == "RECORD") { sx_p0 } else { {} };
    let sx_aid = "local";
    if (type(sx_p0) == "STRING") {
        sx_aid = sanitize_id(sx_p0);
    } else if (type(get(sx_prec, "agentId")) == "STRING") {
        sx_aid = sanitize_id(get(sx_prec, "agentId"));
    }
    if (sx_aid == "") { sx_aid = "local"; }
    if (len(sx_aid) > 128) { sx_aid = slice(sx_aid, 0, 128); }
    let sx_stored = read_own("session-settings-" + sx_aid);
    if (type(sx_stored) != "RECORD") { sx_stored = {}; }
    let sx_ag = {};
    let sx_found = false;
    try {
        let sx_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(sx_aid) + " LIMIT 1");
        if (type(sx_rows) == "ARRAY" && len(sx_rows) > 0) {
            sx_found = true;
            sx_ag = json_parse(get(sx_rows[0], "agent_json") ?? "{}");
        }
    } catch (e) { sx_ag = {}; sx_found = false; }
    if (type(sx_ag) != "RECORD") { sx_ag = {}; }
    let sx_prov = get(sx_ag, "provider");
    if (!(type(sx_prov) == "STRING" && len(sx_prov) > 0)) { sx_prov = "opencode"; }
    let sx_model_part = sx_aid;
    let sx_model_raw = get(sx_ag, "model");
    if (type(sx_model_raw) == "STRING" && len(sx_model_raw) > 0) {
        let sx_last = "";
        for (sx_seg in split(sx_model_raw, "/")) { sx_last = sx_seg; }
        if (type(sx_last) == "STRING" && len(sx_last) > 0) { sx_model_part = sx_last; }
    }
    let sx_identity = slice(sx_prov + "/" + sx_model_part, 0, 160);
    if (!sx_found) { sx_identity = "opencode/local"; }
    let sx_stored_identity = get(sx_stored, "providerIdentity");
    if (type(sx_stored_identity) == "STRING" && len(sx_stored_identity) > 0 && len(sx_stored_identity) <= 160) {
        sx_identity = sx_stored_identity;
    }
    if (sx_identity == "") { sx_identity = "opencode/local"; }
    let sx_pending = get(sx_stored, "pending") == true;
    let sx_options = [];
    let sx_options_raw = get(sx_stored, "options");
    if (type(sx_options_raw) == "ARRAY") {
        for (sx_op in sx_options_raw) {
            if (len(sx_options) < 64 && type(sx_op) == "RECORD") {
                let sx_op_id = get(sx_op, "id");
                let sx_op_name = get(sx_op, "name");
                let sx_op_type = get(sx_op, "type");
                if (type(sx_op_id) == "STRING" && len(sx_op_id) > 0 && len(sx_op_id) <= 256 && type(sx_op_name) == "STRING" && len(sx_op_name) <= 4096) {
                    let sx_op_entry = {id: sx_op_id, name: sx_op_name, type: "boolean", currentValue: false};
                    let sx_op_ok = false;
                    if (sx_op_type == "boolean") {
                        let sx_cv = get(sx_op, "currentValue");
                        if (type(sx_cv) == "BOOLEAN") {
                            sx_op_entry = {id: sx_op_id, name: sx_op_name, type: "boolean", currentValue: sx_cv};
                            sx_op_ok = true;
                        }
                    } else if (sx_op_type == "select") {
                        let sx_cv2 = get(sx_op, "currentValue");
                        if (type(sx_cv2) == "STRING") {
                            let sx_choices = [];
                            let sx_choices_raw = get(sx_op, "options");
                            if (type(sx_choices_raw) == "ARRAY") {
                                for (sx_ch in sx_choices_raw) {
                                    if (len(sx_choices) < 4096 && type(sx_ch) == "RECORD") {
                                        let sx_ch_value = get(sx_ch, "value");
                                        let sx_ch_name = get(sx_ch, "name");
                                        if (type(sx_ch_value) == "STRING" && len(sx_ch_value) <= 4096 && type(sx_ch_name) == "STRING" && len(sx_ch_name) <= 4096) {
                                            let sx_choice = {value: sx_ch_value, name: sx_ch_name};
                                            let sx_ch_desc = get(sx_ch, "description");
                                            if (type(sx_ch_desc) == "STRING" && len(sx_ch_desc) <= 16384) { sx_choice.description = sx_ch_desc; }
                                            let sx_ch_group = get(sx_ch, "group");
                                            if (type(sx_ch_group) == "STRING" && len(sx_ch_group) <= 4096) { sx_choice.group = sx_ch_group; }
                                            sx_choices = push(sx_choices, sx_choice);
                                        }
                                    }
                                }
                            }
                            sx_op_entry = {id: sx_op_id, name: sx_op_name, type: "select", currentValue: slice(sx_cv2, 0, 4096), options: sx_choices};
                            sx_op_ok = true;
                        }
                    }
                    if (sx_op_ok) {
                        let sx_op_desc = get(sx_op, "description");
                        if (type(sx_op_desc) == "STRING" && len(sx_op_desc) <= 16384) { sx_op_entry.description = sx_op_desc; }
                        let sx_op_cat = get(sx_op, "category");
                        if (type(sx_op_cat) == "STRING" && len(sx_op_cat) <= 256) { sx_op_entry.category = sx_op_cat; }
                        sx_options = push(sx_options, sx_op_entry);
                    }
                }
            }
        }
    }
    let sx_overrides = {};
    let sx_overrides_raw = get(sx_stored, "overrides");
    if (type(sx_overrides_raw) == "RECORD") {
        for (sx_ov_key in sx_overrides_raw) {
            if (len(sx_overrides) < 64) {
                let sx_ov = get(sx_overrides_raw, sx_ov_key);
                if (len(sx_ov_key) > 0 && len(sx_ov_key) <= 256) {
                    if (type(sx_ov) == "BOOLEAN") {
                        sx_overrides[sx_ov_key] = sx_ov;
                    } else if (type(sx_ov) == "STRING") {
                        sx_overrides[sx_ov_key] = slice(sx_ov, 0, 4096);
                    }
                }
            }
        }
    }
    let sx_sid = get(sx_prec, "settingId");
    if (!(type(sx_sid) == "STRING")) { sx_sid = get(sx_prec, "id"); }
    if (!(type(sx_sid) == "STRING")) { sx_sid = get(sx_prec, "key"); }
    if (!(type(sx_sid) == "STRING")) { sx_sid = get(sx_prec, "settingKey"); }
    if (type(sx_sid) == "STRING" && len(sx_sid) > 0 && len(sx_sid) <= 256) {
        let sx_ov_new = {};
        for (sx_k in sx_overrides) {
            if (sx_k != sx_sid) { sx_ov_new[sx_k] = get(sx_overrides, sx_k); }
        }
        sx_overrides = sx_ov_new;
    } else {
        sx_overrides = {};
    }
    let sx_result = {agentId: sx_aid, providerIdentity: sx_identity, pending: sx_pending, options: sx_options, overrides: sx_overrides};
    write_own("session-settings-" + sx_aid, sx_result);
    sx_result
// ===== C: agent:sidebar-pins:* / agent:hidden:* / agent:notification-levels:* =====
// Guards: isSidebarPinsSnapshot L4269-4271, isSidebarPinList L4263-4265, isSidebarPin L4257-4259 (kinds agent|channel L4253), isUpdatedAt L4266-4268 (null or string<=64 date-parseable; Alloy approx: contains "-").
// isHiddenAgentsSnapshot L2399-2401 (agents<=500 INPUT_LIMITS.hostAgents), isHiddenAgent L2396-2398, isHiddenAt L2393-2395.
// isAgentNotificationLevelsSnapshot L3616-3618 (agents<=1000), isAgentNotificationLevelEntry L3613-3615, isServerNotificationLevel L3610-3612 (all|needs-me|nothing L3580-3584).
// Renderer payloads: pins set/seed {items} (index sidebar-context); hidden set {agentId,hidden:bool} (index setAgentHiddenByUser); levels set {agentId,level|null} (index setAgentMuted, SettingsModal setAgentLevel). Task-assumed snapshot/array payload forms also accepted defensively.
// REPLACE: the agent:sidebar-pins:get branch below replaces the existing {items:[],updatedAt:null} stub in main.as - do not keep both.
} else if (channel == "agent:sidebar-pins:get") {
    let pg_stored = read_own("sidebar-pins");
    if (type(pg_stored) != "RECORD") { pg_stored = {}; }
    let pg_items = [];
    let pg_seen = {};
    let pg_raw = get(pg_stored, "items");
    if (type(pg_raw) == "ARRAY") {
        for (pg_it in pg_raw) {
            if (len(pg_items) < 1000 && type(pg_it) == "RECORD") {
                let pg_kind = get(pg_it, "kind");
                let pg_id_raw = get(pg_it, "id");
                if ((pg_kind == "agent" || pg_kind == "channel") && type(pg_id_raw) == "STRING") {
                    let pg_sid = sanitize_id(pg_id_raw);
                    let pg_key = pg_kind + ":" + pg_sid;
                    if (pg_sid != "" && !(pg_key in pg_seen)) {
                        pg_seen[pg_key] = true;
                        pg_items = push(pg_items, {kind: pg_kind, id: pg_sid});
                    }
                }
            }
        }
    }
    let pg_upd_raw = get(pg_stored, "updatedAt");
    let pg_upd = null;
    if (type(pg_upd_raw) == "STRING" && len(pg_upd_raw) > 0 && len(pg_upd_raw) <= 64 && contains(pg_upd_raw, "-")) { pg_upd = pg_upd_raw; }
    let pg_result = {items: pg_items, updatedAt: pg_upd};
    pg_result
} else if (channel == "agent:sidebar-pins:set") {
    let ps_raw = args[0] ?? null;
    let ps_p0 = arg_payload(ps_raw);
    let ps_prec = if (type(ps_p0) == "RECORD") { ps_p0 } else { {} };
    let ps_items_raw = get(ps_prec, "items");
    if (type(ps_p0) == "ARRAY") { ps_items_raw = ps_p0; }
    let ps_stored = read_own("sidebar-pins");
    if (type(ps_stored) != "RECORD") { ps_stored = {}; }
    let ps_items = [];
    let ps_seen = {};
    if (type(ps_items_raw) == "ARRAY") {
        for (ps_it in ps_items_raw) {
            if (len(ps_items) < 1000 && type(ps_it) == "RECORD") {
                let ps_kind = get(ps_it, "kind");
                let ps_id_raw = get(ps_it, "id");
                if ((ps_kind == "agent" || ps_kind == "channel") && type(ps_id_raw) == "STRING") {
                    let ps_sid = sanitize_id(ps_id_raw);
                    let ps_key = ps_kind + ":" + ps_sid;
                    if (ps_sid != "" && !(ps_key in ps_seen)) {
                        ps_seen[ps_key] = true;
                        ps_items = push(ps_items, {kind: ps_kind, id: ps_sid});
                    }
                }
            }
        }
    }
    let ps_upd_raw = get(ps_prec, "updatedAt");
    let ps_upd = null;
    let ps_stored_upd = get(ps_stored, "updatedAt");
    if (type(ps_upd_raw) == "STRING" && len(ps_upd_raw) > 0 && len(ps_upd_raw) <= 64 && contains(ps_upd_raw, "-")) {
        ps_upd = ps_upd_raw;
    } else if (type(ps_stored_upd) == "STRING" && len(ps_stored_upd) > 0 && len(ps_stored_upd) <= 64 && contains(ps_stored_upd, "-")) {
        ps_upd = ps_stored_upd;
    }
    let ps_result = {items: ps_items, updatedAt: ps_upd};
    write_own("sidebar-pins", ps_result);
    ps_result
} else if (channel == "agent:sidebar-pins:seed") {
    let pd_raw = args[0] ?? null;
    let pd_p0 = arg_payload(pd_raw);
    let pd_prec = if (type(pd_p0) == "RECORD") { pd_p0 } else { {} };
    let pd_items_raw = get(pd_prec, "items");
    if (type(pd_p0) == "ARRAY") { pd_items_raw = pd_p0; }
    let pd_stored = read_own("sidebar-pins");
    if (type(pd_stored) != "RECORD") { pd_stored = {}; }
    let pd_items = [];
    let pd_seen = {};
    if (type(pd_items_raw) == "ARRAY") {
        for (pd_it in pd_items_raw) {
            if (len(pd_items) < 1000 && type(pd_it) == "RECORD") {
                let pd_kind = get(pd_it, "kind");
                let pd_id_raw = get(pd_it, "id");
                if ((pd_kind == "agent" || pd_kind == "channel") && type(pd_id_raw) == "STRING") {
                    let pd_sid = sanitize_id(pd_id_raw);
                    let pd_key = pd_kind + ":" + pd_sid;
                    if (pd_sid != "" && !(pd_key in pd_seen)) {
                        pd_seen[pd_key] = true;
                        pd_items = push(pd_items, {kind: pd_kind, id: pd_sid});
                    }
                }
            }
        }
    }
    let pd_upd_raw = get(pd_prec, "updatedAt");
    let pd_upd = null;
    let pd_stored_upd = get(pd_stored, "updatedAt");
    if (type(pd_upd_raw) == "STRING" && len(pd_upd_raw) > 0 && len(pd_upd_raw) <= 64 && contains(pd_upd_raw, "-")) {
        pd_upd = pd_upd_raw;
    } else if (type(pd_stored_upd) == "STRING" && len(pd_stored_upd) > 0 && len(pd_stored_upd) <= 64 && contains(pd_stored_upd, "-")) {
        pd_upd = pd_stored_upd;
    }
    let pd_result = {items: pd_items, updatedAt: pd_upd};
    write_own("sidebar-pins", pd_result);
    pd_result
// REPLACE: the agent:hidden:list branch below replaces the existing {agents:[]} stub in main.as - do not keep both.
} else if (channel == "agent:hidden:list") {
    let hl_stored = read_own("hidden-agents");
    if (type(hl_stored) != "RECORD") { hl_stored = {}; }
    let hl_agents = [];
    let hl_seen = {};
    let hl_raw = get(hl_stored, "agents");
    if (type(hl_raw) == "ARRAY") {
        for (hl_en in hl_raw) {
            if (len(hl_agents) < 500 && type(hl_en) == "RECORD") {
                let hl_aid_raw = get(hl_en, "agentId");
                if (type(hl_aid_raw) == "STRING") {
                    let hl_said = sanitize_id(hl_aid_raw);
                    if (hl_said != "" && !(hl_said in hl_seen)) {
                        hl_seen[hl_said] = true;
                        let hl_at_raw = get(hl_en, "hiddenAt");
                        let hl_at = "2026-12-14T00:00:00.000Z";
                        if (type(hl_at_raw) == "STRING" && len(hl_at_raw) > 0 && len(hl_at_raw) <= 64 && contains(hl_at_raw, "-")) { hl_at = hl_at_raw; }
                        hl_agents = push(hl_agents, {agentId: hl_said, hiddenAt: hl_at});
                    }
                }
            }
        }
    }
    let hl_result = {agents: hl_agents};
    hl_result
} else if (channel == "agent:hidden:set") {
    let hs_raw = args[0] ?? null;
    let hs_p0 = arg_payload(hs_raw);
    let hs_prec = if (type(hs_p0) == "RECORD") { hs_p0 } else { {} };
    let hs_stored = read_own("hidden-agents");
    if (type(hs_stored) != "RECORD") { hs_stored = {}; }
    let hs_agents = [];
    let hs_seen = {};
    let hs_raw_list = get(hs_stored, "agents");
    if (type(hs_raw_list) == "ARRAY") {
        for (hs_en in hs_raw_list) {
            if (len(hs_agents) < 500 && type(hs_en) == "RECORD") {
                let hs_aid_raw = get(hs_en, "agentId");
                if (type(hs_aid_raw) == "STRING") {
                    let hs_said = sanitize_id(hs_aid_raw);
                    if (hs_said != "" && !(hs_said in hs_seen)) {
                        hs_seen[hs_said] = true;
                        let hs_at_raw = get(hs_en, "hiddenAt");
                        let hs_at = "2026-12-14T00:00:00.000Z";
                        if (type(hs_at_raw) == "STRING" && len(hs_at_raw) > 0 && len(hs_at_raw) <= 64 && contains(hs_at_raw, "-")) { hs_at = hs_at_raw; }
                        hs_agents = push(hs_agents, {agentId: hs_said, hiddenAt: hs_at});
                    }
                }
            }
        }
    }
    if (has(hs_prec, "agents") && type(get(hs_prec, "agents")) == "ARRAY") {
        let hs_new_agents = [];
        let hs_new_seen = {};
        for (hs_pen in get(hs_prec, "agents")) {
            if (len(hs_new_agents) < 500 && type(hs_pen) == "RECORD") {
                let hs_p_aid_raw = get(hs_pen, "agentId");
                if (type(hs_p_aid_raw) == "STRING") {
                    let hs_p_said = sanitize_id(hs_p_aid_raw);
                    if (hs_p_said != "" && !(hs_p_said in hs_new_seen)) {
                        hs_new_seen[hs_p_said] = true;
                        let hs_p_at_raw = get(hs_pen, "hiddenAt");
                        let hs_p_at = "2026-12-14T00:00:00.000Z";
                        if (type(hs_p_at_raw) == "STRING" && len(hs_p_at_raw) > 0 && len(hs_p_at_raw) <= 64 && contains(hs_p_at_raw, "-")) { hs_p_at = hs_p_at_raw; }
                        hs_new_agents = push(hs_new_agents, {agentId: hs_p_said, hiddenAt: hs_p_at});
                    }
                }
            }
        }
        hs_agents = hs_new_agents;
    } else {
        let hs_aid = "";
        if (type(hs_p0) == "STRING") {
            hs_aid = sanitize_id(hs_p0);
        } else if (type(get(hs_prec, "agentId")) == "STRING") {
            hs_aid = sanitize_id(get(hs_prec, "agentId"));
        }
        let hs_hidden_raw = get(hs_prec, "hidden");
        if (hs_aid != "" && type(hs_hidden_raw) == "BOOLEAN") {
            if (hs_hidden_raw == true) {
                if (!(hs_aid in hs_seen) && len(hs_agents) < 500) {
                    let hs_new_at_raw = get(hs_prec, "hiddenAt");
                    let hs_new_at = "2026-12-14T00:00:00.000Z";
                    if (type(hs_new_at_raw) == "STRING" && len(hs_new_at_raw) > 0 && len(hs_new_at_raw) <= 64 && contains(hs_new_at_raw, "-")) { hs_new_at = hs_new_at_raw; }
                    hs_agents = push(hs_agents, {agentId: hs_aid, hiddenAt: hs_new_at});
                }
            } else {
                let hs_filtered = [];
                for (hs_cur in hs_agents) {
                    if (get(hs_cur, "agentId") != hs_aid) { hs_filtered = push(hs_filtered, hs_cur); }
                }
                hs_agents = hs_filtered;
            }
        }
    }
    let hs_result = {agents: hs_agents};
    write_own("hidden-agents", hs_result);
    hs_result
// REPLACE: the agent:notification-levels:list branch below replaces the existing {server:null,agents:[]} stub in main.as - do not keep both.
} else if (channel == "agent:notification-levels:list") {
    let ll_stored = read_own("notification-levels");
    if (type(ll_stored) != "RECORD") { ll_stored = {}; }
    let ll_server_raw = get(ll_stored, "server");
    let ll_server = null;
    if (ll_server_raw == "all" || ll_server_raw == "needs-me" || ll_server_raw == "nothing") { ll_server = ll_server_raw; }
    let ll_agents = [];
    let ll_seen = {};
    let ll_raw = get(ll_stored, "agents");
    if (type(ll_raw) == "ARRAY") {
        for (ll_en in ll_raw) {
            if (len(ll_agents) < 1000 && type(ll_en) == "RECORD") {
                let ll_aid_raw = get(ll_en, "agentId");
                let ll_level_raw = get(ll_en, "level");
                if (type(ll_aid_raw) == "STRING" && (ll_level_raw == "all" || ll_level_raw == "needs-me" || ll_level_raw == "nothing")) {
                    let ll_said = sanitize_id(ll_aid_raw);
                    if (ll_said != "" && !(ll_said in ll_seen)) {
                        ll_seen[ll_said] = true;
                        ll_agents = push(ll_agents, {agentId: ll_said, level: ll_level_raw});
                    }
                }
            }
        }
    }
    let ll_result = {server: ll_server, agents: ll_agents};
    ll_result
} else if (channel == "agent:notification-levels:set") {
    let ls_raw = args[0] ?? null;
    let ls_p0 = arg_payload(ls_raw);
    let ls_prec = if (type(ls_p0) == "RECORD") { ls_p0 } else { {} };
    let ls_stored = read_own("notification-levels");
    if (type(ls_stored) != "RECORD") { ls_stored = {}; }
    let ls_server_raw0 = get(ls_stored, "server");
    let ls_server = null;
    if (ls_server_raw0 == "all" || ls_server_raw0 == "needs-me" || ls_server_raw0 == "nothing") { ls_server = ls_server_raw0; }
    let ls_agents = [];
    let ls_seen = {};
    let ls_raw_list = get(ls_stored, "agents");
    if (type(ls_raw_list) == "ARRAY") {
        for (ls_en in ls_raw_list) {
            if (len(ls_agents) < 1000 && type(ls_en) == "RECORD") {
                let ls_aid_raw = get(ls_en, "agentId");
                let ls_level_raw = get(ls_en, "level");
                if (type(ls_aid_raw) == "STRING" && (ls_level_raw == "all" || ls_level_raw == "needs-me" || ls_level_raw == "nothing")) {
                    let ls_said = sanitize_id(ls_aid_raw);
                    if (ls_said != "" && !(ls_said in ls_seen)) {
                        ls_seen[ls_said] = true;
                        ls_agents = push(ls_agents, {agentId: ls_said, level: ls_level_raw});
                    }
                }
            }
        }
    }
    if (has(ls_prec, "agents") && type(get(ls_prec, "agents")) == "ARRAY") {
        if (has(ls_prec, "server")) {
            let ls_srv_raw = get(ls_prec, "server");
            if (ls_srv_raw == null) {
                ls_server = null;
            } else if (ls_srv_raw == "all" || ls_srv_raw == "needs-me" || ls_srv_raw == "nothing") {
                ls_server = ls_srv_raw;
            } else {
                ls_server = null;
            }
        }
        let ls_new_agents = [];
        let ls_new_seen = {};
        for (ls_pen in get(ls_prec, "agents")) {
            if (len(ls_new_agents) < 1000 && type(ls_pen) == "RECORD") {
                let ls_p_aid_raw = get(ls_pen, "agentId");
                let ls_p_level_raw = get(ls_pen, "level");
                if (type(ls_p_aid_raw) == "STRING" && (ls_p_level_raw == "all" || ls_p_level_raw == "needs-me" || ls_p_level_raw == "nothing")) {
                    let ls_p_said = sanitize_id(ls_p_aid_raw);
                    if (ls_p_said != "" && !(ls_p_said in ls_new_seen)) {
                        ls_new_seen[ls_p_said] = true;
                        ls_new_agents = push(ls_new_agents, {agentId: ls_p_said, level: ls_p_level_raw});
                    }
                }
            }
        }
        ls_agents = ls_new_agents;
    } else if (has(ls_prec, "server") && !has(ls_prec, "agentId")) {
        let ls_srv_raw2 = get(ls_prec, "server");
        if (ls_srv_raw2 == null) {
            ls_server = null;
        } else if (ls_srv_raw2 == "all" || ls_srv_raw2 == "needs-me" || ls_srv_raw2 == "nothing") {
            ls_server = ls_srv_raw2;
        }
    } else {
        let ls_aid = "";
        if (type(ls_p0) == "STRING") {
            ls_aid = sanitize_id(ls_p0);
        } else if (type(get(ls_prec, "agentId")) == "STRING") {
            ls_aid = sanitize_id(get(ls_prec, "agentId"));
        }
        let ls_level_raw3 = get(ls_prec, "level");
        if (ls_aid != "" && has(ls_prec, "level")) {
            if (ls_level_raw3 == null) {
                let ls_filtered = [];
                for (ls_cur in ls_agents) {
                    if (get(ls_cur, "agentId") != ls_aid) { ls_filtered = push(ls_filtered, ls_cur); }
                }
                ls_agents = ls_filtered;
            } else if (ls_level_raw3 == "all" || ls_level_raw3 == "needs-me" || ls_level_raw3 == "nothing") {
                let ls_upserted = [];
                for (ls_cur2 in ls_agents) {
                    if (get(ls_cur2, "agentId") != ls_aid) { ls_upserted = push(ls_upserted, ls_cur2); }
                }
                if (len(ls_upserted) < 1000) { ls_upserted = push(ls_upserted, {agentId: ls_aid, level: ls_level_raw3}); }
                ls_agents = ls_upserted;
            }
        }
    }
    let ls_result = {server: ls_server, agents: ls_agents};
    write_own("notification-levels", ls_result);
    ls_result
// ===== C: agent:notification-rules:* =====
// Guards: isNotificationRules L4214-4225, decodeNotificationDefaults L4200-4213, knownNotificationKinds L4150-4153 + NOTIFICATION_KINDS L4120-4130, decodeNotificationException L4180-4199, NOTIFICATION_SCOPES L4138-4142, NOTIFICATION_RULE_LEVELS L4131-4137, NOTIFICATION_AWAY_SECONDS L4143-4149, decodeDevices L4160-4169, decodeMute L4170-4176. Renderer payloads (SettingsModal io): set-defaults {defaults}, set-exception {exception}, remove {scope,id}; flat fallbacks accepted.
} else if (channel == "agent:notification-rules:get") {
    let rg_stored = read_own("notification-rules");
    if (type(rg_stored) != "RECORD") { rg_stored = {}; }
    let rg_saved = get(rg_stored, "saved") == true;
    let rg_def_raw = get(rg_stored, "defaults");
    let rg_def_rec = if (type(rg_def_raw) == "RECORD") { rg_def_raw } else { {} };
    let rg_def_kinds = [];
    let rg_def_kinds_raw = get(rg_def_rec, "kinds");
    if (type(rg_def_kinds_raw) == "ARRAY" && len(rg_def_kinds_raw) <= 64) {
        for (rg_kind in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
            if (rg_kind in rg_def_kinds_raw) { rg_def_kinds = push(rg_def_kinds, rg_kind); }
        }
    }
    let rg_def_phone = get(rg_def_rec, "phoneOnlyWhenAway") == true;
    let rg_def_away_raw = get(rg_def_rec, "awayAfterSeconds");
    let rg_def_away = 30;
    if (rg_def_away_raw == 30) { rg_def_away = 30; } else if (rg_def_away_raw == 60) { rg_def_away = 60; } else if (rg_def_away_raw == 120) { rg_def_away = 120; } else if (rg_def_away_raw == 300) { rg_def_away = 300; } else if (rg_def_away_raw == 600) { rg_def_away = 600; }
    let rg_def_upd_raw = get(rg_def_rec, "updatedAt");
    let rg_def_upd = 0;
    if (type(rg_def_upd_raw) == "INTEGER" && rg_def_upd_raw >= 0) { rg_def_upd = rg_def_upd_raw; }
    let rg_defaults = {kinds: rg_def_kinds, phoneOnlyWhenAway: rg_def_phone, awayAfterSeconds: rg_def_away, updatedAt: rg_def_upd};
    let rg_exceptions = [];
    let rg_exc_seen = {};
    let rg_exc_raw = get(rg_stored, "exceptions");
    if (type(rg_exc_raw) == "ARRAY") {
        for (rg_entry in rg_exc_raw) {
            if (type(rg_entry) == "RECORD") {
                let rg_scope = get(rg_entry, "scope");
                let rg_level = get(rg_entry, "level");
                let rg_id_raw = get(rg_entry, "id");
                let rg_ex_ok = (rg_scope == "server" || rg_scope == "agent" || rg_scope == "channel") && (rg_level == "default" || rg_level == "all" || rg_level == "needs-me" || rg_level == "nothing" || rg_level == "custom");
                let rg_id_out = "";
                if (rg_scope == "server") {
                    if (rg_id_raw == "server") { rg_id_out = "server"; } else { rg_ex_ok = false; }
                } else if (type(rg_id_raw) == "STRING") {
                    let rg_sid = sanitize_id(rg_id_raw);
                    if (rg_sid != "" && len(rg_sid) <= 128) { rg_id_out = rg_sid; } else { rg_ex_ok = false; }
                } else {
                    rg_ex_ok = false;
                }
                let rg_kinds = [];
                let rg_kinds_raw = get(rg_entry, "kinds");
                if (type(rg_kinds_raw) == "ARRAY" && len(rg_kinds_raw) <= 64) {
                    for (rg_k in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
                        if (rg_k in rg_kinds_raw) { rg_kinds = push(rg_kinds, rg_k); }
                    }
                }
                let rg_dev_raw = get(rg_entry, "devices");
                let rg_dev_rec = if (type(rg_dev_raw) == "RECORD") { rg_dev_raw } else { {} };
                let rg_comp = get(rg_dev_rec, "computer") == true;
                let rg_phone = get(rg_dev_rec, "phone") == true;
                let rg_mute_raw = get(rg_entry, "mute");
                let rg_mute = null;
                if (rg_mute_raw == null) {
                    rg_mute = null;
                } else if (type(rg_mute_raw) == "RECORD") {
                    let rg_until = get(rg_mute_raw, "until");
                    if (rg_until == null) {
                        rg_mute = {until: null};
                    } else if (type(rg_until) == "INTEGER" && rg_until > 0) {
                        rg_mute = {until: rg_until};
                    } else {
                        rg_ex_ok = false;
                    }
                } else {
                    rg_ex_ok = false;
                }
                if (rg_ex_ok) {
                    let rg_key = rg_scope + ":" + rg_id_out;
                    if (!(rg_key in rg_exc_seen) && len(rg_exceptions) < 1000) {
                        rg_exc_seen[rg_key] = true;
                        rg_exceptions = push(rg_exceptions, {scope: rg_scope, id: rg_id_out, level: rg_level, kinds: rg_kinds, devices: {computer: rg_comp, phone: rg_phone}, mute: rg_mute});
                    }
                }
            }
        }
    }
    let rg_result = {saved: rg_saved, defaults: rg_defaults, exceptions: rg_exceptions};
    rg_result
} else if (channel == "agent:notification-rules:set-defaults") {
    let rd_raw = args[0] ?? null;
    let rd_p0 = arg_payload(rd_raw);
    let rd_prec = if (type(rd_p0) == "RECORD") { rd_p0 } else { {} };
    let rd_stored = read_own("notification-rules");
    if (type(rd_stored) != "RECORD") { rd_stored = {}; }
    let rd_def_raw = get(rd_stored, "defaults");
    let rd_def_rec = if (type(rd_def_raw) == "RECORD") { rd_def_raw } else { {} };
    let rd_stored_away_raw = get(rd_def_rec, "awayAfterSeconds");
    let rd_stored_away = 30;
    if (rd_stored_away_raw == 30) { rd_stored_away = 30; } else if (rd_stored_away_raw == 60) { rd_stored_away = 60; } else if (rd_stored_away_raw == 120) { rd_stored_away = 120; } else if (rd_stored_away_raw == 300) { rd_stored_away = 300; } else if (rd_stored_away_raw == 600) { rd_stored_away = 600; }
    let rd_saved0 = get(rd_stored, "saved") == true;
    let rd_exceptions = [];
    let rd_exc_seen = {};
    let rd_exc_raw = get(rd_stored, "exceptions");
    if (type(rd_exc_raw) == "ARRAY") {
        for (rd_entry in rd_exc_raw) {
            if (type(rd_entry) == "RECORD") {
                let rd_scope = get(rd_entry, "scope");
                let rd_level = get(rd_entry, "level");
                let rd_id_raw = get(rd_entry, "id");
                let rd_ex_ok = (rd_scope == "server" || rd_scope == "agent" || rd_scope == "channel") && (rd_level == "default" || rd_level == "all" || rd_level == "needs-me" || rd_level == "nothing" || rd_level == "custom");
                let rd_id_out = "";
                if (rd_scope == "server") {
                    if (rd_id_raw == "server") { rd_id_out = "server"; } else { rd_ex_ok = false; }
                } else if (type(rd_id_raw) == "STRING") {
                    let rd_sid = sanitize_id(rd_id_raw);
                    if (rd_sid != "" && len(rd_sid) <= 128) { rd_id_out = rd_sid; } else { rd_ex_ok = false; }
                } else {
                    rd_ex_ok = false;
                }
                let rd_kinds = [];
                let rd_kinds_raw = get(rd_entry, "kinds");
                if (type(rd_kinds_raw) == "ARRAY" && len(rd_kinds_raw) <= 64) {
                    for (rd_k in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
                        if (rd_k in rd_kinds_raw) { rd_kinds = push(rd_kinds, rd_k); }
                    }
                }
                let rd_dev_raw = get(rd_entry, "devices");
                let rd_dev_rec = if (type(rd_dev_raw) == "RECORD") { rd_dev_raw } else { {} };
                let rd_comp = get(rd_dev_rec, "computer") == true;
                let rd_phone = get(rd_dev_rec, "phone") == true;
                let rd_mute_raw = get(rd_entry, "mute");
                let rd_mute = null;
                if (rd_mute_raw == null) {
                    rd_mute = null;
                } else if (type(rd_mute_raw) == "RECORD") {
                    let rd_until = get(rd_mute_raw, "until");
                    if (rd_until == null) {
                        rd_mute = {until: null};
                    } else if (type(rd_until) == "INTEGER" && rd_until > 0) {
                        rd_mute = {until: rd_until};
                    } else {
                        rd_ex_ok = false;
                    }
                } else {
                    rd_ex_ok = false;
                }
                if (rd_ex_ok) {
                    let rd_key = rd_scope + ":" + rd_id_out;
                    if (!(rd_key in rd_exc_seen) && len(rd_exceptions) < 1000) {
                        rd_exc_seen[rd_key] = true;
                        rd_exceptions = push(rd_exceptions, {scope: rd_scope, id: rd_id_out, level: rd_level, kinds: rd_kinds, devices: {computer: rd_comp, phone: rd_phone}, mute: rd_mute});
                    }
                }
            }
        }
    }
    let rd_drec0 = get(rd_prec, "defaults");
    let rd_drec = if (type(rd_drec0) == "RECORD") { rd_drec0 } else { rd_prec };
    let rd_new_kinds = [];
    let rd_new_kinds_raw = get(rd_drec, "kinds");
    if (type(rd_new_kinds_raw) == "ARRAY" && len(rd_new_kinds_raw) <= 64) {
        for (rd_nk in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
            if (rd_nk in rd_new_kinds_raw) { rd_new_kinds = push(rd_new_kinds, rd_nk); }
        }
    }
    let rd_new_phone = get(rd_drec, "phoneOnlyWhenAway") == true;
    let rd_new_away_raw = get(rd_drec, "awayAfterSeconds");
    let rd_new_away = rd_stored_away;
    if (rd_new_away_raw == 30) { rd_new_away = 30; } else if (rd_new_away_raw == 60) { rd_new_away = 60; } else if (rd_new_away_raw == 120) { rd_new_away = 120; } else if (rd_new_away_raw == 300) { rd_new_away = 300; } else if (rd_new_away_raw == 600) { rd_new_away = 600; }
    let rd_new_upd_raw = get(rd_drec, "updatedAt");
    let rd_new_upd = 0;
    if (type(rd_new_upd_raw) == "INTEGER" && rd_new_upd_raw >= 0) { rd_new_upd = rd_new_upd_raw; }
    let rd_new_defaults = {kinds: rd_new_kinds, phoneOnlyWhenAway: rd_new_phone, awayAfterSeconds: rd_new_away, updatedAt: rd_new_upd};
    let rd_result = {saved: true, defaults: rd_new_defaults, exceptions: rd_exceptions};
    write_own("notification-rules", rd_result);
    rd_result
} else if (channel == "agent:notification-rules:set-exception") {
    let re_raw = args[0] ?? null;
    let re_p0 = arg_payload(re_raw);
    let re_prec = if (type(re_p0) == "RECORD") { re_p0 } else { {} };
    let re_stored = read_own("notification-rules");
    if (type(re_stored) != "RECORD") { re_stored = {}; }
    let re_saved = get(re_stored, "saved") == true;
    let re_def_raw = get(re_stored, "defaults");
    let re_def_rec = if (type(re_def_raw) == "RECORD") { re_def_raw } else { {} };
    let re_def_kinds = [];
    let re_def_kinds_raw = get(re_def_rec, "kinds");
    if (type(re_def_kinds_raw) == "ARRAY" && len(re_def_kinds_raw) <= 64) {
        for (re_kind in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
            if (re_kind in re_def_kinds_raw) { re_def_kinds = push(re_def_kinds, re_kind); }
        }
    }
    let re_def_phone = get(re_def_rec, "phoneOnlyWhenAway") == true;
    let re_def_away_raw = get(re_def_rec, "awayAfterSeconds");
    let re_def_away = 30;
    if (re_def_away_raw == 30) { re_def_away = 30; } else if (re_def_away_raw == 60) { re_def_away = 60; } else if (re_def_away_raw == 120) { re_def_away = 120; } else if (re_def_away_raw == 300) { re_def_away = 300; } else if (re_def_away_raw == 600) { re_def_away = 600; }
    let re_def_upd_raw = get(re_def_rec, "updatedAt");
    let re_def_upd = 0;
    if (type(re_def_upd_raw) == "INTEGER" && re_def_upd_raw >= 0) { re_def_upd = re_def_upd_raw; }
    let re_defaults = {kinds: re_def_kinds, phoneOnlyWhenAway: re_def_phone, awayAfterSeconds: re_def_away, updatedAt: re_def_upd};
    let re_exceptions = [];
    let re_exc_seen = {};
    let re_exc_raw = get(re_stored, "exceptions");
    if (type(re_exc_raw) == "ARRAY") {
        for (re_entry in re_exc_raw) {
            if (type(re_entry) == "RECORD") {
                let re_scope0 = get(re_entry, "scope");
                let re_level0 = get(re_entry, "level");
                let re_id_raw0 = get(re_entry, "id");
                let re_ex_ok0 = (re_scope0 == "server" || re_scope0 == "agent" || re_scope0 == "channel") && (re_level0 == "default" || re_level0 == "all" || re_level0 == "needs-me" || re_level0 == "nothing" || re_level0 == "custom");
                let re_id_out0 = "";
                if (re_scope0 == "server") {
                    if (re_id_raw0 == "server") { re_id_out0 = "server"; } else { re_ex_ok0 = false; }
                } else if (type(re_id_raw0) == "STRING") {
                    let re_sid0 = sanitize_id(re_id_raw0);
                    if (re_sid0 != "" && len(re_sid0) <= 128) { re_id_out0 = re_sid0; } else { re_ex_ok0 = false; }
                } else {
                    re_ex_ok0 = false;
                }
                let re_kinds0 = [];
                let re_kinds_raw0 = get(re_entry, "kinds");
                if (type(re_kinds_raw0) == "ARRAY" && len(re_kinds_raw0) <= 64) {
                    for (re_k0 in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
                        if (re_k0 in re_kinds_raw0) { re_kinds0 = push(re_kinds0, re_k0); }
                    }
                }
                let re_dev_raw0 = get(re_entry, "devices");
                let re_dev_rec0 = if (type(re_dev_raw0) == "RECORD") { re_dev_raw0 } else { {} };
                let re_comp0 = get(re_dev_rec0, "computer") == true;
                let re_phone0 = get(re_dev_rec0, "phone") == true;
                let re_mute_raw0 = get(re_entry, "mute");
                let re_mute0 = null;
                if (re_mute_raw0 == null) {
                    re_mute0 = null;
                } else if (type(re_mute_raw0) == "RECORD") {
                    let re_until0 = get(re_mute_raw0, "until");
                    if (re_until0 == null) {
                        re_mute0 = {until: null};
                    } else if (type(re_until0) == "INTEGER" && re_until0 > 0) {
                        re_mute0 = {until: re_until0};
                    } else {
                        re_ex_ok0 = false;
                    }
                } else {
                    re_ex_ok0 = false;
                }
                if (re_ex_ok0) {
                    let re_key0 = re_scope0 + ":" + re_id_out0;
                    if (!(re_key0 in re_exc_seen) && len(re_exceptions) < 1000) {
                        re_exc_seen[re_key0] = true;
                        re_exceptions = push(re_exceptions, {scope: re_scope0, id: re_id_out0, level: re_level0, kinds: re_kinds0, devices: {computer: re_comp0, phone: re_phone0}, mute: re_mute0});
                    }
                }
            }
        }
    }
    let re_rules = {saved: re_saved, defaults: re_defaults, exceptions: re_exceptions};
    let re_result = re_rules;
    let re_exc0 = get(re_prec, "exception");
    let re_exc = if (type(re_exc0) == "RECORD") { re_exc0 } else { re_prec };
    if (type(re_exc) == "RECORD") {
        let re_nscope = get(re_exc, "scope");
        let re_nlevel = get(re_exc, "level");
        let re_nid_raw = get(re_exc, "id");
        let re_nok = (re_nscope == "server" || re_nscope == "agent" || re_nscope == "channel") && (re_nlevel == "default" || re_nlevel == "all" || re_nlevel == "needs-me" || re_nlevel == "nothing" || re_nlevel == "custom");
        let re_nid_out = "";
        if (re_nscope == "server") {
            if (re_nid_raw == "server") { re_nid_out = "server"; } else { re_nok = false; }
        } else if (type(re_nid_raw) == "STRING") {
            let re_nsid = sanitize_id(re_nid_raw);
            if (re_nsid != "" && len(re_nsid) <= 128) { re_nid_out = re_nsid; } else { re_nok = false; }
        } else {
            re_nok = false;
        }
        let re_nkinds = [];
        let re_nkinds_raw = get(re_exc, "kinds");
        if (type(re_nkinds_raw) == "ARRAY" && len(re_nkinds_raw) <= 64) {
            for (re_nk in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
                if (re_nk in re_nkinds_raw) { re_nkinds = push(re_nkinds, re_nk); }
            }
        }
        let re_ndev_raw = get(re_exc, "devices");
        let re_ndev_rec = if (type(re_ndev_raw) == "RECORD") { re_ndev_raw } else { {} };
        let re_ncomp = get(re_ndev_rec, "computer") == true;
        let re_nphone = get(re_ndev_rec, "phone") == true;
        let re_nmute_raw = get(re_exc, "mute");
        let re_nmute = null;
        if (re_nmute_raw == null) {
            re_nmute = null;
        } else if (type(re_nmute_raw) == "RECORD") {
            let re_nuntil = get(re_nmute_raw, "until");
            if (re_nuntil == null) {
                re_nmute = {until: null};
            } else if (type(re_nuntil) == "INTEGER" && re_nuntil > 0) {
                re_nmute = {until: re_nuntil};
            } else {
                re_nok = false;
            }
        } else {
            re_nok = false;
        }
        if (re_nok) {
            let re_nkey = re_nscope + ":" + re_nid_out;
            let re_new_exc = [];
            for (re_cur in re_exceptions) {
                let re_cur_key = get(re_cur, "scope") + ":" + get(re_cur, "id");
                if (re_cur_key != re_nkey) { re_new_exc = push(re_new_exc, re_cur); }
            }
            if (len(re_new_exc) < 1000) {
                re_new_exc = push(re_new_exc, {scope: re_nscope, id: re_nid_out, level: re_nlevel, kinds: re_nkinds, devices: {computer: re_ncomp, phone: re_nphone}, mute: re_nmute});
            }
            re_result = {saved: true, defaults: re_defaults, exceptions: re_new_exc};
            write_own("notification-rules", re_result);
        }
    }
    re_result
} else if (channel == "agent:notification-rules:remove-exception") {
    let rm_raw = args[0] ?? null;
    let rm_p0 = arg_payload(rm_raw);
    let rm_prec = if (type(rm_p0) == "RECORD") { rm_p0 } else { {} };
    let rm_stored = read_own("notification-rules");
    if (type(rm_stored) != "RECORD") { rm_stored = {}; }
    let rm_saved = get(rm_stored, "saved") == true;
    let rm_def_raw = get(rm_stored, "defaults");
    let rm_def_rec = if (type(rm_def_raw) == "RECORD") { rm_def_raw } else { {} };
    let rm_def_kinds = [];
    let rm_def_kinds_raw = get(rm_def_rec, "kinds");
    if (type(rm_def_kinds_raw) == "ARRAY" && len(rm_def_kinds_raw) <= 64) {
        for (rm_kind in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
            if (rm_kind in rm_def_kinds_raw) { rm_def_kinds = push(rm_def_kinds, rm_kind); }
        }
    }
    let rm_def_phone = get(rm_def_rec, "phoneOnlyWhenAway") == true;
    let rm_def_away_raw = get(rm_def_rec, "awayAfterSeconds");
    let rm_def_away = 30;
    if (rm_def_away_raw == 30) { rm_def_away = 30; } else if (rm_def_away_raw == 60) { rm_def_away = 60; } else if (rm_def_away_raw == 120) { rm_def_away = 120; } else if (rm_def_away_raw == 300) { rm_def_away = 300; } else if (rm_def_away_raw == 600) { rm_def_away = 600; }
    let rm_def_upd_raw = get(rm_def_rec, "updatedAt");
    let rm_def_upd = 0;
    if (type(rm_def_upd_raw) == "INTEGER" && rm_def_upd_raw >= 0) { rm_def_upd = rm_def_upd_raw; }
    let rm_defaults = {kinds: rm_def_kinds, phoneOnlyWhenAway: rm_def_phone, awayAfterSeconds: rm_def_away, updatedAt: rm_def_upd};
    let rm_exceptions = [];
    let rm_exc_seen = {};
    let rm_exc_raw = get(rm_stored, "exceptions");
    if (type(rm_exc_raw) == "ARRAY") {
        for (rm_entry in rm_exc_raw) {
            if (type(rm_entry) == "RECORD") {
                let rm_scope0 = get(rm_entry, "scope");
                let rm_level0 = get(rm_entry, "level");
                let rm_id_raw0 = get(rm_entry, "id");
                let rm_ex_ok0 = (rm_scope0 == "server" || rm_scope0 == "agent" || rm_scope0 == "channel") && (rm_level0 == "default" || rm_level0 == "all" || rm_level0 == "needs-me" || rm_level0 == "nothing" || rm_level0 == "custom");
                let rm_id_out0 = "";
                if (rm_scope0 == "server") {
                    if (rm_id_raw0 == "server") { rm_id_out0 = "server"; } else { rm_ex_ok0 = false; }
                } else if (type(rm_id_raw0) == "STRING") {
                    let rm_sid0 = sanitize_id(rm_id_raw0);
                    if (rm_sid0 != "" && len(rm_sid0) <= 128) { rm_id_out0 = rm_sid0; } else { rm_ex_ok0 = false; }
                } else {
                    rm_ex_ok0 = false;
                }
                let rm_kinds0 = [];
                let rm_kinds_raw0 = get(rm_entry, "kinds");
                if (type(rm_kinds_raw0) == "ARRAY" && len(rm_kinds_raw0) <= 64) {
                    for (rm_k0 in ["input", "approval", "sign-in", "browser", "reply", "failed", "workflow", "channel", "thread"]) {
                        if (rm_k0 in rm_kinds_raw0) { rm_kinds0 = push(rm_kinds0, rm_k0); }
                    }
                }
                let rm_dev_raw0 = get(rm_entry, "devices");
                let rm_dev_rec0 = if (type(rm_dev_raw0) == "RECORD") { rm_dev_raw0 } else { {} };
                let rm_comp0 = get(rm_dev_rec0, "computer") == true;
                let rm_phone0 = get(rm_dev_rec0, "phone") == true;
                let rm_mute_raw0 = get(rm_entry, "mute");
                let rm_mute0 = null;
                if (rm_mute_raw0 == null) {
                    rm_mute0 = null;
                } else if (type(rm_mute_raw0) == "RECORD") {
                    let rm_until0 = get(rm_mute_raw0, "until");
                    if (rm_until0 == null) {
                        rm_mute0 = {until: null};
                    } else if (type(rm_until0) == "INTEGER" && rm_until0 > 0) {
                        rm_mute0 = {until: rm_until0};
                    } else {
                        rm_ex_ok0 = false;
                    }
                } else {
                    rm_ex_ok0 = false;
                }
                if (rm_ex_ok0) {
                    let rm_key0 = rm_scope0 + ":" + rm_id_out0;
                    if (!(rm_key0 in rm_exc_seen) && len(rm_exceptions) < 1000) {
                        rm_exc_seen[rm_key0] = true;
                        rm_exceptions = push(rm_exceptions, {scope: rm_scope0, id: rm_id_out0, level: rm_level0, kinds: rm_kinds0, devices: {computer: rm_comp0, phone: rm_phone0}, mute: rm_mute0});
                    }
                }
            }
        }
    }
    let rm_rules = {saved: rm_saved, defaults: rm_defaults, exceptions: rm_exceptions};
    let rm_result = rm_rules;
    let rm_scope = get(rm_prec, "scope");
    let rm_id_raw = get(rm_prec, "id");
    let rm_id_out = "";
    let rm_ok = (rm_scope == "server" || rm_scope == "agent" || rm_scope == "channel");
    if (rm_scope == "server") {
        if (rm_id_raw == "server") { rm_id_out = "server"; } else { rm_ok = false; }
    } else if (type(rm_id_raw) == "STRING") {
        let rm_sid = sanitize_id(rm_id_raw);
        if (rm_sid != "" && len(rm_sid) <= 128) { rm_id_out = rm_sid; } else { rm_ok = false; }
    } else {
        rm_ok = false;
    }
    if (rm_ok) {
        let rm_filtered = [];
        for (rm_cur in rm_exceptions) {
            if (!(get(rm_cur, "scope") == rm_scope && get(rm_cur, "id") == rm_id_out)) { rm_filtered = push(rm_filtered, rm_cur); }
        }
        rm_result = {saved: true, defaults: rm_defaults, exceptions: rm_filtered};
        write_own("notification-rules", rm_result);
    }
    rm_result
// ===== C: agent:admin:* (per-agent) =====
// Guards: isAgentHostSettings L2722-2724 + isBusyMessageMode L1528-1531 (queue|steer); decodeAgentBackupModelSettings L2747-2758, decodeBackupModels L2739-2746, isAgentBackupModels L2689-2691, isAgentModelChoice L2680-2682, isAgentUsageLimitReturn L2683-2685, AGENT_PROVIDERS L199-218, AGENT_REASONING_EFFORTS L744-753, isProviderAccountId L2303-2306 (/^(default|a[0-9a-f]{16})$/), isAgentModel L770-772 (valid_model_id helper in main.as); decodeAgentNewChatSettings L2759-2762; decodeAgentPlanCardSettings L2763-2766; decodeAgentBuiltinMemorySettings L2767-2770; decodeAgentFastModeSettings L2771-2777; isAgentAdminSettings L2715-2717 + AGENT_ACCESS_MODES L2654-2657 (full|workspace).
// Renderer payloads (index remoteAgentAdmin): getters = agentId STRING; host update {agentId,computerUse?,allowAutomation?,busyMessageMode?} partial; backup update {agentId,backupModels}; newchat {agentId,allowNewChat}; plancard {agentId,quickAcknowledgement}; builtin {agentId,memory}; fast {agentId,fastMode,ultrafast:true-only}; admin-settings update partial {agentId,access} or {agentId,access:"full",autoApprove} (agentPermissionUpdate, Schema chunk).
} else if (channel == "agent:admin:get-host-settings") {
    let hg_raw = args[0] ?? null;
    let hg_p0 = arg_payload(hg_raw);
    let hg_prec = if (type(hg_p0) == "RECORD") { hg_p0 } else { {} };
    let hg_aid = "local";
    if (type(hg_p0) == "STRING") {
        hg_aid = sanitize_id(hg_p0);
    } else if (type(get(hg_prec, "agentId")) == "STRING") {
        hg_aid = sanitize_id(get(hg_prec, "agentId"));
    }
    if (hg_aid == "") { hg_aid = "local"; }
    let hg_stored = read_own("admin-host-" + hg_aid);
    if (type(hg_stored) != "RECORD") { hg_stored = {}; }
    let hg_ag = {};
    try {
        let hg_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(hg_aid) + " LIMIT 1");
        if (type(hg_rows) == "ARRAY" && len(hg_rows) > 0) { hg_ag = json_parse(get(hg_rows[0], "agent_json") ?? "{}"); }
    } catch (e) { hg_ag = {}; }
    if (type(hg_ag) != "RECORD") { hg_ag = {}; }
    let hg_cu = false;
    if (type(get(hg_stored, "computerUse")) == "BOOLEAN") { hg_cu = get(hg_stored, "computerUse"); } else if (type(get(hg_ag, "computerUse")) == "BOOLEAN") { hg_cu = get(hg_ag, "computerUse"); }
    let hg_aa = false;
    if (type(get(hg_stored, "allowAutomation")) == "BOOLEAN") { hg_aa = get(hg_stored, "allowAutomation"); } else if (type(get(hg_ag, "allowAutomation")) == "BOOLEAN") { hg_aa = get(hg_ag, "allowAutomation"); }
    let hg_busy = null;
    let hg_busy_stored = get(hg_stored, "busyMessageMode");
    if (hg_busy_stored == "queue" || hg_busy_stored == "steer") { hg_busy = hg_busy_stored; }
    let hg_def_busy = "queue";
    let hg_def_busy_stored = get(hg_stored, "defaultBusyMessageMode");
    if (hg_def_busy_stored == "queue" || hg_def_busy_stored == "steer") { hg_def_busy = hg_def_busy_stored; }
    let hg_result = {computerUse: hg_cu, allowAutomation: hg_aa, busyMessageMode: hg_busy, defaultBusyMessageMode: hg_def_busy};
    hg_result
} else if (channel == "agent:admin:update-host-settings") {
    let hu_raw = args[0] ?? null;
    let hu_p0 = arg_payload(hu_raw);
    let hu_prec = if (type(hu_p0) == "RECORD") { hu_p0 } else { {} };
    let hu_aid = "local";
    if (type(hu_p0) == "STRING") {
        hu_aid = sanitize_id(hu_p0);
    } else if (type(get(hu_prec, "agentId")) == "STRING") {
        hu_aid = sanitize_id(get(hu_prec, "agentId"));
    }
    if (hu_aid == "") { hu_aid = "local"; }
    let hu_stored = read_own("admin-host-" + hu_aid);
    if (type(hu_stored) != "RECORD") { hu_stored = {}; }
    let hu_ag = {};
    try {
        let hu_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(hu_aid) + " LIMIT 1");
        if (type(hu_rows) == "ARRAY" && len(hu_rows) > 0) { hu_ag = json_parse(get(hu_rows[0], "agent_json") ?? "{}"); }
    } catch (e) { hu_ag = {}; }
    if (type(hu_ag) != "RECORD") { hu_ag = {}; }
    let hu_cu = false;
    if (type(get(hu_stored, "computerUse")) == "BOOLEAN") { hu_cu = get(hu_stored, "computerUse"); } else if (type(get(hu_ag, "computerUse")) == "BOOLEAN") { hu_cu = get(hu_ag, "computerUse"); }
    if (has(hu_prec, "computerUse")) { hu_cu = get(hu_prec, "computerUse") == true; }
    let hu_aa = false;
    if (type(get(hu_stored, "allowAutomation")) == "BOOLEAN") { hu_aa = get(hu_stored, "allowAutomation"); } else if (type(get(hu_ag, "allowAutomation")) == "BOOLEAN") { hu_aa = get(hu_ag, "allowAutomation"); }
    if (has(hu_prec, "allowAutomation")) { hu_aa = get(hu_prec, "allowAutomation") == true; }
    let hu_busy = null;
    let hu_busy_stored = get(hu_stored, "busyMessageMode");
    if (hu_busy_stored == "queue" || hu_busy_stored == "steer") { hu_busy = hu_busy_stored; }
    if (has(hu_prec, "busyMessageMode")) {
        let hu_busy_new = get(hu_prec, "busyMessageMode");
        if (hu_busy_new == null) { hu_busy = null; } else if (hu_busy_new == "queue" || hu_busy_new == "steer") { hu_busy = hu_busy_new; }
    }
    let hu_def_busy = "queue";
    let hu_def_busy_stored = get(hu_stored, "defaultBusyMessageMode");
    if (hu_def_busy_stored == "queue" || hu_def_busy_stored == "steer") { hu_def_busy = hu_def_busy_stored; }
    if (has(hu_prec, "defaultBusyMessageMode")) {
        let hu_def_new = get(hu_prec, "defaultBusyMessageMode");
        if (hu_def_new == "queue" || hu_def_new == "steer") { hu_def_busy = hu_def_new; }
    }
    let hu_result = {computerUse: hu_cu, allowAutomation: hu_aa, busyMessageMode: hu_busy, defaultBusyMessageMode: hu_def_busy};
    write_own("admin-host-" + hu_aid, hu_result);
    hu_result
} else if (channel == "agent:admin:get-backup-models") {
    let bg_raw = args[0] ?? null;
    let bg_p0 = arg_payload(bg_raw);
    let bg_prec = if (type(bg_p0) == "RECORD") { bg_p0 } else { {} };
    let bg_aid = "local";
    if (type(bg_p0) == "STRING") {
        bg_aid = sanitize_id(bg_p0);
    } else if (type(get(bg_prec, "agentId")) == "STRING") {
        bg_aid = sanitize_id(get(bg_prec, "agentId"));
    }
    if (bg_aid == "") { bg_aid = "local"; }
    let bg_stored = read_own("admin-backup-" + bg_aid);
    if (type(bg_stored) != "RECORD") { bg_stored = {}; }
    let bg_bm = null;
    let bg_bm_raw0 = get(bg_stored, "backupModels");
    if (type(bg_bm_raw0) == "RECORD") {
        let bg_order = [];
        let bg_order_raw = get(bg_bm_raw0, "order");
        if (type(bg_order_raw) == "ARRAY") {
            for (bg_entry in bg_order_raw) {
                if (len(bg_order) < 8 && type(bg_entry) == "RECORD") {
                    let bg_prov = get(bg_entry, "provider");
                    let bg_model = get(bg_entry, "model");
                    if (bg_prov in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"] && type(bg_model) == "STRING" && valid_model_id(bg_model)) {
                        let bg_choice = {provider: bg_prov, model: bg_model};
                        let bg_pai = get(bg_entry, "providerAccountId");
                        let bg_pai_ok = false;
                        if (type(bg_pai) == "STRING") {
                            if (bg_pai == "default") {
                                bg_pai_ok = true;
                            } else if (len(bg_pai) == 17 && slice(bg_pai, 0, 1) == "a") {
                                let bg_hex_ok = true;
                                let bg_idx = 0;
                                for (bg_ch in bg_pai) {
                                    if (bg_idx > 0 && !(bg_ch in "0123456789abcdef")) { bg_hex_ok = false; }
                                    bg_idx = bg_idx + 1;
                                }
                                bg_pai_ok = bg_hex_ok;
                            }
                        }
                        if (bg_pai_ok) { bg_choice.providerAccountId = bg_pai; }
                        let bg_effort = get(bg_entry, "reasoningEffort");
                        if (bg_effort in ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]) { bg_choice.reasoningEffort = bg_effort; }
                        bg_order = push(bg_order, bg_choice);
                    }
                }
            }
        }
        bg_bm = {automatic: get(bg_bm_raw0, "automatic") == true, order: bg_order};
    }
    let bg_ulr = null;
    let bg_ulr_raw = get(bg_stored, "usageLimitReturn");
    if (type(bg_ulr_raw) == "RECORD") {
        let bg_uprov = get(bg_ulr_raw, "provider");
        let bg_umodel = get(bg_ulr_raw, "model");
        let bg_ueffort = get(bg_ulr_raw, "reasoningEffort");
        if (bg_uprov in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"] && type(bg_umodel) == "STRING" && valid_model_id(bg_umodel) && bg_ueffort in ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]) {
            let bg_uent = {provider: bg_uprov, model: bg_umodel, reasoningEffort: bg_ueffort};
            let bg_upai = get(bg_ulr_raw, "providerAccountId");
            let bg_upai_ok = false;
            if (type(bg_upai) == "STRING") {
                if (bg_upai == "default") {
                    bg_upai_ok = true;
                } else if (len(bg_upai) == 17 && slice(bg_upai, 0, 1) == "a") {
                    let bg_uhex_ok = true;
                    let bg_uidx = 0;
                    for (bg_uch in bg_upai) {
                        if (bg_uidx > 0 && !(bg_uch in "0123456789abcdef")) { bg_uhex_ok = false; }
                        bg_uidx = bg_uidx + 1;
                    }
                    bg_upai_ok = bg_uhex_ok;
                }
            }
            if (bg_upai_ok) { bg_uent.providerAccountId = bg_upai; }
            bg_ulr = bg_uent;
        }
    }
    let bg_result = {backupModels: bg_bm, usageLimitReturn: bg_ulr};
    bg_result
} else if (channel == "agent:admin:update-backup-models") {
    let bu_raw = args[0] ?? null;
    let bu_p0 = arg_payload(bu_raw);
    let bu_prec = if (type(bu_p0) == "RECORD") { bu_p0 } else { {} };
    let bu_aid = "local";
    if (type(bu_p0) == "STRING") {
        bu_aid = sanitize_id(bu_p0);
    } else if (type(get(bu_prec, "agentId")) == "STRING") {
        bu_aid = sanitize_id(get(bu_prec, "agentId"));
    }
    if (bu_aid == "") { bu_aid = "local"; }
    let bu_stored = read_own("admin-backup-" + bu_aid);
    if (type(bu_stored) != "RECORD") { bu_stored = {}; }
    let bu_bm = null;
    let bu_bm_raw0 = get(bu_stored, "backupModels");
    if (type(bu_bm_raw0) == "RECORD") {
        let bu_order = [];
        let bu_order_raw = get(bu_bm_raw0, "order");
        if (type(bu_order_raw) == "ARRAY") {
            for (bu_entry in bu_order_raw) {
                if (len(bu_order) < 8 && type(bu_entry) == "RECORD") {
                    let bu_prov = get(bu_entry, "provider");
                    let bu_model = get(bu_entry, "model");
                    if (bu_prov in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"] && type(bu_model) == "STRING" && valid_model_id(bu_model)) {
                        let bu_choice = {provider: bu_prov, model: bu_model};
                        let bu_pai = get(bu_entry, "providerAccountId");
                        let bu_pai_ok = false;
                        if (type(bu_pai) == "STRING") {
                            if (bu_pai == "default") {
                                bu_pai_ok = true;
                            } else if (len(bu_pai) == 17 && slice(bu_pai, 0, 1) == "a") {
                                let bu_hex_ok = true;
                                let bu_idx = 0;
                                for (bu_ch in bu_pai) {
                                    if (bu_idx > 0 && !(bu_ch in "0123456789abcdef")) { bu_hex_ok = false; }
                                    bu_idx = bu_idx + 1;
                                }
                                bu_pai_ok = bu_hex_ok;
                            }
                        }
                        if (bu_pai_ok) { bu_choice.providerAccountId = bu_pai; }
                        let bu_effort = get(bu_entry, "reasoningEffort");
                        if (bu_effort in ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]) { bu_choice.reasoningEffort = bu_effort; }
                        bu_order = push(bu_order, bu_choice);
                    }
                }
            }
        }
        bu_bm = {automatic: get(bu_bm_raw0, "automatic") == true, order: bu_order};
    }
    let bu_ulr = null;
    let bu_ulr_raw0 = get(bu_stored, "usageLimitReturn");
    if (type(bu_ulr_raw0) == "RECORD") {
        let bu_uprov0 = get(bu_ulr_raw0, "provider");
        let bu_umodel0 = get(bu_ulr_raw0, "model");
        let bu_ueffort0 = get(bu_ulr_raw0, "reasoningEffort");
        if (bu_uprov0 in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"] && type(bu_umodel0) == "STRING" && valid_model_id(bu_umodel0) && bu_ueffort0 in ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]) {
            let bu_uent0 = {provider: bu_uprov0, model: bu_umodel0, reasoningEffort: bu_ueffort0};
            let bu_upai0 = get(bu_ulr_raw0, "providerAccountId");
            let bu_upai_ok0 = false;
            if (type(bu_upai0) == "STRING") {
                if (bu_upai0 == "default") {
                    bu_upai_ok0 = true;
                } else if (len(bu_upai0) == 17 && slice(bu_upai0, 0, 1) == "a") {
                    let bu_uhex_ok0 = true;
                    let bu_uidx0 = 0;
                    for (bu_uch0 in bu_upai0) {
                        if (bu_uidx0 > 0 && !(bu_uch0 in "0123456789abcdef")) { bu_uhex_ok0 = false; }
                        bu_uidx0 = bu_uidx0 + 1;
                    }
                    bu_upai_ok0 = bu_uhex_ok0;
                }
            }
            if (bu_upai_ok0) { bu_uent0.providerAccountId = bu_upai0; }
            bu_ulr = bu_uent0;
        }
    }
    if (has(bu_prec, "backupModels")) {
        let bu_new_raw = get(bu_prec, "backupModels");
        if (bu_new_raw == null) {
            bu_bm = null;
        } else if (type(bu_new_raw) == "RECORD") {
            let bu_new_order = [];
            let bu_new_order_raw = get(bu_new_raw, "order");
            if (type(bu_new_order_raw) == "ARRAY") {
                for (bu_nentry in bu_new_order_raw) {
                    if (len(bu_new_order) < 8 && type(bu_nentry) == "RECORD") {
                        let bu_nprov = get(bu_nentry, "provider");
                        let bu_nmodel = get(bu_nentry, "model");
                        if (bu_nprov in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"] && type(bu_nmodel) == "STRING" && valid_model_id(bu_nmodel)) {
                            let bu_nchoice = {provider: bu_nprov, model: bu_nmodel};
                            let bu_npai = get(bu_nentry, "providerAccountId");
                            let bu_npai_ok = false;
                            if (type(bu_npai) == "STRING") {
                                if (bu_npai == "default") {
                                    bu_npai_ok = true;
                                } else if (len(bu_npai) == 17 && slice(bu_npai, 0, 1) == "a") {
                                    let bu_nhex_ok = true;
                                    let bu_nidx = 0;
                                    for (bu_nch in bu_npai) {
                                        if (bu_nidx > 0 && !(bu_nch in "0123456789abcdef")) { bu_nhex_ok = false; }
                                        bu_nidx = bu_nidx + 1;
                                    }
                                    bu_npai_ok = bu_nhex_ok;
                                }
                            }
                            if (bu_npai_ok) { bu_nchoice.providerAccountId = bu_npai; }
                            let bu_neffort = get(bu_nentry, "reasoningEffort");
                            if (bu_neffort in ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]) { bu_nchoice.reasoningEffort = bu_neffort; }
                            bu_new_order = push(bu_new_order, bu_nchoice);
                        }
                    }
                }
            }
            bu_bm = {automatic: get(bu_new_raw, "automatic") == true, order: bu_new_order};
        }
    }
    if (has(bu_prec, "usageLimitReturn")) {
        let bu_new_ulr_raw = get(bu_prec, "usageLimitReturn");
        if (bu_new_ulr_raw == null) {
            bu_ulr = null;
        } else if (type(bu_new_ulr_raw) == "RECORD") {
            let bu_nuprov = get(bu_new_ulr_raw, "provider");
            let bu_numodel = get(bu_new_ulr_raw, "model");
            let bu_nueffort = get(bu_new_ulr_raw, "reasoningEffort");
            if (bu_nuprov in ["codex", "claude", "grok", "opencode", "antigravity", "cursor", "cline", "pi", "muse", "inception", "deepseek", "openrouter", "hermes", "acp", "kimi", "devin", "copilot", "mistral"] && type(bu_numodel) == "STRING" && valid_model_id(bu_numodel) && bu_nueffort in ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]) {
                let bu_nuent = {provider: bu_nuprov, model: bu_numodel, reasoningEffort: bu_nueffort};
                let bu_nupai = get(bu_new_ulr_raw, "providerAccountId");
                let bu_nupai_ok = false;
                if (type(bu_nupai) == "STRING") {
                    if (bu_nupai == "default") {
                        bu_nupai_ok = true;
                    } else if (len(bu_nupai) == 17 && slice(bu_nupai, 0, 1) == "a") {
                        let bu_nuhex_ok = true;
                        let bu_nuidx = 0;
                        for (bu_nuch in bu_nupai) {
                            if (bu_nuidx > 0 && !(bu_nuch in "0123456789abcdef")) { bu_nuhex_ok = false; }
                            bu_nuidx = bu_nuidx + 1;
                        }
                        bu_nupai_ok = bu_nuhex_ok;
                    }
                }
                if (bu_nupai_ok) { bu_nuent.providerAccountId = bu_nupai; }
                bu_ulr = bu_nuent;
            }
        }
    }
    let bu_result = {backupModels: bu_bm, usageLimitReturn: bu_ulr};
    write_own("admin-backup-" + bu_aid, bu_result);
    bu_result
} else if (channel == "agent:admin:get-new-chat") {
    let ng_raw = args[0] ?? null;
    let ng_p0 = arg_payload(ng_raw);
    let ng_prec = if (type(ng_p0) == "RECORD") { ng_p0 } else { {} };
    let ng_aid = "local";
    if (type(ng_p0) == "STRING") {
        ng_aid = sanitize_id(ng_p0);
    } else if (type(get(ng_prec, "agentId")) == "STRING") {
        ng_aid = sanitize_id(get(ng_prec, "agentId"));
    }
    if (ng_aid == "") { ng_aid = "local"; }
    let ng_stored = read_own("admin-newchat-" + ng_aid);
    if (type(ng_stored) != "RECORD") { ng_stored = {}; }
    let ng_val = false;
    if (type(get(ng_stored, "allowNewChat")) == "BOOLEAN") {
        ng_val = get(ng_stored, "allowNewChat");
    } else {
        let ng_ag = {};
        try {
            let ng_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(ng_aid) + " LIMIT 1");
            if (type(ng_rows) == "ARRAY" && len(ng_rows) > 0) { ng_ag = json_parse(get(ng_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { ng_ag = {}; }
        if (type(ng_ag) == "RECORD" && type(get(ng_ag, "allowNewChat")) == "BOOLEAN") { ng_val = get(ng_ag, "allowNewChat"); }
    }
    let ng_result = {allowNewChat: ng_val};
    ng_result
} else if (channel == "agent:admin:update-new-chat") {
    let nu_raw = args[0] ?? null;
    let nu_p0 = arg_payload(nu_raw);
    let nu_prec = if (type(nu_p0) == "RECORD") { nu_p0 } else { {} };
    let nu_aid = "local";
    if (type(nu_p0) == "STRING") {
        nu_aid = sanitize_id(nu_p0);
    } else if (type(get(nu_prec, "agentId")) == "STRING") {
        nu_aid = sanitize_id(get(nu_prec, "agentId"));
    }
    if (nu_aid == "") { nu_aid = "local"; }
    let nu_stored = read_own("admin-newchat-" + nu_aid);
    if (type(nu_stored) != "RECORD") { nu_stored = {}; }
    let nu_val = false;
    if (type(get(nu_stored, "allowNewChat")) == "BOOLEAN") {
        nu_val = get(nu_stored, "allowNewChat");
    } else {
        let nu_ag = {};
        try {
            let nu_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(nu_aid) + " LIMIT 1");
            if (type(nu_rows) == "ARRAY" && len(nu_rows) > 0) { nu_ag = json_parse(get(nu_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { nu_ag = {}; }
        if (type(nu_ag) == "RECORD" && type(get(nu_ag, "allowNewChat")) == "BOOLEAN") { nu_val = get(nu_ag, "allowNewChat"); }
    }
    if (has(nu_prec, "allowNewChat")) { nu_val = get(nu_prec, "allowNewChat") == true; }
    let nu_result = {allowNewChat: nu_val};
    write_own("admin-newchat-" + nu_aid, nu_result);
    nu_result
} else if (channel == "agent:admin:get-plan-card") {
    let plg_raw = args[0] ?? null;
    let plg_p0 = arg_payload(plg_raw);
    let plg_prec = if (type(plg_p0) == "RECORD") { plg_p0 } else { {} };
    let plg_aid = "local";
    if (type(plg_p0) == "STRING") {
        plg_aid = sanitize_id(plg_p0);
    } else if (type(get(plg_prec, "agentId")) == "STRING") {
        plg_aid = sanitize_id(get(plg_prec, "agentId"));
    }
    if (plg_aid == "") { plg_aid = "local"; }
    let plg_stored = read_own("admin-plancard-" + plg_aid);
    if (type(plg_stored) != "RECORD") { plg_stored = {}; }
    let plg_val = false;
    if (type(get(plg_stored, "quickAcknowledgement")) == "BOOLEAN") {
        plg_val = get(plg_stored, "quickAcknowledgement");
    } else {
        let plg_ag = {};
        try {
            let plg_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(plg_aid) + " LIMIT 1");
            if (type(plg_rows) == "ARRAY" && len(plg_rows) > 0) { plg_ag = json_parse(get(plg_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { plg_ag = {}; }
        if (type(plg_ag) == "RECORD" && type(get(plg_ag, "quickAcknowledgement")) == "BOOLEAN") { plg_val = get(plg_ag, "quickAcknowledgement"); }
    }
    let plg_result = {quickAcknowledgement: plg_val};
    plg_result
} else if (channel == "agent:admin:update-plan-card") {
    let plu_raw = args[0] ?? null;
    let plu_p0 = arg_payload(plu_raw);
    let plu_prec = if (type(plu_p0) == "RECORD") { plu_p0 } else { {} };
    let plu_aid = "local";
    if (type(plu_p0) == "STRING") {
        plu_aid = sanitize_id(plu_p0);
    } else if (type(get(plu_prec, "agentId")) == "STRING") {
        plu_aid = sanitize_id(get(plu_prec, "agentId"));
    }
    if (plu_aid == "") { plu_aid = "local"; }
    let plu_stored = read_own("admin-plancard-" + plu_aid);
    if (type(plu_stored) != "RECORD") { plu_stored = {}; }
    let plu_val = false;
    if (type(get(plu_stored, "quickAcknowledgement")) == "BOOLEAN") {
        plu_val = get(plu_stored, "quickAcknowledgement");
    } else {
        let plu_ag = {};
        try {
            let plu_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(plu_aid) + " LIMIT 1");
            if (type(plu_rows) == "ARRAY" && len(plu_rows) > 0) { plu_ag = json_parse(get(plu_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { plu_ag = {}; }
        if (type(plu_ag) == "RECORD" && type(get(plu_ag, "quickAcknowledgement")) == "BOOLEAN") { plu_val = get(plu_ag, "quickAcknowledgement"); }
    }
    if (has(plu_prec, "quickAcknowledgement")) { plu_val = get(plu_prec, "quickAcknowledgement") == true; }
    let plu_result = {quickAcknowledgement: plu_val};
    write_own("admin-plancard-" + plu_aid, plu_result);
    plu_result
} else if (channel == "agent:admin:get-builtin-memory") {
    let mg_raw = args[0] ?? null;
    let mg_p0 = arg_payload(mg_raw);
    let mg_prec = if (type(mg_p0) == "RECORD") { mg_p0 } else { {} };
    let mg_aid = "local";
    if (type(mg_p0) == "STRING") {
        mg_aid = sanitize_id(mg_p0);
    } else if (type(get(mg_prec, "agentId")) == "STRING") {
        mg_aid = sanitize_id(get(mg_prec, "agentId"));
    }
    if (mg_aid == "") { mg_aid = "local"; }
    let mg_stored = read_own("admin-builtin-" + mg_aid);
    if (type(mg_stored) != "RECORD") { mg_stored = {}; }
    let mg_val = false;
    if (type(get(mg_stored, "memory")) == "BOOLEAN") {
        mg_val = get(mg_stored, "memory");
    } else {
        let mg_ag = {};
        try {
            let mg_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(mg_aid) + " LIMIT 1");
            if (type(mg_rows) == "ARRAY" && len(mg_rows) > 0) { mg_ag = json_parse(get(mg_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { mg_ag = {}; }
        if (type(mg_ag) == "RECORD" && type(get(mg_ag, "memory")) == "BOOLEAN") { mg_val = get(mg_ag, "memory"); }
    }
    let mg_result = {memory: mg_val};
    mg_result
} else if (channel == "agent:admin:update-builtin-memory") {
    let mu_raw = args[0] ?? null;
    let mu_p0 = arg_payload(mu_raw);
    let mu_prec = if (type(mu_p0) == "RECORD") { mu_p0 } else { {} };
    let mu_aid = "local";
    if (type(mu_p0) == "STRING") {
        mu_aid = sanitize_id(mu_p0);
    } else if (type(get(mu_prec, "agentId")) == "STRING") {
        mu_aid = sanitize_id(get(mu_prec, "agentId"));
    }
    if (mu_aid == "") { mu_aid = "local"; }
    let mu_stored = read_own("admin-builtin-" + mu_aid);
    if (type(mu_stored) != "RECORD") { mu_stored = {}; }
    let mu_val = false;
    if (type(get(mu_stored, "memory")) == "BOOLEAN") {
        mu_val = get(mu_stored, "memory");
    } else {
        let mu_ag = {};
        try {
            let mu_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(mu_aid) + " LIMIT 1");
            if (type(mu_rows) == "ARRAY" && len(mu_rows) > 0) { mu_ag = json_parse(get(mu_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { mu_ag = {}; }
        if (type(mu_ag) == "RECORD" && type(get(mu_ag, "memory")) == "BOOLEAN") { mu_val = get(mu_ag, "memory"); }
    }
    if (has(mu_prec, "memory")) { mu_val = get(mu_prec, "memory") == true; }
    let mu_result = {memory: mu_val};
    write_own("admin-builtin-" + mu_aid, mu_result);
    mu_result
} else if (channel == "agent:admin:get-fast-mode") {
    let fg_raw = args[0] ?? null;
    let fg_p0 = arg_payload(fg_raw);
    let fg_prec = if (type(fg_p0) == "RECORD") { fg_p0 } else { {} };
    let fg_aid = "local";
    if (type(fg_p0) == "STRING") {
        fg_aid = sanitize_id(fg_p0);
    } else if (type(get(fg_prec, "agentId")) == "STRING") {
        fg_aid = sanitize_id(get(fg_prec, "agentId"));
    }
    if (fg_aid == "") { fg_aid = "local"; }
    let fg_stored = read_own("admin-fastmode-" + fg_aid);
    if (type(fg_stored) != "RECORD") { fg_stored = {}; }
    let fg_fm = null;
    if (type(get(fg_stored, "fastMode")) == "BOOLEAN") {
        fg_fm = get(fg_stored, "fastMode");
    } else if (has(fg_stored, "fastMode") && get(fg_stored, "fastMode") == null) {
        fg_fm = null;
    } else {
        let fg_ag = {};
        try {
            let fg_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(fg_aid) + " LIMIT 1");
            if (type(fg_rows) == "ARRAY" && len(fg_rows) > 0) { fg_ag = json_parse(get(fg_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { fg_ag = {}; }
        if (type(fg_ag) == "RECORD" && type(get(fg_ag, "fastMode")) == "BOOLEAN") { fg_fm = get(fg_ag, "fastMode"); }
    }
    let fg_result = {fastMode: fg_fm};
    if (fg_fm == true && get(fg_stored, "ultrafast") == true) { fg_result.ultrafast = true; }
    fg_result
} else if (channel == "agent:admin:update-fast-mode") {
    let fu_raw = args[0] ?? null;
    let fu_p0 = arg_payload(fu_raw);
    let fu_prec = if (type(fu_p0) == "RECORD") { fu_p0 } else { {} };
    let fu_aid = "local";
    if (type(fu_p0) == "STRING") {
        fu_aid = sanitize_id(fu_p0);
    } else if (type(get(fu_prec, "agentId")) == "STRING") {
        fu_aid = sanitize_id(get(fu_prec, "agentId"));
    }
    if (fu_aid == "") { fu_aid = "local"; }
    let fu_stored = read_own("admin-fastmode-" + fu_aid);
    if (type(fu_stored) != "RECORD") { fu_stored = {}; }
    let fu_fm = null;
    if (type(get(fu_stored, "fastMode")) == "BOOLEAN") {
        fu_fm = get(fu_stored, "fastMode");
    } else if (has(fu_stored, "fastMode") && get(fu_stored, "fastMode") == null) {
        fu_fm = null;
    } else {
        let fu_ag = {};
        try {
            let fu_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(fu_aid) + " LIMIT 1");
            if (type(fu_rows) == "ARRAY" && len(fu_rows) > 0) { fu_ag = json_parse(get(fu_rows[0], "agent_json") ?? "{}"); }
        } catch (e) { fu_ag = {}; }
        if (type(fu_ag) == "RECORD" && type(get(fu_ag, "fastMode")) == "BOOLEAN") { fu_fm = get(fu_ag, "fastMode"); }
    }
    let fu_ultra_stored = get(fu_stored, "ultrafast") == true;
    let fu_ultra = fu_ultra_stored;
    if (has(fu_prec, "fastMode")) {
        let fu_new_raw = get(fu_prec, "fastMode");
        if (fu_new_raw == null) {
            fu_fm = null;
        } else if (type(fu_new_raw) == "BOOLEAN") {
            fu_fm = fu_new_raw;
        }
        fu_ultra = get(fu_prec, "ultrafast") == true;
    }
    if (!(fu_fm == true)) { fu_ultra = false; }
    let fu_write = {fastMode: fu_fm, ultrafast: fu_ultra};
    write_own("admin-fastmode-" + fu_aid, fu_write);
    let fu_result = {fastMode: fu_fm};
    if (fu_fm == true && fu_ultra == true) { fu_result.ultrafast = true; }
    fu_result
} else if (channel == "agent:admin:get-settings") {
    let asg_raw = args[0] ?? null;
    let asg_p0 = arg_payload(asg_raw);
    let asg_prec = if (type(asg_p0) == "RECORD") { asg_p0 } else { {} };
    let asg_aid = "local";
    if (type(asg_p0) == "STRING") {
        asg_aid = sanitize_id(asg_p0);
    } else if (type(get(asg_prec, "agentId")) == "STRING") {
        asg_aid = sanitize_id(get(asg_prec, "agentId"));
    }
    if (asg_aid == "") { asg_aid = "local"; }
    let asg_stored = read_own("admin-settings-" + asg_aid);
    if (type(asg_stored) != "RECORD") { asg_stored = {}; }
    let asg_ag = {};
    try {
        let asg_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(asg_aid) + " LIMIT 1");
        if (type(asg_rows) == "ARRAY" && len(asg_rows) > 0) { asg_ag = json_parse(get(asg_rows[0], "agent_json") ?? "{}"); }
    } catch (e) { asg_ag = {}; }
    if (type(asg_ag) != "RECORD") { asg_ag = {}; }
    let asg_access = "full";
    let asg_access_stored = get(asg_stored, "access");
    let asg_access_ag = get(asg_ag, "access");
    if (asg_access_stored == "full" || asg_access_stored == "workspace") {
        asg_access = asg_access_stored;
    } else if (asg_access_ag == "full" || asg_access_ag == "workspace") {
        asg_access = asg_access_ag;
    }
    let asg_aa = false;
    if (type(get(asg_stored, "autoApprove")) == "BOOLEAN") { asg_aa = get(asg_stored, "autoApprove"); } else if (type(get(asg_ag, "autoApprove")) == "BOOLEAN") { asg_aa = get(asg_ag, "autoApprove"); }
    let asg_aal = false;
    if (type(get(asg_stored, "autoApproveLocked")) == "BOOLEAN") { asg_aal = get(asg_stored, "autoApproveLocked"); } else if (type(get(asg_ag, "autoApproveLocked")) == "BOOLEAN") { asg_aal = get(asg_ag, "autoApproveLocked"); }
    let asg_result = {access: asg_access, autoApprove: asg_aa, autoApproveLocked: asg_aal};
    asg_result
} else if (channel == "agent:admin:update-settings") {
    let asu_raw = args[0] ?? null;
    let asu_p0 = arg_payload(asu_raw);
    let asu_prec = if (type(asu_p0) == "RECORD") { asu_p0 } else { {} };
    let asu_aid = "local";
    if (type(asu_p0) == "STRING") {
        asu_aid = sanitize_id(asu_p0);
    } else if (type(get(asu_prec, "agentId")) == "STRING") {
        asu_aid = sanitize_id(get(asu_prec, "agentId"));
    }
    if (asu_aid == "") { asu_aid = "local"; }
    let asu_stored = read_own("admin-settings-" + asu_aid);
    if (type(asu_stored) != "RECORD") { asu_stored = {}; }
    let asu_ag = {};
    try {
        let asu_rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents WHERE agent_id = " + sql_str(asu_aid) + " LIMIT 1");
        if (type(asu_rows) == "ARRAY" && len(asu_rows) > 0) { asu_ag = json_parse(get(asu_rows[0], "agent_json") ?? "{}"); }
    } catch (e) { asu_ag = {}; }
    if (type(asu_ag) != "RECORD") { asu_ag = {}; }
    let asu_access = "full";
    let asu_access_stored = get(asu_stored, "access");
    let asu_access_ag = get(asu_ag, "access");
    if (asu_access_stored == "full" || asu_access_stored == "workspace") {
        asu_access = asu_access_stored;
    } else if (asu_access_ag == "full" || asu_access_ag == "workspace") {
        asu_access = asu_access_ag;
    }
    if (has(asu_prec, "access")) {
        let asu_access_new = get(asu_prec, "access");
        if (asu_access_new == "full" || asu_access_new == "workspace") { asu_access = asu_access_new; }
    }
    let asu_aa = false;
    if (type(get(asu_stored, "autoApprove")) == "BOOLEAN") { asu_aa = get(asu_stored, "autoApprove"); } else if (type(get(asu_ag, "autoApprove")) == "BOOLEAN") { asu_aa = get(asu_ag, "autoApprove"); }
    if (has(asu_prec, "autoApprove")) { asu_aa = get(asu_prec, "autoApprove") == true; }
    let asu_aal = false;
    if (type(get(asu_stored, "autoApproveLocked")) == "BOOLEAN") { asu_aal = get(asu_stored, "autoApproveLocked"); } else if (type(get(asu_ag, "autoApproveLocked")) == "BOOLEAN") { asu_aal = get(asu_ag, "autoApproveLocked"); }
    if (has(asu_prec, "autoApproveLocked")) { asu_aal = get(asu_prec, "autoApproveLocked") == true; }
    let asu_result = {access: asu_access, autoApprove: asu_aa, autoApproveLocked: asu_aal};
    write_own("admin-settings-" + asu_aid, asu_result);
    asu_result
// ===== C: agent:admin:get-agent-defaults / update-agent-defaults / set-agent-default-choice =====
// Guards: decodeAgentDefaultsOverview L2789-2813, isAgentDefaults L2677-2679 + AGENT_DEFAULT_KEYS L2658-2662, isPlanStartAfterMs L2674-2676 (null or int%1000==0, 5000..2147483647), isAutomationRunsPerHour L2671-2673 (int 1..10000), decodeOwnFlag L2785-2788 (bool|null), isBusyMessageMode L1528-1531. Defaults DEFAULT_AGENT_DEFAULTS L2663-2670.
// Renderer payloads (ServerSettingsModal): update = single-field partials ({busyMessageMode},{[setting]:on},{planStartAfterMs},{automationRunsPerHour},{commitCoAuthor}); set-choice {agentIds,setting,choice} with choice default|on|off (agentDefaultChoiceValues, Schema chunk: busy on=steer off=queue default=null).
} else if (channel == "agent:admin:get-agent-defaults") {
    let dg_stored = read_own("agent-defaults");
    if (type(dg_stored) != "RECORD") { dg_stored = {}; }
    let dg_def_raw = get(dg_stored, "defaults");
    let dg_def_rec = if (type(dg_def_raw) == "RECORD") { dg_def_raw } else { {} };
    let dg_d_aa = false;
    if (type(get(dg_def_rec, "allowAutomation")) == "BOOLEAN") { dg_d_aa = get(dg_def_rec, "allowAutomation"); }
    let dg_d_nc = false;
    if (type(get(dg_def_rec, "allowNewChat")) == "BOOLEAN") { dg_d_nc = get(dg_def_rec, "allowNewChat"); }
    let dg_d_qa = false;
    if (type(get(dg_def_rec, "quickAcknowledgement")) == "BOOLEAN") { dg_d_qa = get(dg_def_rec, "quickAcknowledgement"); }
    let dg_plan_raw = get(dg_def_rec, "planStartAfterMs");
    let dg_plan = 10000;
    if (dg_plan_raw == null && has(dg_def_rec, "planStartAfterMs")) {
        dg_plan = null;
    } else if (type(dg_plan_raw) == "INTEGER" && dg_plan_raw % 1000 == 0 && dg_plan_raw >= 5000 && dg_plan_raw <= 2147483647) {
        dg_plan = dg_plan_raw;
    }
    let dg_runs_raw = get(dg_def_rec, "automationRunsPerHour");
    let dg_runs = 30;
    if (type(dg_runs_raw) == "INTEGER" && dg_runs_raw >= 1 && dg_runs_raw <= 10000) { dg_runs = dg_runs_raw; }
    let dg_commit = true;
    if (type(get(dg_def_rec, "commitCoAuthor")) == "BOOLEAN") { dg_commit = get(dg_def_rec, "commitCoAuthor"); }
    let dg_busy = "queue";
    let dg_busy_raw = get(dg_stored, "busyMessageMode");
    if (dg_busy_raw == "queue" || dg_busy_raw == "steer") { dg_busy = dg_busy_raw; }
    let dg_defaults = {allowAutomation: dg_d_aa, allowNewChat: dg_d_nc, quickAcknowledgement: dg_d_qa, planStartAfterMs: dg_plan, automationRunsPerHour: dg_runs, commitCoAuthor: dg_commit};
    let dg_map = {};
    let dg_map_raw = get(dg_stored, "agents");
    if (type(dg_map_raw) == "RECORD") {
        for (dg_mkey in dg_map_raw) {
            let dg_skey = sanitize_id(dg_mkey);
            let dg_en_rec = get(dg_map_raw, dg_mkey);
            if (dg_skey != "" && type(dg_en_rec) == "RECORD") {
                let dg_e_aa = null;
                if (type(get(dg_en_rec, "allowAutomation")) == "BOOLEAN") { dg_e_aa = get(dg_en_rec, "allowAutomation"); }
                let dg_e_nc = null;
                if (type(get(dg_en_rec, "allowNewChat")) == "BOOLEAN") { dg_e_nc = get(dg_en_rec, "allowNewChat"); }
                let dg_e_qa = null;
                if (type(get(dg_en_rec, "quickAcknowledgement")) == "BOOLEAN") { dg_e_qa = get(dg_en_rec, "quickAcknowledgement"); }
                let dg_e_busy_raw = get(dg_en_rec, "busyMessageMode");
                let dg_e_busy = null;
                if (dg_e_busy_raw == "queue" || dg_e_busy_raw == "steer") { dg_e_busy = dg_e_busy_raw; }
                dg_map[dg_skey] = {allowAutomation: dg_e_aa, allowNewChat: dg_e_nc, quickAcknowledgement: dg_e_qa, busyMessageMode: dg_e_busy};
            }
        }
    }
    let dg_agents = [];
    let dg_rows = [];
    try { dg_rows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents ORDER BY sort_order"); } catch (e) { dg_rows = []; }
    if (type(dg_rows) == "ARRAY") {
        for (dg_row in dg_rows) {
            let dg_raw_id = if (type(dg_row) == "RECORD") { get(dg_row, "agent_id") } else { null };
            let dg_entry_id = "";
            let dg_skip = true;
            if (type(dg_raw_id) == "STRING" && len(dg_raw_id) > 0 && len(dg_raw_id) <= 128) {
                dg_entry_id = dg_raw_id;
                dg_skip = false;
            } else if (type(dg_raw_id) == "STRING") {
                let dg_san = sanitize_id(dg_raw_id);
                if (dg_san != "") { dg_entry_id = slice(dg_san, 0, 128); dg_skip = false; }
            }
            if (!dg_skip) {
                let dg_key = sanitize_id(dg_entry_id);
                let dg_own_raw = get(dg_map, dg_key);
                let dg_own = if (type(dg_own_raw) == "RECORD") { dg_own_raw } else { {} };
                let dg_o_aa = null;
                if (type(get(dg_own, "allowAutomation")) == "BOOLEAN") { dg_o_aa = get(dg_own, "allowAutomation"); }
                let dg_o_nc = null;
                if (type(get(dg_own, "allowNewChat")) == "BOOLEAN") { dg_o_nc = get(dg_own, "allowNewChat"); }
                let dg_o_qa = null;
                if (type(get(dg_own, "quickAcknowledgement")) == "BOOLEAN") { dg_o_qa = get(dg_own, "quickAcknowledgement"); }
                let dg_o_busy_raw = get(dg_own, "busyMessageMode");
                let dg_o_busy = null;
                if (dg_o_busy_raw == "queue" || dg_o_busy_raw == "steer") { dg_o_busy = dg_o_busy_raw; }
                dg_agents = push(dg_agents, {agentId: dg_entry_id, allowAutomation: dg_o_aa, allowNewChat: dg_o_nc, quickAcknowledgement: dg_o_qa, busyMessageMode: dg_o_busy});
            }
        }
    }
    let dg_overview = {defaults: dg_defaults, busyMessageMode: dg_busy, agents: dg_agents};
    dg_overview
} else if (channel == "agent:admin:update-agent-defaults") {
    let du_raw = args[0] ?? null;
    let du_p0 = arg_payload(du_raw);
    let du_prec = if (type(du_p0) == "RECORD") { du_p0 } else { {} };
    let du_stored = read_own("agent-defaults");
    if (type(du_stored) != "RECORD") { du_stored = {}; }
    let du_def_raw = get(du_stored, "defaults");
    let du_def_rec = if (type(du_def_raw) == "RECORD") { du_def_raw } else { {} };
    let du_d_aa = false;
    if (type(get(du_def_rec, "allowAutomation")) == "BOOLEAN") { du_d_aa = get(du_def_rec, "allowAutomation"); }
    let du_d_nc = false;
    if (type(get(du_def_rec, "allowNewChat")) == "BOOLEAN") { du_d_nc = get(du_def_rec, "allowNewChat"); }
    let du_d_qa = false;
    if (type(get(du_def_rec, "quickAcknowledgement")) == "BOOLEAN") { du_d_qa = get(du_def_rec, "quickAcknowledgement"); }
    let du_plan_raw = get(du_def_rec, "planStartAfterMs");
    let du_plan = 10000;
    if (du_plan_raw == null && has(du_def_rec, "planStartAfterMs")) {
        du_plan = null;
    } else if (type(du_plan_raw) == "INTEGER" && du_plan_raw % 1000 == 0 && du_plan_raw >= 5000 && du_plan_raw <= 2147483647) {
        du_plan = du_plan_raw;
    }
    let du_runs_raw = get(du_def_rec, "automationRunsPerHour");
    let du_runs = 30;
    if (type(du_runs_raw) == "INTEGER" && du_runs_raw >= 1 && du_runs_raw <= 10000) { du_runs = du_runs_raw; }
    let du_commit = true;
    if (type(get(du_def_rec, "commitCoAuthor")) == "BOOLEAN") { du_commit = get(du_def_rec, "commitCoAuthor"); }
    let du_busy = "queue";
    let du_busy_raw = get(du_stored, "busyMessageMode");
    if (du_busy_raw == "queue" || du_busy_raw == "steer") { du_busy = du_busy_raw; }
    let du_map = {};
    let du_map_raw = get(du_stored, "agents");
    if (type(du_map_raw) == "RECORD") {
        for (du_mkey in du_map_raw) {
            let du_skey = sanitize_id(du_mkey);
            let du_en_rec = get(du_map_raw, du_mkey);
            if (du_skey != "" && type(du_en_rec) == "RECORD") {
                let du_e_aa = null;
                if (type(get(du_en_rec, "allowAutomation")) == "BOOLEAN") { du_e_aa = get(du_en_rec, "allowAutomation"); }
                let du_e_nc = null;
                if (type(get(du_en_rec, "allowNewChat")) == "BOOLEAN") { du_e_nc = get(du_en_rec, "allowNewChat"); }
                let du_e_qa = null;
                if (type(get(du_en_rec, "quickAcknowledgement")) == "BOOLEAN") { du_e_qa = get(du_en_rec, "quickAcknowledgement"); }
                let du_e_busy_raw = get(du_en_rec, "busyMessageMode");
                let du_e_busy = null;
                if (du_e_busy_raw == "queue" || du_e_busy_raw == "steer") { du_e_busy = du_e_busy_raw; }
                du_map[du_skey] = {allowAutomation: du_e_aa, allowNewChat: du_e_nc, quickAcknowledgement: du_e_qa, busyMessageMode: du_e_busy};
            }
        }
    }
    let du_src0 = get(du_prec, "defaults");
    let du_src = du_prec;
    if (type(du_src0) == "RECORD") { du_src = merge(du_src0, du_prec); }
    if (has(du_src, "allowAutomation")) { du_d_aa = get(du_src, "allowAutomation") == true; }
    if (has(du_src, "allowNewChat")) { du_d_nc = get(du_src, "allowNewChat") == true; }
    if (has(du_src, "quickAcknowledgement")) { du_d_qa = get(du_src, "quickAcknowledgement") == true; }
    if (has(du_src, "planStartAfterMs")) {
        let du_new_plan = get(du_src, "planStartAfterMs");
        if (du_new_plan == null) {
            du_plan = null;
        } else if (type(du_new_plan) == "INTEGER" && du_new_plan % 1000 == 0 && du_new_plan >= 5000 && du_new_plan <= 2147483647) {
            du_plan = du_new_plan;
        }
    }
    if (has(du_src, "automationRunsPerHour")) {
        let du_new_runs = get(du_src, "automationRunsPerHour");
        if (type(du_new_runs) == "INTEGER" && du_new_runs >= 1 && du_new_runs <= 10000) { du_runs = du_new_runs; }
    }
    if (has(du_src, "commitCoAuthor")) { du_commit = get(du_src, "commitCoAuthor") == true; }
    if (has(du_src, "busyMessageMode")) {
        let du_new_busy = get(du_src, "busyMessageMode");
        if (du_new_busy == "queue" || du_new_busy == "steer") { du_busy = du_new_busy; }
    }
    let du_defaults = {allowAutomation: du_d_aa, allowNewChat: du_d_nc, quickAcknowledgement: du_d_qa, planStartAfterMs: du_plan, automationRunsPerHour: du_runs, commitCoAuthor: du_commit};
    let du_write = {defaults: du_defaults, busyMessageMode: du_busy, agents: du_map};
    write_own("agent-defaults", du_write);
    let du_agents = [];
    let du_rows = [];
    try { du_rows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents ORDER BY sort_order"); } catch (e) { du_rows = []; }
    if (type(du_rows) == "ARRAY") {
        for (du_row in du_rows) {
            let du_raw_id = if (type(du_row) == "RECORD") { get(du_row, "agent_id") } else { null };
            let du_entry_id = "";
            let du_skip = true;
            if (type(du_raw_id) == "STRING" && len(du_raw_id) > 0 && len(du_raw_id) <= 128) {
                du_entry_id = du_raw_id;
                du_skip = false;
            } else if (type(du_raw_id) == "STRING") {
                let du_san = sanitize_id(du_raw_id);
                if (du_san != "") { du_entry_id = slice(du_san, 0, 128); du_skip = false; }
            }
            if (!du_skip) {
                let du_key = sanitize_id(du_entry_id);
                let du_own_raw = get(du_map, du_key);
                let du_own = if (type(du_own_raw) == "RECORD") { du_own_raw } else { {} };
                let du_o_aa = null;
                if (type(get(du_own, "allowAutomation")) == "BOOLEAN") { du_o_aa = get(du_own, "allowAutomation"); }
                let du_o_nc = null;
                if (type(get(du_own, "allowNewChat")) == "BOOLEAN") { du_o_nc = get(du_own, "allowNewChat"); }
                let du_o_qa = null;
                if (type(get(du_own, "quickAcknowledgement")) == "BOOLEAN") { du_o_qa = get(du_own, "quickAcknowledgement"); }
                let du_o_busy_raw = get(du_own, "busyMessageMode");
                let du_o_busy = null;
                if (du_o_busy_raw == "queue" || du_o_busy_raw == "steer") { du_o_busy = du_o_busy_raw; }
                du_agents = push(du_agents, {agentId: du_entry_id, allowAutomation: du_o_aa, allowNewChat: du_o_nc, quickAcknowledgement: du_o_qa, busyMessageMode: du_o_busy});
            }
        }
    }
    let du_overview = {defaults: du_defaults, busyMessageMode: du_busy, agents: du_agents};
    du_overview
} else if (channel == "agent:admin:set-agent-default-choice") {
    let dc_raw = args[0] ?? null;
    let dc_p0 = arg_payload(dc_raw);
    let dc_prec = if (type(dc_p0) == "RECORD") { dc_p0 } else { {} };
    let dc_stored = read_own("agent-defaults");
    if (type(dc_stored) != "RECORD") { dc_stored = {}; }
    let dc_def_raw = get(dc_stored, "defaults");
    let dc_def_rec = if (type(dc_def_raw) == "RECORD") { dc_def_raw } else { {} };
    let dc_d_aa = false;
    if (type(get(dc_def_rec, "allowAutomation")) == "BOOLEAN") { dc_d_aa = get(dc_def_rec, "allowAutomation"); }
    let dc_d_nc = false;
    if (type(get(dc_def_rec, "allowNewChat")) == "BOOLEAN") { dc_d_nc = get(dc_def_rec, "allowNewChat"); }
    let dc_d_qa = false;
    if (type(get(dc_def_rec, "quickAcknowledgement")) == "BOOLEAN") { dc_d_qa = get(dc_def_rec, "quickAcknowledgement"); }
    let dc_plan_raw = get(dc_def_rec, "planStartAfterMs");
    let dc_plan = 10000;
    if (dc_plan_raw == null && has(dc_def_rec, "planStartAfterMs")) {
        dc_plan = null;
    } else if (type(dc_plan_raw) == "INTEGER" && dc_plan_raw % 1000 == 0 && dc_plan_raw >= 5000 && dc_plan_raw <= 2147483647) {
        dc_plan = dc_plan_raw;
    }
    let dc_runs_raw = get(dc_def_rec, "automationRunsPerHour");
    let dc_runs = 30;
    if (type(dc_runs_raw) == "INTEGER" && dc_runs_raw >= 1 && dc_runs_raw <= 10000) { dc_runs = dc_runs_raw; }
    let dc_commit = true;
    if (type(get(dc_def_rec, "commitCoAuthor")) == "BOOLEAN") { dc_commit = get(dc_def_rec, "commitCoAuthor"); }
    let dc_busy = "queue";
    let dc_busy_raw = get(dc_stored, "busyMessageMode");
    if (dc_busy_raw == "queue" || dc_busy_raw == "steer") { dc_busy = dc_busy_raw; }
    let dc_defaults = {allowAutomation: dc_d_aa, allowNewChat: dc_d_nc, quickAcknowledgement: dc_d_qa, planStartAfterMs: dc_plan, automationRunsPerHour: dc_runs, commitCoAuthor: dc_commit};
    let dc_map = {};
    let dc_map_raw = get(dc_stored, "agents");
    if (type(dc_map_raw) == "RECORD") {
        for (dc_mkey in dc_map_raw) {
            let dc_skey = sanitize_id(dc_mkey);
            let dc_en_rec = get(dc_map_raw, dc_mkey);
            if (dc_skey != "" && type(dc_en_rec) == "RECORD") {
                let dc_e_aa = null;
                if (type(get(dc_en_rec, "allowAutomation")) == "BOOLEAN") { dc_e_aa = get(dc_en_rec, "allowAutomation"); }
                let dc_e_nc = null;
                if (type(get(dc_en_rec, "allowNewChat")) == "BOOLEAN") { dc_e_nc = get(dc_en_rec, "allowNewChat"); }
                let dc_e_qa = null;
                if (type(get(dc_en_rec, "quickAcknowledgement")) == "BOOLEAN") { dc_e_qa = get(dc_en_rec, "quickAcknowledgement"); }
                let dc_e_busy_raw = get(dc_en_rec, "busyMessageMode");
                let dc_e_busy = null;
                if (dc_e_busy_raw == "queue" || dc_e_busy_raw == "steer") { dc_e_busy = dc_e_busy_raw; }
                dc_map[dc_skey] = {allowAutomation: dc_e_aa, allowNewChat: dc_e_nc, quickAcknowledgement: dc_e_qa, busyMessageMode: dc_e_busy};
            }
        }
    }
    let dc_setting = get(dc_prec, "setting");
    let dc_choice = get(dc_prec, "choice");
    let dc_ids_raw = get(dc_prec, "agentIds");
    if (!(type(dc_ids_raw) == "ARRAY")) {
        dc_ids_raw = [];
        if (type(get(dc_prec, "agentId")) == "STRING") { dc_ids_raw = [get(dc_prec, "agentId")]; }
    }
    let dc_apply_busy = false;
    let dc_busy_val = null;
    let dc_apply_flag = false;
    let dc_flag_val = null;
    if (dc_setting == "busyMessageMode") {
        if (dc_choice == "default" || dc_choice == null) {
            dc_apply_busy = true;
            dc_busy_val = null;
        } else if (dc_choice == "on" || dc_choice == "steer") {
            dc_apply_busy = true;
            dc_busy_val = "steer";
        } else if (dc_choice == "off" || dc_choice == "queue") {
            dc_apply_busy = true;
            dc_busy_val = "queue";
        }
    } else if (dc_setting == "allowAutomation" || dc_setting == "allowNewChat" || dc_setting == "quickAcknowledgement") {
        if (dc_choice == "default" || dc_choice == null) {
            dc_apply_flag = true;
            dc_flag_val = null;
        } else if (dc_choice == "on") {
            dc_apply_flag = true;
            dc_flag_val = true;
        } else if (dc_choice == "off") {
            dc_apply_flag = true;
            dc_flag_val = false;
        } else if (type(dc_choice) == "BOOLEAN") {
            dc_apply_flag = true;
            dc_flag_val = dc_choice;
        }
    }
    if (dc_apply_busy || dc_apply_flag) {
        for (dc_id_raw in dc_ids_raw) {
            if (type(dc_id_raw) == "STRING") {
                let dc_sid = sanitize_id(dc_id_raw);
                if (dc_sid != "") {
                    let dc_cur_raw = get(dc_map, dc_sid);
                    let dc_cur = if (type(dc_cur_raw) == "RECORD") { dc_cur_raw } else { {allowAutomation: null, allowNewChat: null, quickAcknowledgement: null, busyMessageMode: null} };
                    if (dc_apply_busy) {
                        dc_cur.busyMessageMode = dc_busy_val;
                    } else {
                        dc_cur[dc_setting] = dc_flag_val;
                    }
                    dc_map[dc_sid] = dc_cur;
                }
            }
        }
    }
    let dc_write = {defaults: dc_defaults, busyMessageMode: dc_busy, agents: dc_map};
    write_own("agent-defaults", dc_write);
    let dc_agents = [];
    let dc_rows = [];
    try { dc_rows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents ORDER BY sort_order"); } catch (e) { dc_rows = []; }
    if (type(dc_rows) == "ARRAY") {
        for (dc_row in dc_rows) {
            let dc_raw_id = if (type(dc_row) == "RECORD") { get(dc_row, "agent_id") } else { null };
            let dc_entry_id = "";
            let dc_skip = true;
            if (type(dc_raw_id) == "STRING" && len(dc_raw_id) > 0 && len(dc_raw_id) <= 128) {
                dc_entry_id = dc_raw_id;
                dc_skip = false;
            } else if (type(dc_raw_id) == "STRING") {
                let dc_san = sanitize_id(dc_raw_id);
                if (dc_san != "") { dc_entry_id = slice(dc_san, 0, 128); dc_skip = false; }
            }
            if (!dc_skip) {
                let dc_key = sanitize_id(dc_entry_id);
                let dc_own_raw = get(dc_map, dc_key);
                let dc_own = if (type(dc_own_raw) == "RECORD") { dc_own_raw } else { {} };
                let dc_o_aa = null;
                if (type(get(dc_own, "allowAutomation")) == "BOOLEAN") { dc_o_aa = get(dc_own, "allowAutomation"); }
                let dc_o_nc = null;
                if (type(get(dc_own, "allowNewChat")) == "BOOLEAN") { dc_o_nc = get(dc_own, "allowNewChat"); }
                let dc_o_qa = null;
                if (type(get(dc_own, "quickAcknowledgement")) == "BOOLEAN") { dc_o_qa = get(dc_own, "quickAcknowledgement"); }
                let dc_o_busy_raw = get(dc_own, "busyMessageMode");
                let dc_o_busy = null;
                if (dc_o_busy_raw == "queue" || dc_o_busy_raw == "steer") { dc_o_busy = dc_o_busy_raw; }
                dc_agents = push(dc_agents, {agentId: dc_entry_id, allowAutomation: dc_o_aa, allowNewChat: dc_o_nc, quickAcknowledgement: dc_o_qa, busyMessageMode: dc_o_busy});
            }
        }
    }
    let dc_overview = {defaults: dc_defaults, busyMessageMode: dc_busy, agents: dc_agents};
    dc_overview
} else if (channel == "agent:admin:preview-template") {
    {error: "agent:admin:preview-template not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:publish-template") {
    {error: "agent:admin:publish-template not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:unpublish-template") {
    {error: "agent:admin:unpublish-template not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:add-marketplace-agent") {
    {error: "agent:admin:add-marketplace-agent not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:add-template-agent") {
    {error: "agent:admin:add-template-agent not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:install-skill") {
    {error: "agent:admin:install-skill not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:uninstall-skill") {
    {error: "agent:admin:uninstall-skill not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:set-skill-enabled") {
    {error: "agent:admin:set-skill-enabled not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:read-github-skills") {
    {error: "agent:admin:read-github-skills not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:delete-library-skills") {
    {error: "agent:admin:delete-library-skills not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:list-skills") {
    let scoped = args[0] ?? {};
    let entries = [];
    try { entries = photon.fs.list(CFG + "local-skills"); } catch (e) { entries = []; }
    filter(map(entries, fn(en) { let nm = get(en, "name") ?? ""; {skillId: nm, slug: nm, name: nm, installedVersion: 1, availableVersion: 1, state: "installed", enabled: true}; }), fn(s) { len(get(s, "skillId")) > 0 })
} else if (channel == "agent:admin:list-library-skills") {
    let entries = [];
    try { entries = photon.fs.list(CFG + "local-skills"); } catch (e) { entries = []; }
    filter(map(entries, fn(en) { let nm = get(en, "name") ?? ""; {id: nm, name: nm, description: "", agentIds: []}; }), fn(s) { len(get(s, "id")) > 0 })
} else if (channel == "browser:send-live-view-input") {
    let raw = args[0] ?? {};
    photon.browser.live_input(json_stringify(raw));
    null
} else if (channel == "agent:tasks:list-archived") {
    {tasks: [], hasMore: false}
} else if (channel == "agent:tasks:read") {
    let scoped = args[0] ?? {};
    let p = scoped.payload ?? {};
    let agent_id = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    if (agent_id == "") {
        {error: "agent:tasks:read requires agentId"}
    } else {
        let task_id = if (type(p) == "RECORD" && is_string(get(p, "taskId"))) { sanitize_id(get(p, "taskId")) } else { "" };
        let task_rows = if (task_id == "") { [] } else { photon.sqlite.query(DB, "SELECT t.thread_id, t.active_turn_id, t.last_event_sequence FROM projection_threads t JOIN projection_agent_threads at ON at.thread_id = t.thread_id WHERE at.agent_id = '" + agent_id + "' AND COALESCE(at.legacy_task_id, at.thread_id) = '" + task_id + "' AND at.archived_at IS NULL LIMIT 1") };
        let trows = if (len(task_rows) > 0) { task_rows } else { photon.sqlite.query(DB, "SELECT thread_id, active_turn_id, last_event_sequence FROM projection_threads WHERE agent_id = '" + agent_id + "' ORDER BY (thread_id = 'openbot-thread-' || '" + agent_id + "') DESC LIMIT 1") };
        let thread_id = "";
        let active_turn = null;
        let revision = 0;
        if (len(trows) > 0) {
            thread_id = trows[0].thread_id ?? "";
            active_turn = if ((trows[0].active_turn_id ?? "") == "") { null } else { trows[0].active_turn_id };
            revision = trows[0].last_event_sequence ?? 0;
        }
        let rows = photon.sqlite.query(DB, "SELECT message_id, message_json FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id) + " ORDER BY group_start DESC, group_first DESC, group_id DESC, turn_rank DESC, created_at DESC, ordinal DESC, message_id DESC LIMIT 50");
        let msgs = map(reverse(rows), fn(r) { let m = json_parse(r.message_json ?? "{}"); if (type(get(m, "trace")) == "RECORD") { if (!has(get(m, "trace"), "steps")) { m.trace.steps = []; } if (!has(get(m, "trace"), "endedAt")) { m.trace.endedAt = null; } } m });
        {
            agentId: agent_id,
            threadId: if (thread_id == "") { null } else { thread_id },
            activeTurnId: active_turn,
            revision: revision,
            messages: msgs
        }
    }
} else if (channel == "agent:tasks:read-page") {
    let scoped = args[0] ?? {};
    let p = scoped.payload ?? {};
    let agent_id = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    if (agent_id == "") {
        {error: "agent:tasks:read-page requires agentId"}
    } else {
        let task_id = if (type(p) == "RECORD" && is_string(get(p, "taskId"))) { sanitize_id(get(p, "taskId")) } else { "" };
        let task_rows = if (task_id == "") { [] } else { photon.sqlite.query(DB, "SELECT t.thread_id, t.active_turn_id, t.last_event_sequence FROM projection_threads t JOIN projection_agent_threads at ON at.thread_id = t.thread_id WHERE at.agent_id = '" + agent_id + "' AND COALESCE(at.legacy_task_id, at.thread_id) = '" + task_id + "' AND at.archived_at IS NULL LIMIT 1") };
        let trows = if (len(task_rows) > 0) { task_rows } else { photon.sqlite.query(DB, "SELECT thread_id, active_turn_id, last_event_sequence FROM projection_threads WHERE agent_id = '" + agent_id + "' ORDER BY (thread_id = 'openbot-thread-' || '" + agent_id + "') DESC LIMIT 1") };
        let thread_id = "";
        let active_turn = null;
        let revision = 0;
        if (len(trows) > 0) {
            thread_id = trows[0].thread_id ?? "";
            active_turn = if ((trows[0].active_turn_id ?? "") == "") { null } else { trows[0].active_turn_id };
            revision = trows[0].last_event_sequence ?? 0;
        }
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id));
        let total = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        let rows = photon.sqlite.query(DB, "SELECT message_id, message_json FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id) + " ORDER BY group_start DESC, group_first DESC, group_id DESC, turn_rank DESC, created_at DESC, ordinal DESC, message_id DESC LIMIT 50");
        let msgs = map(reverse(rows), fn(r) { let m = json_parse(r.message_json ?? "{}"); if (type(get(m, "trace")) == "RECORD") { if (!has(get(m, "trace"), "steps")) { m.trace.steps = []; } if (!has(get(m, "trace"), "endedAt")) { m.trace.endedAt = null; } } m });
        {
            conversation: {
                agentId: agent_id,
                threadId: if (thread_id == "") { null } else { thread_id },
                activeTurnId: active_turn,
                revision: revision,
                messages: msgs
            },
            hasOlder: total > len(msgs)
        }
    }
} else if (channel == "agent:tasks:read-around") {
    let scoped = args[0] ?? {};
    let p = scoped.payload ?? {};
    let agent_id = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    if (agent_id == "") {
        {error: "agent:tasks:read-around requires agentId"}
    } else {
        let task_id = if (type(p) == "RECORD" && is_string(get(p, "taskId"))) { sanitize_id(get(p, "taskId")) } else { "" };
        let task_rows = if (task_id == "") { [] } else { photon.sqlite.query(DB, "SELECT t.thread_id, t.active_turn_id, t.last_event_sequence FROM projection_threads t JOIN projection_agent_threads at ON at.thread_id = t.thread_id WHERE at.agent_id = '" + agent_id + "' AND COALESCE(at.legacy_task_id, at.thread_id) = '" + task_id + "' AND at.archived_at IS NULL LIMIT 1") };
        let trows = if (len(task_rows) > 0) { task_rows } else { photon.sqlite.query(DB, "SELECT thread_id, active_turn_id, last_event_sequence FROM projection_threads WHERE agent_id = '" + agent_id + "' ORDER BY (thread_id = 'openbot-thread-' || '" + agent_id + "') DESC LIMIT 1") };
        let thread_id = "";
        let active_turn = null;
        let revision = 0;
        if (len(trows) > 0) {
            thread_id = trows[0].thread_id ?? "";
            active_turn = if ((trows[0].active_turn_id ?? "") == "") { null } else { trows[0].active_turn_id };
            revision = trows[0].last_event_sequence ?? 0;
        }
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id));
        let total = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        let rows = photon.sqlite.query(DB, "SELECT message_id, message_json FROM projection_thread_messages WHERE thread_id = " + sql_str(thread_id) + " ORDER BY group_start DESC, group_first DESC, group_id DESC, turn_rank DESC, created_at DESC, ordinal DESC, message_id DESC LIMIT 50");
        let msgs = map(reverse(rows), fn(r) { let m = json_parse(r.message_json ?? "{}"); if (type(get(m, "trace")) == "RECORD") { if (!has(get(m, "trace"), "steps")) { m.trace.steps = []; } if (!has(get(m, "trace"), "endedAt")) { m.trace.endedAt = null; } } m });
        {
            conversation: {
                agentId: agent_id,
                threadId: if (thread_id == "") { null } else { thread_id },
                activeTurnId: active_turn,
                revision: revision,
                messages: msgs
            },
            hasOlder: total > len(msgs),
            hasNewer: false
        }
    }
} else if (channel == "agent:tasks:start") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let text_raw = get(prec, "text");
    let text = if (is_string(text_raw)) { text_raw } else { "" };
    let attach = get(prec, "attachmentDraftIds") ?? [];
    let client_raw = get(prec, "clientMessageId");
    let client = if (is_string(client_raw) && sanitize_id(client_raw) != "") { sanitize_id(client_raw) } else { null };
    let tk_fit = fn(t) { if (len(t) > 120) { slice(t, 0, 119) + "…" } else { t } };
    let title = "";
    for (ln in split(text, "\n")) { if (title == "" && trim(ln) != "") { title = tk_fit(trim(ln)); } }
    let tk_err = "";
    if (aid == "") { tk_err = "agent:tasks:start requires agentId"; }
    if (tk_err == "" && title == "") { tk_err = "agent:tasks:start requires text"; }
    if (tk_err == "" && is_array(attach) && len(attach) > 0) { tk_err = "agent:tasks:start with attachment drafts not available in the Photon port (text only)"; }
    if (tk_err == "") {
        let arows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents WHERE agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(arows) == 0) { tk_err = "agent:tasks:start unknown agent: " + aid; }
    }
    if (tk_err == "") {
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND archived_at IS NULL");
        let open_n = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        if (open_n >= 50) { tk_err = "agent:tasks:start thread limit reached (50 open tasks)"; }
    }
    seed_random(now_ms());
    let tid = "openbot-thread-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let evid = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let cmd = "agent-thread:" + tid;
    let seq = 0;
    if (tk_err == "") {
        try {
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'agent-thread',?3,'agent-thread.created',strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [evid, cmd, tid, json_stringify({agentId: aid, origin: "user"})]);
            let srows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(evid) + " LIMIT 1");
            seq = if (len(srows) > 0) { srows[0].s ?? 0 } else { 0 };
            photon.openbot.db_write("INSERT INTO projection_threads(thread_id,agent_id,title,active_turn_id,created_at,updated_at,last_event_sequence) VALUES (?1,?2,?3,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [tid, aid, title, seq]);
            photon.openbot.db_write("INSERT INTO projection_agent_threads(thread_id,agent_id,legacy_task_id,origin,title,title_source,outcome,error,created_at,updated_at,archived_at,last_event_sequence,routine_id) VALUES (?1,?2,NULL,'user',?3,'auto',NULL,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),NULL,?4,NULL)", [tid, aid, title, seq]);
            photon.openbot.db_write("INSERT INTO orchestration_command_receipts(command_id,accepted_at,first_sequence,last_sequence,result_json) VALUES (?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?2,?2,'null')", [cmd, seq]);
        } catch (e) { tk_err = "agent:tasks:start write failed in the Photon port"; }
    }
    if (tk_err != "") {
        {error: tk_err}
    } else {
        let send_err = "";
        let replay_tid = "";
        try {
            let receipt = photon.openbot.send_to_task(aid, tid, text, client);
            let rt = get(receipt, "taskId") ?? null;
            if (is_string(rt) && rt != "" && rt != tid) { replay_tid = sanitize_id(rt); }
        } catch (e) { send_err = "agent:tasks:start could not queue the first message (photon.openbot.send_to_task host pending)"; }
        if (send_err != "" || replay_tid != "") {
            // Electron discard(task) on send failure / replay-to-existing-task:
            let drop_tid = if (replay_tid != "") { tid } else { tid };
            try {
                photon.openbot.db_write("DELETE FROM orchestration_command_receipts WHERE command_id = ?1", ["agent-thread:" + drop_tid]);
                photon.openbot.db_write("DELETE FROM orchestration_events WHERE command_id = ?1", ["agent-thread:" + drop_tid]);
                photon.openbot.db_write("DELETE FROM projection_threads WHERE thread_id = ?1", [drop_tid]);
            } catch (e) { send_err = "agent:tasks:start failed and discard cleanup failed"; }
            if (send_err != "") {
                {error: send_err}
            } else {
                // replayed to an earlier task with the same clientMessageId: return it
                let use_tid = replay_tid;
                let trows = photon.sqlite.query(DB, "SELECT t.thread_id, t.agent_id, t.title, t.origin, t.outcome, t.error, t.created_at, t.updated_at, t.archived_at, t.branch_source_thread_id, t.branch_source_message_id, t.branch_through_message_id, t.routine_id, th.active_turn_id FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.thread_id = " + sql_str(use_tid) + " LIMIT 1");
                let qrows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id, d.created_at AS created_at, m.text AS msg_text FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND json_extract(m.message_json, '$.taskId') = " + sql_str(use_tid) + " AND d.status = 'queued' ORDER BY d.created_at ASC, d.delivery_id ASC");
                let qmsgs = [];
                for (qr in qrows) { qmsgs = push(qmsgs, {deliveryId: qr.delivery_id, text: slice(qr.msg_text ?? "", 0, 500), createdAt: qr.created_at}); }
                let trow = trows[0];
                let st = if (trow.archived_at != null) { "closed" } else if ((trow.active_turn_id ?? "") != "") { "running" } else if (len(qmsgs) > 0) { "queued" } else { "idle" };
                {id: use_tid, agentId: aid, threadId: use_tid, origin: trow.origin, title: tk_fit(trow.title), state: st, outcome: trow.outcome ?? null, hold: null, activeTurnId: if ((trow.active_turn_id ?? "") == "" || trow.archived_at != null) { null } else { trow.active_turn_id }, progress: null, error: if (trow.outcome == "failed") { trow.error ?? null } else { null }, queuedMessages: qmsgs, createdAt: trow.created_at, updatedAt: trow.updated_at, closedAt: trow.archived_at ?? null, branch: null, routineId: trow.routine_id ?? null}
            }
        } else {
            let trows = photon.sqlite.query(DB, "SELECT t.thread_id, t.agent_id, t.title, t.origin, t.outcome, t.error, t.created_at, t.updated_at, t.archived_at, t.branch_source_thread_id, t.branch_source_message_id, t.branch_through_message_id, t.routine_id, th.active_turn_id FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.thread_id = " + sql_str(tid) + " LIMIT 1");
            let qrows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id, d.created_at AS created_at, m.text AS msg_text FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND json_extract(m.message_json, '$.taskId') = " + sql_str(tid) + " AND d.status = 'queued' ORDER BY d.created_at ASC, d.delivery_id ASC");
            let qmsgs = [];
            for (qr in qrows) { qmsgs = push(qmsgs, {deliveryId: qr.delivery_id, text: slice(qr.msg_text ?? "", 0, 500), createdAt: qr.created_at}); }
            let trow = trows[0];
            let st = if (trow.archived_at != null) { "closed" } else if ((trow.active_turn_id ?? "") != "") { "running" } else if (len(qmsgs) > 0) { "queued" } else { "idle" };
            {id: tid, agentId: aid, threadId: tid, origin: trow.origin, title: tk_fit(trow.title), state: st, outcome: trow.outcome ?? null, hold: null, activeTurnId: if ((trow.active_turn_id ?? "") == "" || trow.archived_at != null) { null } else { trow.active_turn_id }, progress: null, error: if (trow.outcome == "failed") { trow.error ?? null } else { null }, queuedMessages: qmsgs, createdAt: trow.created_at, updatedAt: trow.updated_at, closedAt: trow.archived_at ?? null, branch: null, routineId: trow.routine_id ?? null}
        }
    }
// @@ agent:tasks:run-queued-message  REPLACE honest stub (main.as:6305-6306)
// Electron: AgentService.runQueuedMessageAsTask = tasks.create(agentId,
//   delivery.text, "user") + MailboxStore.moveToTask (rewrite mailbox
//   message taskId, persist event mailbox.task-assigned on aggregate
//   mailbox/mailbox, prune older mailbox events/receipts) + remove the
//   delivery's thread message from the home snapshot.
// ASSUMES A2 host claim routing by mailbox taskId (see report §6): with the
//   current daemon the moved delivery would be claimed against the home
//   thread and fail lookup (delivery stays queued, engine logs).
// Payload (parseRunQueuedMessageAsTask): {agentId, deliveryId}.
} else if (channel == "agent:tasks:run-queued-message") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let did = sanitize_id(get(prec, "deliveryId") ?? "");
    let tk_fit = fn(t) { if (len(t) > 120) { slice(t, 0, 119) + "…" } else { t } };
    let tk_err = "";
    if (aid == "" || did == "") { tk_err = "agent:tasks:run-queued-message requires agentId and deliveryId"; }
    let drows = if (tk_err == "") { photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id, d.message_id AS message_id, d.status AS status, d.recipient_agent_id AS recipient, json_extract(d.delivery_json, '$.planContinuation.queued') AS planq, m.text AS msg_text, m.message_json AS message_json FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.delivery_id = " + sql_str(did) + " LIMIT 1") } else { [] };
    let drow = if (len(drows) > 0) { drows[0] } else { null };
    let mid = "";
    let mtext = "";
    if (tk_err == "" && drow == null) { tk_err = "agent:tasks:run-queued-message queued message unavailable"; }
    if (tk_err == "") {
        if (drow.recipient != aid || drow.status != "queued" || (drow.planq ?? 0) == 1) { tk_err = "agent:tasks:run-queued-message queued message unavailable"; }
    }
    if (tk_err == "") {
        let mj = json_parse(drow.message_json ?? "{}");
        let sender = get(mj, "sender") ?? {};
        let skind = get(sender, "kind") ?? "";
        mid = drow.message_id ?? "";
        mtext = drow.msg_text ?? "";
        if (skind != "user" || has(mj, "channelId") || has(mj, "messaging") || has(mj, "taskId")) { tk_err = "agent:tasks:run-queued-message queued message cannot move to a task"; }
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_deliveries WHERE message_id = " + sql_str(mid));
        let dcnt = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        if (tk_err == "" && dcnt != 1) { tk_err = "agent:tasks:run-queued-message queued message cannot move to a task"; }
    }
    let title = "";
    for (ln in split(mtext, "\n")) { if (title == "" && trim(ln) != "") { title = tk_fit(trim(ln)); } }
    if (tk_err == "" && title == "") { tk_err = "agent:tasks:run-queued-message queued message text required for a title"; }
    let home = "";
    if (tk_err == "") {
        let arows = photon.sqlite.query(DB, "SELECT agent_id, thread_id, json_extract(agent_json, '$.threadId') AS jtid FROM projection_agents WHERE agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(arows) == 0) { tk_err = "agent:tasks:run-queued-message unknown agent: " + aid; } else {
            let h0 = arows[0].thread_id ?? "";
            let h1 = arows[0].jtid ?? "";
            home = if (h0 != "") { h0 } else if (h1 != "") { h1 } else { "openbot-thread-" + aid };
        }
    }
    if (tk_err == "") {
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND archived_at IS NULL");
        let open_n = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        if (open_n >= 50) { tk_err = "agent:tasks:run-queued-message thread limit reached (50 open tasks)"; }
    }
    seed_random(now_ms());
    let tid = "openbot-thread-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let evid = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let cmd = "agent-thread:" + tid;
    if (tk_err == "") {
        try {
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'agent-thread',?3,'agent-thread.created',strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [evid, cmd, tid, json_stringify({agentId: aid, origin: "user"})]);
            let srows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(evid) + " LIMIT 1");
            let seq = if (len(srows) > 0) { srows[0].s ?? 0 } else { 0 };
            photon.openbot.db_write("INSERT INTO projection_threads(thread_id,agent_id,title,active_turn_id,created_at,updated_at,last_event_sequence) VALUES (?1,?2,?3,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [tid, aid, title, seq]);
            photon.openbot.db_write("INSERT INTO projection_agent_threads(thread_id,agent_id,legacy_task_id,origin,title,title_source,outcome,error,created_at,updated_at,archived_at,last_event_sequence,routine_id) VALUES (?1,?2,NULL,'user',?3,'auto',NULL,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),NULL,?4,NULL)", [tid, aid, title, seq]);
            photon.openbot.db_write("INSERT INTO orchestration_command_receipts(command_id,accepted_at,first_sequence,last_sequence,result_json) VALUES (?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?2,?2,'null')", [cmd, seq]);
            let counts = photon.sqlite.query(DB, "SELECT (SELECT COUNT(*) FROM projection_mailbox_messages) AS m, (SELECT COUNT(*) FROM projection_deliveries) AS d");
            let mc = counts[0].m ?? 0;
            let dc = counts[0].d ?? 0;
            let mevid = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
            let mcmd = "mailbox:task-assigned:" + did;
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'mailbox','mailbox','mailbox.task-assigned',strftime('%Y-%m-%dT%H:%M:%fZ','now'),?3)", [mevid, mcmd, json_stringify({messages: mc, deliveries: dc})]);
            let mrows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(mevid) + " LIMIT 1");
            let mseq = if (len(mrows) > 0) { mrows[0].s ?? 0 } else { 0 };
            photon.openbot.db_write("DELETE FROM orchestration_command_receipts WHERE command_id IN (SELECT command_id FROM orchestration_events WHERE aggregate_type = 'mailbox' AND aggregate_id = 'mailbox' AND sequence < ?1)", [mseq]);
            photon.openbot.db_write("DELETE FROM orchestration_events WHERE aggregate_type = 'mailbox' AND aggregate_id = 'mailbox' AND sequence < ?1", [mseq]);
            photon.openbot.db_write("UPDATE projection_mailbox_messages SET message_json = json_set(message_json, '$.taskId', ?1), last_event_sequence = ?2 WHERE message_id = ?3", [tid, mseq, mid]);
            let prows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_queue_state WHERE paused = 1 AND agent_id <> '__mailbox__'");
            let plist = ["__mailbox__"];
            for (pr in prows) { plist = push(plist, pr.agent_id); }
            photon.openbot.db_write("DELETE FROM projection_queue_state WHERE agent_id NOT IN (SELECT value FROM json_each(?1))", [json_stringify(plist)]);
            photon.openbot.db_write("INSERT INTO projection_queue_state(agent_id,paused,metadata_json,last_event_sequence) VALUES ('__mailbox__',0,'{}',?1) ON CONFLICT(agent_id) DO UPDATE SET paused = excluded.paused, metadata_json = excluded.metadata_json, last_event_sequence = excluded.last_event_sequence WHERE projection_queue_state.paused IS NOT excluded.paused OR projection_queue_state.metadata_json IS NOT excluded.metadata_json", [mseq]);
            for (pr in prows) {
                photon.openbot.db_write("INSERT INTO projection_queue_state(agent_id,paused,metadata_json,last_event_sequence) VALUES (?1,1,'{}',?2) ON CONFLICT(agent_id) DO UPDATE SET paused = excluded.paused, metadata_json = excluded.metadata_json, last_event_sequence = excluded.last_event_sequence WHERE projection_queue_state.paused IS NOT excluded.paused OR projection_queue_state.metadata_json IS NOT excluded.metadata_json", [pr.agent_id, mseq]);
            }
            photon.openbot.db_write("DELETE FROM projection_thread_messages WHERE thread_id = ?1 AND message_id = ?2", [home, did]);
            photon.openbot.db_write("DELETE FROM projection_attachments WHERE owner_kind = 'thread-message' AND owner_id = ?1", [home + ":" + did]);
            photon.openbot.db_write("INSERT INTO orchestration_command_receipts(command_id,accepted_at,first_sequence,last_sequence,result_json) VALUES (?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?2,?2,'null')", [mcmd, mseq]);
        } catch (e) { tk_err = "agent:tasks:run-queued-message write failed in the Photon port"; }
    }
    if (tk_err != "") {
        {error: tk_err}
    } else {
        let trows = photon.sqlite.query(DB, "SELECT t.thread_id, t.agent_id, t.title, t.origin, t.outcome, t.error, t.created_at, t.updated_at, t.archived_at, t.branch_source_thread_id, t.branch_source_message_id, t.branch_through_message_id, t.routine_id, th.active_turn_id FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.thread_id = " + sql_str(tid) + " LIMIT 1");
        let qrows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id, d.created_at AS created_at, m.text AS msg_text FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND json_extract(m.message_json, '$.taskId') = " + sql_str(tid) + " AND d.status = 'queued' ORDER BY d.created_at ASC, d.delivery_id ASC");
        let qmsgs = [];
        for (qr in qrows) { qmsgs = push(qmsgs, {deliveryId: qr.delivery_id, text: slice(qr.msg_text ?? "", 0, 500), createdAt: qr.created_at}); }
        let trow = trows[0];
        let st = if (trow.archived_at != null) { "closed" } else if ((trow.active_turn_id ?? "") != "") { "running" } else if (len(qmsgs) > 0) { "queued" } else { "idle" };
        {id: tid, agentId: aid, threadId: tid, origin: trow.origin, title: tk_fit(trow.title), state: st, outcome: trow.outcome ?? null, hold: null, activeTurnId: if ((trow.active_turn_id ?? "") == "" || trow.archived_at != null) { null } else { trow.active_turn_id }, progress: null, error: if (trow.outcome == "failed") { trow.error ?? null } else { null }, queuedMessages: qmsgs, createdAt: trow.created_at, updatedAt: trow.updated_at, closedAt: trow.archived_at ?? null, branch: null, routineId: trow.routine_id ?? null}
    }
// @@ agent:tasks:branch  REPLACE honest stub (main.as:6307-6308)
// Electron: AgentTasks.#branch + AgentThreadStore.branchSource/branch:
//   source = home thread (taskId null) or task thread; message must be a
//   completed assistant message with group_start; copies every message with
//   (group_start,group_first,group_id) <= chosen group tuple, fresh ids,
//   replyTo remapped, delivery/reaction(s) stripped; dispatch events
//   agent-thread.branched + thread.branched under command
//   agent-thread-branch:<agentId>:<requestId> (idempotent via receipt).
//   Branch title: home -> taskTitle(last user text) or "Branch"; task ->
//   branchTitle(sourceTitle minus trailing " #N" when auto-branch, titles).
// Subset deviations: attachment FILES are not staged-copied (attachment
//   rows/objects copied, paths shared with source); writes are sequential
//   db_write calls (slow on very long threads). Group cols: source values
//   copied with group_first recomputed (earliest-created member's new
//   ordinal) and single-message group_id remapped — proven equal to
//   Electron whole-thread refresh on a 1099-message lab branch.
// Payload (parseBranchAgentTask): {agentId, taskId|null, messageId, requestId}.
} else if (channel == "agent:tasks:branch") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let mid = sanitize_id(get(prec, "messageId") ?? "");
    let req_raw = get(prec, "requestId");
    let req = if (is_string(req_raw)) { sanitize_id(req_raw) } else { "" };
    let task_raw = get(prec, "taskId");
    let src_task_id = if (task_raw == null) { null } else if (is_string(task_raw)) { sanitize_id(task_raw) } else { "!" };
    let tk_fit = fn(t) { if (len(t) > 120) { slice(t, 0, 119) + "…" } else { t } };
    let tk_err = "";
    if (aid == "" || mid == "") { tk_err = "agent:tasks:branch requires agentId and messageId"; }
    if (tk_err == "" && req == "") { tk_err = "agent:tasks:branch requires requestId"; }
    if (tk_err == "" && src_task_id == "!") { tk_err = "agent:tasks:branch invalid taskId"; }
    if (tk_err == "" && src_task_id != null && src_task_id == "") { tk_err = "agent:tasks:branch invalid taskId"; }
    let home = "";
    if (tk_err == "") {
        let arows = photon.sqlite.query(DB, "SELECT agent_id, thread_id, json_extract(agent_json, '$.threadId') AS jtid FROM projection_agents WHERE agent_id = " + sql_str(aid) + " LIMIT 1");
        if (len(arows) == 0) { tk_err = "agent:tasks:branch unknown agent: " + aid; } else {
            let h0 = arows[0].thread_id ?? "";
            let h1 = arows[0].jtid ?? "";
            home = if (h0 != "") { h0 } else if (h1 != "") { h1 } else { "openbot-thread-" + aid };
        }
    }
    let bcmd = "agent-thread-branch:" + aid + ":" + req;
    let existing_tid = "";
    if (tk_err == "") {
        let rrows = photon.sqlite.query(DB, "SELECT result_json FROM orchestration_command_receipts WHERE command_id = " + sql_str(bcmd) + " LIMIT 1");
        if (len(rrows) > 0) {
            let res = json_parse(rrows[0].result_json ?? "{}");
            let rt = get(res, "threadId") ?? "";
            if (is_string(rt) && rt != "") {
                let erows = photon.sqlite.query(DB, "SELECT thread_id FROM projection_agent_threads WHERE thread_id = " + sql_str(sanitize_id(rt)) + " AND agent_id = " + sql_str(aid) + " LIMIT 1");
                if (len(erows) > 0) { existing_tid = sanitize_id(rt); } else { tk_err = "agent:tasks:branch requestId already used for a deleted branch"; }
            }
        }
    }
    let src_thread = home;
    let src_title = null;
    let src_is_home = true;
    if (tk_err == "" && existing_tid == "" && src_task_id != null) {
        let trows = photon.sqlite.query(DB, "SELECT thread_id, agent_id, title, title_source, branch_source_thread_id FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND (legacy_task_id = " + sql_str(src_task_id) + " OR (legacy_task_id IS NULL AND thread_id = " + sql_str(src_task_id) + ")) LIMIT 1");
        if (len(trows) == 0) { tk_err = "agent:tasks:branch source task not found"; } else {
            src_thread = trows[0].thread_id;
            src_is_home = false;
            let stitle = trows[0].title ?? "";
            if ((trows[0].branch_source_thread_id ?? null) != null && trows[0].title_source == "auto") {
                let cut = -1;
                let idx = 0;
                for (ch in stitle) {
                    if (ch == "#" && idx > 0 && slice(stitle, idx - 1, 1) == " ") { cut = idx - 1; }
                    idx = idx + 1;
                }
                if (cut >= 0) {
                    let suf = slice(stitle, cut + 2, len(stitle) - cut - 2);
                    let digits_ok = len(suf) >= 1 && len(suf) <= 4;
                    for (ch in suf) { if (!contains("0123456789", ch)) { digits_ok = false; } }
                    if (digits_ok) { stitle = slice(stitle, 0, cut); }
                }
            }
            src_title = stitle;
        }
    }
    if (tk_err == "" && existing_tid == "") {
        let throws = photon.sqlite.query(DB, "SELECT active_turn_id FROM projection_threads WHERE thread_id = " + sql_str(src_thread) + " LIMIT 1");
        let aturn = if (len(throws) > 0) { throws[0].active_turn_id ?? null } else { null };
        if (aturn != null && aturn != "") { tk_err = "agent:tasks:branch source is busy"; }
        if (tk_err == "" && !src_is_home) {
            let lrows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND json_extract(m.message_json, '$.taskId') = " + sql_str(src_task_id) + " AND d.status IN ('starting', 'running') LIMIT 1");
            if (len(lrows) > 0) { tk_err = "agent:tasks:branch source is busy"; }
        }
    }
    if (tk_err == "") {
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND archived_at IS NULL");
        let open_n = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        if (open_n >= 50) { tk_err = "agent:tasks:branch thread limit reached (50 open tasks)"; }
    }
    let srows = [];
    let chosen = null;
    if (tk_err == "" && existing_tid == "") {
        let chrows = photon.sqlite.query(DB, "SELECT message_id, group_start, group_first, group_id FROM projection_thread_messages WHERE thread_id = " + sql_str(src_thread) + " AND message_id = " + sql_str(mid) + " AND author = 'assistant' AND status <> 'streaming' AND group_start IS NOT NULL LIMIT 1");
        if (len(chrows) == 0) { tk_err = "agent:tasks:branch message not found"; } else {
            chosen = chrows[0];
            srows = photon.sqlite.query(DB, "SELECT message_id, turn_id, author, status, item_type, created_at, message_json, group_start, group_first, group_id, turn_rank FROM projection_thread_messages WHERE thread_id = " + sql_str(src_thread) + " AND (group_start, group_first, group_id) <= (" + sql_str(chosen.group_start) + ", " + str(chosen.group_first ?? 0) + ", " + sql_str(chosen.group_id) + ") ORDER BY ordinal ASC, message_id ASC");
            if (len(srows) == 0) { tk_err = "agent:tasks:branch message not found"; }
        }
    }
    let btitle = "";
    if (tk_err == "" && existing_tid == "") {
        if (src_title == null) {
            let last_user_text = "";
            for (sr in srows) {
                let mj0 = json_parse(sr.message_json ?? "{}");
                if ((sr.author ?? "") == "user") { last_user_text = get(mj0, "text") ?? ""; }
            }
            for (ln in split(last_user_text, "\n")) { if (btitle == "" && trim(ln) != "") { btitle = tk_fit(trim(ln)); } }
            if (btitle == "") { btitle = "Branch"; }
        } else {
            let room = 114;
            let prefix = if (len(src_title) > room) { slice(src_title, 0, room - 1) + "… #" } else { src_title + " #" };
            let lastn = 1;
            let trows2 = photon.sqlite.query(DB, "SELECT title FROM projection_agent_threads WHERE agent_id = " + sql_str(aid));
            for (tr in trows2) {
                let tt = tr.title ?? "";
                if (starts_with(tt, prefix)) {
                    let suf = slice(tt, len(prefix), len(tt) - len(prefix));
                    let digits_ok = len(suf) >= 1 && len(suf) <= 4;
                    for (ch in suf) { if (!contains("0123456789", ch)) { digits_ok = false; } }
                    if (digits_ok) {
                        let n = 0;
                        for (ch in suf) { n = n * 10 + (index_of("0123456789", ch) ?? 0); }
                        if (n > lastn) { lastn = n; }
                    }
                }
            }
            btitle = prefix + str(lastn + 1);
        }
    }
    seed_random(now_ms());
    let tid = "openbot-thread-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let tk_started = false;
    if (tk_err == "" && existing_tid == "") {
        tk_started = true;
        try {
            let idmap = {};
            let copies = [];
            let first_ord = {};
            let best_created = {};
            let sidx = 0;
            for (sr in srows) {
                let oid = sr.message_id ?? "";
                let nid = "msg-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
                idmap[oid] = nid;
                let gid0 = sr.group_id ?? "";
                let created0 = sr.created_at ?? "";
                if (!has(first_ord, gid0) || created0 < (best_created[gid0] ?? "")) {
                    best_created[gid0] = created0;
                    first_ord[gid0] = sidx;
                }
                sidx = sidx + 1;
            }
            sidx = 0;
            for (sr in srows) {
                let mj = json_parse(sr.message_json ?? "{}");
                let cp = {};
                for (k in mj) {
                    if (!(k == "delivery" || k == "reaction" || k == "reactions" || k == "replyToMessageId")) { cp[k] = get(mj, k); }
                }
                cp["id"] = get(idmap, sr.message_id ?? "") ?? (sr.message_id ?? "");
                let rt0 = get(mj, "replyToMessageId");
                if (is_string(rt0) && has(idmap, rt0)) { cp["replyToMessageId"] = get(idmap, rt0); }
                copies = push(copies, cp);
                sidx = sidx + 1;
            }
            let snap = {agentId: aid, threadId: tid, activeTurnId: null, revision: 0, messages: copies};
            let ev_a = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
            let ev_b = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'agent-thread',?3,'agent-thread.branched',strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [ev_a, bcmd, tid, json_stringify({agentId: aid, origin: "user", sourceThreadId: src_thread, sourceMessageId: mid})]);
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'thread',?3,'thread.branched',strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [ev_b, bcmd, tid, json_stringify({detail: {sourceThreadId: src_thread, sourceMessageId: mid}, snapshot: snap, recovery: {turnProviderSessionIds: {}}})]);
            let sarows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(ev_a) + " LIMIT 1");
            let sbrows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(ev_b) + " LIMIT 1");
            let seq_a = if (len(sarows) > 0) { sarows[0].s ?? 0 } else { 0 };
            let seq_b = if (len(sbrows) > 0) { sbrows[0].s ?? 0 } else { 0 };
            photon.openbot.db_write("INSERT INTO projection_threads(thread_id,agent_id,title,active_turn_id,created_at,updated_at,last_event_sequence) VALUES (?1,?2,?3,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [tid, aid, btitle, seq_b]);
            sidx = 0;
            for (sr in srows) {
                let cp2 = copies[sidx];
                let turn0 = sr.turn_id ?? null;
                let is_single = turn0 == null || turn0 == "";
                let ngid = if (is_single) { "message:" + (cp2.id ?? "") } else { sr.group_id ?? "" };
                let gfirst = if (is_single) { sidx } else { get(first_ord, sr.group_id ?? "") ?? sidx };
                photon.openbot.db_write("INSERT INTO projection_thread_messages(thread_id,message_id,turn_id,author,status,item_type,created_at,ordinal,message_json,last_event_sequence,group_start,group_first,group_id,turn_rank) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)", [tid, cp2.id, turn0, sr.author, sr.status, sr.item_type, sr.created_at, sidx, json_stringify(cp2), seq_b, sr.group_start, gfirst, ngid, sr.turn_rank]);
                let arows2 = photon.sqlite.query(DB, "SELECT attachment_id, name, metadata_json, created_at FROM projection_attachments WHERE owner_kind = 'thread-message' AND owner_id = " + sql_str(src_thread + ":" + (sr.message_id ?? "")) + " ORDER BY attachment_id ASC");
                let aj = 0;
                for (ar2 in arows2) {
                    photon.openbot.db_write("INSERT INTO projection_attachments(attachment_id,owner_kind,owner_id,name,path,metadata_json,created_at,last_event_sequence) VALUES (?1,'thread-message',?2,?3,'',?4,?5,?6)", [tid + ":" + (cp2.id ?? "") + ":" + str(aj), tid + ":" + (cp2.id ?? ""), ar2.name, ar2.metadata_json, ar2.created_at, seq_b]);
                    aj = aj + 1;
                }
                sidx = sidx + 1;
            }
            let lrows = photon.sqlite.query(DB, "SELECT message_id FROM projection_thread_messages WHERE thread_id = " + sql_str(tid) + " ORDER BY group_start DESC, group_first DESC, group_id DESC, turn_rank DESC, created_at DESC, ordinal DESC, message_id DESC LIMIT 1");
            let through_id = if (len(lrows) > 0) { lrows[0].message_id ?? "" } else { "" };
            if (through_id == "") { tk_err = "agent:tasks:branch needs at least one message"; }
            if (tk_err == "") {
                photon.openbot.db_write("INSERT INTO projection_agent_threads(thread_id,agent_id,legacy_task_id,origin,title,title_source,outcome,error,created_at,updated_at,archived_at,last_event_sequence,branch_source_thread_id,branch_source_message_id,branch_through_message_id) VALUES (?1,?2,NULL,'user',?3,'auto',NULL,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),NULL,?4,?5,?6,?7)", [tid, aid, btitle, seq_a, src_thread, mid, through_id]);
                photon.openbot.db_write("INSERT INTO orchestration_command_receipts(command_id,accepted_at,first_sequence,last_sequence,result_json) VALUES (?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?2,?3,?4)", [bcmd, seq_a, seq_b, json_stringify({threadId: tid})]);
            }
        } catch (e) { tk_err = "agent:tasks:branch write failed in the Photon port"; }
    }
    if (tk_err != "" && existing_tid == "" && tk_started) {
        try {
            photon.openbot.db_write("DELETE FROM orchestration_command_receipts WHERE command_id = ?1", [bcmd]);
            photon.openbot.db_write("DELETE FROM orchestration_events WHERE command_id = ?1", [bcmd]);
            photon.openbot.db_write("DELETE FROM projection_threads WHERE thread_id = ?1", [tid]);
        } catch (e) { tk_err = tk_err; }
        {error: tk_err}
    } else {
        let use_tid = if (existing_tid != "") { existing_tid } else { tid };
        let trows = photon.sqlite.query(DB, "SELECT t.thread_id, t.agent_id, t.title, t.origin, t.outcome, t.error, t.created_at, t.updated_at, t.archived_at, t.branch_source_thread_id, t.branch_source_message_id, t.branch_through_message_id, t.routine_id, th.active_turn_id FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.thread_id = " + sql_str(use_tid) + " LIMIT 1");
        let qrows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id, d.created_at AS created_at, m.text AS msg_text FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND json_extract(m.message_json, '$.taskId') = " + sql_str(use_tid) + " AND d.status = 'queued' ORDER BY d.created_at ASC, d.delivery_id ASC");
        let qmsgs = [];
        for (qr in qrows) { qmsgs = push(qmsgs, {deliveryId: qr.delivery_id, text: slice(qr.msg_text ?? "", 0, 500), createdAt: qr.created_at}); }
        let trow = trows[0];
        let branch_obj = null;
        if ((trow.branch_source_thread_id ?? null) != null) {
            let src_tid2 = trow.branch_source_thread_id;
            if (src_tid2 == home) {
                branch_obj = {sourceTaskId: null, sourceTitle: null, sourceMessageId: trow.branch_source_message_id, throughMessageId: trow.branch_through_message_id};
            } else {
                let srows2 = photon.sqlite.query(DB, "SELECT thread_id, title, COALESCE(legacy_task_id, thread_id) AS task_id FROM projection_agent_threads WHERE thread_id = " + sql_str(src_tid2) + " LIMIT 1");
                if (len(srows2) > 0) {
                    branch_obj = {sourceTaskId: srows2[0].task_id, sourceTitle: tk_fit(srows2[0].title ?? ""), sourceMessageId: trow.branch_source_message_id, throughMessageId: trow.branch_through_message_id};
                } else {
                    branch_obj = {sourceTaskId: src_tid2, sourceTitle: null, sourceMessageId: trow.branch_source_message_id, throughMessageId: trow.branch_through_message_id};
                }
            }
        }
        let st = if (trow.archived_at != null) { "closed" } else if ((trow.active_turn_id ?? "") != "") { "running" } else if (len(qmsgs) > 0) { "queued" } else { "idle" };
        {id: use_tid, agentId: aid, threadId: use_tid, origin: trow.origin, title: tk_fit(trow.title), state: st, outcome: trow.outcome ?? null, hold: null, activeTurnId: if ((trow.active_turn_id ?? "") == "" || trow.archived_at != null) { null } else { trow.active_turn_id }, progress: null, error: if (trow.outcome == "failed") { trow.error ?? null } else { null }, queuedMessages: qmsgs, createdAt: trow.created_at, updatedAt: trow.updated_at, closedAt: trow.archived_at ?? null, branch: branch_obj, routineId: trow.routine_id ?? null}
    }
// @@ agent:tasks:stop  REPLACE honest stub (Phase 4)
// Electron: cancel queued task messages + interrupt the active turn in the
//   provider process (outcome set on turn-end). Photon: queued task work
//   stays an honest error below (no mailbox-cancel host); a live Photon
//   turn is interrupted by the daemon host (turn_pids kill + turn loop
//   settles turn/delivery/assistant as `interrupted`); a live Electron
//   turn stays the honest stopped-app error (host gate); idle = truthful
//   no-op (decodeVoid). Payload: {agentId, taskId}.
} else if (channel == "agent:tasks:stop") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let tid = sanitize_id(get(prec, "taskId") ?? "");
    let tk_err = "";
    if (aid == "" || tid == "") { tk_err = "agent:tasks:stop requires agentId and taskId"; }
    let throws = if (tk_err == "") { photon.sqlite.query(DB, "SELECT th.active_turn_id AS aturn, t.thread_id AS thread_id FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.agent_id = " + sql_str(aid) + " AND (t.legacy_task_id = " + sql_str(tid) + " OR (t.legacy_task_id IS NULL AND t.thread_id = " + sql_str(tid) + ")) LIMIT 1") } else { [] };
    if (tk_err == "" && len(throws) == 0) { tk_err = "agent:tasks:stop task not found"; }
    if (tk_err == "") {
        let brows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND (json_extract(m.message_json, '$.taskId') = " + sql_str(tid) + " OR json_extract(m.message_json, '$.senderTaskId') = " + sql_str(tid) + ") AND d.status IN ('queued', 'starting', 'running') LIMIT 1");
        if (len(brows) > 0) { tk_err = "agent:tasks:stop with queued task messages not available in the Photon port (stopped-app model)"; }
    }
    if (tk_err == "") {
        try { photon.openbot.task_stop(aid, tid); } catch (e) { tk_err = "agent:tasks:stop cannot interrupt a live Electron turn from the Photon port (stopped-app model)"; }
    }
    if (tk_err != "") { {error: tk_err} } else { null }
// @@ agent:tasks:close  REPLACE honest stub (main.as:6311-6312)
// Electron: AgentService.closeTask waits for turn-end, returns task answers,
//   stops queued work, errors if still busy, then AgentThreadStore.close =
//   direct SQL archived_at=now (NO event, LES unchanged). Photon subset:
//   idle tasks only (live turn / queued work -> honest error, above).
//   Payload {agentId, taskId}; decodeVoid.
} else if (channel == "agent:tasks:close") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let tid = sanitize_id(get(prec, "taskId") ?? "");
    let tk_err = "";
    if (aid == "" || tid == "") { tk_err = "agent:tasks:close requires agentId and taskId"; }
    let throws = if (tk_err == "") { photon.sqlite.query(DB, "SELECT th.active_turn_id AS aturn FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.agent_id = " + sql_str(aid) + " AND (t.legacy_task_id = " + sql_str(tid) + " OR (t.legacy_task_id IS NULL AND t.thread_id = " + sql_str(tid) + ")) LIMIT 1") } else { [] };
    if (tk_err == "" && len(throws) == 0) { tk_err = "agent:tasks:close task not found"; }
    if (tk_err == "" && (throws[0].aturn ?? null) != null && throws[0].aturn != "") { tk_err = "agent:tasks:close task is still running"; }
    if (tk_err == "") {
        let brows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND json_extract(m.message_json, '$.taskId') = " + sql_str(tid) + " AND d.status IN ('queued', 'starting', 'running') LIMIT 1");
        if (len(brows) > 0) { tk_err = "agent:tasks:close task is still running"; }
    }
    if (tk_err == "") {
        try {
            photon.openbot.db_write("UPDATE projection_agent_threads SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE (legacy_task_id = ?1 OR (legacy_task_id IS NULL AND thread_id = ?2)) AND archived_at IS NULL", [tid, tid]);
        } catch (e) { tk_err = "agent:tasks:close write failed in the Photon port"; }
    }
    if (tk_err != "") { {error: tk_err} } else { null }
// @@ agent:tasks:reopen  REPLACE honest stub (main.as:6313-6314)
// Electron: AgentTasks.reopen (room check when closed) +
//   AgentThreadStore.reopen = direct SQL archived_at=NULL (NO event).
//   Payload {agentId, taskId}; decodeVoid.
} else if (channel == "agent:tasks:reopen") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let tid = sanitize_id(get(prec, "taskId") ?? "");
    let tk_err = "";
    if (aid == "" || tid == "") { tk_err = "agent:tasks:reopen requires agentId and taskId"; }
    let trows = if (tk_err == "") { photon.sqlite.query(DB, "SELECT archived_at FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND (legacy_task_id = " + sql_str(tid) + " OR (legacy_task_id IS NULL AND thread_id = " + sql_str(tid) + ")) LIMIT 1") } else { [] };
    if (tk_err == "" && len(trows) == 0) { tk_err = "agent:tasks:reopen task not found"; }
    if (tk_err == "" && (trows[0].archived_at ?? null) != null) {
        let crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND archived_at IS NULL");
        let open_n = if (len(crows) > 0) { crows[0].c ?? 0 } else { 0 };
        if (open_n >= 50) { tk_err = "agent:tasks:reopen thread limit reached (50 open tasks)"; }
    }
    if (tk_err == "") {
        try {
            photon.openbot.db_write("UPDATE projection_agent_threads SET archived_at = NULL, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE (legacy_task_id = ?1 OR (legacy_task_id IS NULL AND thread_id = ?2))", [tid, tid]);
        } catch (e) { tk_err = "agent:tasks:reopen write failed in the Photon port"; }
    }
    if (tk_err != "") { {error: tk_err} } else { null }
// @@ agent:tasks:rename  REPLACE honest stub (main.as:6315-6316)
// Electron: AgentThreadStore.rename dispatches agent-thread.renamed
//   (payload {}) then UPDATE title, title_source='user', LES=seq.
//   Title validated by agentThreadTitle (trim, 1..120). Payload
//   {agentId, taskId, title}; decodeVoid.
} else if (channel == "agent:tasks:rename") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let tid = sanitize_id(get(prec, "taskId") ?? "");
    let title_raw = get(prec, "title");
    let title = if (is_string(title_raw)) { trim(title_raw) } else { "" };
    let tk_err = "";
    if (aid == "" || tid == "") { tk_err = "agent:tasks:rename requires agentId and taskId"; }
    if (tk_err == "" && (title == "" || len(title) > 120)) { tk_err = "agent:tasks:rename invalid title"; }
    if (tk_err == "") {
        let trows = photon.sqlite.query(DB, "SELECT thread_id FROM projection_agent_threads WHERE agent_id = " + sql_str(aid) + " AND (legacy_task_id = " + sql_str(tid) + " OR (legacy_task_id IS NULL AND thread_id = " + sql_str(tid) + ")) LIMIT 1");
        if (len(trows) == 0) { tk_err = "agent:tasks:rename task not found"; }
    }
    seed_random(now_ms());
    let evid = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let cmd = "agent-thread-renamed:" + tid + ":" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    if (tk_err == "") {
        try {
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'agent-thread',?3,'agent-thread.renamed',strftime('%Y-%m-%dT%H:%M:%fZ','now'),'{}')", [evid, cmd, tid]);
            let srows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(evid) + " LIMIT 1");
            let seq = if (len(srows) > 0) { srows[0].s ?? 0 } else { 0 };
            photon.openbot.db_write("UPDATE projection_agent_threads SET title = ?1, title_source = 'user', last_event_sequence = ?2 WHERE thread_id = ?3", [title, seq, tid]);
            photon.openbot.db_write("INSERT INTO orchestration_command_receipts(command_id,accepted_at,first_sequence,last_sequence,result_json) VALUES (?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?2,?2,'null')", [cmd, seq]);
        } catch (e) { tk_err = "agent:tasks:rename write failed in the Photon port"; }
    }
    if (tk_err != "") { {error: tk_err} } else { null }
// @@ agent:tasks:delete  REPLACE honest stub (main.as:6317-6318)
// Electron: AgentService.deleteTask rejects live turns / busy lanes, closes
//   if open, returns+cancels lane messages, deletes lane mailbox messages
//   (teammate answers kept), then AgentThreadStore.delete dispatches
//   agent-thread.deleted (aggregate agent-threads/<agentId>, payload
//   {threadIds:[tid]}) and deleteThreadRows (aggregate histories for
//   agent-task/agent-thread/thread, thread-message attachments, thread row
//   cascading agent_threads/messages/activities).
// Photon subset: live-turn or any queued/starting/running lane or held
//   senderTaskId work -> honest error (no mailbox-cancel host). Managed
//   files on disk are not deleted (Electron deleteTaskMessages does).
//   Payload {agentId, taskId}; decodeVoid.
} else if (channel == "agent:tasks:delete") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let tid = sanitize_id(get(prec, "taskId") ?? "");
    let tk_err = "";
    if (aid == "" || tid == "") { tk_err = "agent:tasks:delete requires agentId and taskId"; }
    let throws = if (tk_err == "") { photon.sqlite.query(DB, "SELECT th.active_turn_id AS aturn, t.thread_id AS thread_id FROM projection_agent_threads t JOIN projection_threads th ON th.thread_id = t.thread_id WHERE t.agent_id = " + sql_str(aid) + " AND (t.legacy_task_id = " + sql_str(tid) + " OR (t.legacy_task_id IS NULL AND t.thread_id = " + sql_str(tid) + ")) LIMIT 1") } else { [] };
    let real_tid = "";
    if (tk_err == "" && len(throws) == 0) { tk_err = "agent:tasks:delete task not found"; }
    if (tk_err == "") {
        real_tid = throws[0].thread_id ?? tid;
        if ((throws[0].aturn ?? null) != null && throws[0].aturn != "") { tk_err = "agent:tasks:delete task is still running"; }
    }
    if (tk_err == "") {
        let brows = photon.sqlite.query(DB, "SELECT d.delivery_id AS delivery_id FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id WHERE d.recipient_agent_id = " + sql_str(aid) + " AND (json_extract(m.message_json, '$.taskId') = " + sql_str(tid) + " OR json_extract(m.message_json, '$.senderTaskId') = " + sql_str(tid) + ") AND d.status IN ('queued', 'starting', 'running') LIMIT 1");
        if (len(brows) > 0) { tk_err = "agent:tasks:delete task is still running"; }
    }
    seed_random(now_ms());
    let evid = "evt-" + str(now_ms()) + "-" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    let cmd = "agent-thread-deleted:" + real_tid + ":" + str(random_int(100000, 999999999)) + "-" + str(random_int(100000, 999999999));
    if (tk_err == "") {
        try {
            // lane mailbox messages first (deliveries cascade via FK; teammate answers kept)
            photon.openbot.db_write("DELETE FROM projection_mailbox_idempotency WHERE message_id IN (SELECT message_id FROM projection_mailbox_messages WHERE json_extract(message_json, '$.taskId') = ?1 AND NOT (sender_kind = 'agent' AND sender_agent_id <> ?2))", [tid, aid]);
            photon.openbot.db_write("DELETE FROM projection_mailbox_messages WHERE json_extract(message_json, '$.taskId') = ?1 AND NOT (sender_kind = 'agent' AND sender_agent_id <> ?2)", [tid, aid]);
            photon.openbot.db_write("INSERT INTO orchestration_events(event_id,command_id,aggregate_type,aggregate_id,event_type,occurred_at,payload_json) VALUES (?1,?2,'agent-threads',?3,'agent-thread.deleted',strftime('%Y-%m-%dT%H:%M:%fZ','now'),?4)", [evid, cmd, aid, json_stringify({threadIds: [real_tid]})]);
            let srows = photon.sqlite.query(DB, "SELECT sequence AS s FROM orchestration_events WHERE event_id = " + sql_str(evid) + " LIMIT 1");
            let seq = if (len(srows) > 0) { srows[0].s ?? 0 } else { 0 };
            photon.openbot.db_write("DELETE FROM orchestration_command_receipts WHERE command_id IN (SELECT DISTINCT command_id FROM orchestration_events WHERE (aggregate_type = 'agent-task' AND aggregate_id = ?1) OR (aggregate_type = 'agent-thread' AND aggregate_id = ?2) OR (aggregate_type = 'thread' AND aggregate_id = ?3))", [tid, real_tid, real_tid]);
            photon.openbot.db_write("DELETE FROM orchestration_events WHERE (aggregate_type = 'agent-task' AND aggregate_id = ?1) OR (aggregate_type = 'agent-thread' AND aggregate_id = ?2) OR (aggregate_type = 'thread' AND aggregate_id = ?3)", [tid, real_tid, real_tid]);
            photon.openbot.db_write("DELETE FROM projection_attachments WHERE owner_kind = 'thread-message' AND owner_id >= ?1 AND owner_id < ?2", [real_tid + ":", real_tid + ";"]);
            photon.openbot.db_write("DELETE FROM projection_threads WHERE thread_id = ?1", [real_tid]);
            photon.openbot.db_write("INSERT INTO orchestration_command_receipts(command_id,accepted_at,first_sequence,last_sequence,result_json) VALUES (?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),?2,?2,'null')", [cmd, seq]);
        } catch (e) { tk_err = "agent:tasks:delete write failed in the Photon port"; }
    }
    if (tk_err != "") { {error: tk_err} } else { null }
// @@ agent:tasks:compact-context  REPLACE honest stub (main.as:6334-6335)
// Electron: requires an active provider session for the task thread and
//   reserves/requests provider compaction (AgentService.compactTaskContext).
//   Photon has no provider-session compaction host (cf. the existing
//   agent:compact-context / channels compact-availability posture) — honest
//   error, unchanged. Payload {agentId, taskId}; decodeVoid.
} else if (channel == "agent:tasks:mark-read") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let tid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "taskId") ?? "") };
    let through_raw = if (type(p) == "STRING") { null } else { get(p, "throughMessageId") ?? null };
    let through = if (type(through_raw) == "STRING" && sanitize_id(through_raw) != "") { sanitize_id(through_raw) } else { null };
    if (tid == "") {
        {error: "agent:tasks:mark-read requires taskId"}
    } else {
        let reads0 = read_own("task-reads");
        let recs = if (type(reads0) == "RECORD") { reads0 } else { {} };
        recs[tid] = through;
        write_own("task-reads", recs);
        {taskId: tid, unreadCount: 0, firstUnreadMessageId: null, throughMessageId: through}
    }
} else if (channel == "agent:tasks:compact-context") {
    // Payload {agentId, taskId}; decodeVoid. Daemon host refuses while a
    // turn is active / task work is queued / compaction is already
    // running, then summarizes thread history in a background thread and
    // stores a projection_thread_summaries row; future turn prompts
    // substitute the summary for pre-cutoff history.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let aid = sanitize_id(get(prec, "agentId") ?? "");
    let tid = sanitize_id(get(prec, "taskId") ?? "");
    if (aid == "" || tid == "") {
        {error: "agent:tasks:compact-context requires agentId and taskId"}
    } else {
        let failed = false;
        try { photon.openbot.task_compact(aid, tid); } catch (e) { failed = true; }
        if (failed) { {error: "agent:tasks:compact-context failed: " + tid} } else { null }
    }
} else if (channel == "agent:channels:read") {
    // REAL page: ChannelStore.pageWithoutExtent (191766) — latest 100 shown
    // messages (deleted excluded), olderCursor, throughSequence = latest
    // shown sequence (NOT contexts; corrected vs brief). Tasks passthrough.
    // waits/olderCount/oldestAt omitted (all optional in decodeChannelPage);
    // seenDependencies enrichment skipped (no waiting tasks can exist in v1).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "RECORD") { get(p, "channelId") } else { p };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let before_raw = if (type(p) == "RECORD") { get(p, "beforeSequence") } else { null };
    let ch_err = "";
    if (cid == "") { ch_err = "agent:channels:read requires channelId"; }
    if (ch_err == "" && before_raw != null && type(before_raw) != "INTEGER") { ch_err = "agent:channels:read requires integer beforeSequence"; }
    if (ch_err == "" && type(before_raw) == "INTEGER" && before_raw < 0) { ch_err = "agent:channels:read requires integer beforeSequence"; }
    let ch_rows = if (ch_err == "") { photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1") } else { [] };
    if (ch_err == "" && len(ch_rows) == 0) { ch_err = "agent:channels:read unknown channel: " + cid; }
    if (ch_err != "") {
        {error: ch_err}
    } else {
        let ch_rec = json_parse(ch_rows[0].channel_json ?? "{}");
        let ch_msg_sql = if (type(before_raw) == "INTEGER") {
            "SELECT message_json FROM projection_channel_messages WHERE channel_id = " + sql_str(cid) + " AND sequence < " + str(before_raw) + " AND COALESCE(json_extract(message_json, '$.deleted'), 0) != 1 ORDER BY sequence DESC, message_id DESC LIMIT 101"
        } else {
            "SELECT message_json FROM projection_channel_messages WHERE channel_id = " + sql_str(cid) + " AND COALESCE(json_extract(message_json, '$.deleted'), 0) != 1 ORDER BY sequence DESC, message_id DESC LIMIT 101"
        };
        let ch_mrows = photon.sqlite.query(DB, ch_msg_sql);
        let ch_desc = map(ch_mrows, fn(r) { json_parse(r.message_json ?? "{}"); });
        let ch_has_older = len(ch_desc) > 100;
        let ch_msgs = reverse(slice(ch_desc, 0, 100));
        let ch_through = 0;
        if (len(ch_desc) > 0 && type(get(ch_desc[0], "sequence")) == "INTEGER") { ch_through = get(ch_desc[0], "sequence"); }
        let ch_older = null;
        if (ch_has_older && len(ch_msgs) > 0 && type(get(ch_msgs[0], "sequence")) == "INTEGER") { ch_older = get(ch_msgs[0], "sequence"); }
        let ch_trows = photon.sqlite.query(DB, "SELECT task_json FROM projection_channel_tasks WHERE channel_id = " + sql_str(cid) + " ORDER BY rowid");
        let ch_tasks = map(ch_trows, fn(r) { json_parse(r.task_json ?? "{}"); });
        {channel: ch_rec, messages: ch_msgs, tasks: ch_tasks, olderCursor: ch_older, throughSequence: ch_through}
    }
// @@ agent:channels:command  REPLACE honest stub (main.as:6321-6322)
} else if (channel == "agent:channels:command") {
    // Discriminated by payload.type (parseChannelCommand, chunk 5532):
    // save (create unless update:true)/archive/restore/read(markRead) REAL via
    // photon.openbot.channel_save / channel_mark_read (spec E2-report §5);
    // send REAL v1 (sequential lead-coordinator) via
    // photon.openbot.channel_send below; request (routine-originated,
    // origin.kind routine) and stop/resume/reassign/cancel (task ops —
    // v1 creates no channel tasks) honest v2.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "RECORD") { get(p, "channelId") } else { null };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let op0 = if (type(p) == "RECORD") { get(p, "operationId") } else { null };
    let opid = if (is_string(op0)) { sanitize_id(op0) } else { "" };
    let ctype0 = if (type(p) == "RECORD") { get(p, "type") } else { null };
    let ctype = if (is_string(ctype0)) { ctype0 } else { "" };
    let cmd_err = "";
    if (type(p) != "RECORD") { cmd_err = "agent:channels:command requires a command record"; }
    if (cmd_err == "" && cid == "") { cmd_err = "agent:channels:command requires channelId"; }
    if (cmd_err == "" && opid == "") { cmd_err = "agent:channels:command requires operationId"; }
    if (cmd_err == "" && ctype == "request") { cmd_err = "agent:channels:command request not available in the Photon port (local mode; routine-originated channel requests are v2)"; }
    if (cmd_err == "" && (ctype == "stop" || ctype == "resume" || ctype == "reassign" || ctype == "cancel")) { cmd_err = "agent:channels:command " + ctype + " not available in the Photon port (local mode; channel task engine is v2)"; }
    if (cmd_err == "" && ctype != "save" && ctype != "archive" && ctype != "restore" && ctype != "read" && ctype != "send") { cmd_err = "agent:channels:command requires a valid type"; }
    let ex_rec = null;
    let ex_rows = if (cmd_err == "") { photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1") } else { [] };
    if (len(ex_rows) > 0) { ex_rec = json_parse(ex_rows[0].channel_json ?? "{}"); }
    if (type(ex_rec) != "RECORD") { ex_rec = null; }
    let ex_rev = 0;
    if (ex_rec != null && type(get(ex_rec, "revision")) == "INTEGER") { ex_rev = get(ex_rec, "revision"); }
    if (cmd_err == "" && (ctype == "archive" || ctype == "restore" || ctype == "read") && ex_rec == null) { cmd_err = "agent:channels:command unknown channel: " + cid; }
    if (cmd_err == "" && ctype == "save") {
        let is_update = get(p, "update") == true;
        if (is_update && ex_rec == null) { cmd_err = "agent:channels:command unknown channel: " + cid; }
        let draft = get(p, "draft");
        if (cmd_err == "" && type(draft) != "RECORD") { cmd_err = "agent:channels:command save requires draft"; }
        if (cmd_err == "") {
            let name_raw = get(draft, "name");
            let title_raw = get(draft, "title");
            let instr_raw = get(draft, "instructions");
            if (instr_raw == null && has(draft, "purpose")) {
                let purp = get(draft, "purpose");
                instr_raw = if (is_string(purp)) { purp } else { "" };
                if (title_raw == null) { title_raw = ""; }
            }
            if (!is_string(name_raw) || len(name_raw) > 80 || len(trim(name_raw)) == 0) { cmd_err = "agent:channels:command save requires name (1..80 chars)"; }
            if (cmd_err == "" && (!is_string(title_raw) || len(title_raw) > 120)) { cmd_err = "agent:channels:command save requires title (<=120 chars)"; }
            if (cmd_err == "" && (!is_string(instr_raw) || len(instr_raw) > 32000)) { cmd_err = "agent:channels:command save requires instructions (<=32000 chars)"; }
            if (cmd_err == "" && len(instr_raw) > 2000) {
                let ex_instr = if (ex_rec != null) { get(ex_rec, "instructions") } else { null };
                if (instr_raw != ex_instr) { cmd_err = "agent:channels:command save instructions too long (max 2000)"; }
            }
            let members_raw = get(draft, "members");
            if (cmd_err == "" && (!is_array(members_raw) || len(members_raw) > 500)) { cmd_err = "agent:channels:command save requires members (<=500)"; }
            let members = [];
            if (cmd_err == "") {
                for (ch_m in members_raw) {
                    let ch_aid0 = if (type(ch_m) == "RECORD") { get(ch_m, "agentId") } else { null };
                    let ch_aid = if (is_string(ch_aid0)) { sanitize_id(ch_aid0) } else { "" };
                    if (ch_aid == "" || len(ch_aid0) > 128) { if (cmd_err == "") { cmd_err = "agent:channels:command save member requires agentId"; } }
                    let ch_dup = false;
                    for (ch_seen in members) { if (get(ch_seen, "agentId") == ch_aid) { ch_dup = true; } }
                    if (ch_dup && cmd_err == "") { cmd_err = "agent:channels:command save duplicate member: " + ch_aid; }
                    if (cmd_err == "") { members = push(members, {agentId: ch_aid}); }
                }
            }
            let lead_raw = get(draft, "leadAgentId");
            let lead = null;
            if (cmd_err == "" && !has(draft, "leadAgentId")) { cmd_err = "agent:channels:command save requires leadAgentId"; }
            if (cmd_err == "") {
                if (lead_raw == null) {
                    lead = null;
                } else if (is_string(lead_raw)) {
                    lead = sanitize_id(lead_raw);
                    let ch_lead_ok = false;
                    for (ch_seen2 in members) { if (get(ch_seen2, "agentId") == lead) { ch_lead_ok = true; } }
                    if (lead == "" || !ch_lead_ok) { cmd_err = "agent:channels:command save leadAgentId must be null or a member"; }
                } else {
                    cmd_err = "agent:channels:command save leadAgentId must be null or a member";
                }
            }
            let iso_raw = get(draft, "isolated");
            if (cmd_err == "" && has(draft, "isolated") && type(iso_raw) != "BOOLEAN") { cmd_err = "agent:channels:command save isolated must be boolean"; }
            let browser_rec = null;
            let has_browser = has(draft, "browser");
            if (cmd_err == "" && has_browser) {
                let b_raw = get(draft, "browser");
                if (type(b_raw) == "RECORD" && get(b_raw, "kind") == "members" && len(b_raw) == 1) {
                    browser_rec = {kind: "members"};
                } else if (type(b_raw) == "RECORD" && get(b_raw, "kind") == "none" && len(b_raw) == 1) {
                    browser_rec = {kind: "none"};
                } else if (type(b_raw) == "RECORD" && get(b_raw, "kind") == "member" && len(b_raw) == 2) {
                    let b_aid0 = get(b_raw, "agentId");
                    let b_aid = if (is_string(b_aid0)) { sanitize_id(b_aid0) } else { "" };
                    let b_ok = false;
                    for (ch_seen3 in members) { if (get(ch_seen3, "agentId") == b_aid) { b_ok = true; } }
                    if (b_aid != "" && b_ok) { browser_rec = {kind: "member", agentId: b_aid}; }
                }
                if (browser_rec == null) { cmd_err = "agent:channels:command save invalid browser"; }
            }
            let icon_rec = null;
            let has_icon = has(draft, "icon");
            if (cmd_err == "" && has_icon) {
                let i_raw = get(draft, "icon");
                if (i_raw == null) {
                    icon_rec = null;
                } else if (type(i_raw) == "RECORD") {
                    let i_name = get(i_raw, "name");
                    let i_hue = get(i_raw, "hue");
                    let i_ok = is_string(i_name) && len(i_name) >= 1 && len(i_name) <= 40 && wf_is_int(i_hue) && i_hue >= 0 && i_hue < 360;
                    if (i_ok) {
                        let i_first = slice(i_name, 0, 1);
                        if (!contains("abcdefghijklmnopqrstuvwxyz", i_first)) { i_ok = false; }
                        for (ch_c in i_name) { if (!contains("abcdefghijklmnopqrstuvwxyz0123456789-", ch_c)) { i_ok = false; } }
                    }
                    if (i_ok) { icon_rec = {name: i_name, hue: floor(i_hue)}; }
                }
                if (i_raw != null && icon_rec == null) { cmd_err = "agent:channels:command save invalid icon"; }
            }
            if (cmd_err == "") {
                // New members must be known agents (Electron 192649); removed
                // members owning open tasks would be paused there — refuse here.
                let ex_mems = if (ex_rec != null && is_array(get(ex_rec, "members"))) { get(ex_rec, "members") } else { [] };
                for (ch_nm in members) {
                    let ch_known = false;
                    for (ch_em in ex_mems) { if (type(ch_em) == "RECORD" && get(ch_em, "agentId") == get(ch_nm, "agentId")) { ch_known = true; } }
                    if (!ch_known) {
                        let ch_arows = photon.sqlite.query(DB, "SELECT agent_id FROM projection_agents WHERE agent_id = " + sql_str(get(ch_nm, "agentId")) + " LIMIT 1");
                        if (len(ch_arows) == 0) { cmd_err = "agent:channels:command save unknown member agent: " + get(ch_nm, "agentId"); }
                    }
                }
                if (cmd_err == "") {
                    for (ch_em2 in ex_mems) {
                        if (type(ch_em2) == "RECORD") {
                            let ch_rm = false;
                            for (ch_nm2 in members) { if (get(ch_nm2, "agentId") == get(ch_em2, "agentId")) { ch_rm = true; } }
                            if (!ch_rm) {
                                let ch_trows2 = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_tasks WHERE channel_id = " + sql_str(cid) + " AND json_extract(task_json, '$.ownerAgentId') = " + sql_str(get(ch_em2, "agentId")) + " AND json_extract(task_json, '$.state') NOT IN ('completed', 'cancelled') LIMIT 1");
                                if (len(ch_trows2) > 0) { cmd_err = "agent:channels:command save removing a member with open tasks is not available in the Photon port (v2)"; }
                            }
                        }
                    }
                }
            }
            if (cmd_err == "") {
                let rec = {};
                if (ex_rec != null) { rec = ex_rec; }
                rec["name"] = name_raw;
                rec["title"] = title_raw;
                rec["instructions"] = instr_raw;
                rec["members"] = members;
                rec["leadAgentId"] = lead;
                if (has(draft, "isolated")) { rec["isolated"] = iso_raw; }
                if (has_browser) { rec["browser"] = browser_rec; }
                if (has_icon && icon_rec != null) { rec["icon"] = icon_rec; }
                if (has_icon && icon_rec == null) { rec["icon"] = null; }
                if (ex_rec == null) {
                    let ts_rows = photon.sqlite.query(DB, "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now') AS now_iso");
                    rec["id"] = cid;
                    rec["archived"] = false;
                    rec["revision"] = 1;
                    rec["createdAt"] = if (len(ts_rows) > 0) { ts_rows[0].now_iso ?? "" } else { "" };
                } else {
                    rec["revision"] = ex_rev + 1;
                }
                try { photon.openbot.channel_save(json_stringify(rec), opid); } catch (e) { cmd_err = "agent:channels:command save write failed in the Photon port"; }
                if (cmd_err == "") {
                    let rr_rows = photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
                    if (len(rr_rows) > 0) { ex_rec = json_parse(rr_rows[0].channel_json ?? "{}"); }
                    if (type(ex_rec) != "RECORD") { ex_rec = rec; }
                }
            }
        }
    }
    if (cmd_err == "" && (ctype == "archive" || ctype == "restore")) {
        // REAL only with no open tasks (Electron pauses them on archive —
        // no pump in Photon v1); running-task archive refusal is subsumed.
        let ch_orows = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_tasks WHERE channel_id = " + sql_str(cid) + " AND json_extract(task_json, '$.state') NOT IN ('completed', 'cancelled') LIMIT 1");
        if (len(ch_orows) > 0) {
            cmd_err = "agent:channels:command " + ctype + " with open tasks is not available in the Photon port (v2)";
        } else {
            let rec2 = ex_rec;
            rec2["archived"] = ctype == "archive";
            rec2["revision"] = ex_rev + 1;
            try { photon.openbot.channel_save(json_stringify(rec2), opid); } catch (e) { cmd_err = "agent:channels:command " + ctype + " write failed in the Photon port"; }
            if (cmd_err == "") {
                let rr_rows2 = photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
                if (len(rr_rows2) > 0) { ex_rec = json_parse(rr_rows2[0].channel_json ?? "{}"); }
                if (type(ex_rec) != "RECORD") { ex_rec = rec2; }
            }
        }
    }
    if (cmd_err == "" && ctype == "send") {
        // REAL v1 (sequential lead-coordinator) via
        // photon.openbot.channel_send: member message commits first
        // (operationId receipt), then the lead agent answers headless
        // and its reply appends as a coordinator message. Electron
        // send additionally creates queued tasks + lead routing +
        // per-member assignments — none of that exists in v1, so
        // recipient-specific sends, reply threading and attachment
        // drafts stay honest v2 errors here (daemon re-validates
        // text/archived/lead). Return is the updated CHANNEL record
        // (preload decodeChannel for every command type).
        let send_text = get(p, "text");
        if (ex_rec == null) { cmd_err = "agent:channels:command unknown channel: " + cid; }
        if (cmd_err == "" && get(ex_rec, "archived") == true) { cmd_err = "agent:channels:command channel is archived"; }
        if (cmd_err == "" && (!is_string(send_text) || len(trim(send_text)) == 0)) { cmd_err = "agent:channels:command send requires text"; }
        if (cmd_err == "" && len(send_text) > 100000) { cmd_err = "agent:channels:command send text too long (max 100000)"; }
        let send_recip = get(p, "recipientAgentId");
        if (cmd_err == "" && send_recip != null && !is_string(send_recip)) { cmd_err = "agent:channels:command send invalid recipientAgentId"; }
        if (cmd_err == "" && is_string(send_recip)) {
            let send_lead = get(ex_rec, "leadAgentId");
            if (send_lead == null || sanitize_id(send_recip) != send_lead) { cmd_err = "agent:channels:command send to a specific member is not available in the Photon port v1 (lead coordinator only; multi-member routing is v2)"; }
        }
        if (cmd_err == "" && get(p, "replyToMessageId") != null) { cmd_err = "agent:channels:command send reply threading is not available in the Photon port v1 (replyToMessageId is v2)"; }
        let send_att = get(p, "attachmentDraftIds");
        if (cmd_err == "" && is_array(send_att) && len(send_att) > 0) { cmd_err = "agent:channels:command send attachments are not available in the Photon port v1 (text only)"; }
        if (cmd_err == "") {
            try { photon.openbot.channel_send(cid, send_text, null, opid); } catch (e) { cmd_err = "agent:channels:command send failed in the Photon port"; }
            if (cmd_err == "") {
                let rr_rows4 = photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
                if (len(rr_rows4) > 0) { ex_rec = json_parse(rr_rows4[0].channel_json ?? "{}"); }
            }
        }
    }
    if (cmd_err == "" && ctype == "read") {
        let through_raw = get(p, "throughSequence");
        if (type(through_raw) != "INTEGER" || through_raw < 0) {
            cmd_err = "agent:channels:command read requires throughSequence";
        } else {
            try { photon.openbot.channel_mark_read(cid, through_raw, opid); } catch (e) { cmd_err = "agent:channels:command read write failed in the Photon port"; }
            if (cmd_err == "") {
                let rr_rows3 = photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
                if (len(rr_rows3) > 0) { ex_rec = json_parse(rr_rows3[0].channel_json ?? "{}"); }
            }
        }
    }
    if (cmd_err != "") {
        {error: cmd_err}
    } else {
        ex_rec
    }
// @@ agent:channels:delete  REPLACE honest stub (main.as:6323-6324)
} else if (channel == "agent:channels:delete") {
    // REAL via photon.openbot.channel_delete (spec E2-report §5): one tx
    // deleting channel events/receipts, all projection_channel_* rows,
    // context threads+attachments — Electron ChannelStore.delete order.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "STRING") { p } else if (type(p) == "RECORD") { get(p, "channelId") } else { null };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let del_err = "";
    if (cid == "") { del_err = "agent:channels:delete requires channelId"; }
    if (del_err == "") {
        let del_rows = photon.sqlite.query(DB, "SELECT channel_id FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
        if (len(del_rows) == 0) { del_err = "agent:channels:delete unknown channel: " + cid; }
    }
    if (del_err == "") {
        try { photon.openbot.channel_delete(cid); } catch (e) { del_err = "agent:channels:delete write failed in the Photon port"; }
    }
    if (del_err != "") {
        {error: del_err}
    } else {
        null
    }
// @@ agent:channels:delete-message  REPLACE honest stub (main.as:6325-6326)
} else if (channel == "agent:channels:delete-message") {
    // REAL via photon.openbot.channel_delete_message (spec §5): tombstone
    // (deleted:true, text cleared) + channel revision+1 channel.changed
    // event + prior channel events rewritten (Electron 192627-192916).
    // Projection-only tombstone would leave text in event payloads — hence
    // the daemon host fn, not db_write.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "RECORD") { get(p, "channelId") } else { null };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let mid0 = if (type(p) == "RECORD") { get(p, "messageId") } else { null };
    let mid = if (is_string(mid0)) { sanitize_id(mid0) } else { "" };
    let dm_err = "";
    if (cid == "") { dm_err = "agent:channels:delete-message requires channelId"; }
    if (dm_err == "" && mid == "") { dm_err = "agent:channels:delete-message requires messageId"; }
    let dm_entry = null;
    if (dm_err == "") {
        let dm_rows = photon.sqlite.query(DB, "SELECT message_json FROM projection_channel_messages WHERE channel_id = " + sql_str(cid) + " AND message_id = " + sql_str(mid) + " AND COALESCE(json_extract(message_json, '$.deleted'), 0) != 1 LIMIT 1");
        if (len(dm_rows) == 0) {
            dm_err = "agent:channels:delete-message unknown message: " + mid;
        } else {
            dm_entry = json_parse(dm_rows[0].message_json ?? "{}");
        }
    }
    if (dm_err == "" && type(dm_entry) == "RECORD") {
        let dm_msg = get(dm_entry, "message");
        if (type(dm_msg) == "RECORD" && get(dm_msg, "status") == "streaming") { dm_err = "agent:channels:delete-message message is busy"; }
    }
    if (dm_err == "") {
        let dm_taskid = if (type(dm_entry) == "RECORD") { get(dm_entry, "taskId") } else { null };
        let dm_tsql = "SELECT 1 FROM projection_channel_tasks WHERE channel_id = " + sql_str(cid) + " AND json_extract(task_json, '$.state') NOT IN ('completed', 'cancelled') AND (json_extract(task_json, '$.requestMessageId') = " + sql_str(mid);
        if (is_string(dm_taskid)) { dm_tsql = dm_tsql + " OR json_extract(task_json, '$.id') = " + sql_str(dm_taskid); }
        dm_tsql = dm_tsql + " OR json_extract(task_json, '$.sourceMessageIds') LIKE " + sql_str("%\"" + mid + "\"%") + ") LIMIT 1";
        let dm_trows = photon.sqlite.query(DB, dm_tsql);
        if (len(dm_trows) > 0) { dm_err = "agent:channels:delete-message message is busy (open task)"; }
    }
    if (dm_err == "") {
        try { photon.openbot.channel_delete_message(cid, mid); } catch (e) { dm_err = "agent:channels:delete-message write failed in the Photon port"; }
    }
    if (dm_err != "") {
        {error: dm_err}
    } else {
        null
    }
// @@ agent:channels:set-image  REPLACE honest stub (main.as:6327-6328)
} else if (channel == "agent:channels:set-image") {
    // Subset REAL: image==null (clear) via channel_save (imageUrl=null,
    // revision+1). Non-null image honest: Electron writes an avatar file +
    // serves it by URL (ChannelImages) — no Photon image store/serving yet.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "RECORD") { get(p, "channelId") } else { null };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let img_raw = if (type(p) == "RECORD" && has(p, "image")) { get(p, "image") } else { null };
    let si_err = "";
    if (cid == "") { si_err = "agent:channels:set-image requires channelId"; }
    if (si_err == "" && img_raw != null) { si_err = "agent:channels:set-image with image data not available in the Photon port (local mode)"; }
    let si_rows = if (si_err == "") { photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1") } else { [] };
    if (si_err == "" && len(si_rows) == 0) { si_err = "agent:channels:set-image unknown channel: " + cid; }
    let si_rec = null;
    if (si_err == "") {
        si_rec = json_parse(si_rows[0].channel_json ?? "{}");
        if (type(si_rec) != "RECORD") { si_err = "agent:channels:set-image corrupt channel record: " + cid; }
    }
    if (si_err == "") {
        let si_rev = if (type(get(si_rec, "revision")) == "INTEGER") { get(si_rec, "revision") } else { 0 };
        si_rec["imageUrl"] = null;
        si_rec["revision"] = si_rev + 1;
        seed_random(now_ms());
        let si_op = sanitize_id("setimage-" + str(now_ms()) + "-" + str(random_int(100000, 999999)));
        try { photon.openbot.channel_save(json_stringify(si_rec), si_op); } catch (e) { si_err = "agent:channels:set-image write failed in the Photon port"; }
        if (si_err == "") {
            let si_rr = photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
            if (len(si_rr) > 0) { si_rec = json_parse(si_rr[0].channel_json ?? "{}"); }
            if (type(si_rec) != "RECORD") { si_err = "agent:channels:set-image write failed in the Photon port"; }
        }
    }
    if (si_err != "") {
        {error: si_err}
    } else {
        si_rec
    }
// @@ agent:channels:clear-context  REPLACE honest stub (main.as:6329-6330)
} else if (channel == "agent:channels:clear-context") {
    // Guarded no-op subset ONLY (Electron ChannelService.clearContext
    // 192490): archived/busy refusals, then `if (!last) return` — with no
    // shown messages Electron does nothing (threads not even ended).
    // With messages it appends a context-reset marker + summary and ends
    // every context thread's session — honest error until v2 send engine.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "STRING") { p } else if (type(p) == "RECORD") { get(p, "channelId") } else { null };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let cc_err = "";
    if (cid == "") { cc_err = "agent:channels:clear-context requires channelId"; }
    let cc_rows = if (cc_err == "") { photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1") } else { [] };
    if (cc_err == "" && len(cc_rows) == 0) { cc_err = "agent:channels:clear-context unknown channel: " + cid; }
    if (cc_err == "") {
        let cc_rec = json_parse(cc_rows[0].channel_json ?? "{}");
        if (type(cc_rec) == "RECORD" && get(cc_rec, "archived") == true) { cc_err = "agent:channels:clear-context channel is archived"; }
    }
    if (cc_err == "") {
        let cc_brows = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_tasks WHERE channel_id = " + sql_str(cid) + " AND json_extract(task_json, '$.state') IN ('queued', 'running', 'waiting') LIMIT 1");
        if (len(cc_brows) > 0) { cc_err = "agent:channels:clear-context channel is busy"; }
    }
    if (cc_err == "") {
        let cc_srows = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_contexts AS c JOIN projection_threads AS t ON t.thread_id = c.thread_id WHERE c.channel_id = " + sql_str(cid) + " AND t.active_turn_id IS NOT NULL AND t.active_turn_id != '' LIMIT 1");
        if (len(cc_srows) > 0) { cc_err = "agent:channels:clear-context channel is busy"; }
    }
    if (cc_err == "") {
        let cc_mrows = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_messages WHERE channel_id = " + sql_str(cid) + " AND COALESCE(json_extract(message_json, '$.deleted'), 0) != 1 LIMIT 1");
        if (len(cc_mrows) > 0) { cc_err = "agent:channels:clear-context context reset not available in the Photon port (local mode; channel engine is v2)"; }
    }
    if (cc_err != "") {
        {error: cc_err}
    } else {
        null
    }
// @@ agent:channels:delete-history  REPLACE honest stub (main.as:6331-6332)
} else if (channel == "agent:channels:delete-history") {
    // Guarded no-op subset ONLY (Electron ChannelService.deleteHistory
    // 192547 + store.deleteHistory 191917): archived/busy refusals, then
    // through==0 returns false and (with no contexts) mailbox-copy deletion
    // and member-thread forget are no-ops. Otherwise honest error: full
    // delete tombstones every shown message, bumps summary, scrubs prior
    // events, deletes mailbox copies and context-thread histories.
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid0 = if (type(p) == "STRING") { p } else if (type(p) == "RECORD") { get(p, "channelId") } else { null };
    let cid = if (is_string(cid0)) { sanitize_id(cid0) } else { "" };
    let dh_err = "";
    if (cid == "") { dh_err = "agent:channels:delete-history requires channelId"; }
    let dh_rows = if (dh_err == "") { photon.sqlite.query(DB, "SELECT channel_json FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1") } else { [] };
    if (dh_err == "" && len(dh_rows) == 0) { dh_err = "agent:channels:delete-history unknown channel: " + cid; }
    if (dh_err == "") {
        let dh_rec = json_parse(dh_rows[0].channel_json ?? "{}");
        if (type(dh_rec) == "RECORD" && get(dh_rec, "archived") == true) { dh_err = "agent:channels:delete-history channel is archived"; }
    }
    if (dh_err == "") {
        let dh_brows = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_tasks WHERE channel_id = " + sql_str(cid) + " AND json_extract(task_json, '$.state') IN ('queued', 'running', 'waiting') LIMIT 1");
        if (len(dh_brows) > 0) { dh_err = "agent:channels:delete-history channel is busy"; }
    }
    if (dh_err == "") {
        let dh_srows = photon.sqlite.query(DB, "SELECT 1 FROM projection_channel_contexts AS c JOIN projection_threads AS t ON t.thread_id = c.thread_id WHERE c.channel_id = " + sql_str(cid) + " AND t.active_turn_id IS NOT NULL AND t.active_turn_id != '' LIMIT 1");
        if (len(dh_srows) > 0) { dh_err = "agent:channels:delete-history channel is busy"; }
    }
    if (dh_err == "") {
        let dh_mrows = photon.sqlite.query(DB, "SELECT COALESCE(MAX(sequence), 0) AS mx FROM projection_channel_messages WHERE channel_id = " + sql_str(cid));
        let dh_max = if (len(dh_mrows) > 0 && type(dh_mrows[0].mx) == "INTEGER") { dh_mrows[0].mx } else { 0 };
        let dh_crows = photon.sqlite.query(DB, "SELECT COUNT(*) AS c FROM projection_channel_contexts WHERE channel_id = " + sql_str(cid));
        let dh_ctx = if (len(dh_crows) > 0 && type(dh_crows[0].c) == "INTEGER") { dh_crows[0].c } else { 0 };
        if (dh_max > 0 || dh_ctx > 0) { dh_err = "agent:channels:delete-history history deletion not available in the Photon port (local mode; channel engine is v2)"; }
    }
    if (dh_err != "") {
        {error: dh_err}
    } else {
        null
    }
} else if (channel == "agent:channels:compact-context") {
    {error: "agent:channels:compact-context not available in the Photon port (local mode)"}
} else if (channel == "agent:channels:compact-availability") {
    {available: false}

// --- agent:channel-memories:* ---
} else if (channel == "agent:channel-memories:list") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "channelId") ?? "") };
    let cm_rows = if (cid == "") { [] } else { photon.sqlite.query(DB, "SELECT memory_id, channel_id, text, origin, source_turn_id, created_at, updated_at FROM projection_channel_memories WHERE channel_id = " + sql_str(cid) + " ORDER BY updated_at DESC, memory_id") };
    let cm_out = [];
    for (cm_row in cm_rows) {
        cm_out = push(cm_out, {id: cm_row.memory_id, channelId: cm_row.channel_id, text: cm_row.text, origin: cm_row.origin, sourceTurnId: cm_row.source_turn_id, createdAt: cm_row.created_at, updatedAt: cm_row.updated_at});
    }
    cm_out
// @@ agent:channel-memories:create  REPLACE honest stub (main.as:5142-5143) [BONUS]
} else if (channel == "agent:channel-memories:create") {
    // Payload {channelId, text} (renderer channelMemoriesPort.create).
    // projection_channel_memories has no FTS/selection triggers (verified).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "RECORD") { sanitize_id(get(p, "channelId") ?? "") } else { "" };
    let text_raw = if (type(p) == "RECORD") { get(p, "text") } else { null };
    let text = if (is_string(text_raw)) { trim(text_raw) } else { "" };
    let cm_err = "";
    if (cid == "") { cm_err = "agent:channel-memories:create requires channelId"; }
    if (cm_err == "") {
        if (text == "") { cm_err = "agent:channel-memories:create requires text"; }
    }
    if (cm_err == "") {
        if (len(text) > 500) { cm_err = "agent:channel-memories:create text too long (max 500)"; }
    }
    if (cm_err == "") {
        let crows = photon.sqlite.query(DB, "SELECT channel_id FROM projection_channels WHERE channel_id = " + sql_str(cid) + " LIMIT 1");
        if (len(crows) == 0) { cm_err = "agent:channel-memories:create unknown channel: " + cid; }
    }
    if (cm_err == "") {
        let drows = photon.sqlite.query(DB, "SELECT memory_id FROM projection_channel_memories WHERE channel_id = " + sql_str(cid) + " AND normalized_text = " + sql_str(text) + " LIMIT 1");
        if (len(drows) > 0) { cm_err = "agent:channel-memories:create duplicate memory text for this channel"; }
    }
    let mid = "";
    if (cm_err == "") {
        seed_random(now_ms());
        mid = sanitize_id("manual-" + str(now_ms()) + "-" + str(random_int(100000, 999999)) + "-" + str(random_int(100000, 999999)));
        try {
            photon.openbot.db_write("INSERT INTO projection_channel_memories(memory_id,channel_id,text,normalized_text,origin,source_turn_id,created_at,updated_at,last_event_sequence) VALUES (?1,?2,?3,?3,'manual',NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now'),strftime('%Y-%m-%dT%H:%M:%fZ','now'),(SELECT COALESCE(MAX(sequence),0) FROM orchestration_events))", [mid, cid, text]);
        } catch (e) { cm_err = "agent:channel-memories:create write failed in the Photon port"; }
    }
    if (cm_err != "") {
        {error: cm_err}
    } else {
        let rrows = photon.sqlite.query(DB, "SELECT memory_id, channel_id, text, origin, source_turn_id, created_at, updated_at FROM projection_channel_memories WHERE memory_id = " + sql_str(mid) + " LIMIT 1");
        let rrow = rrows[0];
        {id: rrow.memory_id, channelId: rrow.channel_id, text: rrow.text, origin: rrow.origin, sourceTurnId: rrow.source_turn_id, createdAt: rrow.created_at, updatedAt: rrow.updated_at}
    }
// @@ agent:channel-memories:update  REPLACE honest stub (main.as:5144-5145) [BONUS]
} else if (channel == "agent:channel-memories:update") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "RECORD") { sanitize_id(get(p, "channelId") ?? "") } else { "" };
    let mid = if (type(p) == "RECORD") { sanitize_id(get(p, "memoryId") ?? "") } else { "" };
    let text_raw = if (type(p) == "RECORD") { get(p, "text") } else { null };
    let text = if (is_string(text_raw)) { trim(text_raw) } else { "" };
    let cm_err = "";
    if (cid == "") { cm_err = "agent:channel-memories:update requires channelId"; }
    if (cm_err == "") {
        if (mid == "") { cm_err = "agent:channel-memories:update requires memoryId"; }
    }
    if (cm_err == "") {
        if (text == "") { cm_err = "agent:channel-memories:update requires text"; }
    }
    if (cm_err == "") {
        if (len(text) > 500) { cm_err = "agent:channel-memories:update text too long (max 500)"; }
    }
    if (cm_err == "") {
        let erows = photon.sqlite.query(DB, "SELECT memory_id FROM projection_channel_memories WHERE memory_id = " + sql_str(mid) + " AND channel_id = " + sql_str(cid) + " LIMIT 1");
        if (len(erows) == 0) { cm_err = "agent:channel-memories:update unknown memory for this channel: " + mid; }
    }
    if (cm_err == "") {
        let drows = photon.sqlite.query(DB, "SELECT memory_id FROM projection_channel_memories WHERE channel_id = " + sql_str(cid) + " AND normalized_text = " + sql_str(text) + " AND memory_id <> " + sql_str(mid) + " LIMIT 1");
        if (len(drows) > 0) { cm_err = "agent:channel-memories:update duplicate memory text for this channel"; }
    }
    if (cm_err == "") {
        try {
            photon.openbot.db_write("UPDATE projection_channel_memories SET text = ?1, normalized_text = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now'), last_event_sequence = (SELECT COALESCE(MAX(sequence),0) FROM orchestration_events) WHERE memory_id = ?2 AND channel_id = ?3", [text, mid, cid]);
        } catch (e) { cm_err = "agent:channel-memories:update write failed in the Photon port"; }
    }
    if (cm_err != "") {
        {error: cm_err}
    } else {
        let rrows = photon.sqlite.query(DB, "SELECT memory_id, channel_id, text, origin, source_turn_id, created_at, updated_at FROM projection_channel_memories WHERE memory_id = " + sql_str(mid) + " LIMIT 1");
        let rrow = rrows[0];
        {id: rrow.memory_id, channelId: rrow.channel_id, text: rrow.text, origin: rrow.origin, sourceTurnId: rrow.source_turn_id, createdAt: rrow.created_at, updatedAt: rrow.updated_at}
    }
// @@ agent:channel-memories:delete  REPLACE honest stub (main.as:5146-5147) [BONUS]
} else if (channel == "agent:channel-memories:delete") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "RECORD") { sanitize_id(get(p, "channelId") ?? "") } else { "" };
    let mid = if (type(p) == "RECORD") { sanitize_id(get(p, "memoryId") ?? "") } else { "" };
    let cm_err = "";
    if (cid == "") { cm_err = "agent:channel-memories:delete requires channelId"; }
    if (cm_err == "") {
        if (mid == "") { cm_err = "agent:channel-memories:delete requires memoryId"; }
    }
    if (cm_err == "") {
        try {
            photon.openbot.db_write("DELETE FROM projection_channel_memories WHERE memory_id = ?1 AND channel_id = ?2", [mid, cid]);
        } catch (e) { cm_err = "agent:channel-memories:delete write failed in the Photon port"; }
    }
    if (cm_err != "") {
        {error: cm_err}
    } else {
        null
    }
// @@ agent:channel-memories:clear  REPLACE honest stub (main.as:5148-5149) [BONUS]
} else if (channel == "agent:channel-memories:clear") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let cid = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "channelId") ?? "") };
    let cm_err = "";
    if (cid == "") { cm_err = "agent:channel-memories:clear requires channelId"; }
    if (cm_err == "") {
        try {
            photon.openbot.db_write("DELETE FROM projection_channel_memories WHERE channel_id = ?1", [cid]);
        } catch (e) { cm_err = "agent:channel-memories:clear write failed in the Photon port"; }
    }
    if (cm_err != "") {
        {error: cm_err}
    } else {
        null
    }
// @@ workflows:export-file  REPLACE honest stub (main.as:1743-1744)
} else if (channel == "agent:channel-routines:list") {
    []
} else if (channel == "agent:channel-routines:create") {
    {error: "agent:channel-routines:create not available in the Photon port (local mode)"}
} else if (channel == "agent:channel-routines:update") {
    {error: "agent:channel-routines:update not available in the Photon port (local mode)"}
} else if (channel == "agent:channel-routines:delete") {
    {error: "agent:channel-routines:delete not available in the Photon port (local mode)"}
} else if (channel == "agent:channel-routines:test") {
    {error: "agent:channel-routines:test not available in the Photon port (local mode)"}
} else if (channel == "agent:channel-routines:runs") {
    []

// --- agent:admin:*browser* ---
} else if (channel == "agent:admin:list-browser-profiles") {
    {profiles: [], sharedAgentIds: []}
} else if (channel == "agent:admin:create-browser-profile") {
    {error: "agent:admin:create-browser-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:edit-browser-profile") {
    {error: "agent:admin:edit-browser-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:clear-browser-data") {
    {error: "agent:admin:clear-browser-data not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:delete-browser-profile") {
    {error: "agent:admin:delete-browser-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:get-browser-profile") {
    {error: "agent:admin:get-browser-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:update-browser-profile") {
    {error: "agent:admin:update-browser-profile not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:list-browser-proxies") {
    {proxies: [], computers: []}
} else if (channel == "agent:admin:save-browser-proxy") {
    {error: "agent:admin:save-browser-proxy not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:delete-browser-proxy") {
    {error: "agent:admin:delete-browser-proxy not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:set-browser-profile-proxy") {
    {error: "agent:admin:set-browser-profile-proxy not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:get-browser-computer-sharing") {
    null
} else if (channel == "agent:admin:set-browser-computer-sharing") {
    {error: "agent:admin:set-browser-computer-sharing not available in the Photon port (local mode)"}
} else if (channel == "agent:admin:list-browser-tab-profiles") {
    filter(map(photon.browser.tab_list(), fn(t) {
        let raw_id = get(t, "id") ?? get(t, "tabId") ?? "";
        {tabId: if (type(raw_id) == "STRING") { raw_id } else { "" }, name: null, hue: null}
    }), fn(e) { type(e.tabId) == "STRING" && len(e.tabId) > 0 })

// --- servers:mcp:* ---
} else if (channel == "servers:mcp:save") {
    let mp = arg_payload(args[0] ?? {});
    let mc = if (type(mp) == "RECORD") { get(mp, "config") ?? {} } else { {} };
    let merr = mcp_check(mc);
    if (merr != "") { {error: merr} } else {
        let mlist = mcp_list_load();
        let mid_in = if (type(get(mc, "id")) == "STRING") { sanitize_id(get(mc, "id")) } else { "" };
        seed_random(now_ms());
        let mid = if (len(mid_in) > 0) { mid_in } else { sanitize_id("mcp-" + str(now_ms()) + "-" + str(random_int(100000, 999999999))) };
        let men = if (type(get(mc, "enabled")) == "BOOLEAN") { get(mc, "enabled") } else { true };
        let mrow = mcp_clean(mc, mid, men);
        let mfound = len(filter(mlist, fn(r) { get(r, "id") == mid })) > 0;
        let mnext = if (mfound) { map(mlist, fn(r) { if (get(r, "id") == mid) { mrow } else { r } }) } else { push(mlist, mrow) };
        mcp_list_save(mnext)
    }
} else if (channel == "servers:mcp:remove") {
    let mp = arg_payload(args[0] ?? {});
    let mrm = if (type(mp) == "RECORD") { sanitize_id(mcp_str(get(mp, "mcpServerId"))) } else { "" };
    let mlist = mcp_list_load();
    mcp_list_save(filter(mlist, fn(r) { get(r, "id") != mrm }))
} else if (channel == "servers:mcp:set-enabled") {
    let mp = arg_payload(args[0] ?? {});
    let msid = if (type(mp) == "RECORD") { sanitize_id(mcp_str(get(mp, "mcpServerId"))) } else { "" };
    let men = if (type(mp) == "RECORD" && type(get(mp, "enabled")) == "BOOLEAN") { get(mp, "enabled") } else { false };
    let mlist = mcp_list_load();
    mcp_list_save(map(mlist, fn(r) { if (get(r, "id") == msid) { merge(r, {enabled: men}) } else { r } }))
} else if (channel == "servers:mcp:test") {
    {error: "servers:mcp:test not available in the Photon port (local mode)"}
} else if (channel == "servers:mcp:sign-in") {
    {error: "servers:mcp:sign-in not available in the Photon port (local mode)"}
} else if (channel == "servers:mcp:sign-in-page") {
    null
} else if (channel == "servers:mcp:sign-in-relay") {
    null
} else if (channel == "servers:mcp:open-sign-in-relay") {
    {error: "servers:mcp:open-sign-in-relay not available in the Photon port (local mode)"}
} else if (channel == "servers:mcp:complete-sign-in-relay") {
    {error: "servers:mcp:complete-sign-in-relay not available in the Photon port (local mode)"}
} else if (channel == "servers:mcp:cancel-sign-in") {
    null
} else if (channel == "servers:mcp:copy-sign-in-link") {
    {error: "servers:mcp:copy-sign-in-link not available in the Photon port (local mode)"}
} else if (channel == "servers:mcp:sign-out") {
    []
} else if (channel == "servers:mcp:list-sign-ins") {
    []
} else if (channel == "servers:mcp:sign-in-app") {
    {redirectUrl: null, app: null}
} else if (channel == "servers:mcp:save-sign-in-app") {
    {error: "servers:mcp:save-sign-in-app not available in the Photon port (local mode)"}
} else if (channel == "servers:mcp:remove-sign-in-app") {
    {redirectUrl: null, app: null}
} else if (channel == "servers:mcp:get-access") {
    let own = read_own("mcp-access");
    let src = if (type(own) == "RECORD" && type(get(own, "revision")) == "INTEGER") { own } else { read_json_file(CFG + "openbot-mcp-access-v1.json") };
    let levels = ["none", "use", "manage"];
    let rev_raw = get(src, "revision") ?? 0;
    let revision = if (type(rev_raw) == "INTEGER" && rev_raw >= 0) { rev_raw } else { 0 };
    let mine_out = {};
    let mine_raw = get(src, "mine") ?? {};
    if (type(mine_raw) == "RECORD") {
        for (mid in mine_raw) {
            let lvl = get(mine_raw, mid);
            let clean_mid = sanitize_id(mid);
            if (clean_mid != "" && lvl in levels) {
                mine_out[clean_mid] = lvl;
            }
        }
    }
    let servers_out = {};
    let servers_raw = get(src, "servers") ?? {};
    if (type(servers_raw) == "RECORD") {
        for (srv_id in servers_raw) {
            let acc = get(servers_raw, srv_id);
            let clean_id = sanitize_id(srv_id);
            if (type(acc) == "RECORD" && clean_id != "" && (get(acc, "everyone") ?? "") in levels) {
                let agents_raw = get(acc, "agents") ?? null;
                let agents_out = if (type(agents_raw) == "ARRAY") { filter(map(agents_raw, fn(a) { if (type(a) == "STRING") { sanitize_id(a) } else { "" } }), fn(a) { len(a) > 0 }) } else { null };
                let roles_out = {};
                let roles_raw = get(acc, "roles") ?? {};
                if (type(roles_raw) == "RECORD") {
                    for (rid in roles_raw) {
                        let rlvl = get(roles_raw, rid);
                        let clean_rid = sanitize_id(rid);
                        if (clean_rid != "" && rlvl in levels) {
                            roles_out[clean_rid] = rlvl;
                        }
                    }
                }
                servers_out[clean_id] = {agents: agents_out, everyone: get(acc, "everyone"), roles: roles_out};
            }
        }
    }
    {revision: revision, mine: mine_out, servers: servers_out}
} else if (channel == "servers:mcp:set-access") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let levels = ["none", "use", "manage"];
    let own = read_own("mcp-access");
    let stored_rev_raw = if (type(own) == "RECORD") { get(own, "revision") ?? 0 } else { 0 };
    let stored_rev = if (type(stored_rev_raw) == "INTEGER" && stored_rev_raw >= 0) { stored_rev_raw } else { 0 };
    let mine_out = {};
    let mine_raw = if (type(p) == "RECORD") { get(p, "mine") ?? {} } else { {} };
    if (type(mine_raw) == "RECORD") {
        for (mid in mine_raw) {
            let lvl = get(mine_raw, mid);
            let clean_mid = sanitize_id(mid);
            if (clean_mid != "" && lvl in levels) {
                mine_out[clean_mid] = lvl;
            }
        }
    }
    let servers_out = {};
    let servers_raw = if (type(p) == "RECORD") { get(p, "servers") ?? {} } else { {} };
    if (type(servers_raw) == "RECORD") {
        for (srv_id in servers_raw) {
            let acc = get(servers_raw, srv_id);
            let clean_id = sanitize_id(srv_id);
            if (type(acc) == "RECORD" && clean_id != "" && (get(acc, "everyone") ?? "") in levels) {
                let agents_raw = get(acc, "agents") ?? null;
                let agents_out = if (type(agents_raw) == "ARRAY") { filter(map(agents_raw, fn(a) { if (type(a) == "STRING") { sanitize_id(a) } else { "" } }), fn(a) { len(a) > 0 }) } else { null };
                let roles_out = {};
                let roles_raw = get(acc, "roles") ?? {};
                if (type(roles_raw) == "RECORD") {
                    for (rid in roles_raw) {
                        let rlvl = get(roles_raw, rid);
                        let clean_rid = sanitize_id(rid);
                        if (clean_rid != "" && rlvl in levels) {
                            roles_out[clean_rid] = rlvl;
                        }
                    }
                }
                servers_out[clean_id] = {agents: agents_out, everyone: get(acc, "everyone"), roles: roles_out};
            }
        }
    }
    let snap = {revision: stored_rev + 1, mine: mine_out, servers: servers_out};
    write_own("mcp-access", snap);
    snap

// --- auth:company-sign-in:* ---
} else if (channel == "auth:company-sign-in:get") {
    {redirectUri: "https://openbot.run/auth/company/callback", scimUrl: "https://openbot.run/scim/v2", domainRecord: {name: "", value: ""}, domainCheck: false, connection: null}
} else if (channel == "auth:company-sign-in:test") {
    {error: "auth:company-sign-in:test not available in the Photon port (local mode)"}
} else if (channel == "auth:company-sign-in:cancel-test") {
    null
} else if (channel == "auth:company-sign-in:set-enabled") {
    {error: "auth:company-sign-in:set-enabled not available in the Photon port (local mode)"}
} else if (channel == "auth:company-sign-in:remove") {
    {error: "auth:company-sign-in:remove not available in the Photon port (local mode)"}
} else if (channel == "auth:company-sign-in:create-scim-token") {
    {error: "auth:company-sign-in:create-scim-token not available in the Photon port (local mode)"}
} else if (channel == "auth:company-sign-in:revoke-scim-token") {
    {error: "auth:company-sign-in:revoke-scim-token not available in the Photon port (local mode)"}

// --- workflows:setPaused ---
} else if (channel == "workflows:setPaused") {
    // Payload: {workflowId, paused:boolean}. Guard: isWorkflowSummary
    // (paused key present ONLY when true).
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let prec = if (type(p) == "RECORD") { p } else { {} };
    let wid = sanitize_id(get(prec, "workflowId") ?? "");
    let paused_raw = get(prec, "paused");
    if (len(wid) == 0 || len(wid) > 128 || type(paused_raw) != "BOOLEAN") {
        {error: "workflows:setPaused invalid workflowId or paused"}
    } else {
        let affected = -1;
        try { affected = photon.sqlite.write(DB, "UPDATE workflows SET paused = ?, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE workflow_id = ?", [if (paused_raw) { 1 } else { 0 }, wid]); } catch (e) { affected = -1; }
        let summary = if (affected == 1) { wf_summary_for(wid) } else { null };
        if (summary == null) { {error: "workflows:setPaused workflow not found: " + wid} } else { summary }
    }
    // (no closing brace here: the following "} else {" unimplemented arm
    //  in main.as closes this branch, per chain convention)
} else {
    {error: "unimplemented channel: " + channel}
};

// Only a STRING error is a transport error. Success shapes may
// carry error:null (disconnected-status records) — those must
// stay wrapped as {value: ...} (audit E §5.0).
if (type(out) == "RECORD" && type(get(out, "error")) == "STRING") {
    json_stringify(out)
} else {
    json_stringify({value: out})
}
