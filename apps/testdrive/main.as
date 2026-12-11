// testdrive — first real Photon app test.
// Deterministic: drives the FakeAgent provider end-to-end through the
// daemon host API (no AI spend). Run via POST /api/apps/testdrive/run.
photon.log("testdrive starting");
print(photon.providers());

let id = photon.sessions.create("fake", "/tmp");
photon.sessions.prompt(id, "hello from testdrive");
let n = 0;
let state = photon.sessions.state(id);
while (state != "done") {
    photon.sleep(100);
    state = photon.sessions.state(id);
    n = n + 1;
    if (n > 300) {
        state = "done";
    }
}
print(photon.sessions.events(id));
print("testdrive done");
