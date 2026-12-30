"""Check the release reporting flow without network calls or real keys."""

import hashlib
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from reports import (
    candidate_hashes,
    digests,
    downloads,
    main,
    publish,
    release_files,
    table,
    update_body,
)
from virustotal import VirusTotal, destination, score

TAG = "v1.0.0"
EXPECTED = {
    "Solganis.Desilt-win-Setup.exe": ("Windows x64", "Installer"),
    "Solganis.Desilt-win-Portable.zip": ("Windows x64", "Portable ZIP"),
    "Solganis.Desilt-linux-x64.AppImage": ("Linux x64", "AppImage"),
    "Solganis.Desilt-linux-arm64.AppImage": ("Linux ARM64", "AppImage"),
    "Solganis.Desilt-osx-x64-Portable.zip": ("macOS Intel", "ZIP"),
    "Solganis.Desilt-osx-arm64-Portable.zip": ("macOS Apple silicon", "ZIP"),
}
STATS = {"malicious": 0, "suspicious": 0, "harmless": 1, "undetected": 61, "timeout": 5}


class ReportTests(unittest.TestCase):
    def setUp(self) -> None:
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.client = VirusTotal("offline")
        self.enterContext(
            patch("socket.create_connection", side_effect=AssertionError("Network access in offline test"))
        )
        self.exchange = self.enterContext(patch.object(VirusTotal, "exchange"))
        self.enterContext(patch("virustotal.time.sleep"))
        self.binary = self.folder / "test.zip"
        self.binary.write_bytes(b"download")
        self.digest = hashlib.sha256(b"download").hexdigest()
        self.hashes = {self.binary.name: self.digest}
        self.report = {"sha256": self.digest, "last_analysis_stats": STATS}

    def test_score_includes_suspicious_and_excludes_timeouts(self) -> None:
        self.assertEqual(score(STATS), "0/62")
        self.assertEqual(score(dict(STATS, malicious=2, suspicious=1)), "3/65")
        for invalid in [False, -1]:
            with self.subTest(value=invalid), self.assertRaises(ValueError):
                score(dict(STATS, malicious=invalid))
        with self.assertRaises(ValueError):
            score(dict(STATS, harmless=0, undetected=0))

    def test_known_file_never_uploaded(self) -> None:
        self.exchange.return_value = 200, json.dumps({"data": {"attributes": self.report}})
        self.assertEqual(self.client.scan(self.folder, self.hashes), {self.digest: "0/62"})
        self.exchange.assert_called_once_with(f"https://www.virustotal.com/api/v3/files/{self.digest}", None)

    def test_only_unknown_files_uploaded_once(self) -> None:
        self.exchange.side_effect = [
            (404, ""),
            (200, '{"data":{"id":"analysis"}}'),
            (200, '{"data":{"attributes":{"status":"queued"}}}'),
            (200, '{"data":{"attributes":{"status":"completed"}}}'),
            (200, json.dumps({"data": {"attributes": self.report}})),
        ]
        self.assertEqual(self.client.scan(self.folder, self.hashes), {self.digest: "0/62"})
        self.assertEqual([call.args[1] for call in self.exchange.call_args_list], [None, self.binary, None, None, None])

    def test_last_lookup_fails_before_any_submission(self) -> None:
        files = {}
        for name in EXPECTED:
            (self.folder / name).write_bytes(name.encode())
            files[name] = hashlib.sha256(name.encode()).hexdigest()
        self.exchange.side_effect = [(404, "")] * 5 + [(403, "")]
        with self.assertRaisesRegex(RuntimeError, "403"):
            self.client.scan(self.folder, files)
        self.assertEqual(self.exchange.call_count, 6)
        self.assertTrue(all(call.args[1] is None for call in self.exchange.call_args_list))

    def test_empty_success_or_access_denial_never_triggers_upload(self) -> None:
        for status in (200, 403):
            self.exchange.reset_mock()
            self.exchange.return_value = status, "{}"
            with self.subTest(status=status), self.assertRaises((ValueError, RuntimeError)):
                self.client.scan(self.folder, self.hashes)
            self.assertEqual(self.exchange.call_count, 1)

    def test_checks_all_downloads_before_first_request(self) -> None:
        (self.folder / "changed.exe").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
            self.client.scan(self.folder, {**self.hashes, "changed.exe": self.digest})
        self.exchange.assert_not_called()

    def test_reject_unrelated_report(self) -> None:
        self.report["sha256"] = "f" * 64
        self.exchange.return_value = 200, json.dumps({"data": {"attributes": self.report}})
        with self.assertRaisesRegex(ValueError, "report digest"):
            self.client.scan(self.folder, self.hashes)

    def test_rate_limit_and_fresh_upload_ticket(self) -> None:
        self.exchange.side_effect = [
            (200, '{"data":"https://bigfiles.virustotal.com/one"}'),
            (429, ""),
            (200, '{"data":"https://bigfiles.virustotal.com/two"}'),
            (200, '{"data":{"id":"analysis"}}'),
        ]
        with patch("virustotal.DIRECT_LIMIT", 1):
            self.client.request("files", self.binary)
        calls = [call.args[0] for call in self.exchange.call_args_list if call.args[1] is not None]
        self.assertEqual(calls, ["https://bigfiles.virustotal.com/one", "https://bigfiles.virustotal.com/two"])

    def test_large_file_ticket_destination(self) -> None:
        self.assertEqual(
            destination("http://bigfiles.virustotal.com/upload?id=7", large=True),
            ("bigfiles.virustotal.com", "/upload?id=7"),
        )
        for address in [
            "https://example.org/upload",
            "https://user@virustotal.com/upload",
            "https://virustotal.com:99/a",
        ]:
            with self.subTest(address=address), self.assertRaises(ValueError):
                destination(address, large=True)

    def published_fixture(self) -> dict:
        sums = [f"{hashlib.sha256(name.encode()).hexdigest()}  {name}" for name in sorted(release_files(TAG))]
        checksum_file = "\n".join(sums).encode()
        (self.folder / "SHA256SUMS").write_bytes(checksum_file)
        files = {name: name.encode() for name in release_files(TAG)}
        files["SHA256SUMS"] = checksum_file
        assets = [
            {"name": name, "state": "uploaded", "digest": "sha256:" + hashlib.sha256(data).hexdigest()}
            for name, data in files.items()
        ]
        return {"tag_name": TAG, "assets": assets, "id": 42, "body": "My notes"}

    def assert_report_link(self, row: str, digest: str, verdict: str) -> None:
        flagged, total = verdict.split("/")
        color = "brightgreen" if flagged == "0" else "orange"
        badge = f"https://img.shields.io/badge/-{flagged}%2F{total}-{color}?"
        self.assertIn(f"[![VirusTotal {verdict}]({badge}", row)
        self.assertIn(f")](https://www.virustotal.com/gui/file/{digest}/detection)", row)

    def test_candidate_summary_and_preview_use_the_same_six_files(self) -> None:
        info = self.published_fixture()
        self.assertEqual(
            {name for name in release_files(TAG) if name.endswith(".sbom.cdx.json")},
            {
                f"Solganis.Desilt-{channel}.sbom.cdx.json"
                for channel in ("win", "linux-x64", "linux-arm64", "osx-x64", "osx-arm64")
            },
        )
        self.assertEqual(downloads(TAG), EXPECTED)
        expected = {name: hashlib.sha256(name.encode()).hexdigest() for name in EXPECTED}
        self.assertEqual(candidate_hashes(self.folder, TAG), expected)
        self.assertEqual(candidate_hashes(self.folder, TAG, digests(info)), expected)
        scores = {digest: f"{index}/62" for index, digest in enumerate(expected.values())}
        for tag, candidate in ((TAG, True), (TAG + "-rc.1", False)):
            body = table(tag, expected, scores, candidate=candidate)
            header = "| Platform | Download | VirusTotal |"
            self.assertEqual(body.count("## Downloads"), 1)
            self.assertEqual(body.count(header), 1)
            lines = body.splitlines()
            first = lines.index(header) + 2
            rows = lines[first : first + len(expected)]
            self.assertTrue(all(row.startswith("| ") for row in rows))
            self.assertEqual(body.count("virustotal.com/gui/file/"), 6)
            for name, digest in expected.items():
                platform, label = EXPECTED[name]
                reference = (
                    name
                    if candidate
                    else f"[**{label}**](https://github.com/Solganis/Desilt/releases/download/{tag}/{name})"
                )
                (row,) = (line for line in rows if reference in line)
                self.assertIn(f"| {platform} |", row)
                self.assert_report_link(row, digest, scores[digest])
            self.assertNotIn("nupkg", body)
            self.assertNotIn(".json", body)

    def test_stable_downloads_match_each_platform_and_report(self) -> None:
        self.published_fixture()
        hashes = candidate_hashes(self.folder, TAG)
        scores = {digest: f"{index}/62" for index, digest in enumerate(hashes.values())}
        body = table(TAG, hashes, scores, candidate=False)
        title, windows, linux, macos = body.split("### ")
        self.assertEqual(title.strip(), "## Install")
        for section, platform, instruction, filenames in (
            (
                windows,
                "Windows",
                "Run the installer or extract the ZIP and open `Desilt.exe`",
                ("win-Setup.exe", "win-Portable.zip"),
            ),
            (
                linux,
                "Linux",
                "Make the AppImage executable with `chmod +x` and run it",
                ("linux-x64.AppImage", "linux-arm64.AppImage"),
            ),
            (
                macos,
                "macOS",
                "Extract the ZIP, move `Desilt.app` to Applications and open it",
                ("osx-arm64-Portable.zip", "osx-x64-Portable.zip"),
            ),
        ):
            self.assertTrue(section.startswith(platform + "\n"))
            self.assertTrue(section.rstrip().endswith(instruction))
            header = "| Download | VirusTotal |\n| --- | :---: |\n"
            self.assertEqual(section.count(header), 1)
            rows = section.split(header)[1].split("\n\n")[0].splitlines()
            for row, filename in zip(rows, filenames, strict=True):
                name = f"Solganis.Desilt-{filename}"
                platform_name, label = EXPECTED[name]
                architecture = platform_name.removeprefix(platform + " ")
                digest = hashes[name]
                link = f"https://github.com/Solganis/Desilt/releases/download/{TAG}/{name}"
                self.assertIn(f"[**{label} ({architecture})**]({link})", row)
                self.assert_report_link(row, digest, scores[digest])
        self.assertEqual(body.count("/releases/download/"), len(hashes))
        self.assertEqual(body.count("/detection"), len(hashes))
        self.assertNotIn("nupkg", body)
        self.assertNotIn(".json", body)

    def test_preview_reports_cannot_modify_stable_releases(self) -> None:
        candidate = TAG + "-rc.1"
        self.assertEqual(downloads(candidate), EXPECTED)
        self.assertIn(f"Solganis.Desilt-{candidate[1:]}-full.nupkg", release_files(candidate))
        with patch("reports.subprocess.run") as request:
            with self.assertRaisesRegex(ValueError, "stable"):
                publish(candidate, {}, {})
            request.assert_not_called()
        for suffix in ("-rc.0", "-rc.01", "-rc", "-test"):
            with self.subTest(suffix=suffix), self.assertRaises(ValueError):
                downloads(TAG + suffix)

    def test_wrong_release_or_swapped_architectures(self) -> None:
        remote = digests(self.published_fixture())
        with self.assertRaisesRegex(ValueError, "version"):
            candidate_hashes(self.folder, "v1.0.1")
        for pattern in ("linux-{}.AppImage", "osx-{}-Portable.zip"):
            first, second = [f"Solganis.Desilt-{pattern.format(cpu)}" for cpu in ("arm64", "x64")]
            wrong = {**remote, first: remote[second], second: remote[first]}
            with self.subTest(pattern=pattern), self.assertRaisesRegex(ValueError, "checksums"):
                candidate_hashes(self.folder, TAG, wrong)

    def test_candidate_flags_a_detection_and_keeps_the_report(self) -> None:
        self.published_fixture()
        for name in EXPECTED:
            (self.folder / name).write_bytes(name.encode())
        summary = self.folder / "summary.md"
        variables = {
            "GITHUB_REF": "refs/heads/main",
            "RUNNER_TEMP": str(self.folder),
            "GITHUB_STEP_SUMMARY": str(summary),
            "VT_API_KEY": "offline",
        }
        with (
            patch.dict(os.environ, variables),
            patch("sys.argv", ["reports.py", "candidate"]),
            patch("reports.requested_version", return_value=TAG[1:]),
            patch("reports.OUTPUT", self.folder),
            patch("sys.stdout", new_callable=io.StringIO),
            self.assertRaisesRegex(SystemExit, "Review the candidate"),
        ):
            self.exchange.side_effect = [
                (
                    200,
                    json.dumps(
                        {
                            "data": {
                                "attributes": {
                                    "sha256": hashlib.sha256(name.encode()).hexdigest(),
                                    "last_analysis_stats": dict(STATS, suspicious=int(name.endswith(".exe"))),
                                }
                            }
                        }
                    ),
                )
                for name in downloads(TAG)
            ]
            main()
        self.assertIn("VirusTotal 1/63", summary.read_text(encoding="utf-8"))
        self.assertEqual(len(json.loads((self.folder / "virustotal.json").read_bytes())), 6)

    def test_update_the_release_only_once(self) -> None:
        info = self.published_fixture()
        hashes = candidate_hashes(self.folder, TAG)
        snapshot = {"hashes": hashes, "id": info["id"], "remote": digests(info)}
        scores = dict.fromkeys(hashes.values(), "0/62")
        final = update_body(info["body"], table(TAG, hashes, scores, candidate=False))
        updated = dict(info, body=final)
        with (
            patch("reports.published", side_effect=[info, info, updated, updated]),
            patch("reports.subprocess.run") as request,
        ):
            publish(TAG, snapshot, scores)
            publish(TAG, snapshot, scores)
            request.assert_called_once()
            self.assertEqual(json.loads(request.call_args.kwargs["input"]), {"body": final})

    def test_notes_changed_before_patch(self) -> None:
        info = self.published_fixture()
        hashes = candidate_hashes(self.folder, TAG)
        snapshot = {"hashes": hashes, "id": info["id"], "remote": digests(info)}
        changed = dict(info, body="Edited while preparing the table")
        with patch("reports.published", side_effect=[info, changed]), patch("reports.subprocess.run") as request:
            with self.assertRaisesRegex(ValueError, "edited"):
                publish(TAG, snapshot, dict.fromkeys(hashes.values(), "0/62"))
            request.assert_not_called()

    def test_preserve_notes_when_refreshing(self) -> None:
        notes = "## Install\r\n\r\nKeep instructions\r\n## Changes\r\nKeep changes"
        first = update_body(notes, "Previous")
        refreshed = update_body(first, "Current")
        self.assertTrue(refreshed.endswith(notes))
        self.assertEqual(refreshed, update_body(refreshed, "Current"))
        self.assertNotIn("Previous", refreshed)
        with self.assertRaises(ValueError):
            update_body(first + first, "No change")

    def test_release_replaced_before_publish(self) -> None:
        with patch("reports.published", return_value={"id": 2}), patch("reports.subprocess.run") as request:
            with self.assertRaisesRegex(ValueError, "changed"):
                publish(TAG, {"id": 1}, {})
            request.assert_not_called()


if __name__ == "__main__":
    unittest.main()
