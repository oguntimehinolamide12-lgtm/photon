// Kyoudai-Lite — the best harness we know how to write, in AlloyScript.
//
// Distilled from Kyoudai's core loop (provider chain + breakers,
// token budget as the real bound, judge with repair rounds, loop
// detection, hash-chained ledger) running on the Photon daemon's
// provider engine. Sequential by design: one quota, one lane at a
// time — Kyoudai's measured diet, kept.
//
// Edit TASK / PROVIDER below, then run via POST /api/apps/harness/run.
// Set JUDGE_PROVIDER to a real agent ("opencode" etc.) for model
// judging; "fake" uses the deterministic EXPECTED-substring verifier.

import "apps/harness/lib/config.as" as cfg;
import "apps/harness/lib/providers.as" as prov;
import "apps/harness/lib/ledger.as" as ledger;
import "apps/harness/lib/budget.as" as budget;

let TASK = "Reply with exactly: harness-ok. Do not use any tools.";
let EXPECTED = "harness-ok";
let WORKDIR = "/tmp";
let PROVIDER = "fake";
let JUDGE_PROVIDER = "fake";
let LEDGER_PATH = "/tmp/photon-harness-ledger.txt";

let wait_done = fn(sid) {
    let n = 0;
    let st = photon.sessions.state(sid);
    while (st != "done") {
        photon.sleep(cfg.STEP_SLEEP_MS);
        st = photon.sessions.state(sid);
        n = n + 1;
        if (n > cfg.MAX_WAIT_POLLS) {
            st = "done";
        }
    }
    st
};

ledger.reset(LEDGER_PATH);
ledger.record(LEDGER_PATH, "genesis", "chain=" + str(cfg.CHAIN));

let chain = [PROVIDER];
for (name in cfg.CHAIN) {
    if (name != PROVIDER) {
        chain = chain + [name];
    }
}
let failures = [];
let ci = 0;
while (ci < len(chain)) {
    failures = failures + [0];
    ci = ci + 1;
}

let budget_state = budget.make(cfg.BUDGET_TOKENS);
let rejects = 0;
let attempt = 0;
let verdict = "FAIL";
let outcome = "exhausted";
let last_sig = "";
let same_count = 0;

while (attempt < cfg.MAX_STEPS) {
    attempt = attempt + 1;
    let idx = prov.pick(chain, failures);
    if (idx < 0) {
        outcome = "no-providers";
        break;
    }
    let provider = chain[idx];
    let sid = photon.sessions.create(provider, WORKDIR);
    photon.sessions.prompt(sid, TASK);
    let final_state = wait_done(sid);
    let text = join(photon.sessions.events(sid), "\n");
    let est = budget.estimate(text);
    let spend_result = budget.spend(budget_state, est);
    budget_state = spend_result[1];
    if (spend_result[0] == 0) {
        ledger.record(LEDGER_PATH, "budget-exhausted", "spent=" + str(budget_state[1]));
        outcome = "budget";
        break;
    }
    if (final_state != "done") {
        failures = prov.record_failure(failures, idx);
        ledger.record(LEDGER_PATH, "provider-error", provider + " est=" + str(est));
    } else {
        let v = "FAIL";
        if (JUDGE_PROVIDER == "fake") {
            if (contains(text, EXPECTED)) {
                v = "PASS";
            }
        } else {
            let jid = photon.sessions.create(JUDGE_PROVIDER, WORKDIR);
            photon.sessions.prompt(
                jid,
                "You are a strict judge. Reply with exactly PASS if the output satisfies the task, otherwise exactly FAIL. Task: " + TASK + " Output: " + text
            );
            wait_done(jid);
            let jtext = join(photon.sessions.events(jid), "\n");
            if (contains(jtext, "FAIL")) {
                v = "FAIL";
            } else {
                if (contains(jtext, "PASS")) {
                    v = "PASS";
                }
            }
        }
        verdict = v;
        ledger.record(LEDGER_PATH, "verdict", provider + " " + v + " est=" + str(est));
        if (v == "PASS") {
            outcome = "pass";
            break;
        }
        rejects = rejects + 1;
        failures = prov.record_failure(failures, idx);
        let sig = provider + ":" + str(len(text));
        if (sig == last_sig) {
            same_count = same_count + 1;
        } else {
            same_count = 0;
            last_sig = sig;
        }
        if (same_count >= 2) {
            outcome = "loop-detected";
            break;
        }
        if (rejects > cfg.JUDGE_REJECT_ROUNDS) {
            outcome = "judge-rejected";
            break;
        }
    }
}

let verified = ledger.verify(LEDGER_PATH);
print("chain=" + str(prov.describe(chain, failures)));
print("attempts=" + str(attempt) + " verdict=" + verdict + " outcome=" + outcome);
print("ledger verified=" + str(verified));
if (outcome == "pass") {
    print("HARNESS PASS");
} else {
    print("HARNESS FAIL outcome=" + outcome);
}
photon.notify("Harness", "verdict=" + verdict + " outcome=" + outcome);
