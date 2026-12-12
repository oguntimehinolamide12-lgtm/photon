// fnf — FNF Launcher (Photon app).
// Thin glue by design (see README): all launcher logic lives in the Rust
// fnf-core sidecar (`fnf serve`, 127.0.0.1:7421). AlloyScript stays a
// log/guard role, like apps/hello; the HTML UI does the talking.
photon.log("fnf-app starting");
print("FNF Launcher app: keep `fnf serve` running on 127.0.0.1:7421, then use the UI.");
print("Mods, engines, installs, play lifecycle: fnf-core (Rust). UI: this app.");
