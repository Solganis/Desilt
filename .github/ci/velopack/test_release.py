"""Offline checks for the release asset contract."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from zipfile import ZipFile

from pack import APP_ID, LICENSES, ROOT, stage, verify_vpk_version
from release import CHANNELS, assemble, assets, check_archive, verify_payload, verify_windows_setup, version_for


class ReleaseTests(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.output = self.root / "distribution"
        self.version = version_for("refs/heads/main")

    def packages(self) -> None:
        for channel in CHANNELS:
            folder = self.root / f"package-{channel}"
            folder.mkdir()
            feed, package, *downloads = assets(channel, self.version)
            content = package.encode()
            (folder / package).write_bytes(content)
            for download in downloads:
                (folder / download).write_text(download, encoding="utf-8")
            record = {
                "Type": "Full",
                "PackageId": APP_ID,
                "Version": self.version,
                "FileName": package,
                "Size": len(content),
                "SHA256": hashlib.sha256(content).hexdigest().upper(),
            }
            (folder / feed).write_text(json.dumps({"Assets": [record]}), encoding="utf-8")

    def test_cli_version_must_match_the_full_sdk_version(self) -> None:
        version = "1.3.39-g8d2844f"
        verify_vpk_version("  Velopack CLI 1.2.161, for distributing applications.", "1.2.161")
        banner = f"Description:\n  Velopack CLI {version} (prerelease), for distributing applications."
        verify_vpk_version(banner, version)
        github_banner = f"Description:\n  \x1b[1mVelopack CLI {version} (prerelease), for distributing applications.\x1b[0m"
        verify_vpk_version(github_banner, version)
        for wrong in ("1.3.39", "1.3.39-g8d2844", "1.3.39-g8d2844e"):
            with self.subTest(version=wrong), self.assertRaises(RuntimeError):
                verify_vpk_version(github_banner, wrong)
        with self.assertRaises(RuntimeError):
            verify_vpk_version(banner.replace(".", "x"), version)

    def test_windows_staging_leaves_the_cli_in_the_build_directory(self) -> None:
        (self.root / "desilt.exe").write_bytes(b"desktop")
        (self.root / "desilt-cli.exe").write_bytes(b"developer tool")
        with patch("pack.sys.platform", "win32"):
            directory, _ = stage(self.root, self.version, self.root)
        self.assertEqual((directory / "desilt.exe").read_bytes(), b"desktop")
        self.assertFalse((directory / "desilt-cli.exe").exists())
        self.assertTrue((self.root / "desilt-cli.exe").exists())

    def test_desktop_archives_reject_an_embedded_cli(self) -> None:
        for entry in ("lib/app/desilt-cli.exe", "current/Desilt-CLI.exe", "Desilt.app/Contents/MacOS/desilt-cli"):
            with self.subTest(entry=entry):
                with ZipFile(self.root / "desktop.zip", "w") as archive:
                    archive.writestr(entry, b"developer tool")
                with ZipFile(self.root / "desktop.zip") as archive, self.assertRaisesRegex(ValueError, "Unexpected CLI"):
                    check_archive(archive)

    def test_matching_tag_or_main_only(self) -> None:
        self.assertEqual(version_for(f"refs/tags/v{self.version}"), self.version)
        for ref in ["refs/tags/v0.0.0", "refs/heads/experimental"]:
            with self.subTest(ref=ref), self.assertRaises(ValueError):
                version_for(ref)

    def test_combined_distribution(self) -> None:
        self.packages()
        assemble(self.root, self.output, self.version)
        checksums = (self.output / "SHA256SUMS").read_bytes()
        self.assertNotIn(b"\r", checksums)
        rows = checksums.decode("ascii").splitlines()
        self.assertEqual(len(rows), 16)
        for row in rows:
            digest, name = row.split("  ")
            self.assertEqual(hashlib.sha256((self.output / name).read_bytes()).hexdigest(), digest)
        self.assertTrue((self.output / f"Solganis.Desilt-{self.version}-full.nupkg").exists())
        self.assertTrue((self.output / "Solganis.Desilt-linux-arm64.AppImage").exists())
        self.assertTrue((self.output / "Solganis.Desilt-osx-x64-Portable.zip").exists())

    def test_missing_download(self) -> None:
        self.packages()
        (self.root / "package-win/Solganis.Desilt-win-Setup.exe").unlink()
        with self.assertRaisesRegex(ValueError, "asset set"):
            assemble(self.root, self.output, self.version)
        self.assertFalse(self.output.exists())

    def test_modified_update_same_size(self) -> None:
        self.packages()
        package = next((self.root / "package-linux-x64").glob("*.nupkg"))
        package.write_bytes(b"x" * package.stat().st_size)
        with self.assertRaisesRegex(ValueError, "SHA256"):
            assemble(self.root, self.output, self.version)

    def test_reject_extra_file(self) -> None:
        self.packages()
        (self.root / "package-win/Winapp3.ini").touch()
        with self.assertRaisesRegex(ValueError, "asset set"):
            assemble(self.root, self.output, self.version)

    def test_setup_must_contain_the_same_package(self) -> None:
        setup, package = self.root / "setup.exe", self.root / "update.nupkg"
        setup.write_bytes(b"MZ-stub-package")
        package.write_bytes(b"package")
        verify_windows_setup(setup, package)
        package.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "different update"):
            verify_windows_setup(setup, package)

    def write_linux_package(self, channel: str, arch: str) -> None:
        _, package, _ = assets(channel, self.version)
        with ZipFile(self.root / package, "w") as bundle:
            bundle.writestr(f"lib/app/{APP_ID}.AppImage", b"original")
            bundle.writestr(
                f"{APP_ID}.nuspec",
                f"<package><metadata><id>{APP_ID}</id><version>{self.version}</version><channel>{channel}</channel>"
                f"<os>linux</os><machineArchitecture>{arch}</machineArchitecture>"
                "<mainExe>desilt</mainExe></metadata></package>",
            )

    def test_wrong_architecture_or_appimage(self) -> None:
        channel = "linux-arm64"
        _, _, image = assets(channel, self.version)
        (self.root / image).write_bytes(b"modified")
        for arch, reason in (("x64", "machineArchitecture"), ("arm64", "differs")):
            self.write_linux_package(channel, arch)
            with self.subTest(arch=arch), self.assertRaisesRegex(ValueError, reason):
                verify_payload(self.root, channel, self.version, self.root)

    def test_appimage_rejects_the_cli_outside_usr_bin(self) -> None:
        channel = "linux-x64"
        _, _, image = assets(channel, self.version)
        (self.root / image).write_bytes(b"original")
        (self.root / "desilt").write_bytes(b"desktop")
        self.write_linux_package(channel, "x64")

        def extract(*args, cwd: str, **kwargs) -> None:
            usr = Path(cwd) / "squashfs-root/usr"
            installed = usr / "bin"
            installed.mkdir(parents=True)
            for source in [self.root / "desilt", *(ROOT / name for name in LICENSES)]:
                (installed / source.name).write_bytes(source.read_bytes())
            if include_cli:
                (usr / "lib").mkdir()
                (usr / "lib/Desilt-CLI").write_bytes(b"developer tool")

        with patch("release.subprocess.run", side_effect=extract):
            include_cli = False
            verify_payload(self.root, channel, self.version, self.root)
            include_cli = True
            with self.assertRaisesRegex(ValueError, "Unexpected CLI"):
                verify_payload(self.root, channel, self.version, self.root)

    def test_matching_mac_archives_must_also_match_the_built_program(self) -> None:
        channel = "osx-arm64"
        _, package, portable = assets(channel, self.version)
        files = {f"Resources/{Path(name).name}": (ROOT / name).read_bytes() for name in LICENSES}
        files.update(
            {
                "MacOS/desilt": b"application",
                "MacOS/UpdateMac": b"updater",
                "Info.plist": b"properties",
                "Resources/sq.version": b"version",
                "Resources/Desilt.icns": b"icon",
            }
        )
        with ZipFile(self.root / package, "w") as bundle, ZipFile(self.root / portable, "w") as archive:
            bundle.writestr(
                f"{APP_ID}.nuspec",
                f"<package><metadata><id>{APP_ID}</id><version>{self.version}</version><channel>{channel}</channel>"
                "<os>osx</os><machineArchitecture>arm64</machineArchitecture>"
                "<mainExe>Contents/MacOS/desilt</mainExe></metadata></package>",
            )
            for name, content in files.items():
                bundle.writestr(f"lib/app/Contents/{name}", content)
                archive.writestr(f"Desilt.app/Contents/{name}", content)
        (self.root / "desilt").write_bytes(b"application")
        verify_payload(self.root, channel, self.version, self.root)
        (self.root / "desilt").write_bytes(b"new version")
        with self.assertRaisesRegex(ValueError, "MacOS/desilt"):
            verify_payload(self.root, channel, self.version, self.root)


if __name__ == "__main__":
    unittest.main()
