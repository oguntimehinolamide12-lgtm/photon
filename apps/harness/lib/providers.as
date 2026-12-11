// Provider chain with circuit breakers (Kyoudai-lite).
// failures[i] counts consecutive failures for chain[i]; a provider is
// skipped once it reaches the breaker threshold. Pure functions:
// callers rebind the returned array (AlloyScript arrays are values).

let BREAKER_THRESHOLD = 3;

let pick = fn(chain, failures) {
    let i = 0;
    while (i < len(chain)) {
        if (failures[i] < BREAKER_THRESHOLD) {
            return i;
        }
        i = i + 1;
    }
    -1
};

let record_failure = fn(failures, idx) {
    let out = [];
    let i = 0;
    while (i < len(failures)) {
        if (i == idx) {
            out = out + [failures[i] + 1];
        } else {
            out = out + [failures[i]];
        }
        i = i + 1;
    }
    out
};

let describe = fn(chain, failures) {
    let out = [];
    let i = 0;
    while (i < len(chain)) {
        out = out + [chain[i] + ":" + str(failures[i])];
        i = i + 1;
    }
    out
};
