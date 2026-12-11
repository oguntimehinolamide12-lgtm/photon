#!/usr/bin/env bash
# Publish Photon crates to crates.io in dependency order.
# Usage: scripts/publish.sh [--dry-run]
# Requires CARGO_REGISTRY_TOKEN (get one at crates.io -> Account Settings).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DRY_RUN=""
if [ "${1:-}" = "--dry-run" ]; then
  DRY_RUN="--dry-run"
elif [ -z "${CARGO_REGISTRY_TOKEN:-}" ]; then
  echo "CARGO_REGISTRY_TOKEN is not set — create one at crates.io (Account Settings -> API Tokens), then re-run." >&2
  exit 1
fi

# Dependency order: leaves first. Each step waits for the index to catch up.
for crate in photon-protocol alloyscript photon-core photon-store photon-agent alloyscript-cli photon-daemon; do
  echo "== publish $crate =="
  cargo publish --manifest-path "$ROOT/Cargo.toml" -p "$crate" --allow-dirty $DRY_RUN
  if [ -z "$DRY_RUN" ]; then
    sleep 20
  fi
done
echo "done."
