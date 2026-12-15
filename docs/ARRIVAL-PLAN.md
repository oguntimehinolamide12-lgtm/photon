# Operation Potato Faction — Arrival Plan

**Date:** 2026-12-13 · **Status:** adopted · **Home machine:** Pentium Silver N6000,
8 GB RAM, 1366×768 X11 (the reference potato)

Photon is a vibecoding harness built for the users the incumbents nerfed:
potato PCs, cheap Android phones, API-key and free-tier wallets. This document
is the campaign plan. The measurement contract (`docs/acceptance/`, scenarios
S0–S3) is the law that keeps every claim honest.

## Doctrine (non-negotiable)

1. **Arrive light.** Every release ships with measured PSS/RSS receipts taken
   on the reference potato, or it does not ship. Numbers, not adjectives.
2. **Nerfed users are first-class.** No subscription login, ever. API-key and
   free-tier providers are citizens. LAN-first; no company relay required to
   use the product.
3. **Core stays free forever (MIT).** We sell *convenience* (hosted relay,
   team server, backup/sync) — never the harness itself. That is the trust
   wedge incumbents cannot copy without cannibalizing their own plans.

## Who we rule for

The vibe coder the incumbents abandoned: an 8 GB laptop, a cheap 2020 Android
in the pocket, a provider list full of free tiers, sessions dying to quota,
RAM pressure, and stuck models. In student, school, refurb-machine, and
low-bandwidth regions this is not a niche — it is the majority of would-be
builders. US-centric tooling, built on big machines with paid plans, cannot
see them. We live here, so we build here.

## Positioning (measured where marked)

| | Anthropic Remote Control | Happy (MIT) | Electron harnesses | **Photon** |
|---|---|---|---|---|
| Paid subscription login required | Yes (Pro/Max) | No | varies | **No** |
| Works with API keys / free-tier models | No | partial | heavyweight | **Yes, native** |
| Company relay in the path | Anthropic | Happy relay | varies | **None (LAN/PWA)** |
| Weight | — | desktop app | ~3.3 GB tree (measured, OpenBot) | **3.6 MB binary; 2.88 MB idle PSS (S0)** |

Photon-owned total budget stays **< 600 MB** including browser UI
(S1 measured 379 MB tree; S3 real-OpenCode tree 82.8 MB). Idle CPU ≤ 1% of
one core. Budgets only tighten across versions.

## The campaign

### Phase 0 — Proof of landing (now → ~2 weeks)
- Publish the receipts already on disk (`docs/acceptance/` S0–S3).
- Ship the **session supervisor**: detect stuck/no-output sessions and
  provider quota/429 failures from driver JSON streams, switch down the
  fallback provider chain (`providers.toml`), resume the prompt, notify.
- Ship the **RAM governor**: when free memory crashes, pause the
  lowest-value session (extends the existing max-3 concurrency cap) instead
  of swapping the machine to death.
- Dogfood on the N6000 until a free-tier session survives a quota death
  untouched. That is the demo that converts believers.

### Phase 1 — Beachhead (days ~15–60)
- One downloadable binary; `photon serve`; console usable end-to-end.
- **Alloy Pocket:** installable PWA for cheap Android browsers on home WiFi —
  session states, approve blocked sessions, live SSE. No Play Store, no
  account, no relay.
- Recruit ~5 potato testers (old laptop + cheap Android + free models).
  Publish *their* numbers, not ours.

### Phase 2 — Ecosystem (days ~60–90)
- One-click AlloyScript app/plugin installs (browse → install → run).
  A `.as` file plus `index.html` is the entire plugin story; the shipped
  apps (hello, harness, pcmgr, widget, opencode, testdrive) are the gallery.
- Self-sustaining loop #1: light → adopted by the nerfed majority →
  community builds apps for the faction → ecosystem grows itself.

### Phase 3 — The treasury (after traction, not before)
- Optional hosted relay (push notifications outside the LAN), team server,
  encrypted session backup/sync.
- Convenience revenue from users who *can* pay funds maintenance of a core
  that stays free for users who can't. Self-sustaining loop #2.

## Risks (stated plainly)

- Happy is free MIT with a head start; the wedge must be proven with users,
  not asserted with features.
- Vendors will improve their remote-control offerings over time.
- Provider CLIs break without warning; the supervisor treats that as normal
  weather, not an exception.
- Solo-maintainer burnout: small closed loops, measurement gates decide
  "done", fun-first rule. A plan is a compass, not a contract.

## Measurement gates (block merges on regression)

- S0 daemon-only idle: worst-of-3 peak PSS ≤ 60 MB budget (currently 2.88 MB)
- S1 daemon + browser UI: Photon-owned total < 600 MB (currently 379 MB tree)
- S3 real OpenCode session tree: attributed, vendor cost never hidden
- New features (supervisor, governor, Pocket) land with their own scenarios
  in `docs/acceptance/` before they are called done

## Victory condition

Not "replace OpenCode." Victory is a potato owner in a dorm room running
five agents overnight on free tiers, approving them from a cheap Android on
mobile data, total footprint under a browser tab — who chose Photon because
the empire measured 3.3 GB and we measured 2.88 MB.

**Built on a Pentium N6000. Measured, not marketed.**
