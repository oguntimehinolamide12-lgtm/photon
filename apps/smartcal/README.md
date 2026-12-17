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
`smartcal.v1` (`{schema: 1, events: [...]}`). They are **not** synced
anywhere yet — use Export .ics for backups and to move devices.
Clearing site data for the daemon origin erases them.

## How it works

| File | Role |
| --- | --- |
| `index.html` | Shell; loads only the external CSS/JS beside it |
| `style.css` | Paper/ink/red-pencil design tokens and layout |
| `app.js` | Storage, month/agenda rendering, dialog CRUD, briefing + export calls |
| `main.as` | AlloyScript backend: `ping`, `briefing_start`, `briefing_poll`, `briefing`, `export_ics` |
| `app.toml` | `name = "SmartCal"`, `entry = "main.as"`, `trusted = false` |

The UI talks to the backend at `POST /api/apps/smartcal/run` with the
daemon-injected app-scoped token. No external network calls, fonts,
or libraries.

## Later phases (designed for, not built)

SmartCal is step one of a personal AI assistant:

1. **AI sync:** the assistant will pull events in itself (email
   deadlines, anime schedules, hackathon listings) instead of manual
   entry. Events already carry a `source` field for this
   (`"manual"` today), and storage can move to a daemon-side store
   behind the same schema when that phase lands.
2. **Google Calendar sync:** create a project in Google Cloud
   Console, enable the Google Calendar API, configure the OAuth
   consent screen, and create an OAuth client ID (Web application,
   with the daemon's local redirect URI). Events already carry a
   `googleId` field (null until sync exists) to hold the mapping.
   Real sync needs those credentials — they don't exist yet, so v1
   is deliberately local-first.

Design doc: `docs/superpowers/specs/2026-12-17-smartcal-design.md`
(relative to the photon root).
