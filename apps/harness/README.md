# Harness — Kyoudai Lite

A lite port of Kyoudai's core loop, written in AlloyScript on the
Photon daemon. Kyoudai is the full Python harness (35 modules:
providers, kernel, tools, memory, compaction, CAS, doctor, MCP
gateway, voice, desktop...). Lite keeps the load-bearing ideas:

| Kyoudai concept | Lite version here |
|---|---|
| Frozen hashed config + provider chain w/ fallbacks | `lib/config.as` CHAIN, genesis ledger line |
| Circuit breakers / RATE_LIMITED handling | `lib/providers.as` pick/record_failure (threshold 3) |
| Token budget as the real bound (200k) | `lib/budget.as` estimate/spend per attempt |
| Judge with max reject rounds | deterministic verifier (fake) or model judge session |
| Loop detection | identical (provider, output-length) signature ×3 |
| Hash-chained ledger | `lib/ledger.as` djb2 chain + `verify()` |
| Supervisor soft caps | daemon max-working guard (HTTP 429) |
| Sequential lanes (measured diet) | one session at a time, by design |

Deliberately dropped: compaction/memory beyond the ledger window,
tool sandboxing tiers (daemon host calls are the boundary), racing
lanes, voice/desktop/CUA, marketplace, self-update, privacy mode.

Run: Console → Apps → **Harness (Kyoudai Lite)** → run, or
`POST /api/apps/harness/run`. Edit `TASK`/`PROVIDER`/`JUDGE_PROVIDER`
at the top of `main.as`. With `PROVIDER = "opencode"` it drives real
sessions; ledger lands at `/tmp/photon-harness-ledger.txt`.
