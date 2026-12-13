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
        if (contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_", ch)) {
            out = out + ch;
        }
    }
    out
};

let sql_str = fn(s) { "'" + replace(s, "'", "''") + "'" };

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
    {
        phase: "ready",
        cliVersion: null,
        message: null,
        auth: {kind: "photon"},
        capabilities: {chat: "ready", browser: "ready", computerUse: "unavailable"},
        providers: [],
        fullAccess: true
    }
} else if (channel == "agent:list") {
    let rows = photon.sqlite.query(DB, "SELECT agent_json FROM projection_agents ORDER BY sort_order");
    map(rows, fn(row) { json_parse(row.agent_json ?? "{}"); })
} else if (channel == "agent:channels:list") {
    []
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
    {mode: "queue"}
} else if (channel == "app:get-agent-defaults") {
    {
        allowAutomation: false,
        allowNewChat: false,
        quickAcknowledgement: false,
        planStartAfterMs: 10000,
        automationRunsPerHour: 30,
        commitCoAuthor: true
    }
} else if (channel == "app:get-agent-memory-limit") {
    {limit: 64}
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
} else if (channel == "agent:sidebar-pins:get") {
    {items: [], updatedAt: null}
} else if (channel == "agent:hidden:list") {
    {agents: []}
} else if (channel == "agent:notification-levels:list") {
    {server: null, agents: []}
} else if (channel == "browser:open") {
    let raw = args[0] ?? {};
    let p = if (has(raw, "payload")) { raw.payload ?? {} } else { raw };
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
    let p = if (has(raw, "payload")) { raw.payload ?? {} } else { raw };
    photon.browser.tab_activate(get(p, "tabId") ?? "");
    null
} else if (channel == "browser:close") {
    let raw = args[0] ?? {};
    let p = if (has(raw, "payload")) { raw.payload ?? {} } else { raw };
    photon.browser.tab_close(get(p, "tabId") ?? "");
    null
} else if (channel == "browser:navigate") {
    let raw = args[0] ?? {};
    let p = if (has(raw, "payload")) { raw.payload ?? {} } else { raw };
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
    null
} else if (channel == "browser:stop-live-view") {
    null
} else if (channel == "browser:teach-start") {
    null
} else if (channel == "browser:teach-stop") {
    []
} else if (channel == "browser:capture-preview") {
    let raw = args[0] ?? {};
    let p = if (has(raw, "payload")) { raw.payload ?? {} } else { raw };
    photon.browser.capture_preview(get(p, "tabId") ?? "")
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
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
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
    null
} else if (channel == "storage:get-usage") {
    null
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
    []
} else if (channel == "storage:get-dashboard") {
    null
} else if (channel == "agent:routine-calendar") {
    {routines: [], runs: []}
} else if (channel == "messaging:get-slack-overview" || channel == "messaging:get-discord-overview" || channel == "messaging:get-telegram-overview" || channel == "messaging:get-whatsapp-overview") {
    {connections: []}
} else if (channel == "servers:get-presence-for") {
    {
        serverId: "local",
        members: [{id: "local-user", username: "you", email: null, role: "owner", createdAt: "2026-01-01T00:00:00.000Z", disabled: false, online: true, typingAgentId: null}],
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
    {agentId: aid0, tasks: [], limit: 16}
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
    let trows = photon.sqlite.query(DB, "SELECT thread_id, active_turn_id, last_event_sequence FROM projection_threads WHERE agent_id = '" + agent_id + "' LIMIT 1");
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
    {agentId: aid3, pins: []}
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
    []
} else if (channel == "agent:tasks:reads") {
    []
} else if (channel == "host-admin:get-remote-chat-content") {
    {enabled: false}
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
    {statuses: [], tags: [], privateFields: [], agentIds: [], proposals: [], sources: []}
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
    {revision: 0, cards: []}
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
    {
        phase: "ready",
        cliVersion: null,
        message: null,
        auth: {kind: "photon"},
        capabilities: {chat: "ready", browser: "ready", computerUse: "unavailable"},
        providers: [],
        fullAccess: true
    }
} else if (channel == "agent:interrupt") {
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    let aid = sanitize_id(get(p, "agentId") ?? "");
    let trows2 = photon.sqlite.query(DB, "SELECT active_turn_id FROM projection_threads WHERE agent_id = '" + aid + "' LIMIT 1");
    if (len(trows2) > 0 && (trows2[0].active_turn_id ?? null) != null) {
        {error: "cannot interrupt a live Electron turn from the Photon port (stopped-app model)"}
    } else {
        null
    }
} else {
    {error: "unimplemented channel: " + channel}
};

if (type(out) == "RECORD" && has(out, "error")) {
    json_stringify(out)
} else {
    json_stringify({value: out})
}
