# SmartCal — design

Date: 2026-12-17 · Status: approved by owner 2026-12-17; implemented same day (briefing delivered as start + poll actions — see plan)
App folder (when built): `photon/apps/smartcal/` — a new app **built with**
the Photon tool (daemon/framework) and AlloyScript (its language).
This design changes neither tool in v1.

## Intent and why

The owner wants one place that tracks *everything* in their life — anime
releases, deadlines that arrive by email, hackathon deadlines, plus
ordinary events — instead of scattering them across a phone calendar,
inboxes, and chat tabs. This calendar is explicitly **step one of a
personal AI assistant**: v1 is manual entry with an AI daily briefing;
later phases add AI syncing (the assistant pulls deadlines in from
email/feeds) and Google Calendar sync. V1 must therefore be designed so
those phases slot in without a redesign.

## Goals / non-goals / anti-goals

Goals (v1):

- Add/edit/delete events manually, each tagged by category:
  `anime`, `email` (a deadline that came by email), `hackathon`,
  `personal`.
- Month grid + agenda ("Coming up") as the main view.
- AI daily briefing on open and on demand (button), produced by the
  app's AlloyScript `main.as` via a Photon AI session — with a
  deterministic, non-AI fallback summary if no provider answers.
- `.ics` export of all events (backup / migration path).
- A versioned event schema with explicit seams (`source`, `googleId`)
  for the future assistant-sync and Google-sync phases.

Non-goals (v1): auto-fetching anime/email/hackathon data; real Google
Calendar sync (no OAuth credentials exist yet — owner will create them
later, guided by the README); notifications; multi-device sync; an AI
chat interface; `.ics` import.

Anti-goals (failure even if it "works"): modifying the Photon daemon or
AlloyScript interpreter; pretending manual data is auto-synced; generic
generated-looking UI (see UI direction); any dependency, CDN, or
framework download at runtime.

## Constraints (from the tools as they exist)

- Photon serves app UIs at `/apps/<name>/` and runs the app's
  AlloyScript entrypoint via `POST /api/apps/<name>/run`; the request
  body is readable in AlloyScript via `photon.neon.payload()`
  (pattern proven by `apps/hello`, `apps/teamapp`).
- AlloyScript host API (`photon.*`, per `crates/alloyscript/SPEC.md`)
  includes `photon.providers()`, `photon.sessions.*` (AI providers),
  `photon.browser.*`, and read-only `photon.sqlite.query`. There is
  **no writable app store and no Google/Gmail/Calendar API** — hence
  Approach A below.
- Untrusted-app serving (the default, and what we will use):
  `trusted = false` in `app.toml`; strict CSP (`script-src 'self'`,
  `font-src 'self' data:`) means **external** JS/CSS files, no inline
  scripts, no CDN fonts or libraries. The daemon replaces a
  `__PHOTON_TOKEN__` placeholder in served JS with an app-scoped token
  accepted for the app's `run` endpoint.
- AlloyScript runs under fuel/depth/30 s wall-clock limits; AI session
  polling must be capped well under the deadline (hello-app pattern:
  poll `photon.sessions.state` with `photon.sleep(100)`).

## Approaches considered

**A — App only, Photon unchanged (chosen).** UI stores events in
browser `localStorage` under a versioned schema; AlloyScript `main.as`
handles `ping`, `briefing`, and `export_ics` actions from payloads.
Fastest path to a usable calendar, zero risk to the tools. Cost:
events live in one browser profile, and a future daemon-side AI
assistant cannot read them directly — that phase migrates storage
behind the same schema/action seam.

**B — App + new writable store inside the Photon daemon.** Add a
`photon.smartcal.*` host namespace backed by SQLite. Best long-term
home for the assistant phase, but it modifies the tool (Rust daemon
work, capability gating, tests) before any calendar exists. Deferred
to the assistant phase, where it becomes the natural storage swap.

**C — App + separate Rust sidecar service** (the fnf-launcher
precedent). Durable storage without touching Photon, but a second
process to run and manage — unjustified plumbing for manual-entry v1.

## The design

### Event schema (stored by the UI, versioned)

`localStorage["smartcal.v1"]` → `{schema: 1, events: [...]}` where each
event is:

```json
{
  "id": "evt_…",
  "title": "Hackathon X — submission deadline",
  "date": "2026-12-20",
  "time": "23:59",
  "category": "hackathon",
  "notes": "",
  "url": "",
  "source": "manual",
  "googleId": null,
  "createdAt": 1765900000000,
  "updatedAt": 1765900000000
}
```

`source` (`manual` now; `ai-email`, `ai-anime`, … later) and
`googleId` (null until sync exists) are the forward seams. Dates are
`YYYY-MM-DD` strings (lexicographic compare works in both JS and
AlloyScript); `time` is optional `HH:MM`.

### AlloyScript backend (`main.as`)

Actions via `POST /api/apps/smartcal/run` (payload → `photon.neon.payload()`):

- `{"action":"ping"}` → `{ok:true, app:"smartcal", providers:[…]}`
- `{"action":"briefing","today":"YYYY-MM-DD","events":[…]}` →
  `{ok:true, source:"ai"|"fallback", provider, briefing:"…"}`
  - Filters/sorts events from today onward, builds a prompt
    (today / overdue / next 7 days, grouped by category), calls
    `photon.sessions.create(<first provider>, <cwd>)` +
    `prompt`, polls state with a hard cap, returns collected events.
  - Wrapped in `try/catch`: any failure (no providers, session error,
    timeout) returns a **rule-based fallback briefing** generated in
    AlloyScript from the same payload — the UI is never blank.
- `{"action":"export_ics","events":[…]}` →
  `{ok:true, ics:"BEGIN:VCALENDAR…"}` (deterministic; UI downloads it).

No CRUD actions in v1 — the UI owns storage. The future daemon-store
phase adds `list`/`upsert`/`delete` actions with this same schema.

### UI structure (Operate mode: precision over spectacle)

```
┌ SmartCal ───────────── [ <  December 2026  > ] [Today] [＋ New event] ┐
│ THE MORNING BRIEF (notebook-margin rule)          ┌ December 2026 ──┐ │
│ "3 things today. Hackathon X locks at 23:59…"     │ Mo Tu We Th Fr… │ │
│ [Brief me again]                                  │ day cells with  │ │
│                                                   │ ink-tick events │ │
│ CATEGORIES  ● Anime ● Email ● Hackathon ● …       └─────────────────┘ │
│ COMING UP                                               ▲ month grid  │
│ Today ─ Hackathon X submission ………… in 6h               │ (left ⅔)     │
│ Tomorrow ─ New episode: ……………… tomorrow                 │               │
│ Fri 20 ─ Email: internship reply due … in 3d            │               │
└────────────────────────────────────────────────────────────────────────┘
```

- ≥1024 px: month grid left (⅔), right rail (⅓) = briefing note,
  category filters with counts, agenda grouped
  Today / Tomorrow / This week / Later (overdue pinned first, in red).
- <1024 px: single column — briefing, month, agenda; filters become a
  horizontal chip row.
- Add/edit via a dialog (title, date, optional time, category, notes,
  URL); delete with inline confirm. Clicking a day selects it and
  filters the agenda header to that day ("Fri 20 December").
- Keyboard: `←`/`→` change month, `t` today, `n` new event (all
  suppressed while typing in a field), `Esc` closes dialog.
- Empty states are invitations, not dead ends: "Nothing coming up.
  Add the first deadline." + button. Briefing loading shows plain
  status text ("Asking the assistant…"); briefing failure shows the
  fallback summary plus a retry button.

### UI direction (anti-vibeslop, per owner instruction)

Thesis: **a paper planner annotated in red pencil, run by a chief of
staff.** Time is a printed grid; beneath it, one person's streams are
marked in the inks they arrived in.

- Palette (paper/ink, light theme — deliberately unlike the dark
  Photon console so the app reads as a desk object, not a dashboard):
  paper `#F6F4EE`, ink `#1D1B16`, hairline `#DDD5C3`, red-pencil
  `#C9331B` (reserved for: today, overdue, due-today — urgency only).
  Category inks, always meaning "which stream this came from":
  anime ballpoint indigo `#3E4CC8`, email ochre `#9A6B14`,
  hackathon teal `#0E7C66`, personal plum `#8A3B76`.
- Type: system sans stack for chrome (native, zero downloads under
  CSP); tabular numbers for dates/counts (`font-variant-numeric`);
  month title large and tight. The briefing is set in a system serif
  — it is prose from the assistant, everything else is labels.
- Shape: hairline-ruled cells, small radii only on real controls,
  no stacked SaaS cards, no gradients/glows/glass, no eyebrow labels,
  no icon tiles. The one authored moment: the briefing's red notebook
  margin rule. Motion only answers actions (month slide, dialog
  open); `prefers-reduced-motion` disables it.
- Quality floor: visible focus rings, AA contrast on paper, all
  controls labelled, agenda and grid usable down to phone widths.

### Files (all inside the app folder; tools untouched)

| File | Purpose |
| --- | --- |
| `app.toml` | `name = "SmartCal"`, `entry = "main.as"`, `trusted = false` |
| `index.html` | Shell only; loads external CSS/JS |
| `style.css` | Tokens above + layout/states |
| `app.js` | Vanilla JS: storage, month/agenda rendering, dialog, filters, briefing + export calls |
| `main.as` | AlloyScript actions: `ping`, `briefing` (+fallback), `export_ics` |
| `README.md` | Run instructions, where data lives, export/backup, later-phase notes (AI sync, Google OAuth guide) |

### Verification (before claiming done)

1. `alloyscript check` on `main.as` (syntax) — plus a daemon smoke:
   isolated instance (`PHOTON_PORT`/`PHOTON_DATA_DIR` overrides),
   `POST /api/apps/smartcal/run` with `ping` and `export_ics`
   payloads returns expected JSON; `briefing` with a canned events
   payload returns AI or fallback text (never an error blank).
2. Browser check at desktop + phone widths: add/edit/delete persists
   across reload, month navigation, filters, briefing on open,
   empty states, no console errors, nothing clipped/overlapping.
3. Confirm no Photon daemon/interpreter files were modified
   (`git -C photon status` shows only the new app folder + this doc).

## Left to the builder

- Exact spacing/stroke weights within the tokens above; provider
  choice order for briefing (first from `photon.providers()`);
  poll cap tuning under the 30 s eval deadline; dialog field order.
- App display name is "SmartCal" unless the owner renames it.

## Later phases (implemented 2026-12-17 as phase 2 — see `docs/superpowers/plans/2026-12-17-smartcal-phase2.md`; Google sync relays via trusted-app curl because the app CSP forbids browser-direct external fetch)

1. **AI sync:** assistant workflows (Photon sessions + browser fetch)
   create events with `source:"ai-…"`; storage likely migrates to a
   daemon store (Approach B) so the assistant can read/write directly.
2. **Google Calendar sync:** owner creates a Google Cloud OAuth
   client (guide in README); `googleId` seam carries the mapping.
