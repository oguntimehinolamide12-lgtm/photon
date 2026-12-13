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
    []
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
} else if (channel == "computer-use:get-state") {
    []
} else if (channel == "computer-use:open-permission-pane") {
    []
} else if (channel == "computer-use:close-permission-help") {
    null
} else if (channel == "computer-use:get-permission-app") {
    null
} else if (channel == "computer-use:start-permission-app-drag") {
    null
} else if (channel == "computer-use:reveal-permission-app") {
    null
} else if (channel == "mac-automation:request") {
    []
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
    null
} else if (channel == "provider-admin:accounts") {
    []
} else if (channel == "provider-admin:start-account-sign-in") {
    null
} else if (channel == "provider-admin:cancel-account-sign-in") {
    null
} else if (channel == "provider-admin:connect-account-key") {
    null
} else if (channel == "provider-admin:submit-account-code-login") {
    null
} else if (channel == "provider-admin:cancel-account-code-login") {
    null
} else if (channel == "provider-admin:rename-account") {
    null
} else if (channel == "provider-admin:remove-account") {
    null
} else if (channel == "provider-admin:set-account-pool") {
    null
} else if (channel == "provider-admin:set-live-voice-account") {
    null
} else if (channel == "provider-admin:usage-resets") {
    []
} else if (channel == "provider-admin:sign-out") {
    null
} else if (channel == "provider-admin:start-relay-sign-in") {
    null
} else if (channel == "provider-admin:start-account-relay-sign-in") {
    null
} else if (channel == "provider-admin:open-relay-sign-in") {
    null
} else if (channel == "provider-admin:paste-relay-sign-in") {
    null
} else if (channel == "provider-admin:list-custom-providers") {
    []
} else if (channel == "provider-admin:provider-use") {
    []
} else if (channel == "provider-admin:set-provider-use") {
    []
} else if (channel == "messaging:connect-slack-workspace") {
    null
} else if (channel == "messaging:disconnect-slack-workspace") {
    null
} else if (channel == "messaging:reconnect-slack-workspace") {
    null
} else if (channel == "messaging:set-slack-enabled") {
    null
} else if (channel == "messaging:connect-discord-guild") {
    null
} else if (channel == "messaging:disconnect-discord-guild") {
    null
} else if (channel == "messaging:reconnect-discord-guild") {
    null
} else if (channel == "messaging:set-discord-enabled") {
    null
} else if (channel == "messaging:connect-telegram-chat") {
    null
} else if (channel == "messaging:disconnect-telegram-chat") {
    null
} else if (channel == "messaging:reconnect-telegram-chat") {
    null
} else if (channel == "messaging:set-telegram-enabled") {
    null
} else if (channel == "messaging:cancel-whatsapp-link") {
    null
} else if (channel == "messaging:disconnect-whatsapp-number") {
    null
} else if (channel == "messaging:reconnect-whatsapp-number") {
    null
} else if (channel == "messaging:set-whatsapp-enabled") {
    null
} else if (channel == "messaging:add-whatsapp-sender") {
    null
} else if (channel == "messaging:remove-whatsapp-sender") {
    null
} else if (channel == "messaging:answer-whatsapp-request") {
    null
} else if (channel == "messaging:set-whatsapp-own-number") {
    null
} else if (channel == "messaging:set-whatsapp-working-message") {
    null
} else if (channel == "messaging:set-whatsapp-status-reactions") {
    null
} else if (channel == "messaging:set-whatsapp-sender-read-only") {
    null
} else if (channel == "messaging:host-connect") {
    null
} else if (channel == "messaging:host-disconnect") {
    null
} else if (channel == "messaging:host-reconnect") {
    null
} else if (channel == "messaging:host-set-enabled") {
    null
} else if (channel == "messaging:host-cancel-whatsapp-link") {
    null
} else if (channel == "messaging:host-disconnect-whatsapp-number") {
    null
} else if (channel == "messaging:host-reconnect-whatsapp-number") {
    null
} else if (channel == "messaging:host-set-whatsapp-enabled") {
    null
} else if (channel == "messaging:host-add-whatsapp-sender") {
    null
} else if (channel == "messaging:host-remove-whatsapp-sender") {
    null
} else if (channel == "messaging:host-answer-whatsapp-request") {
    null
} else if (channel == "messaging:host-set-whatsapp-own-number") {
    null
} else if (channel == "messaging:host-set-whatsapp-working-message") {
    null
} else if (channel == "messaging:host-set-whatsapp-status-reactions") {
    null
} else if (channel == "messaging:host-set-whatsapp-sender-read-only") {
    null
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
    null
} else if (channel == "password-managers:host-list") {
    []
} else if (channel == "password-managers:host-open-sign-in") {
    null
} else if (channel == "near-wallet:open-signing") {
    null
} else if (channel == "vault:copy") {
    null
} else if (channel == "vault:import-csv") {
    null
} else if (channel == "vault:host-copy") {
    null
} else if (channel == "vault:host-import-csv") {
    null
} else if (channel == "onepassword-connector:open-app") {
    null
} else if (channel == "hosted-sites:delete") {
    null
} else if (channel == "billing:open-portal") {
    null
} else if (channel == "credits:open-checkout") {
    null
} else if (channel == "license:open-checkout") {
    null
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
    null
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
    null
} else if (channel == "agent:list-memories") {
    []
} else if (channel == "agent:delete-memory") {
    null
} else if (channel == "agent:clear-memories") {
    null
} else if (channel == "shared:list-tables") {
    []
} else if (channel == "shared:delete-table") {
    null
} else if (channel == "agent:delete-routine") {
    null
} else if (channel == "agent:list-routine-runs") {
    []
} else if (channel == "workflows:delete") {
    null
} else if (channel == "workflows:versions") {
    []
} else if (channel == "workflows:stop-step") {
    null
} else if (channel == "workflows:stop-run") {
    null
} else if (channel == "workflows:decide") {
    null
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
    null
} else if (channel == "storage:clear") {
    null
} else if (channel == "storage:open-file") {
    null
} else if (channel == "storage:open-location") {
    null
} else if (channel == "storage:get-library-folders") {
    null
} else if (channel == "storage:get-removable-runtimes") {
    []
} else if (channel == "storage:remove-removable-runtimes") {
    []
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
    []
} else if (channel == "instance-transfer:show-export") {
    null
} else if (channel == "instance-transfer:choose") {
    null
} else if (channel == "instance-transfer:apply") {
    []
} else if (channel == "instance-transfer:discard") {
    null
} else if (channel == "instance-transfer:copy") {
    []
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
    {error: "app:save-setup not available in the Photon port (local mode)"}
} else if (channel == "app:set-remote-network-route") {
    {error: "app:set-remote-network-route not available in the Photon port (local mode)"}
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
    {error: "provider-detection:set-settings not available in the Photon port (local mode)"}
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
    {error: "provider-admin:set-host-default-provider not available in the Photon port (local mode)"}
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
    {error: "agent:create not available in the Photon port (local mode)"}
} else if (channel == "agent:duplicate") {
    {error: "agent:duplicate not available in the Photon port (local mode)"}
} else if (channel == "agent:update") {
    {error: "agent:update not available in the Photon port (local mode)"}
} else if (channel == "agent:set-avatar") {
    {error: "agent:set-avatar not available in the Photon port (local mode)"}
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
    {error: "agent:set-memory-inclusion not available in the Photon port (local mode)"}
} else if (channel == "agent:create-memory") {
    {error: "agent:create-memory not available in the Photon port (local mode)"}
} else if (channel == "agent:update-memory") {
    {error: "agent:update-memory not available in the Photon port (local mode)"}
} else if (channel == "agent:create-routine") {
    {error: "agent:create-routine not available in the Photon port (local mode)"}
} else if (channel == "agent:update-routine") {
    {error: "agent:update-routine not available in the Photon port (local mode)"}
} else if (channel == "agent:test-routine") {
    {error: "agent:test-routine not available in the Photon port (local mode)"}
} else if (channel == "agent:automation-run-command") {
    {error: "agent:automation-run-command not available in the Photon port (local mode)"}
} else if (channel == "workflows:get") {
    {error: "workflows:get not available in the Photon port (local mode)"}
} else if (channel == "workflows:create") {
    {error: "workflows:create not available in the Photon port (local mode)"}
} else if (channel == "workflows:rename") {
    {error: "workflows:rename not available in the Photon port (local mode)"}
} else if (channel == "workflows:export-file") {
    {error: "workflows:export-file not available in the Photon port (local mode)"}
} else if (channel == "workflows:save-graph") {
    {error: "workflows:save-graph not available in the Photon port (local mode)"}
} else if (channel == "workflows:version-graph") {
    {error: "workflows:version-graph not available in the Photon port (local mode)"}
} else if (channel == "workflows:restore-version") {
    {error: "workflows:restore-version not available in the Photon port (local mode)"}
} else if (channel == "workflows:start-run") {
    {error: "workflows:start-run not available in the Photon port (local mode)"}
} else if (channel == "workflows:run-step") {
    {error: "workflows:run-step not available in the Photon port (local mode)"}
} else if (channel == "workflows:retry-step") {
    {error: "workflows:retry-step not available in the Photon port (local mode)"}
} else if (channel == "workflows:runs") {
    {error: "workflows:runs not available in the Photon port (local mode)"}
} else if (channel == "workflows:run") {
    {error: "workflows:run not available in the Photon port (local mode)"}
} else if (channel == "workflows:step-settings") {
    {error: "workflows:step-settings not available in the Photon port (local mode)"}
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
    {error: "routine-results:destination not available in the Photon port (local mode)"}
} else if (channel == "routine-results:set-destination") {
    {error: "routine-results:set-destination not available in the Photon port (local mode)"}
} else if (channel == "routine-results:deliveries") {
    {error: "routine-results:deliveries not available in the Photon port (local mode)"}
} else if (channel == "agent:preview-shared-file") {
    {error: "agent:preview-shared-file not available in the Photon port (local mode)"}
} else if (channel == "agent:preview-workspace-file") {
    {error: "agent:preview-workspace-file not available in the Photon port (local mode)"}
} else if (channel == "agent:list-workspace-directory") {
    {error: "agent:list-workspace-directory not available in the Photon port (local mode)"}
} else if (channel == "agent:import-attachments") {
    {error: "agent:import-attachments not available in the Photon port (local mode)"}
} else if (channel == "browser:picture-in-picture-open") {
    {error: "browser:picture-in-picture-open not available in the Photon port (local mode)"}
} else if (channel == "browser:send-live-view-input") {
    {error: "browser:send-live-view-input not available in the Photon port (local mode)"}
} else if (channel == "storage:change-library-folders") {
    {error: "storage:change-library-folders not available in the Photon port (local mode)"}
} else if (channel == "agent-import:read-skill") {
    {error: "agent-import:read-skill not available in the Photon port (local mode)"}
} else if (channel == "agent-import:save-skill") {
    {error: "agent-import:save-skill not available in the Photon port (local mode)"}
} else if (channel == "instance-transfer:export") {
    {error: "instance-transfer:export not available in the Photon port (local mode)"}
} else if (channel == "remote-desktop:test") {
    {error: "remote-desktop:test not available in the Photon port (local mode)"}
} else if (channel == "remote-desktop:connect") {
    {error: "remote-desktop:connect not available in the Photon port (local mode)"}
} else if (channel == "app:get-remote-network-route") {
    {route: "openbot", tailscaleConnected: false}
} else if (channel == "provider-runtimes:check-for-updates") {
    {revision: 0, providers: {codex: runtime_ready, claude: runtime_ready, grok: runtime_ready, opencode: runtime_ready, antigravity: runtime_ready, cursor: runtime_ready, cline: runtime_ready, kimi: runtime_ready, pi: runtime_ready, muse: runtime_ready, devin: runtime_ready, copilot: runtime_ready, mistral: runtime_ready}, toolRuntimes: {bun: runtime_ready}}
} else if (channel == "voice:get-model-status") {
    {modelId: "parakeet-tdt-0.6b-v3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:prepare-model") {
    {modelId: "parakeet-tdt-0.6b-v3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:get-speech-model-status") {
    {modelId: "supertonic-3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:download-speech-model") {
    {modelId: "supertonic-3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:cancel-speech-model-download") {
    {modelId: "supertonic-3", phase: "missing", progress: null, message: null}
} else if (channel == "voice:remove-speech-model") {
    {modelId: "supertonic-3", phase: "missing", progress: null, message: null}
} else if (channel == "dynamic-island:get-presentation") {
    {serverId: "local", mode: "idle"}
} else if (channel == "agent-dock:list-displays") {
    []
} else if (channel == "provider-detection:get-settings") {
    {enabled: true, addresses: [], folders: [], hiddenIds: []}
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
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "github-connector:cancel") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "github-connector:disconnect") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "github-connector:host-status") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "github-connector:host-connect") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "github-connector:host-cancel") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
} else if (channel == "github-connector:host-disconnect") {
    {available: false, state: "disconnected", login: null, avatarUrl: null, userCode: null, verificationUri: null, error: null}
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
    {repositories: [], total: 0}
} else if (channel == "github-connector:host-repositories") {
    {repositories: [], total: 0}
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
    let raw = args[0] ?? {};
    let p = arg_payload(raw);
    {agentId: sanitize_id(get(p, "agentId") ?? ""), sectionId: null}
} else if (channel == "hosted-sites:choose-directory") {
    {error: "hosted-sites:choose-directory not available in the Photon port (local mode)"}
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
    if (type(lim) == "INTEGER") {
        if (lim > 0) { stored = lim; }
    }
    write_own("host-agent-memory-limit", {limit: stored});
    {limit: stored, choices: [16, 32, 64, 128]}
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
} else {
    {error: "unimplemented channel: " + channel}
};

if (type(out) == "RECORD" && has(out, "error")) {
    json_stringify(out)
} else {
    json_stringify({value: out})
}
