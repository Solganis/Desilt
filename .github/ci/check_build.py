"""Check the two optimized binaries before packaging or distribution."""

import ctypes
import json
import os
import subprocess
from pathlib import Path

metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"])
version = next(package["version"] for package in json.loads(metadata)["packages"] if package["name"] == "desilt-gui")
roots = {
    "workspace": Path.cwd(),
    "Cargo home": Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")),
}
if os.name == "nt":
    short = ctypes.create_unicode_buffer(32768)
    for label, root in list(roots.items()):
        length = ctypes.windll.kernel32.GetShortPathNameW(str(root), short, len(short))
        if not 0 < length < len(short):
            raise SystemExit(f"Cannot resolve the short {label} path")
        roots[f"short {label}"] = Path(short.value)
for name in ("desilt", "desilt-cli"):
    binary = Path("target/release") / (name + (".exe" if os.name == "nt" else ""))
    reported = subprocess.check_output([binary, "--version"], text=True).strip()
    if reported != f"{name} {version}":
        raise SystemExit(f"{name} reports {reported!r}, expected version {version}")
    data = binary.read_bytes().lower()
    for label, root in roots.items():
        for path in {root.absolute(), root.resolve()}:
            for text in {str(path), path.as_posix()}:
                if any(text.lower().encode(encoding) in data for encoding in ("utf-8", "utf-16le")):
                    raise SystemExit(f"{name} contains the local {label} path")
