# SmartCal Phase 2 Implementation Plan

Goal: add reminders, AI smart-add intake, and Google Calendar sync
(built with the Photon tool + AlloyScript; tools unchanged) on top of
the v1 app in `photon/apps/smartcal/`, preserving the `smartcal.v1`
event schema.

Spec: `photon/docs/superpowers/specs/2026-12-17-smartcal-design.md`
("Later phases"), owner-approved 2026-12-17 ("add em all").

## Global Constraints

- Settings live in `localStorage["smartcal.settings.v1"]`:
  `{reminders:{enabled, leadMinutes, reminded:{key:ts}}, google:{clientId,
  accessToken, refreshToken, expiry, calendarId, lastSyncAt}, tombstones:[{googleId, deletedAt}]}`.
  Existing `smartcal.v1` events are migrated never destructively.
- Reminders: scan on load, after every render, and every 30 s. Fire
  once per event+day+kind via `reminded` keys: overdue (daily),
  today-with-time within `[time-lead, time+60m)`, today-no-time 09:00–12:00,
  tomorrow 09:00–10:00. Browser Notification only when permission granted.
- Smart add: pasted text is sent as-is; a single URL token goes through
  `photon.browser.fetch` in `main.as` (`intake_start`). Extraction is
  start/poll (`ai_poll`) returning assistant text; the UI parses one
  JSON object `{title,date,time,category,notes}` and opens the normal
  event dialog prefilled with `source:"ai-intake"` for human confirm.
  No parse or no assistant → clear error, nothing saved.
- Google sync: browser OAuth 2.0 PKCE (no client secret in browser),
  redirect URI = the app's own URL (`origin + pathname`), scope
  `https://www.googleapis.com/auth/calendar`, `access_type=offline` +
  `prompt=consent` for a refresh token. Sync = tombstone DELETEs,
  pull (window: lastSync-6h or 30 d ago → +370 d), push creates/PATCHes
  with `extendedProperties.private.smartcalCategory/smartcalSource`.
  `lastSyncAt` advances only on full success.
- All v1 constraints still hold (CSP, external JS/CSS, tokens, palette).

## Tasks

- [x] **Backend:** `main.as` gains `ai_poll` and `intake_start`
  (fetch-or-text → extraction prompt, capped 6000 chars, JSON-only
  instruction). Verify: `alloyscript check`; isolated-daemon curl —
  `intake_start` returns `pending`, `ai_poll` transitions correctly.
- [x] **Reminders:** settings load/save, scan loop + rules above,
  rail “Reminders” block (permission button, lead-time select, status).
  Verify in Chromium: stubbed Notification records a firing for a
  due-now seeded event; no double-fire on rescan.
- [x] **Smart add:** rail block + textarea; URL detection; start/poll
  loop (48×2.5 s); JSON extraction with field validation; dialog
  prefill with `source:"ai-intake"`. Verify in Chromium with stubbed
  run-endpoint: canned AI JSON lands prefilled in dialog, save creates
  the event; garbage AI reply → error, nothing saved.
- [x] **Google sync:** PKCE connect + redirect handling on load,
  token refresh, settings block (client ID, calendar ID, connect /
  disconnect / sync), sync engine (tombstones, pull, push), delete
  hook records tombstones for `googleId` events. Verify in Chromium
  with stubbed Google endpoints: connect URL carries challenge+scope;
  sync pulls a remote event, pushes a local one (id stored), deletes a
  tombstoned event, advances `lastSyncAt`.
- [x] **Docs + ship:** README gains the exact Google Cloud setup steps
  and token-storage security note; screenshots inspected; committed
  (`feat(smartcal): phase 2 …`); live tab reloaded.
