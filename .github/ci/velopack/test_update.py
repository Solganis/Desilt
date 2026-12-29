"""Install and update a test copy of Desilt on a disposable GitHub-hosted runner."""

import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from contextlib import suppress
from pathlib import Path
from zipfile import ZipFile

from pack import APP_ID, CHANNEL, MACHINE, ROOT, install_vpk, pack, payload_sha256

INITIAL = "0.1.0"
TARGET = "0.2.0"


def replace_once(path: Path, old: str, new: str) -> None:
    source = path.read_text(encoding="utf-8")
    if source.count(old) != 1:
        raise ValueError(f"Expected exactly one {old!r} in {path}")
    path.write_text(source.replace(old, new), encoding="utf-8")


def prepare_workspace(work: Path) -> None:
    for folder in ("crates", "rules"):
        shutil.copytree(ROOT / folder, work / folder)
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copy2(ROOT / name, work)

    source = work / "crates/gui/src"
    shutil.copy2(Path(__file__).with_name("probe.rs"), source / "program")
    program = source / "program.rs"
    replace_once(program, "use velopack::sources::GithubSource;", "pub(crate) mod probe;")
    replace_once(program, 'const REPOSITORY: &str = "https://github.com/Solganis/Desilt";', "")
    replace_once(
        program,
        "GithubSource::new(REPOSITORY, None, false)",
        'velopack::sources::FileSource::new(std::env::var_os("DESILT_FEED")?)',
    )
    replace_once(
        source / "main.rs",
        "let arguments = Arguments::parse();",
        """if std::env::var_os("DESILT_RESULT").is_some() {
        #[cfg(windows)]
        let installed = program::Program::installed();
        #[cfg(unix)]
        let installed = unix_program;
        return program::probe::run(installed);
    }
    let arguments = Arguments::parse();""",
    )


def set_version(work: Path, version: str) -> None:
    locked = tomllib.loads((work / "Cargo.lock").read_text(encoding="utf-8"))
    for component in ("gui", "cli"):
        manifest = work / f"crates/{component}/Cargo.toml"
        package = f"desilt-{component}"
        (previous,) = (entry["version"] for entry in locked["package"] if entry["name"] == package)
        old = "version.workspace = true\n" if version == INITIAL else f'version = "{previous}"\n'
        replace_once(manifest, "\n" + old, f'\nversion = "{version}"\n')
        prefix = f'name = "{package}"\nversion = '
        replace_once(work / "Cargo.lock", f'{prefix}"{previous}"', f'{prefix}"{version}"')


def build_package(work: Path, tool: Path, version: str) -> Path:
    set_version(work, version)
    programs = ["--bin", "desilt"]
    if CHANNEL == "win":
        programs += ["--bin", "desilt-cli"]
    subprocess.run(
        ["cargo", "build", "--locked", *programs, "--target-dir", work / "target"],
        cwd=work,
        env={**os.environ, "CARGO_PROFILE_DEV_DEBUG": "0"},
        check=True,
    )
    return pack(work, tool, version, work / "target/debug")


def install(feed: Path, directory: Path) -> Path:
    if sys.platform == "win32":
        (setup,) = feed.glob("*-Setup.exe")
        subprocess.run([setup, "--silent", "--installto", directory], check=True, timeout=120)
        return directory / "current/desilt.exe"
    directory.mkdir()
    if sys.platform == "darwin":
        archive = feed / f"{APP_ID}-{CHANNEL}-Portable.zip"
        subprocess.run(["ditto", "-x", "-k", archive, directory], check=True)
        return directory / "Desilt.app/Contents/MacOS/desilt"
    image = directory / f"{APP_ID}-{CHANNEL}.AppImage"
    shutil.copy2(feed / image.name, image)
    image.chmod(0o755)
    return image


def probe(executable: Path, feed: Path, version: str) -> None:
    if CHANNEL == "win":
        cli = executable.with_name("desilt-cli.exe")
        if subprocess.check_output([cli, "--version"], text=True, timeout=120).strip() != f"desilt-cli {version}":
            raise RuntimeError(f"Expected installed CLI {version}")
    result = feed.parent / f"result-{version}"
    environment = {
        **os.environ,
        "DESILT_FEED": str(feed),
        "DESILT_RESULT": str(result),
        "DESILT_TARGET": TARGET,
    }
    subprocess.run([executable], env=environment, check=True, timeout=120)
    if result.read_text(encoding="utf-8") != version:
        raise RuntimeError(f"Expected installed Desilt {version}")
    print(f"Verified installed Desilt {version} on {CHANNEL}", flush=True)


def wait_for_payload(executable: Path, feed: Path) -> None:
    (package,) = feed.glob("*-full.nupkg")
    payload = {
        "win32": "lib/app/desilt.exe",
        "linux": f"lib/app/{APP_ID}.AppImage",
        "darwin": "lib/app/Contents/MacOS/desilt",
    }[sys.platform]
    with ZipFile(package) as archive:
        checksums = {executable: payload_sha256(archive, payload)}
        if CHANNEL == "win":
            checksums[executable.with_name("desilt-cli.exe")] = payload_sha256(archive, "lib/app/desilt-cli.exe")
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        try:
            for program, checksum in checksums.items():
                with program.open("rb") as installed:
                    if hashlib.file_digest(installed, "sha256").hexdigest() != checksum:
                        break
            else:
                if CHANNEL == "win":
                    # The installer still holds an exclusive lock briefly after replacing both files.
                    lock = executable.parents[1] / "packages" / ".velopack_lock"
                    with suppress(FileNotFoundError):
                        lock.open("rb").close()
                return
        except (FileNotFoundError, PermissionError):
            pass
        time.sleep(0.5)
    raise TimeoutError(f"Velopack did not finish installing {package} at {executable}")


def main() -> None:
    if os.getenv("GITHUB_ACTIONS") != "true" or os.getenv("DESILT_RUNNER_ENVIRONMENT") != "github-hosted":
        raise RuntimeError("This test installs software and requires a disposable GitHub-hosted runner")
    expected = {"X64": "x86_64", "ARM64": "arm64"}[os.environ["RUNNER_ARCH"]]
    if MACHINE != expected:
        raise RuntimeError(f"Expected a native {expected} runner")
    with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as folder:
        work = Path(folder).resolve()
        prepare_workspace(work)
        tool = install_vpk(work)
        initial = build_package(work, tool, INITIAL)
        update = build_package(work, tool, TARGET)
        executable = install(initial, work / "installed")
        probe(executable, update, INITIAL)
        wait_for_payload(executable, update)
        probe(executable, update, TARGET)


if __name__ == "__main__":
    main()
