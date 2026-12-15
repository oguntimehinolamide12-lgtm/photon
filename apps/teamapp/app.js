/* Photon Team — thin web client for the daemon's Team API v1.
 *
 * Auth model (master-free by design):
 *   - The daemon master token is NEVER used here. The owner mints a
 *     single-use invite out-of-band (POST /api/team/v1/invites with
 *     the master token, from curl/the Photon console).
 *   - POST /api/team/v1/join {inviteToken, displayName} returns
 *     {member, sessionToken, sessionExpiresAt}; only that member
 *     sessionToken is stored (localStorage key "photon-team-session")
 *     and sent as a Bearer token to the member endpoints.
 *   - This file is external (not inline) because untrusted apps are
 *     served under script-src 'self' — see app.toml.
 *
 * Team API contracts used (crates/photon-daemon/src/main.rs):
 *   POST /api/team/v1/join                         team_join (201)
 *   GET  /api/team/v1/agents                      team_list_agents
 *   POST /api/team/v1/agents/{id}/messages        team_send_message (202)
 *   POST /api/team/v1/presence/heartbeat          team_heartbeat
 *   GET  /api/team/v1/events?token=<sessionToken> handle_team_sse
 *          (EventSource cannot set Authorization, hence ?token=;
 *           Bearer is also accepted by the daemon)
 * SSE payloads are flat JSON on unnamed `data:` lines; the `event`
 * field inside the JSON is one of: "presence", "agent.invalidated"
 * {agentId, revision}, "agent.status" {ready, revision}. There are
 * no named SSE events and no message-content/delta events in v1.
 */
(function () {
  "use strict";

  var STORAGE_KEY = "photon-team-session";
  var API_BASE = "/api/team/v1";
  var HEARTBEAT_MS = 30000;

  var session = null;            // {member:{id,username}, sessionToken, sessionExpiresAt}
  var agents = [];               // last GET /agents result
  var selectedAgentId = null;
  var messagesByAgent = {};      // agentId -> [local messages] (v1 has no history API)
  var updatedAgents = {};        // agentId -> true when SSE reports activity
  var lastInvalidatedRevision = {};
  var eventSource = null;
  var heartbeatTimer = null;

  function $(id) { return document.getElementById(id); }

  /* ---------------- session storage ---------------- */

  function storageGet() {
    try { return window.localStorage.getItem(STORAGE_KEY); } catch (e) { return null; }
  }
  function storageSet(value) {
    try { window.localStorage.setItem(STORAGE_KEY, value); } catch (e) { /* in-memory only */ }
  }
  function storageRemove() {
    try { window.localStorage.removeItem(STORAGE_KEY); } catch (e) { /* ignore */ }
  }

  function loadSession() {
    var raw = storageGet();
    if (!raw) return null;
    var parsed;
    try { parsed = JSON.parse(raw); } catch (e) { storageRemove(); return null; }
    if (!parsed || !parsed.sessionToken || !parsed.member || !parsed.member.id) {
      storageRemove();
      return null;
    }
    if (parsed.sessionExpiresAt) {
      var exp = Date.parse(parsed.sessionExpiresAt);
      if (!isNaN(exp) && exp <= Date.now()) { storageRemove(); return null; }
    }
    return parsed;
  }

  function saveSession(next) {
    session = next;
    storageSet(JSON.stringify(next));
  }

  function clearSession() {
    session = null;
    storageRemove();
    stopHeartbeat();
    closeEvents();
    agents = [];
    selectedAgentId = null;
    messagesByAgent = {};
    updatedAgents = {};
    lastInvalidatedRevision = {};
  }

  /* ---------------- API helper ---------------- */

  function apiError(status, data, fallback) {
    var msg = (data && data.error) ? String(data.error) : fallback;
    var err = new Error(msg + " (HTTP " + status + ")");
    err.status = status;
    return err;
  }

  // fetch wrapper: attaches the MEMBER sessionToken (never a master
  // token), parses JSON best-effort, and throws an Error carrying the
  // daemon's {"error": "..."} message plus the HTTP status.
  function api(path, method, bodyObj) {
    var opts = { method: method || "GET", headers: {} };
    if (session && session.sessionToken) {
      opts.headers["Authorization"] = "Bearer " + session.sessionToken;
    }
    if (bodyObj !== undefined) {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(bodyObj);
    }
    return fetch(path, opts).then(function (res) {
      return res.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (e) { data = null; }
        if (!res.ok) throw apiError(res.status, data, res.statusText || "request failed");
        return data;
      });
    });
  }

  function handleUnauthorized(err, notice) {
    if (err && err.status === 401 && session) {
      var msg = notice || "Session expired or revoked — please join again with a new invite.";
      clearSession();
      showJoin(msg);
      return true;
    }
    return false;
  }

  /* ---------------- view switching ---------------- */

  function showJoin(notice) {
    $("join-view").hidden = false;
    $("app-view").hidden = true;
    $("member-label").hidden = true;
    $("member-label").textContent = "";
    $("logout-button").hidden = true;
    var errEl = $("join-error");
    if (notice) { errEl.textContent = notice; errEl.hidden = false; }
    else { errEl.textContent = ""; errEl.hidden = true; }
    setSseStatus("events: not connected");
    $("send-status").textContent = "";
  }

  function showApp() {
    $("join-view").hidden = true;
    $("app-view").hidden = false;
    $("join-error").hidden = true;
    $("join-error").textContent = "";
    var label = $("member-label");
    label.textContent = "Signed in as " + (session.member.username || session.member.id);
    label.hidden = false;
    $("logout-button").hidden = false;
  }

  function setSseStatus(text) { $("sse-status").textContent = text; }
  function setSendStatus(text) { $("send-status").textContent = text || ""; }

  /* ---------------- join / logout ---------------- */

  function onJoinSubmit(ev) {
    ev.preventDefault();
    var inviteToken = $("invite-token").value.trim();
    var displayName = $("display-name").value.trim();
    var errEl = $("join-error");
    errEl.hidden = true;
    if (!inviteToken) { errEl.textContent = "Invite token is required."; errEl.hidden = false; return; }
    if (!displayName) { errEl.textContent = "Display name is required."; errEl.hidden = false; return; }

    var btn = $("join-button");
    btn.disabled = true;
    api(API_BASE + "/join", "POST", { inviteToken: inviteToken, displayName: displayName })
      .then(function (data) {
        btn.disabled = false;
        if (!data || !data.sessionToken || !data.member) {
          throw new Error("Unexpected join response from the daemon.");
        }
        saveSession({
          member: data.member,
          sessionToken: data.sessionToken,
          sessionExpiresAt: data.sessionExpiresAt || null
        });
        // Do not leave the single-use invite token sitting in the DOM.
        $("invite-token").value = "";
        enterApp();
      })
      .catch(function (err) {
        btn.disabled = false;
        errEl.textContent = err.message || String(err);
        errEl.hidden = false;
      });
  }

  function onLogout() {
    // Local sign-out only: the daemon member session stays valid
    // until its expiry or owner revocation (DELETE /members/{id}).
    clearSession();
    $("invite-token").value = "";
    $("display-name").value = "";
    $("message-input").value = "";
    $("agents-list").innerHTML = "";
    $("presence-list").textContent = "waiting for presence events\u2026";
    showJoin("Signed out. Your stored member session was cleared from this browser.");
  }

  /* ---------------- heartbeat ---------------- */

  function heartbeat() {
    if (!session) return;
    // Empty body = plain presence (daemon updates lastSeenAt and,
    // with no typingAgentId, clears any typing state). Sent every
    // 30 s so the member stays "online" (60 s presence window).
    api(API_BASE + "/presence/heartbeat", "POST", {}).catch(function (err) {
      if (!handleUnauthorized(err)) {
        setSendStatus("heartbeat failed: " + err.message);
      }
    });
  }

  function startHeartbeat() {
    stopHeartbeat();
    heartbeat();
    heartbeatTimer = window.setInterval(heartbeat, HEARTBEAT_MS);
  }
  function stopHeartbeat() {
    if (heartbeatTimer !== null) { window.clearInterval(heartbeatTimer); heartbeatTimer = null; }
  }

  /* ---------------- agents ---------------- */

  function agentTitle(a) { return a.title || a.name || a.id; }

  function renderAgents() {
    var list = $("agents-list");
    list.innerHTML = "";
    if (!agents.length) {
      var empty = document.createElement("div");
      empty.className = "hint";
      empty.textContent = "No agents returned by the daemon.";
      list.appendChild(empty);
      return;
    }
    agents.forEach(function (a) {
      var btn = document.createElement("button");
      btn.type = "button";
      btn.className = "agent" + (a.id === selectedAgentId ? " selected" : "");
      btn.setAttribute("data-agent-id", a.id);

      var title = document.createElement("div");
      title.className = "t";
      title.textContent = agentTitle(a);

      var meta = document.createElement("div");
      meta.className = "m";
      var parts = [];
      if (a.provider) parts.push(String(a.provider));
      if (a.model) parts.push(String(a.model));
      parts.push(a.id);
      meta.textContent = parts.join(" \u00b7 ");

      btn.appendChild(title);
      btn.appendChild(meta);
      if (updatedAgents[a.id]) {
        var upd = document.createElement("div");
        upd.className = "updated";
        upd.textContent = "updated via SSE";
        btn.appendChild(upd);
      }
      btn.addEventListener("click", function () { selectAgent(a.id); });
      list.appendChild(btn);
    });
  }

  function loadAgents() {
    return api(API_BASE + "/agents", "GET").then(function (data) {
      agents = (data && Array.isArray(data.agents)) ? data.agents : [];
      var stillThere = agents.some(function (a) { return a.id === selectedAgentId; });
      if (!stillThere) {
        selectedAgentId = agents.length ? agents[0].id : null;
      }
      renderAgents();
      renderChatHead();
      renderMessages();
    }).catch(function (err) {
      if (!handleUnauthorized(err)) {
        var list = $("agents-list");
        list.innerHTML = "";
        var hint = document.createElement("div");
        hint.className = "hint";
        hint.textContent = "error loading agents: " + err.message;
        list.appendChild(hint);
      }
    });
  }

  function selectedAgent() {
    for (var i = 0; i < agents.length; i++) {
      if (agents[i].id === selectedAgentId) return agents[i];
    }
    return null;
  }

  function renderChatHead() {
    var a = selectedAgent();
    $("chat-title").textContent = a ? ("Chat \u2014 " + agentTitle(a)) : "Select an agent";
    var has = !!a;
    $("message-input").disabled = !has;
    $("send-button").disabled = !has;
  }

  function selectAgent(id) {
    selectedAgentId = id;
    delete updatedAgents[id];
    renderAgents();
    renderChatHead();
    renderMessages();
    setSendStatus("");
    var input = $("message-input");
    if (input && !input.disabled) input.focus();
  }

  /* ---------------- messages (session-local only) ---------------- */

  function localMessages(agentId) {
    if (!messagesByAgent[agentId]) messagesByAgent[agentId] = [];
    return messagesByAgent[agentId];
  }

  function renderMessages() {
    var box = $("messages");
    box.innerHTML = "";
    if (!selectedAgentId) {
      var ph = document.createElement("div");
      ph.className = "empty";
      ph.textContent = "Select an agent on the left. Team API v1 has no message-history endpoint: only messages sent from this browser session are shown here.";
      box.appendChild(ph);
      return;
    }
    var msgs = localMessages(selectedAgentId);
    if (!msgs.length) {
      var empty = document.createElement("div");
      empty.className = "empty";
      empty.textContent = "No messages in this browser session yet. Team API v1 cannot fetch history \u2014 send a message below and it will appear here. Agent replies are not delivered over the Team SSE stream in v1.";
      box.appendChild(empty);
      return;
    }
    msgs.forEach(function (m) {
      var div = document.createElement("div");
      div.className = "msg " + (m.kind || "system");
      var who = document.createElement("div");
      who.className = "who";
      who.textContent = m.kind === "you" ? "you" : (m.kind || "system");
      var body = document.createElement("div");
      body.textContent = m.text || "";
      div.appendChild(who);
      div.appendChild(body);
      if (m.meta) {
        var meta = document.createElement("div");
        meta.className = "meta";
        meta.textContent = m.meta;
        div.appendChild(meta);
      }
      box.appendChild(div);
    });
    box.scrollTop = box.scrollHeight;
  }

  function appendLocalMessage(agentId, msg) {
    var arr = localMessages(agentId);
    arr.push(msg);
    if (agentId === selectedAgentId) renderMessages();
    return msg;
  }

  function newClientMessageId() {
    if (window.crypto && typeof window.crypto.randomUUID === "function") {
      return window.crypto.randomUUID();
    }
    return "teamapp-" + Date.now() + "-" + Math.random().toString(16).slice(2);
  }

  function sendMessage() {
    if (!session || !selectedAgentId) return;
    var text = $("message-input").value.trim();
    if (!text) return;
    var agentId = selectedAgentId;
    var clientMessageId = newClientMessageId();
    var msg = appendLocalMessage(agentId, {
      kind: "you",
      text: text,
      clientMessageId: clientMessageId,
      meta: "sending\u2026"
    });
    $("message-input").value = "";
    setSendStatus("sending\u2026");

    api(API_BASE + "/agents/" + encodeURIComponent(agentId) + "/messages", "POST", {
      text: text,
      clientMessageId: clientMessageId
    }).then(function (data) {
      var bits = [];
      bits.push("queued");
      if (data && data.messageId) bits.push("message " + data.messageId);
      if (data && data.status) bits.push("status: " + data.status);
      if (data && data.replayed) bits.push("replayed");
      msg.meta = bits.join(" \u00b7 ");
      if (agentId === selectedAgentId) renderMessages();
      setSendStatus("sent to " + agentId + " (202)");
      heartbeat();
    }).catch(function (err) {
      msg.kind = "failed";
      msg.meta = "failed: " + err.message;
      if (agentId === selectedAgentId) renderMessages();
      if (!handleUnauthorized(err)) {
        setSendStatus("send failed: " + err.message);
      }
    });
  }

  /* ---------------- presence + SSE ---------------- */

  function renderPresence(members) {
    var box = $("presence-list");
    box.innerHTML = "";
    if (!Array.isArray(members) || !members.length) {
      box.textContent = "no presence data yet";
      return;
    }
    members.forEach(function (m) {
      var row = document.createElement("div");
      row.className = "presence-row";
      var name = document.createElement("span");
      name.textContent = m.username || m.id || "?";
      if (m.typingAgentId) name.textContent += " (typing)";
      var state = document.createElement("span");
      state.className = m.online ? "online" : "offline";
      state.textContent = m.online ? "online" : "offline";
      row.appendChild(name);
      row.appendChild(state);
      box.appendChild(row);
    });
  }

  function onSseData(data) {
    if (!data || typeof data !== "object") return;
    if (data.event === "presence") {
      renderPresence(data.members);
    } else if (data.event === "agent.invalidated") {
      var agentId = data.agentId;
      if (agentId) updatedAgents[agentId] = true;
      if (agentId && agentId === selectedAgentId) {
        if (lastInvalidatedRevision[agentId] !== data.revision) {
          lastInvalidatedRevision[agentId] = data.revision;
          appendLocalMessage(agentId, {
            kind: "system",
            text: "Agent updated (revision " + data.revision + "). Team API v1 SSE signals changes but does not carry message content \u2014 replies are not shown here.",
            meta: "agent.invalidated"
          });
        }
      } else if (agentId) {
        setSendStatus("agent updated: " + agentId);
      }
      renderAgents();
    } else if (data.event === "agent.status") {
      setSseStatus("events: connected \u00b7 agent.status rev " + data.revision);
    }
  }

  function closeEvents() {
    if (eventSource) {
      try { eventSource.close(); } catch (e) { /* ignore */ }
      eventSource = null;
    }
  }

  function connectEvents() {
    closeEvents();
    if (!session || !session.sessionToken) return;
    // EventSource cannot set an Authorization header; the daemon
    // accepts the member token via ?token= (or Bearer) — see
    // handle_team_sse. Tradeoff: the token appears in this URL.
    var url = API_BASE + "/events?token=" + encodeURIComponent(session.sessionToken);
    var es = new EventSource(url);
    eventSource = es;
    setSseStatus("events: connecting\u2026");
    es.onopen = function () { setSseStatus("events: connected"); };
    es.onmessage = function (ev) {
      var data;
      try { data = JSON.parse(ev.data); } catch (e) { return; }
      onSseData(data);
    };
    es.onerror = function () {
      // EventSource auto-reconnects; keep the user informed.
      if (eventSource === es) setSseStatus("events: disconnected (retrying\u2026)");
    };
  }

  /* ---------------- app entry ---------------- */

  function enterApp() {
    showApp();
    startHeartbeat();
    connectEvents();
    loadAgents();
  }

  function init() {
    $("join-form").addEventListener("submit", onJoinSubmit);
    $("logout-button").addEventListener("click", onLogout);
    $("refresh-agents").addEventListener("click", function () { loadAgents(); });
    $("send-button").addEventListener("click", sendMessage);
    $("message-input").addEventListener("keydown", function (e) {
      if (e.key === "Enter" && !e.shiftKey) {
        e.preventDefault();
        sendMessage();
      }
    });

    session = loadSession();
    if (session) {
      enterApp();
    } else {
      showJoin();
    }
  }

  init();
})();
