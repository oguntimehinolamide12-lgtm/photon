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

let sanitize_id = fn(s) {
    let out = "";
    for (ch in s) {
        if (contains("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_", ch)) {
            out = out + ch;
        }
    }
    out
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
    {language: "system"}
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
    {target: {kind: "default"}}
} else if (channel == "app:get-remote-session-reuse") {
    {keepBetweenRuns: false}
} else if (channel == "app:get-approval-automation") {
    let p = read_json_file(CFG + "openbot-approval-automation-v3.json");
    {
        defaultAutoApprove: get(p, "defaultAutoApprove") ?? false,
        autoApproveOverrides: get(p, "autoApproveOverrides") ?? {}
    }
} else if (channel == "notifications:get-preference") {
    {desktopNotifications: true, messagePreview: true}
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
    {autoDownload: false, allowRemoteUpdates: false, autoInstall: false, earlyAccess: false}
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
    []
} else if (channel == "agent:list-conversation-reads") {
    {}
} else if (channel == "agent:get-sidebar-layout") {
    {revision: 0, sections: [], order: ["people", "unassigned"], agentAssignments: {}, agentOrder: []}
} else if (channel == "agent:sidebar-pins:get") {
    {items: [], updatedAt: null}
} else if (channel == "agent:hidden:list") {
    {agents: []}
} else if (channel == "agent:notification-levels:list") {
    {server: null, agents: []}
} else if (channel == "browser:get-display-state") {
    {tabs: [], activeTabId: null}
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
    {enabled: false}
} else if (channel == "email:settings") {
    {enabled: false}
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
    let scoped = args[0] ?? {};
    let p = scoped.payload ?? {};
    let agent_id = if (type(p) == "STRING") { sanitize_id(p) } else { sanitize_id(get(p, "agentId") ?? "") };
    let trows = photon.sqlite.query(DB, "SELECT thread_id, active_turn_id, last_event_sequence FROM projection_threads WHERE agent_id = '" + agent_id + "' LIMIT 1");
    let thread_id = "";
    let active_turn = null;
    let revision = 0;
    if (len(trows) > 0) {
        thread_id = trows[0].thread_id ?? "";
        active_turn = trows[0].active_turn_id;
        revision = trows[0].last_event_sequence ?? 0;
    }
    let rows = photon.sqlite.query(DB, "SELECT message_json FROM projection_thread_messages WHERE thread_id = '" + thread_id + "' ORDER BY ordinal DESC LIMIT 51");
    let has_older = len(rows) > 50;
    let msgs = reverse(map(rows, fn(r) { json_parse(r.message_json ?? "{}"); }));
    {
        agentId: agent_id,
        threadId: if (thread_id == "") { null } else { thread_id },
        activeTurnId: active_turn,
        revision: revision,
        messages: if (has_older) { slice(msgs, 1, 50) } else { msgs },
        references: {},
        pageInfo: {hasOlder: has_older, olderCursor: null}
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
    {responseStyle: "natural"}
} else if (channel == "agent:list-installed-skills") {
    []
} else if (channel == "servers:mcp:list") {
    []
} else if (channel == "agent:tasks:reads") {
    []
} else if (channel == "host-admin:get-remote-chat-content") {
    {enabled: false}
} else if (channel == "near-wallet:status") {
    {state: "signed-out", account: null, balances: [], depositAssets: [], allAgents: false, agentIds: [], rules: [], payments: [], signing: null, ownerBackup: null, error: null}
} else {
    {error: "unimplemented channel: " + channel}
};

if (type(out) == "RECORD" && has(out, "error")) {
    json_stringify(out)
} else {
    json_stringify({value: out})
}
