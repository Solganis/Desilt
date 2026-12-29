"""Exercise draft uploads and downloads with an in-memory GitHub CLI substitute."""

import base64
import hashlib
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import draft
import reports

TAG = "v1.0.0-rc.1"
SHA = "a" * 40


class DraftTests(unittest.TestCase):
    def setUp(self) -> None:
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.directory = root / "distribution"
        self.directory.mkdir()
        self.signatures = root / "signatures"
        self.output = root / "output"
        self.report = root / "scores.json"
        preview = root / "preview.md"
        preview.write_text("Preview", encoding="utf-8")
        self.enterContext(patch.multiple(draft, OUTPUT=self.directory, SIGNATURES=self.signatures, PREVIEW=preview))
        self.enterContext(
            patch.dict(
                os.environ,
                RELEASE_VERSION=TAG[1:],
                GITHUB_REF="refs/heads/main",
                GITHUB_SHA=SHA,
                RELEASE_ID="42",
                GITHUB_REPOSITORY=reports.REPO,
                GITHUB_OUTPUT=str(self.output),
                VT_REPORT=str(self.report),
            )
        )
        self.enterContext(patch("release.workspace_version", return_value="1.0.0"))
        self.info: dict = {"id": 42, "assets": [], "published_at": None}
        self.stored = {}
        self.tags = b""
        self.gh = self.enterContext(patch("draft.subprocess.run", side_effect=self.github))
        self.distribution(TAG)

    def distribution(self, tag: str) -> None:
        self.hashes = {}
        for name in reports.release_files(tag):
            data = name.encode()
            (self.directory / name).write_bytes(data)
            self.hashes[name] = hashlib.sha256(data).hexdigest()
        lines = [f"{digest}  {name}\n" for name, digest in self.hashes.items()]
        (self.directory / "SHA256SUMS").write_text("".join(lines), encoding="ascii")
        self.subjects = [
            {"name": path.name, "digest": {"sha256": hashlib.sha256(path.read_bytes()).hexdigest()}}
            for path in self.directory.iterdir()
        ]

    def github(self, command, *, stdout=None, input=None, check=True, **kwargs):
        self.assertTrue(check)
        if command[:3] == ["gh", "attestation", "verify"]:
            self.assertEqual(command[3], self.directory / "SHA256SUMS")
            options = dict(zip(command[4::2], command[5::2], strict=True))
            self.assertEqual(options["--bundle"], self.signatures / draft.PROVENANCE)
            self.assertEqual(options["--repo"], reports.REPO)
            self.assertEqual(options["--source-digest"], SHA)
            self.assertEqual(options["--source-ref"], os.environ["GITHUB_REF"])
            self.assertEqual(options["--signer-workflow"], f"{reports.REPO}/.github/workflows/release.yml")
            envelope = json.loads(options["--bundle"].read_bytes())["dsseEnvelope"]
            statement = json.loads(base64.b64decode(envelope["payload"]))
            verified = [{"verificationResult": {"statement": statement}}]
            return subprocess.CompletedProcess(command, 0, json.dumps(verified).encode())
        self.assertEqual(command[:2], ["gh", "api"])
        endpoint = command[2]
        release = f"{draft.RELEASES}/42"
        if "matching-refs" in endpoint:
            return subprocess.CompletedProcess(command, 0, b"[]")
        if "--paginate" in command:
            return subprocess.CompletedProcess(command, 0, self.tags)
        if input is not None:
            payload = json.loads(input)
            if endpoint == draft.RELEASES:
                self.assertIn("POST", command)
                self.assertTrue(payload["draft"] and payload["prerelease"])
            else:
                self.assertEqual(endpoint, release)
                self.assertIn("PATCH", command)
                self.assertEqual(set(payload), {"body", "tag_name", "target_commitish", "draft", "prerelease"})
                self.assertEqual(payload["tag_name"], TAG)
                self.assertEqual(payload["target_commitish"], SHA)
                self.assertIs(payload["draft"], True)
                self.assertIs(payload["prerelease"], True)
            self.info.update(payload)
        elif endpoint.startswith(f"https://uploads.github.com/{release}/assets?name="):
            self.assertEqual(command[command.index("--method") + 1], "POST")
            self.assertEqual(command[command.index("-H") + 1], "Content-Type: application/octet-stream")
            path = Path(command[command.index("--input") + 1])
            self.assertEqual(endpoint.split("=")[1], path.name)
            number = len(self.stored) + 1
            self.stored[number] = path.read_bytes()
            digest = hashlib.sha256(self.stored[number]).hexdigest()
            self.info["assets"].append(
                {"name": path.name, "id": number, "state": "uploaded", "digest": f"sha256:{digest}"}
            )
        elif endpoint.startswith(f"{draft.RELEASES}/assets/"):
            self.assertEqual(command[command.index("-H") + 1], "Accept: application/octet-stream")
            if stdout is None:
                self.fail("Expected an output stream for the downloaded asset")
            stdout.write(self.stored[int(endpoint.split("/")[-1])])
        else:
            self.assertEqual(endpoint, release)
        return subprocess.CompletedProcess(command, 0, json.dumps(self.info).encode())

    def execute(self, command: str) -> None:
        with patch("sys.argv", ["draft.py", command]):
            draft.main()

    def stage(self) -> None:
        self.execute("create")
        self.signatures_for(TAG)
        scores = {self.hashes[name]: "0/62" for name in reports.downloads(TAG)}
        self.report.write_text(json.dumps(scores), encoding="utf-8")

    def signatures_for(self, tag: str) -> None:
        self.signatures.mkdir()
        sboms = [path.name for path in self.directory.glob("*.sbom.cdx.json")]
        self.assertEqual(len(sboms), 5)
        for name in [*reports.downloads(tag), *sboms, "SHA256SUMS"]:
            (self.signatures / f"{name}.sigstore.json").write_bytes(name.encode())
        self.write_provenance(self.subjects)

    def write_provenance(self, subjects: list[dict]) -> None:
        payload = base64.b64encode(json.dumps({"subject": subjects}).encode()).decode()
        envelope = {"payloadType": "application/vnd.in-toto+json", "payload": payload, "signatures": [{"sig": "YQ=="}]}
        (self.signatures / draft.PROVENANCE).write_text(json.dumps({"dsseEnvelope": envelope}), encoding="utf-8")
        (self.signatures / draft.ENVELOPE).write_text(json.dumps(envelope) + "\n", encoding="utf-8")

    def test_upload_and_verify_draft_assets_and_download_table(self) -> None:
        self.stage()
        self.execute("check-signatures")
        self.assertEqual(self.output.read_text(encoding="utf-8").strip(), "release_id=42")
        self.assertEqual(len(self.stored), 22)
        self.execute("attach")
        self.assertEqual(len(self.stored), 36)
        self.execute("report")
        self.execute("verify")
        self.assertEqual(self.info["body"].count(f"/releases/download/{TAG}/"), 6)
        self.assertTrue(self.info["body"].endswith("Preview"))
        self.assertTrue(self.info["draft"])

    def test_stable_verification_passes_the_source_ref_without_touching_releases(self) -> None:
        for path in self.directory.iterdir():
            path.unlink()
        self.distribution("v1.0.0")
        self.signatures_for("v1.0.0")
        for ref in ("refs/heads/main", "refs/tags/v1.0.0"):
            with self.subTest(ref=ref), patch.dict(os.environ, GITHUB_REF=ref, RELEASE_VERSION=""):
                self.gh.reset_mock()
                self.execute("check-signatures")
                self.gh.assert_called_once()
                self.assertEqual(self.gh.call_args.args[0][:3], ["gh", "attestation", "verify"])
                for operation in ("create", "report", "attach"):
                    with self.assertRaisesRegex(ValueError, "release candidate"):
                        self.execute(operation)
                self.gh.assert_called_once()
        with (
            patch.dict(os.environ, GITHUB_REF="refs/tags/v1.0.1", RELEASE_VERSION=""),
            self.assertRaisesRegex(ValueError, r"matching v1\.0\.0 tag"),
        ):
            self.execute("check-signatures")

    def test_incomplete_or_mismatched_provenance_stops_before_attachment(self) -> None:
        self.stage()
        original = self.subjects
        swapped = [dict(original[0], digest=original[1]["digest"]), *original[1:]]
        for subjects in (original[:-1], [*original, original[0]], swapped):
            self.write_provenance(subjects)
            with self.assertRaisesRegex(ValueError, "Attested files"):
                self.execute("attach")
        (self.signatures / draft.PROVENANCE).unlink()
        with self.assertRaisesRegex(ValueError, "Unexpected files"):
            self.execute("attach")
        self.assertEqual(len(self.stored), 22)

    def test_changed_or_repeated_envelope_stops_before_attachment(self) -> None:
        self.stage()
        path = self.signatures / draft.ENVELOPE
        original = path.read_bytes()
        for data in (original.replace(b"YQ==", b"Yg=="), original * 2):
            path.write_bytes(data)
            with self.assertRaisesRegex(ValueError, "DSSE envelope"):
                self.execute("attach")
        self.assertEqual(len(self.stored), 22)

    def test_manual_edit_while_preparing_report_survives(self) -> None:
        self.stage()
        self.execute("attach")

        def edit_draft(body, section):
            self.info["body"] = "Edited by the maintainer"
            return section + body

        with patch("reports.update_body", side_effect=edit_draft), self.assertRaisesRegex(ValueError, "Draft edited"):
            self.execute("report")
        self.assertEqual(self.info["body"], "Edited by the maintainer")

    def test_report_fails_if_github_replaces_the_draft_tag(self) -> None:
        self.stage()
        self.execute("attach")

        def reset_tag(command, **kwargs):
            response = self.github(command, **kwargs)
            if "PATCH" in command:
                response.stdout = json.dumps(dict(self.info, tag_name="untagged-example")).encode()
            return response

        self.gh.side_effect = reset_tag
        with self.assertRaisesRegex(ValueError, "original prerelease draft"):
            self.execute("report")

    def test_changed_package_or_existing_draft_stops_before_post(self) -> None:
        self.tags = TAG.encode()
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.execute("create")
        self.assertNotIn("tag_name", self.info)
        self.gh.reset_mock()
        (self.directory / next(iter(self.hashes))).write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.execute("create")
        self.gh.assert_not_called()

    def test_metadata_and_downloaded_bytes_must_both_match(self) -> None:
        self.execute("create")
        for key, wrong in (
            ("id", 43),
            ("tag_name", "v2"),
            ("target_commitish", "b" * 40),
            ("draft", False),
            ("prerelease", False),
            ("published_at", "today"),
        ):
            with self.subTest(key=key), patch.dict(self.info, {key: wrong}), self.assertRaises(ValueError):
                self.execute("verify")
        with patch.dict(self.info["assets"][0], digest="sha256:" + "0" * 64), self.assertRaises(ValueError):
            self.execute("verify")
        self.stored[1] = b"changed"
        with self.assertRaisesRegex(ValueError, "Downloaded bytes"):
            self.execute("verify")
