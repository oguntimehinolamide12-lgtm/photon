#!/usr/bin/env python3
"""Extract OpenBot's renderer bundle from its installed AppImage into
apps/openbot/ (the Photon port rehosts the real UI; see apps/openbot/README).

Usage: python3 scripts/extract-openbot-bundle.py [path-to-AppImage]
Default AppImage: ~/Downloads/OpenBot-0.84.0-x86_64.AppImage
The bundle itself is gitignored (54MB of upstream JS/fonts/images);
this script regenerates it deterministically from your installed copy,
transforms the preload for browser use (photon-preload.js), and
injects photon-bridge.js + photon-preload.js into index.html.
"""
import os
import struct
import subprocess
import sys
import tempfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
APPIMAGE = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser(
    "~/Downloads/OpenBot-0.84.0-x86_64.AppImage"
)
DEST = os.path.join(REPO, "apps", "openbot")


def asar_files(asar_path):
    with open(asar_path, "rb") as f:
        _, hlen = struct.unpack("<II", f.read(8))
        f.seek(8)
        hdr = f.read(hlen).decode("utf-8", errors="replace")
    import json

    doc, _ = json.JSONDecoder().raw_decode(hdr[hdr.find("{"):])
    data_start = 8 + hlen

    def walk(node, prefix=""):
        if isinstance(node, dict) and "files" in node:
            for name, child in node["files"].items():
                yield from walk(child, f"{prefix}/{name}" if prefix else name)
        elif isinstance(node, dict) and "offset" in node:
            yield prefix, int(node["offset"]), int(node.get("size", 0))

    return data_start, list(walk(doc))


def main():
    if not os.path.exists(APPIMAGE):
        sys.exit(f"AppImage not found: {APPIMAGE}")
    mount = None
    for cand in os.listdir("/tmp"):
        if cand.startswith(".mount_OpenBo") and os.path.exists(
            os.path.join("/tmp", cand, "resources", "app.asar")
        ):
            mount = os.path.join("/tmp", cand)
            break
    tmpdir = None
    if mount is None:
        tmpdir = tempfile.mkdtemp(prefix="openbot-extract-")
        subprocess.run([APPIMAGE, "--appimage-extract"], cwd=tmpdir, check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        mount = os.path.join(tmpdir, "squashfs-root")
    asar = os.path.join(mount, "resources", "app.asar")
    data_start, files = asar_files(asar)
    wanted = [f for f in files if f[0].startswith("out/renderer/")]
    print(f"extracting {len(wanted)} renderer files -> {DEST}")
    with open(asar, "rb") as f:
        for rel, off, size in wanted:
            out_path = os.path.join(DEST, rel[len("out/renderer/"):])
            os.makedirs(os.path.dirname(out_path), exist_ok=True)
            f.seek(data_start + off)
            with open(out_path, "wb") as out:
                out.write(f.read(size))
        # Preload -> browser-loadable photon-preload.js: swap the single
        # require("electron") for our shim global. All decoders stay real.
        preload = [f for f in files if f[0] == "out/preload/index.cjs"]
        if preload:
            _rel, off, size = preload[0]
            f.seek(data_start + off)
            code = f.read(size).decode("utf-8", errors="replace")
            code = code.replace(
                'let electron = require("electron");',
                "const electron = window.__photonElectronShim;",
                1,
            )
            with open(os.path.join(DEST, "photon-preload.js"), "w") as out:
                out.write(code)
            print("wrote photon-preload.js (electron shimmed)")
    # Inject bridge + preload ahead of the app module (idempotent).
    index_path = os.path.join(DEST, "index.html")
    html = open(index_path).read()
    if "photon-bridge.js" not in html:
        injection = (
            '<script src="./photon-bridge.js"></script>\n'
            '<script src="./photon-preload.js"></script>\n</head>'
        )
        html = html.replace("</head>", injection, 1)
        open(index_path, "w").write(html)
        print("injected photon-bridge.js + photon-preload.js into index.html")
    print("done.")


if __name__ == "__main__":
    main()
