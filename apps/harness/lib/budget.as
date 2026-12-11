// Token budget tracker (Kyoudai-lite).
// State is [remaining, spent]; spend() returns [ok(0/1), new_state]
// so the caller rebinds: state = spend(state, n)[1];

let make = fn(limit) {
    [limit, 0]
};

let estimate = fn(text) {
    (len(text) + 3) / 4
};

let spend = fn(state, n) {
    if (state[0] >= n) {
        [1, [state[0] - n, state[1] + n]]
    } else {
        [0, state]
    }
};

let remaining = fn(state) {
    state[0]
};
