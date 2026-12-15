# Photon Team

A thin, dependency-free web client for the daemon's Photon-native
Team API v1 (`/api/team/v1/*`, implemented in
`crates/photon-daemon/src/main.rs`, `route_team` / `handle_team_sse`).
It is the reference browser client for that API: join with an
owner-issued invite, list agents, chat with an agent, and follow
presence/activity over SSE — all with a **member** session token.
The daemon master token is never used by this app.

## Layout

| File | Purpose |
| --- | --- |
| `app.toml` | `name = "Photon Team"`, `entry = "main.as"`, `trusted = false` (deliberately — see Security) |
| `index.html` | Join screen + agents/chat shell. No inline script. |
| `app.js` | All client logic: join, agents, send, SSE, heartbeat, logout. Vanilla JS, no CDN/deps. |
| `style.css` | Dark theme, loaded as an external stylesheet. |
| `main.as` | Minimal AlloyScript backend following the standard app pattern (`POST /api/apps/teamapp/run`, `action:"ping"|"health"` → `{ok:true,...}`). The UI does not need it for chat. |

External `app.js`/`style.css` are intentional: untrusted apps are
served under the daemon's strict CSP (`script-src 'self'` with no
`'unsafe-inline'`, main.rs `APP_CSP`), so an inline `<script>` copied
from a trusted app would be blocked.

## Run

Loopback (default, development):

```
photon serve
# open http://127.0.0.1:7420/apps/teamapp/
```

LAN opt-in (team members on other machines): the daemon only binds
all interfaces when started with `PHOTON_TEAM_HOST=0.0.0.0`, and even
then only `/api/team/v1/*` and `/apps/teamapp` are reachable via a
non-loopback `Host` — every other route still requires the master
token from a loopback host. Use only on a trusted LAN, never on the
public internet:

```
PHOTON_TEAM_HOST=0.0.0.0 photon serve
# teammates open http://<daemon-host-ip>:7420/apps/teamapp/
```

## Create an invite (owner only, master token — never in the browser)

The master token lives in the daemon data dir (`data/daemon.json`,
mode 0600). From the machine running the daemon:

```sh
TOKEN=$(python3 -c "import json;print(json.load(open('data/daemon.json'))['token'])")
curl -s -X POST http://127.0.0.1:7420/api/team/v1/invites \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"label":"Alex laptop","expiresInHours":24}'
# -> 201 {"invite":{...},"inviteToken":"<shown once>"}
```

Give the teammate the `inviteToken` (single-use, expires after
`expiresInHours`, default 24 h) out-of-band. Only its SHA-256 hash is
stored server-side.

Other master-only endpoints: `GET /api/team/v1/invites`,
`DELETE /api/team/v1/invites/{id}` (revoke unused invite),
`DELETE /api/team/v1/members/{id}` (revoke a member session).

## Use

1. Open `/apps/teamapp/`, paste the invite token, choose a display
   name (1–64 chars), press **Join**.
   (`POST /api/team/v1/join {inviteToken, displayName}` → 201
   `{member:{id,username}, sessionToken, sessionExpiresAt}`. The
   daemon also accepts `username` in place of `displayName`.)
2. The returned `sessionToken` + member are stored in
   `localStorage["photon-team-session"]` and the app view opens.
3. Pick an agent in the left list (`GET /api/team/v1/agents`,
   member Bearer). Type and **Send** (or Enter):
   `POST /api/team/v1/agents/{id}/messages {text, clientMessageId}`
   → 202 `{messageId, deliveryId, agentId, position, status}`.
   Each send mints a fresh `clientMessageId` (idempotent replay
   window server-side). A busy agent returns 409 — v1 does not steer
   busy agents; wait and retry.
4. Live updates arrive over
   `GET /api/team/v1/events?token=<sessionToken>` (SSE): `presence`
   (members + online/typing, every ~2 s), `agent.invalidated`
   `{agentId, revision}`, `agent.status` `{ready, revision}`.
   The client renders presence and appends a session-local
   "agent updated" note when the selected agent changes.
5. The client heartbeats every 30 s
   (`POST /api/team/v1/presence/heartbeat {}`), keeping the member
   "online" (daemon presence window: 60 s).
6. **Log out** clears the stored session, closes SSE, and stops the
   heartbeat. It is local-only: the server-side member session
   remains valid until expiry (30 days) or owner revocation.

## Limitations (v1, by design)

- **No message-history endpoint.** The chat pane shows only messages
  sent from the current browser session (kept in memory, per agent).
  Reloading keeps your session token but not the transcript, and
  other members' messages / agent replies are never fetched. Agent
  replies live in OpenBot / the Photon console; Team SSE in v1
  signals *that* an agent changed (`agent.invalidated`) but carries
  no message content or deltas.
- **Text only.** Attachments and `replyToMessageId` are rejected
  with 400 by the daemon in v1.
- **One conversation per agent, no steering.** Sending while an
  agent has an active turn returns 409, as does sending while
  OpenBot itself is running (write gate) — see daemon errors.
- **Sender attribution gap (daemon-side, v1):** the underlying
  OpenBot message does not stamp the team member's identity; the
  daemon notes this explicitly in `team_send_message`.

## Security notes

- **No master token, ever.** `app.toml` is not `trusted`, the app
  contains no photon-token placeholder, and the only credential
  in the page is the member `sessionToken` obtained from `/join`.
  Untrusted serving also means the daemon would inject only a
  *scoped* app token for that placeholder — this app doesn't use one.
- **`localStorage` tradeoff:** persisting `sessionToken` (30-day
  TTL) makes reloads painless but means any script running in this
  origin (e.g. via a future XSS) can read the token, and anyone with
  access to the browser profile can use it until expiry/revocation.
  Use **Log out** (or owner-side `DELETE /members/{id}`) to end it.
  The invite token itself is cleared from the DOM after joining.
- **SSE token in URL:** `EventSource` cannot set `Authorization`
  headers, so the client connects with `?token=<sessionToken>`
  (daemon accepts Bearer too, for non-browser clients). URLs can end
  up in logs/history — another reason to log out on shared machines.
- **LAN opt-in:** `PHOTON_TEAM_HOST=0.0.0.0` widens the bind address;
  the daemon then allows non-loopback `Host` headers **only** for
  `/api/team/v1/*` and `/apps/teamapp`. Join is rate-limited
  (10 attempts/min/IP) and invites are single-use + hashed at rest,
  but treat the LAN as trusted-only — never expose this to the
  internet.
- Member/invite stores (`team-members.json`, `team-invites.json` in
  the daemon data dir) keep only SHA-256 token hashes, mode 0600.
