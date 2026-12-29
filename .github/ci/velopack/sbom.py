"""Prepare per-target CycloneDX inventories for the Desilt desktop executable."""

import json
import re
import subprocess
from pathlib import Path

from pack import APP_ID, ROOT, sha256

TARGETS = {
    "win": "x86_64-pc-windows-msvc",
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "osx-x64": "x86_64-apple-darwin",
    "osx-arm64": "aarch64-apple-darwin",
}


def filename(channel: str) -> str:
    return f"{APP_ID}-{channel}.sbom.cdx.json"


def select_graph(document: dict, tree: str) -> None:
    # cargo metadata unifies features with dev dependencies, including other renderers.
    root = document["metadata"]["component"]
    components = {}
    for entry in [root, *document["components"]]:
        key = f"{entry['name']} v{entry['version']}"
        if key in components:
            raise ValueError(f"Ambiguous Cargo component {key}")
        if entry["bom-ref"].startswith("path+file:"):
            entry["purl"] = entry["purl"].partition("?")[0]
            entry["bom-ref"] = entry["purl"]
        components[key] = entry
    stack: list[str] = []
    edges: dict[str, set[str]] = {}
    for line in tree.splitlines():
        depth, package = line.split("|", 1)
        level = int(depth)
        entry = components[package.partition(" (")[0]]
        reference = entry["bom-ref"]
        if level < 0 or level > len(stack) or (level == 0 and (stack or entry is not root)):
            raise ValueError("Unexpected Cargo dependency tree")
        del stack[level:]
        if stack:
            edges[stack[-1]].add(reference)
        edges.setdefault(reference, set())
        stack.append(reference)
    document["components"] = [entry for entry in document["components"] if entry["bom-ref"] in edges]
    document["dependencies"] = [{"ref": ref, "dependsOn": sorted(deps)} for ref, deps in edges.items()]


def verify(path: Path, channel: str, version: str, binary_digest: str) -> None:
    text = path.read_text(encoding="utf-8")
    document = json.loads(text)
    metadata = document["metadata"]
    root = metadata["component"]
    (binary,) = root["components"]
    (checksum,) = binary["hashes"]
    triples = [item["value"] for item in metadata["properties"] if item["name"] == "cdx:rustc:sbom:target:triple"]
    if (
        document["bomFormat"] != "CycloneDX"
        or document["specVersion"] != "1.6"
        or triples != [TARGETS[channel]]
        or (root["name"], root["version"]) != ("desilt-gui", version)
        or (binary["name"], binary["version"]) != ("desilt", version)
        or checksum["alg"] != "SHA-256"
        or not re.fullmatch("[0-9a-f]{64}", checksum["content"])
        or checksum["content"] != binary_digest
        or "path+file:" in text
        or not document["components"]
    ):
        raise ValueError(f"Unexpected desktop SBOM for {channel} {version}")
    entries = [root, *document["components"]]
    references = {entry["bom-ref"] for entry in entries}
    graph = {item["ref"]: item["dependsOn"] for item in document["dependencies"]}
    if len(references) != len(entries) or len(graph) != len(document["dependencies"]) or graph.keys() != references:
        raise ValueError("SBOM graph and component identifiers differ")
    pending = [root["bom-ref"]]
    visited = set()
    while pending:
        reference = pending.pop()
        if reference not in graph:
            raise ValueError("Unknown SBOM dependency")
        if reference not in visited:
            visited.add(reference)
            pending.extend(graph[reference])
    if visited != references:
        raise ValueError("Unreachable SBOM component")


def generate(channel: str, version: str, binary: Path, destination: Path) -> None:
    target = TARGETS[channel]
    lock = ROOT / "Cargo.lock"
    original = lock.read_bytes()
    gui = ROOT / "crates/gui"
    output = gui / filename(channel)
    if output.exists():
        raise FileExistsError(output)
    subprocess.run(
        [
            "cargo",
            "cyclonedx",
            "--manifest-path",
            gui / "Cargo.toml",
            "--format",
            "json",
            "--spec-version",
            "1.6",
            "--target",
            target,
            "--override-filename",
            output.stem,
        ],
        cwd=ROOT,
        check=True,
    )
    if lock.read_bytes() != original:
        raise ValueError("Cargo.lock changed during SBOM generation")
    document = json.loads(output.read_bytes())
    tree = subprocess.check_output(
        [
            "cargo",
            "tree",
            "--frozen",
            "--color",
            "never",
            "-p",
            "desilt-gui",
            "--target",
            target,
            "--edges",
            "normal,build",
            "--prefix",
            "depth",
            "--format",
            "|{p}",
        ],
        cwd=ROOT,
        encoding="utf-8",
    )
    select_graph(document, tree)
    root = document["metadata"]["component"]
    (executable,) = root["components"]
    executable["bom-ref"] = root["bom-ref"] + "#desilt"
    executable["purl"] = root["purl"] + "#src/main.rs"
    digest = sha256(binary)
    executable["hashes"] = [{"alg": "SHA-256", "content": digest}]
    destination.write_text(json.dumps(document, indent=2) + "\n", encoding="utf-8", newline="\n")
    verify(destination, channel, version, digest)
