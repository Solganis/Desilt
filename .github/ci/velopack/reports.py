"""Generate download tables for verified Desilt packages. Only edit our own marked section."""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

from pack import sha256
from release import CHANNELS, OUTPUT, STABLE, assets, channel_files, requested_version
from virustotal import VirusTotal

REPO = "Solganis/Desilt"
LABELS = {
    "win": ("Windows x64", ("Portable ZIP", "Installer")),
    "linux-x64": ("Linux x64", ("AppImage",)),
    "linux-arm64": ("Linux ARM64", ("AppImage",)),
    "osx-x64": ("macOS Intel", ("ZIP",)),
    "osx-arm64": ("macOS Apple silicon", ("ZIP",)),
}
START = "<!-- desilt-downloads:start -->"
END = "<!-- desilt-downloads:end -->"


def downloads(tag: str) -> dict[str, tuple[str, str]]:
    if not re.fullmatch(rf"v{STABLE}(?:-rc\.[1-9][0-9]*)?", tag):
        raise ValueError("Expected a stable tag or a numbered release candidate")
    result = {}
    for channel in CHANNELS:
        platform, labels = LABELS[channel]
        for name, label in zip(assets(channel, tag[1:])[2:], labels, strict=True):
            result[name] = platform, label
    return result


def published(tag: str) -> dict:
    if not re.fullmatch(rf"v{STABLE}", tag):
        raise ValueError("Expected a published stable release")
    info = json.loads(subprocess.check_output(["gh", "api", f"repos/{REPO}/releases/tags/{tag}"]))
    if info["draft"] or info["prerelease"] or info["tag_name"] != tag or not info["published_at"]:
        raise ValueError("Expected a published stable release")
    return info


def release_files(tag: str) -> set[str]:
    downloads(tag)
    return {name for channel in CHANNELS for name in channel_files(channel, tag[1:])}


def digests(info: dict) -> dict[str, str]:
    files = {item["name"]: item for item in info["assets"]}
    hashes = {}
    for name in release_files(info["tag_name"]) | {"SHA256SUMS"}:
        asset = files[name]
        if asset["state"] != "uploaded" or not re.fullmatch(r"sha256:[a-f0-9]{64}", asset["digest"] or ""):
            raise ValueError(f"Missing SHA-256 for {name}")
        hashes[name] = asset["digest"].removeprefix("sha256:")
    return hashes


def candidate_hashes(directory: Path, tag: str, published_hashes: dict[str, str] | None = None) -> dict[str, str]:
    hashes: dict[str, str] = {}
    for row in (directory / "SHA256SUMS").read_text(encoding="ascii").splitlines():
        digest, name = row.split("  ")
        if not re.fullmatch(r"[a-f0-9]{64}", digest) or name in hashes:
            raise ValueError("Invalid SHA256SUMS")
        hashes[name] = digest
    if set(hashes) != release_files(tag):
        raise ValueError("SHA256SUMS does not match the expected release version and platforms")
    if published_hashes is not None:
        hashes["SHA256SUMS"] = sha256(directory / "SHA256SUMS")
        if hashes != published_hashes:
            raise ValueError("GitHub downloads differ from the release checksums")
    return {name: hashes[name] for name in downloads(tag)}


def report_badge(digest: str, verdict: str) -> str:
    if not re.fullmatch(r"[a-f0-9]{64}", digest) or not re.fullmatch(r"[0-9]+/[1-9][0-9]*", verdict):
        raise ValueError("Invalid scan result")
    color = "brightgreen" if verdict.startswith("0/") else "orange"
    badge = f"https://img.shields.io/badge/-{verdict.replace('/', '%2F')}-{color}"
    image = f"![VirusTotal {verdict}]({badge}?style=flat-square&logo=virustotal&logoColor=white)"
    return f"[{image}](https://www.virustotal.com/gui/file/{digest}/detection)"


def install_tables(tag: str, badges: dict[str, str]) -> str:
    version = tag[1:]
    _, _, portable, installer = assets("win", version)
    sections = (
        (
            "Windows",
            ((installer, "Installer (x64)"), (portable, "Portable ZIP (x64)")),
            "Run the installer or extract the ZIP and open `Desilt.exe`",
        ),
        (
            "Linux",
            (
                (assets("linux-x64", version)[2], "AppImage (x64)"),
                (assets("linux-arm64", version)[2], "AppImage (ARM64)"),
            ),
            "Make the AppImage executable with `chmod +x` and run it",
        ),
        (
            "macOS",
            (
                (assets("osx-arm64", version)[2], "ZIP (Apple silicon)"),
                (assets("osx-x64", version)[2], "ZIP (Intel)"),
            ),
            "Extract the ZIP, move `Desilt.app` to Applications and open it",
        ),
    )
    lines = ["## Install"]
    for platform, rows, instruction in sections:
        lines.extend(["", f"### {platform}", "", "| Download | VirusTotal |", "| --- | :---: |"])
        for name, label in rows:
            link = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
            lines.append(f"| [**{label}**]({link}) | {badges[name]} |")
        lines.extend(["", instruction])
    return "\n".join(lines)


def table(tag: str, hashes: dict[str, str], scores: dict[str, str], *, candidate: bool) -> str:
    files = downloads(tag)
    badges = {name: report_badge(hashes[name], scores[hashes[name]]) for name in files}
    if not candidate and re.fullmatch(rf"v{STABLE}", tag):
        return install_tables(tag, badges)
    lines = ["## Downloads", "", "| Platform | Download | VirusTotal |", "| --- | --- | :---: |"]
    for name, (platform, label) in files.items():
        link = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
        download = f"`{name}`" if candidate else f"[**{label}**]({link})"
        lines.append(f"| {platform} | {download} | {badges[name]} |")
    lines.extend(["", "VirusTotal shows the number of engines that flagged each file as malicious or suspicious."])
    return "\n".join(lines)


def update_body(body: str, section: str) -> str:
    newline = "\r\n" if "\r\n" in body else "\n"
    block = newline.join([START, section.replace("\n", newline), END])
    if START not in body and END not in body:
        return block + (newline * 2 + body if body else "")
    if body.count(START) != 1 or body.count(END) != 1 or body.index(END) < body.index(START):
        raise ValueError("Ambiguous download markers")
    return body[: body.index(START)] + block + body[body.index(END) + len(END) :]


def fetch(tag: str, directory: Path) -> None:
    info = published(tag)
    remote = digests(info)
    directory.mkdir()
    patterns = [arg for name in [*downloads(tag), "SHA256SUMS"] for arg in ("-p", name)]
    subprocess.run(["gh", "release", "download", tag, "-R", REPO, "-D", directory, *patterns], check=True)
    hashes = candidate_hashes(directory, tag, remote)
    snapshot = {"id": info["id"], "hashes": hashes, "remote": remote}
    (directory / "release.json").write_text(json.dumps(snapshot), encoding="utf-8")


def publish(tag: str, snapshot: dict, scores: dict[str, str]) -> None:
    info = published(tag)
    if info["id"] != snapshot["id"] or digests(info) != snapshot["remote"]:
        raise ValueError("Published downloads changed during analysis")
    section = table(tag, snapshot["hashes"], scores, candidate=False)
    body = info["body"] or ""
    updated = update_body(body, section)
    if updated != body:
        latest = published(tag)
        if (latest["id"], latest["body"], digests(latest)) != (info["id"], info["body"], snapshot["remote"]):
            raise ValueError("Release edited while preparing the report")
        endpoint = f"repos/{REPO}/releases/{info['id']}"
        subprocess.run(
            ["gh", "api", "--method", "PATCH", endpoint, "--input", "-", "--silent"],
            input=json.dumps({"body": updated}).encode(),
            check=True,
        )
        if published(tag)["body"] != updated:
            raise RuntimeError("The published report differs from the generated one")


def main() -> None:
    command = sys.argv[1]
    candidate = command == "candidate"
    directory = OUTPUT if candidate else Path(os.environ["RUNNER_TEMP"]) / "release-reports"
    tag = (
        "v" + requested_version(os.environ["GITHUB_REF"], os.getenv("RELEASE_VERSION", ""))
        if candidate
        else os.environ["RELEASE_TAG"]
    )
    if command == "fetch":
        fetch(tag, directory)
        return
    snapshot = (
        {"hashes": candidate_hashes(directory, tag)}
        if candidate
        else json.loads((directory / "release.json").read_bytes())
    )
    results = Path(os.environ["RUNNER_TEMP"]) / "virustotal.json"
    if command == "publish":
        publish(tag, snapshot, json.loads(results.read_bytes()))
        return
    if command not in {"candidate", "scan"}:
        raise ValueError("Unknown action")
    hashes = snapshot["hashes"]
    scores = VirusTotal(os.environ["VT_API_KEY"]).scan(directory, hashes)
    results.write_text(json.dumps(scores, indent=2), encoding="utf-8")
    with Path(os.environ["GITHUB_STEP_SUMMARY"]).open("a", encoding="utf-8") as summary:
        summary.write(table(tag, hashes, scores, candidate=candidate) + "\n")
    flagged = [name for name, digest in hashes.items() if not scores[digest].startswith("0/")]
    if flagged:
        print(f"::warning::Review VirusTotal detections for {', '.join(flagged)}")
        if candidate:
            raise SystemExit("Review the candidate before publication")


if __name__ == "__main__":
    main()
