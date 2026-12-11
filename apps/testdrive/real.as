// testdrive (real agent variant) — run manually via POST /api/eval with
// this file's contents. Swap "fake" for "opencode" (or "copilot",
// "claude", "codex") to drive a real coding agent. Costs one model call.

let id = photon.sessions.create("opencode", "/tmp");
photon.sessions.prompt(id, "Create a file named hello.txt containing the text: shipped from Photon. Then reply with the file path.");
let n = 0;
let state = photon.sessions.state(id);
while (state != "done") {
    photon.sleep(250);
    state = photon.sessions.state(id);
    n = n + 1;
    if (n > 400) {
        state = "done";
    }
}
print(photon.sessions.events(id));
print("real testdrive done");
