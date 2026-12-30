"""Build and verify Desilt assets without publishing them."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import tomllib
from collections.abc import Iterable
from pathlib import Path
from xml.etree import ElementTree
from zipfile import ZipFile

import sbom
from pack import (
    APP_ID,
    CHANNEL,
    LICENSES,
    ROOT,
    WINDOWS_RULES,
    install_vpk,
    pack,
    payload_sha256,
    sha256,
)

CHANNELS = ("win", "linux-x64", "linux-arm64", "osx-x64", "osx-arm64")
BINARIES = ROOT / "target/release"
OUTPUT = ROOT / "target/distribution"
NATIVE_DIGEST = "desilt.sha256"
STABLE = r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}"


def workspace_version(root: Path) -> str:
    return tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]


def version_for(ref: str) -> str:
    version = workspace_version(ROOT)
    if not re.fullmatch(STABLE, version):
        raise ValueError(f"Expected a stable version, got {version}")
    if ref not in ("refs/heads/main", f"refs/tags/v{version}"):
        raise ValueError(f"Select main or the matching v{version} tag")
    return version


def requested_version(ref: str, value: str) -> str:
    if not value:
        return version_for(ref)
    candidate = re.fullmatch(rf"({STABLE})-rc\.[1-9][0-9]*", value)
    if ref != "refs/heads/main" or not candidate or workspace_version(ROOT) not in (candidate[1], value):
        raise ValueError("Select main and enter <workspace-version>-rc.N with a positive number and no leading zeros")
    return value


def prepare(root: Path, version: str) -> None:
    """Set the workspace and local package versions in a disposable checkout."""
    current = workspace_version(root)
    if current == version:
        return
    manifest = root / "Cargo.toml"
    lock = root / "Cargo.lock"
    packages = tomllib.loads(lock.read_text(encoding="utf-8"))["package"]
    local = [entry["name"] for entry in packages if "source" not in entry]
    if sorted(local) != ["desilt-cli", "desilt-core", "desilt-gui", "desilt-update"]:
        raise ValueError("Unexpected local packages in Cargo.lock")
    updated: dict[Path, bytes] = {}
    for path, sections in (
        (manifest, ["[workspace.package]"]),
        (lock, [f'name = "{name}"' for name in local]),
    ):
        data = path.read_bytes()
        newline = b"\r\n" if b"\r\n" in data else b"\n"
        for section in sections:
            prefix = section.encode() + newline
            old = prefix + f'version = "{current}"'.encode()
            if data.count(old) != 1:
                raise ValueError(f"Expected one {section} at version {current} in {path.name}")
            data = data.replace(old, prefix + f'version = "{version}"'.encode())
        updated[path] = data
    for path, data in updated.items():
        path.write_bytes(data)


def assets(channel: str, version: str) -> tuple[str, ...]:
    suffix = "" if channel == "win" else f"-{channel}"
    feed = f"releases.{channel}.json"
    package = f"{APP_ID}-{version}{suffix}-full.nupkg"
    if channel.startswith("linux-"):
        return feed, package, f"{APP_ID}-{channel}.AppImage"
    portable = f"{APP_ID}-{channel}-Portable.zip"
    if channel == "win":
        return feed, package, portable, f"{APP_ID}-win-Setup.exe"
    return feed, package, portable


def channel_files(channel: str, version: str) -> set[str]:
    return {*assets(channel, version), sbom.filename(channel)}


def verify_feed(folder: Path, channel: str, version: str) -> None:
    feed, package, *_ = assets(channel, version)
    (asset,) = json.loads((folder / feed).read_bytes())["Assets"]
    expected = {
        "Type": "Full",
        "PackageId": APP_ID,
        "Version": version,
        "FileName": package,
        "Size": (folder / package).stat().st_size,
    }
    for key, value in expected.items():
        if asset[key] != value:
            raise ValueError(f"Wrong {key} in {feed}")
    if asset["SHA256"].lower() != sha256(folder / package):
        raise ValueError(f"Wrong SHA256 in {feed}")


def manifest(archive: ZipFile, channel: str, version: str) -> None:
    system, arch = ("win", "x64") if channel == "win" else channel.split("-")
    metadata = ElementTree.fromstring(archive.read(f"{APP_ID}.nuspec")).find("{*}metadata")
    main = {"linux": "desilt", "osx": "Contents/MacOS/desilt", "win": "desilt.exe"}
    expected = {
        "id": APP_ID,
        "version": version,
        "channel": channel,
        "os": system,
        "machineArchitecture": arch,
        "mainExe": main[system],
    }
    for key, value in expected.items():
        if metadata is None or metadata.findtext(f"{{*}}{key}") != value:
            raise ValueError(f"Invalid {key} in {channel} manifest")


def check_desktop_files(paths: Iterable[Path]) -> None:
    for path in paths:
        if path.name.casefold() in {"desilt-cli", "desilt-cli.exe"}:
            raise ValueError(f"Unexpected CLI in desktop package: {path}")


def check_archive(archive: ZipFile) -> None:
    entries = archive.namelist()
    if len(entries) != len(set(entries)) or archive.testzip() is not None:
        raise ValueError(f"Duplicate or corrupt entries in {archive.filename}")
    check_desktop_files(Path(name) for name in entries)


def verify_windows_setup(setup: Path, package: Path) -> None:
    # Velopack appends the full update to the unsigned Windows setup stub.
    with setup.open("rb") as stream:
        if stream.read(2) != b"MZ" or stream.seek(-package.stat().st_size, os.SEEK_END) <= 0:
            raise ValueError("Invalid Windows installer")
        if hashlib.file_digest(stream, "sha256").hexdigest() != sha256(package):
            raise ValueError("Setup contains a different update")


def verify_windows_launchers(portable: ZipFile, bundle: ZipFile) -> None:
    portable.getinfo(".portable")
    for name, packaged in (("Desilt.exe", "Desilt_ExecutionStub.exe"), ("Update.exe", "Squirrel.exe")):
        if not portable.getinfo(name).file_size or payload_sha256(portable, name) != payload_sha256(
            bundle, f"lib/app/{packaged}"
        ):
            raise ValueError(f"Portable {name} differs from the full update")


def verify_payload(folder: Path, channel: str, version: str, binaries: Path) -> None:
    _, package, initial, *setup = assets(channel, version)
    files = {Path(name).name: ROOT / name for name in LICENSES}
    with ZipFile(folder / package) as bundle:
        check_archive(bundle)
        manifest(bundle, channel, version)
        if channel.startswith("linux-"):
            image = folder / initial
            if payload_sha256(bundle, f"lib/app/{APP_ID}.AppImage") != sha256(image):
                raise ValueError("AppImage differs from the update")
            files["desilt"] = binaries / "desilt"
            with tempfile.TemporaryDirectory() as directory:
                subprocess.run(
                    [image.resolve(), "--appimage-extract"], cwd=directory, check=True, stdout=subprocess.DEVNULL
                )
                extracted = Path(directory) / "squashfs-root"
                check_desktop_files(extracted.rglob("*"))
                installed = extracted / "usr/bin"
                for name, source in files.items():
                    if sha256(installed / name) != sha256(source):
                        raise ValueError(f"Wrong {name} in AppImage")
            return

        if channel == "win":
            verify_windows_setup(folder / setup[0], folder / package)
            files.update({name: ROOT / name for name in WINDOWS_RULES})
            files["desilt.exe"] = binaries / "desilt.exe"
            common = ["sq.version"]
            prefix = "current/"
        else:
            files = {f"Contents/Resources/{name}": path for name, path in files.items()}
            files["Contents/MacOS/desilt"] = binaries / "desilt"
            common = [
                "Contents/MacOS/UpdateMac",
                "Contents/Resources/sq.version",
                "Contents/Resources/Desilt.icns",
                "Contents/Info.plist",
            ]
            prefix = "Desilt.app/"

        with ZipFile(folder / initial) as portable:
            check_archive(portable)
            if channel == "win":
                verify_windows_launchers(portable, bundle)
            for name in [*common, *files]:
                digest = payload_sha256(bundle, f"lib/app/{name}")
                if (
                    not portable.getinfo(prefix + name).file_size
                    or payload_sha256(portable, prefix + name) != digest
                    or (name in files and sha256(files[name]) != digest)
                ):
                    raise ValueError(f"Wrong {name} in {channel} package")


def build(channel: str, version: str) -> None:
    if CHANNEL != channel:
        raise ValueError(f"Expected {channel}, running on {CHANNEL}")
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory).resolve()
        folder = pack(work, install_vpk(work), version, BINARIES)
        verify_feed(folder, channel, version)
        verify_payload(folder, channel, version, BINARIES)
        OUTPUT.mkdir(parents=True)
        binary = BINARIES / ("desilt.exe" if channel == "win" else "desilt")
        # Only the native runner can extract and compare its own AppImage.
        (OUTPUT / NATIVE_DIGEST).write_text(sha256(binary), encoding="ascii")
        sbom.generate(channel, version, binary, OUTPUT / sbom.filename(channel))
        for name in assets(channel, version):
            shutil.copy2(folder / name, OUTPUT / name)


def assemble(source: Path, destination: Path, version: str) -> None:
    verified: list[Path] = []
    for channel in CHANNELS:
        folder = source / f"package-{channel}"
        expected = channel_files(channel, version)
        if {path.name for path in folder.iterdir()} != expected | {NATIVE_DIGEST}:
            raise ValueError(f"Unexpected asset set for {channel}")
        for name in expected:
            path = folder / name
            if path.is_symlink() or not path.is_file() or not path.stat().st_size:
                raise ValueError(f"Invalid asset {name}")
            verified.append(path)
        verify_feed(folder, channel, version)
        sbom.verify(
            folder / sbom.filename(channel), channel, version, (folder / NATIVE_DIGEST).read_text(encoding="ascii")
        )
    destination.mkdir(parents=True)
    with (destination / "SHA256SUMS").open("x", encoding="ascii", newline="\n") as checksums:
        for asset in sorted(verified, key=lambda path: path.name):
            saved = shutil.copyfile(asset, destination / asset.name)
            checksums.write(f"{sha256(saved)}  {asset.name}\n")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["plan", "prepare", "assemble", *CHANNELS])
    operation = parser.parse_args().operation
    version = requested_version(os.environ["GITHUB_REF"], os.environ.get("RELEASE_VERSION", ""))
    if operation == "plan":
        with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
            output.write(f"version={version}\n")
    elif operation == "prepare":
        prepare(ROOT, version)
    elif operation == "assemble":
        assemble(ROOT / "target/packages", OUTPUT, version)
    else:
        if workspace_version(ROOT) != version:
            raise ValueError("Run prepare before building the release binaries")
        build(operation, version)


if __name__ == "__main__":
    main()
