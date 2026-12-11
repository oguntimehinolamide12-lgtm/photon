// Neon workflow example: webhook echo.
// Create it, then POST any body to /api/hooks/<workflow-id> — the raw
// body arrives via photon.neon.payload().
let payload = photon.neon.payload();
photon.log("webhook received");
print(payload);
print("echo done");
