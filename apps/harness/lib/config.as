// Kyoudai-Lite config — distilled from Kyoudai's frozen config v2:
// provider chain with fallbacks, token budget as the real bound,
// judge reject rounds, sequential lanes (no racing one quota).

let BUDGET_TOKENS = 200000;
let MAX_STEPS = 6;
let JUDGE_REJECT_ROUNDS = 2;
let STEP_SLEEP_MS = 120;
let MAX_WAIT_POLLS = 250;
let CHAIN = ["opencode", "copilot", "claude", "codex", "fake"];
