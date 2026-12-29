"""Check the desktop dependency inventory without compiling a workspace."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import sbom


def inventory(channel: str, version: str) -> dict:
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "metadata": {
            "properties": [{"name": "cdx:rustc:sbom:target:triple", "value": sbom.TARGETS[channel]}],
            "component": {
                "name": "desilt-gui",
                "version": version,
                "bom-ref": "desktop",
                "purl": f"pkg:cargo/desilt-gui@{version}",
                "components": [
                    {
                        "name": "desilt",
                        "version": version,
                        "hashes": [{"alg": "SHA-256", "content": hashlib.sha256(channel.encode()).hexdigest()}],
                    }
                ],
            },
        },
        "components": [{"name": "a", "version": "1", "bom-ref": "dep"}],
        "dependencies": [{"ref": "desktop", "dependsOn": ["dep"]}, {"ref": "dep", "dependsOn": []}],
    }


class SbomTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch("sbom.ROOT", self.root))
        self.lock = self.root / "Cargo.lock"
        self.lock.write_bytes(b"locked")
        self.binary = self.root / "desilt.exe"
        self.binary.write_bytes(b"actual binary")
        self.output = self.root / sbom.filename("win")
        self.gui = self.root / "crates/gui"
        self.gui.mkdir(parents=True)

    def test_only_desktop_graph_and_binary_digest_are_exported(self) -> None:
        document = inventory("win", "1.0.0")
        root = document["metadata"]["component"]
        root["bom-ref"] = "path+file:///runner/crates/gui#desilt-gui@1.0.0"
        root["purl"] += "?download_url=file://."
        document["components"].extend([{"name": name, "version": "1", "bom-ref": name} for name in ("b", "test-only")])
        document["dependencies"] = [{"ref": "desktop", "dependsOn": ["test-only"]}]
        tree = "0|desilt-gui v1.0.0 (local)\n1|a v1\n2|b v1\n1|b v1 (*)\n"

        def create(command, **kwargs):
            self.assertEqual(command[command.index("--target") + 1], "x86_64-pc-windows-msvc")
            name = command[command.index("--override-filename") + 1]
            (self.gui / f"{name}.json").write_text(json.dumps(document), encoding="utf-8")

        with (
            patch("sbom.subprocess.run", side_effect=create),
            patch("sbom.subprocess.check_output", return_value=tree) as cargo,
        ):
            sbom.generate("win", "1.0.0", self.binary, self.output)
        options = cargo.call_args.args[0]
        self.assertEqual(options[options.index("--edges") + 1], "normal,build")
        self.assertEqual(options[options.index("-p") + 1], "desilt-gui")
        self.assertIn("--frozen", options)
        text = self.output.read_text(encoding="utf-8")
        self.assertNotIn("test-only", text)
        self.assertNotIn("file://", text)
        saved = json.loads(text)
        self.assertEqual(len(saved["components"]), 2)
        edges = {edge["ref"]: edge["dependsOn"] for edge in saved["dependencies"]}
        self.assertEqual(edges, {"pkg:cargo/desilt-gui@1.0.0": ["b", "dep"], "dep": ["b"], "b": []})
        (target,) = saved["metadata"]["component"]["components"]
        self.assertEqual(
            target["hashes"], [{"alg": "SHA-256", "content": hashlib.sha256(b"actual binary").hexdigest()}]
        )

    def test_target_version_or_empty_inventory_cannot_be_substituted(self) -> None:
        document = inventory("linux-x64", "1.0.0-rc.1")
        self.output.write_text(json.dumps(document), encoding="utf-8")
        checksum = hashlib.sha256(b"linux-x64").hexdigest()
        sbom.verify(self.output, "linux-x64", "1.0.0-rc.1", checksum)
        for channel, version in (("linux-arm64", "1.0.0-rc.1"), ("linux-x64", "1.0.0")):
            with self.subTest(channel=channel, version=version), self.assertRaises(ValueError):
                sbom.verify(self.output, channel, version, checksum)
        document["components"] = []
        self.output.write_text(json.dumps(document), encoding="utf-8")
        with self.assertRaises(ValueError):
            sbom.verify(self.output, "linux-x64", "1.0.0-rc.1", checksum)

    def test_broken_or_unreachable_graph(self) -> None:
        for nodes in ([], ["missing"], ["desktop"]):
            document = inventory("win", "1.0.0")
            document["dependencies"][0]["dependsOn"] = nodes
            self.output.write_text(json.dumps(document), encoding="utf-8")
            with self.subTest(nodes=nodes), self.assertRaisesRegex(ValueError, "Unknown|Unreachable"):
                sbom.verify(self.output, "win", "1.0.0", hashlib.sha256(b"win").hexdigest())
        document["dependencies"] = []
        self.output.write_text(json.dumps(document), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "graph"):
            sbom.verify(self.output, "win", "1.0.0", hashlib.sha256(b"win").hexdigest())

    def test_generation_must_preserve_build_lock(self) -> None:
        with (
            patch("sbom.subprocess.run", side_effect=lambda *args, **kwargs: self.lock.write_bytes(b"changed")),
            self.assertRaisesRegex(ValueError, "Cargo.lock"),
        ):
            sbom.generate("win", "1.0.0", self.binary, self.output)
        self.assertFalse(self.output.exists())
