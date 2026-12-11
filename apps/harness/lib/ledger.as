// Append-only hash-chained ledger (Kyoudai-lite).
// Each line: prev_hash|event|detail|hash  where hash = djb2 over
// prev|event|detail. Tampering with any line breaks every later hash.
// Storage is a plain text file via the photon.fs host API.

let hash_text = fn(seed, text) {
    let h = seed;
    let i = 0;
    while (i < len(text)) {
        h = (h * 33 + code_at(text, i)) % 1000000007;
        i = i + 1;
    }
    h
};

let parse_int = fn(s) {
    let n = 0;
    let i = 0;
    while (i < len(s)) {
        n = n * 10 + (code_at(s, i) - 48);
        i = i + 1;
    }
    n
};

let reset = fn(path) {
    photon.fs.write(path, "");
};

let record = fn(path, event, detail) {
    let existing = "";
    try {
        existing = photon.fs.read(path);
    } catch (e) {
        existing = "";
    }
    let prev = 0;
    if (len(existing) > 0) {
        let lines = split(existing, "\n");
        let last = "";
        for (line in lines) {
            if (len(line) > 0) {
                last = line;
            }
        }
        if (len(last) > 0) {
            let parts = split(last, "|");
            prev = parse_int(parts[len(parts) - 1]);
        }
    }
    let body = str(prev) + "|" + event + "|" + detail;
    let h = hash_text(prev, event + "|" + detail);
    photon.fs.write(path, existing + body + "|" + str(h) + "\n");
    h
};

let verify = fn(path) {
    let text = photon.fs.read(path);
    let lines = split(text, "\n");
    let prev = 0;
    let i = 0;
    while (i < len(lines)) {
        let line = lines[i];
        if (len(line) > 0) {
            let parts = split(line, "|");
            if (len(parts) != 4) {
                return false;
            }
            let expected = hash_text(prev, parts[1] + "|" + parts[2]);
            if (expected != parse_int(parts[3])) {
                return false;
            }
            prev = expected;
        }
        i = i + 1;
    }
    true
};
