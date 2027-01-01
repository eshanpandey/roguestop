#!/usr/bin/env python3
"""Zip the Rust plugin: the manifest, hooks, commands, the launcher and one program per system.

    python packaging/build_plugin.py --binaries DIR --out roguestop-plugin.zip

DIR holds macos/roguestop, linux-x64/roguestop, linux-arm64/roguestop and
windows-x64/roguestop.exe. Prints the SHA-256 that a marketplace "archive" entry pins.
The same inputs give the same bytes.
"""

import argparse
import hashlib
import json
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLUGIN = ROOT / "packaging" / "plugin"
# folder under --binaries -> path in the zip
BINARIES = {
    "macos/roguestop": "native/macos/roguestop",
    "linux-x64/roguestop": "native/linux-x64/roguestop",
    "linux-arm64/roguestop": "native/linux-arm64/roguestop",
    "windows-x64/roguestop.exe": "native/roguestop.exe",
}


def files(binaries: Path):
    """(path in the zip, source file, executable) for everything the plugin ships."""
    yield ".claude-plugin/plugin.json", ROOT / ".claude-plugin" / "plugin.json", False
    yield ".claude-plugin/icon.png", ROOT / ".claude-plugin" / "icon.png", False
    yield "LICENSE", ROOT / "LICENSE", False
    for path in sorted(PLUGIN.rglob("*")):
        if path.is_file():
            name = path.relative_to(PLUGIN).as_posix()
            yield name, path, name == "native/roguestop"
    for source, name in BINARIES.items():
        yield name, binaries / source, True


def build(binaries: Path, out: Path, version: str | None = None) -> str:
    missing = [str(path) for _, path, _ in files(binaries) if not path.is_file()]
    if missing:
        raise SystemExit("missing: " + ", ".join(missing))
    with zipfile.ZipFile(out, "w") as archive:
        for name, path, executable in sorted(files(binaries)):
            info = zipfile.ZipInfo(name, date_time=(2020, 1, 1, 0, 0, 0))
            info.create_system = 3  # Unix, so the mode below is read
            info.external_attr = (0o100755 if executable else 0o100644) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            data = path.read_bytes()
            if name == "native/roguestop" or path.suffix in (".json", ".md"):
                data = data.replace(b"\r\n", b"\n")  # a Windows checkout must not break the launcher
            if version and name == ".claude-plugin/plugin.json":
                data = json.dumps({**json.loads(data), "version": version}, indent=2).encode()
            archive.writestr(info, data)
    return hashlib.sha256(out.read_bytes()).hexdigest()


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--binaries", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--version", help="write this version into plugin.json (for trying an upgrade)")
    args = parser.parse_args(argv)
    print(build(args.binaries, args.out, args.version))
    return 0


if __name__ == "__main__":
    sys.exit(main())
