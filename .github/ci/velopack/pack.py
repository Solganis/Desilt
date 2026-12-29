"""Native staging and Velopack command shared by distribution and upgrade tests."""

import hashlib
import platform
import plistlib
import re
import shutil
import struct
import subprocess
import sys
import sysconfig
import tomllib
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[3]
APP_ID = "Solganis.Desilt"
_cpu = platform.machine() or sysconfig.get_platform().split("-")[-1]
MACHINE = _cpu.lower().replace("amd64", "x86_64").replace("aarch64", "arm64")
CHANNEL = {
    ("win32", "x86_64"): "win",
    ("linux", "x86_64"): "linux-x64",
    ("linux", "arm64"): "linux-arm64",
    ("darwin", "x86_64"): "osx-x64",
    ("darwin", "arm64"): "osx-arm64",
}[sys.platform, MACHINE]
SUFFIX = ".exe" if sys.platform == "win32" else ""
LICENSES = ("LICENSE", "NOTICE", "crates/gui/assets/LICENSE-APACHE.txt")
WINDOWS_RULES = ("rules/Winapp2.ini", "rules/Developer.ini")


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def payload_sha256(archive: ZipFile, name: str) -> str:
    checksum = hashlib.sha256()
    with archive.open(name) as stream:
        while block := stream.read(1024 * 1024):
            checksum.update(block)
    return checksum.hexdigest()


def verify_vpk_version(help_text: str, version: str) -> None:
    # vpk emits ANSI styling on GitHub Actions even when stdout is redirected.
    help_text = re.sub(r"\x1b\[[0-9;]*m", "", help_text)
    if not re.search(rf"^\s*Velopack CLI {re.escape(version)}(?: \(prerelease\))?,", help_text, re.MULTILINE):
        raise RuntimeError(f"Expected Velopack CLI {version}")


def install_vpk(work: Path) -> Path:
    locked = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    (version,) = (entry["version"] for entry in locked["package"] if entry["name"] == "velopack")
    tools = work / "tools"
    subprocess.run(["dotnet", "tool", "install", "vpk", "--version", version, "--tool-path", tools], check=True)
    tool = tools / f"vpk{SUFFIX}"
    verify_vpk_version(subprocess.check_output([tool, "--help"], text=True), version)
    return tool


def icon_png(icon: Path) -> bytes:
    data = icon.read_bytes()
    count = struct.unpack_from("<H", data, 4)[0]
    size, offset = struct.unpack_from("<II", data, 6 + (count - 1) * 16 + 8)
    png = data[offset : offset + size]
    if not png.startswith(b"\x89PNG\r\n\x1a\n") or struct.unpack_from(">II", png, 16) != (256, 256):
        raise ValueError("Expected the final ICO entry to be a 256 px PNG")
    return png


def stage(work: Path, version: str, binaries: Path) -> tuple[Path, list[str | Path]]:
    directory = work / version
    directory.mkdir()
    icon = ROOT / "crates/gui/assets/desilt.ico"
    resources = directory
    options: list[str | Path]
    if sys.platform == "darwin":
        directory = directory / "Desilt.app"
        contents = directory / "Contents"
        resources = contents / "Resources"
        resources.mkdir(parents=True)
        (contents / "MacOS").mkdir()
        shutil.copy2(binaries / "desilt", contents / "MacOS/desilt")
        png = icon_png(icon)
        icns = struct.pack(">4sI4sI", b"icns", len(png) + 16, b"ic08", len(png) + 8)
        (resources / "Desilt.icns").write_bytes(icns + png)
        bundle_version = version.partition("-")[0]
        properties = {
            "CFBundleExecutable": "desilt",
            "CFBundleIdentifier": "com.solganis.Desilt",
            "CFBundleName": "Desilt",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": bundle_version,
            "CFBundleVersion": bundle_version,
            "CFBundleIconFile": "Desilt.icns",
            "NSHighResolutionCapable": True,
        }
        (contents / "Info.plist").write_bytes(plistlib.dumps(properties))
        options = ["--noInst"]
    elif sys.platform == "win32":
        shutil.copy2(binaries / "desilt.exe", directory)
        (directory / "rules").mkdir()
        for rule in WINDOWS_RULES:
            shutil.copy2(ROOT / rule, directory / rule)
        options = ["--icon", icon, "--shortcuts", "StartMenuRoot"]
    else:
        shutil.copy2(binaries / "desilt", directory)
        image = work / "desilt.png"
        image.write_bytes(icon_png(icon))
        options = ["--icon", image, "--categories", "Utility"]
    for license_path in LICENSES:
        shutil.copy2(ROOT / license_path, resources)
    return directory, options


def pack(work: Path, tool: Path, version: str, binaries: Path) -> Path:
    directory, options = stage(work, version, binaries)
    feed = work / f"feed-{version}"
    runtime = "win-x64" if CHANNEL == "win" else CHANNEL
    subprocess.run(
        [
            tool,
            "--skip-updates",
            "pack",
            "--packId",
            APP_ID,
            "--packVersion",
            version,
            "--packDir",
            directory,
            "--mainExe",
            f"desilt{SUFFIX}",
            "--packTitle",
            "Desilt",
            "--packAuthors",
            "Solganis",
            "--runtime",
            runtime,
            "--channel",
            CHANNEL,
            "--delta",
            "None",
            "--outputDir",
            feed,
            *options,
        ],
        check=True,
    )
    return feed
