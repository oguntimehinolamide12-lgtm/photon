// PC Manager — Photon app v1: one autonomous management pass.
// Runs inside the daemon with the photon.* host API (sys/fs/notify/
// sessions). Read-mostly by design: reports machine state, lists agent
// sessions, notifies. Destructive actions are explicit script lines
// (photon.sys.exec / photon.fs.write) the user reviews before running.

photon.log("pc-manager pass starting");
print(photon.sys.info());
print(photon.sys.exec("df -h / | tail -1"));
print(photon.sys.exec("free -m | head -2"));
print(photon.sessions.list());
photon.notify("PC Manager", "management pass complete");
print("pc-manager pass done");
