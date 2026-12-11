// Neon workflow example: morning machine check.
// Create via POST /api/workflows {name:"morning", schedule:"every 86400s", source:<this file>}
photon.log("neon morning workflow");
print(photon.sys.info());
print(photon.sys.exec("uptime"));
photon.notify("Neon", "morning check done");
print("morning done");
