#!/usr/bin/env bash
# Build release binaries and install `photon` + `alloyscript` to PREFIX/bin.
# Usage: scripts/install.sh [PREFIX]   (default: ~/.local)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="${1:-${PREFIX:-$HOME/.local}}"

cargo build --release --manifest-path "$ROOT/Cargo.toml" -p photon-daemon -p alloyscript-cli
mkdir -p "$PREFIX/bin" "$PREFIX/share/photon"
install -m 0755 "$ROOT/target/release/photon" "$PREFIX/bin/photon"
install -m 0755 "$ROOT/target/release/alloyscript" "$PREFIX/bin/alloyscript"
install -m 0644 "$ROOT/scripts/webkit-render.py" "$PREFIX/share/photon/webkit-render.py"
install -m 0755 "$ROOT/scripts/remote-companion.py" "$PREFIX/share/photon/remote-companion.py"

echo "installed: $PREFIX/bin/photon, $PREFIX/bin/alloyscript"
echo "try: photon --version && photon doctor"
echo "run: photon serve   (prints the Alloy/Photon Console URL with token)"
echo "lang: alloyscript run examples/loops.as"
echo "remote: photon remote   (opens the companion window + pairing QR)"
