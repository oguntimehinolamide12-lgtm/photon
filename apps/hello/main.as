// hello — the reference Photon app. AlloyScript entrypoint running
// inside the daemon with the photon.* host API.
photon.log("hello-app");
print(photon.providers());

let id = photon.sessions.create("fake", "/tmp");
photon.sessions.prompt(id, "hello from hello-app");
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
print("hello-app workflow done");
