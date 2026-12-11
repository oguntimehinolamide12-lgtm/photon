// AlloyScript workflow running inside the Photon daemon (POST /api/eval).
// Uses the photon.* host API to orchestrate a real agent session.
// Swap "fake" for "opencode" to drive your actual OpenCode.

print(photon.providers());
let id = photon.sessions.create("fake", "/tmp");
photon.sessions.prompt(id, "hello from workflow");
let n = 0;
let state = photon.sessions.state(id);
while (state != "done") {
    photon.sleep(100);
    state = photon.sessions.state(id);
    n = n + 1;
    if (n > 200) {
        state = "done";
    }
}
print(photon.sessions.events(id));
print("workflow done");
