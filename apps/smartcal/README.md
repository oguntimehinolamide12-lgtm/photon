# SmartCal

One calendar for everything — anime releases, deadlines that arrive by
email, hackathon deadlines, and the rest of life — with an AI morning
briefing. SmartCal is an app **built with** the Photon tool (daemon)
and AlloyScript (the app's backend language, `main.as`); neither tool
is modified by this app.

## Run

From the photon root:

```sh
photon serve
```

Open the Photon Console URL the daemon prints (so your token is
stored), then open <http://127.0.0.1:7420/apps/smartcal/>.

## Use

- **New event** (or double-click a day, or press `N`): title, date,
  optional time, stream (Anime / Email / Hackathon / Personal),
  optional link and notes. Click an agenda row to edit; Delete asks
  for confirmation inline.
- **Month + agenda:** the grid shows the month; the right rail lists
  what's overdue, today, tomorrow, this week, and later. Select a day
  to see just that day in the agenda. `←` / `→` change month, `T`
  jumps to today.
- **Streams chips** filter both views to one kind of event.
- **Morning brief:** runs when the app opens and whenever you press
  “Brief me again”. The app's AlloyScript backend asks a Photon AI
  provider (opencode/copilot/claude/codex as configured on this
  machine) to summarise your events. While the assistant is writing
  you see a plain, rule-based summary; it is replaced by the
  assistant's briefing when ready. If no provider answers, the plain
  summary stays — the app never shows a blank briefing.
- **Export .ics:** downloads every event as a standard calendar file
  (backup, or import into another calendar app).

## Where your data lives

Events are stored in this browser's `localStorage` under
`smartcal.v1` (`{schema: 1, events: [...]}`); settings (reminders,
Google tokens, sync tombstones) under `smartcal.settings.v1`.
Clearing site data for the daemon origin erases both — use Export
.ics for backups.

## Reminders

The Reminders block can fire browser notifications while the tab is
open: overdue items once a day, timed items at your lead time
(0/15/60 min before), all-day items in the morning, tomorrow items
the evening-before equivalent (09:00–10:00). Press **Enable
notifications** once to grant permission. Fired reminders are
remembered per event/day, so reloading won't re-ping you.

## Smart add

Paste an email (or a single link) into **Smart add** and press
**Extract with assistant**. Links are fetched server-side by the
AlloyScript backend (`photon.browser.fetch`, SSRF-guarded); the
assistant replies with one JSON event, which opens in the normal
dialog prefilled with `source: "ai-intake"` for you to check and
Save. Nothing is saved without your confirmation, and a failed
extraction just tells you to add it manually.

## How it works

| File | Role |
| --- | --- |
| `index.html` | Shell; loads only the external CSS/JS beside it |
| `style.css` | Paper/ink/red-pencil design tokens and layout |
| `app.js` | Storage, month/agenda rendering, dialog CRUD, briefing + export calls |
| `main.as` | AlloyScript backend: `ping`, `briefing`, `briefing_start`/`briefing_poll`, `intake_start`/`ai_poll`, `export_ics`, `google_token`, `google_api` |
| `app.toml` | `name = "SmartCal"`, `entry = "main.as"`, `trusted = true` (see below) |

The UI talks to the backend at `POST /api/apps/smartcal/run`. SmartCal
is deliberately a **trusted** first-party app: the Photon app CSP
forbids browser-direct external calls (`connect-src 'self'`), so
Google token/API calls are relayed server-side by `main.as` via
`photon.sys.exec` + curl (trusted apps only). The Photon tool itself
is unchanged. Tradeoff, chosen consciously: this app's JS receives
the daemon token (it is local, first-party code with no remote
scripts), and OAuth tokens pass through the curl command line
briefly. No fonts or libraries are loaded; the only external
connections are Smart Add fetches and Google sync, both from the
daemon process.

## Google Calendar sync (one-time setup)

Sync is two-way: pulling imports/updates Google events (category
round-trips via `extendedProperties`), pushing creates/updates
SmartCal events, deletions propagate both ways. First sync pulls
the last 30 days through a year ahead; later syncs use a small
overlap window.

1. Go to <https://console.cloud.google.com> and create (or pick) a
   project.
2. **APIs & Services → Library**: enable **Google Calendar API**.
3. **APIs & Services → OAuth consent screen**: External, app name
   “SmartCal”, your email as support/test user, scope
   `https://www.googleapis.com/auth/calendar`, add yourself as a
   test user.
4. **APIs & Services → Credentials → Create credentials → OAuth
   client ID → Web application**. Under **Authorized redirect URIs**
   add exactly the address you open SmartCal at — with the default
   port: `http://127.0.0.1:7420/apps/smartcal/` (if you run the
   daemon on another port, register that port instead; Google
   matches the redirect URI character-for-character).
5. Copy the **Client ID** (no client secret is needed — SmartCal
   uses the PKCE public-client flow) into the Google Calendar block,
   press **Connect Google**, approve access, and press **Sync now**.

Security notes: access/refresh tokens are stored in this browser's
`localStorage` (`smartcal.settings.v1`) — treat your browser profile
as sensitive, and use **Disconnect** to clear tokens. Timed events
sync using their wall-clock time in your local timezone as stored;
all-day events sync as all-day. If you change the daemon port,
reconnect (the redirect URI changes with it).

## Later phases

AI sync is now partially in: Smart Add extracts events from text or
links on demand (`source: "ai-intake"`). Fully automatic watching
(feeds/mailboxes creating events unprompted) and a daemon-side event
store remain future phases, designed for by the versioned schema.

Design doc: `docs/superpowers/specs/2026-12-17-smartcal-design.md`
(relative to the photon root).
