"""Stage a Desilt release candidate and verify the stored assets without publishing."""

import argparse
import filecmp
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import reports
from pack import sha256
from release import OUTPUT, STABLE, requested_version

RELEASES = f"repos/{reports.REPO}/releases"
SIGNATURES = OUTPUT.parent / "signatures"
PREVIEW = Path(__file__).with_name("preview.md")
PROVENANCE = "provenance.sigstore.json"
ENVELOPE = "provenance.intoto.jsonl"


def files(directory: Path, expected: set[str]) -> dict[str, Path]:
    paths = {path.name: path for path in directory.iterdir()}
    if directory.is_symlink() or paths.keys() != expected:
        raise ValueError(f"Unexpected files in {directory}")
    for path in paths.values():
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Invalid asset {path.name}")
    return paths


def check(info: dict, release_id: int, tag: str, hashes: dict[str, str]) -> None:
    if (
        release_id <= 0
        or info["id"] != release_id
        or info["tag_name"] != tag
        or info["target_commitish"] != os.environ["GITHUB_SHA"]
        or info["draft"] is not True
        or info["prerelease"] is not True
        or info["published_at"] is not None
    ):
        raise ValueError("Expected the original prerelease draft and commit")
    assets = info["assets"]
    if len(assets) != len(hashes) or {asset["name"] for asset in assets} != hashes.keys():
        raise ValueError("Unexpected draft assets")
    for asset in assets:
        name = asset["name"]
        if asset["state"] != "uploaded" or asset["digest"] != f"sha256:{hashes[name]}":
            raise ValueError(f"Draft digest mismatch for {name}")


def create(tag: str) -> int:
    refs = f"repos/{reports.REPO}/git/matching-refs/tags/{tag}"
    matches = json.loads(subprocess.check_output(["gh", "api", refs]))
    tags = subprocess.check_output(["gh", "api", RELEASES, "--paginate", "--jq", ".[].tag_name"])
    if any(item["ref"] == f"refs/tags/{tag}" for item in matches) or tag in tags.decode().splitlines():
        raise ValueError(f"Tag or release already exists for {tag}")
    data = {
        "tag_name": tag,
        "target_commitish": os.environ["GITHUB_SHA"],
        "name": f"Desilt {tag}",
        "body": PREVIEW.read_text(encoding="utf-8"),
        "draft": True,
        "prerelease": True,
    }
    command = ["gh", "api", RELEASES, "--method", "POST", "--input", "-"]
    info = json.loads(subprocess.check_output(command, input=json.dumps(data).encode()))
    check(info, info["id"], tag, {})
    return info["id"]


def verify(endpoint: str, tag: str, release_id: int, paths: dict[str, Path], hashes: dict[str, str]) -> dict:
    info = json.loads(subprocess.check_output(["gh", "api", endpoint]))
    check(info, release_id, tag, hashes)
    with tempfile.TemporaryDirectory() as temporary:
        for asset in info["assets"]:
            name = asset["name"]
            saved = Path(temporary) / name
            url = f"{RELEASES}/assets/{int(asset['id'])}"
            with saved.open("xb") as stream:
                subprocess.run(["gh", "api", url, "-H", "Accept: application/octet-stream"], stdout=stream, check=True)
            if sha256(saved) != hashes[name] or not filecmp.cmp(saved, paths[name], shallow=False):
                raise ValueError(f"Downloaded bytes differ for {name}")
            saved.unlink()
    latest = json.loads(subprocess.check_output(["gh", "api", endpoint]))
    check(latest, release_id, tag, hashes)
    if latest["body"] != info["body"]:
        raise ValueError("Draft body changed during verification")
    return latest


def verify_provenance(hashes: dict[str, str]) -> None:
    command = [
        "gh",
        "attestation",
        "verify",
        OUTPUT / "SHA256SUMS",
        "--bundle",
        SIGNATURES / PROVENANCE,
        "--repo",
        reports.REPO,
        "--signer-workflow",
        f"{reports.REPO}/.github/workflows/release.yml",
        "--source-ref",
        os.environ["GITHUB_REF"],
        "--source-digest",
        os.environ["GITHUB_SHA"],
        "--format",
        "json",
    ]
    (verified,) = json.loads(subprocess.check_output(command))
    bundle = json.loads((SIGNATURES / PROVENANCE).read_bytes())
    lines = (SIGNATURES / ENVELOPE).read_bytes().splitlines()
    if len(lines) != 1 or json.loads(lines[0]) != bundle["dsseEnvelope"]:
        raise ValueError("DSSE envelope differs from the verified provenance bundle")
    subjects = verified["verificationResult"]["statement"]["subject"]
    actual = {entry["name"]: entry["digest"]["sha256"] for entry in subjects}
    if len(subjects) != len(hashes) or actual != hashes:
        raise ValueError("Attested files differ from the release candidate")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("create", "verify", "attach", "report", "check-signatures"))
    command = parser.parse_args().command
    tag = "v" + requested_version(os.environ["GITHUB_REF"], os.environ.get("RELEASE_VERSION", ""))
    if os.environ["GITHUB_REPOSITORY"] != reports.REPO:
        raise ValueError("Expected the Desilt repository")
    if command != "check-signatures" and not re.fullmatch(rf"v{STABLE}-rc\.[1-9][0-9]*", tag):
        raise ValueError("Expected a Desilt release candidate")
    if not re.fullmatch("[a-f0-9]{40}", os.environ["GITHUB_SHA"]):
        raise ValueError("Expected a full commit SHA")
    paths = files(OUTPUT, reports.release_files(tag) | {"SHA256SUMS"})
    hashes = {name: sha256(path) for name, path in paths.items()}
    downloads = reports.candidate_hashes(OUTPUT, tag, hashes)
    signatures = {}
    if command in ("attach", "report", "check-signatures") or (command == "verify" and SIGNATURES.exists()):
        sboms = [name for name in paths if name.endswith(".sbom.cdx.json")]
        bundles = {f"{name}.sigstore.json" for name in [*downloads, *sboms, "SHA256SUMS"]}
        signatures = files(SIGNATURES, bundles | {PROVENANCE, ENVELOPE})
    if command == "check-signatures":
        verify_provenance(hashes)
        return
    release_id = create(tag) if command == "create" else int(os.environ["RELEASE_ID"])
    endpoint = f"{RELEASES}/{release_id}"
    if command == "attach":
        verify_provenance(hashes)
        check(json.loads(subprocess.check_output(["gh", "api", endpoint])), release_id, tag, hashes)
    paths.update(signatures)
    hashes.update({name: sha256(path) for name, path in signatures.items()})
    if command in ("create", "attach"):
        uploads = paths if command == "create" else signatures
        for name, path in sorted(uploads.items()):
            url = f"https://uploads.github.com/{endpoint}/assets?name={name}"
            subprocess.run(
                [
                    "gh",
                    "api",
                    url,
                    "--method",
                    "POST",
                    "-H",
                    "Content-Type: application/octet-stream",
                    "--input",
                    path,
                    "--silent",
                ],
                check=True,
            )
    info = verify(endpoint, tag, release_id, paths, hashes)
    if command == "create":
        with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
            print(f"release_id={release_id}", file=output)
    if command == "report":
        scores = json.loads(Path(os.environ["VT_REPORT"]).read_bytes())
        section = reports.table(tag, downloads, scores, candidate=False)
        body = reports.update_body(info["body"] or "", section)
        if body != info["body"]:
            latest = json.loads(subprocess.check_output(["gh", "api", endpoint]))
            check(latest, release_id, tag, hashes)
            if latest["body"] != info["body"]:
                raise ValueError("Draft edited while preparing the report")
            command_line = ["gh", "api", endpoint, "--method", "PATCH", "--input", "-"]
            # A body-only update can reset an unpublished tag to untagged-<id>.
            payload = {
                "tag_name": tag,
                "target_commitish": latest["target_commitish"],
                "draft": True,
                "prerelease": True,
                "body": body,
            }
            updated = json.loads(subprocess.check_output(command_line, input=json.dumps(payload).encode()))
            check(updated, release_id, tag, hashes)
            if updated["body"] != body:
                raise ValueError("GitHub returned a different report")


if __name__ == "__main__":
    main()
