use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use tempfile::TempDir;
#[cfg(unix)]
use velopack::locator::VelopackLocatorConfig;
#[cfg(windows)]
use velopack::locator::create_config_from_root_dir;
use velopack::sources::FileSource;
use zip::write::{SimpleFileOptions, ZipWriter};

use super::*;

fn manifest(version: &str, channel: &str) -> String {
    let (os, arch) = channel.split_once('-').unwrap_or(("win", "x64"));
    let main = match os {
        "linux" => "desilt",
        "osx" => "Contents/MacOS/desilt",
        _ => "desilt.exe",
    };
    format!(
        "<package><metadata><id>{ID}</id><version>{version}</version>\
        <mainExe>{main}</mainExe><channel>{channel}</channel><os>{os}</os>\
        <machineArchitecture>{arch}</machineArchitecture></metadata></package>"
    )
}

pub(crate) fn feed_name() -> String {
    format!("releases.{CHANNEL}.json")
}

pub(crate) fn offered_name() -> String {
    #[cfg(windows)]
    {
        "Solganis.Desilt-0.2.0-full.nupkg".to_owned()
    }
    #[cfg(unix)]
    {
        format!("Solganis.Desilt-0.2.0-{CHANNEL}-full.nupkg")
    }
}

fn payload(channel: &str) -> &'static [&'static str] {
    if channel == "win" {
        &[]
    } else if channel.starts_with("linux-") {
        &["lib/app/Solganis.Desilt.AppImage"]
    } else {
        &[
            "lib/app/Contents/MacOS/desilt",
            "lib/app/Contents/MacOS/UpdateMac",
            "lib/app/Contents/Info.plist",
            "lib/app/Contents/Resources/sq.version",
        ]
    }
}

fn write_package(path: &Path, xml: &str, files: &[&str]) {
    let mut package = ZipWriter::new(fs::File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    package
        .start_file("Solganis.Desilt.nuspec", options)
        .unwrap();
    package.write_all(xml.as_bytes()).unwrap();
    for &file in files {
        package.start_file(file, options).unwrap();
        package.write_all(b"fixture").unwrap();
    }
    package.finish().unwrap();
}

pub(crate) fn offered(root: &Path) -> Program {
    #[cfg(windows)]
    let config = create_config_from_root_dir(root);
    #[cfg(unix)]
    let config = VelopackLocatorConfig {
        RootAppDir: root.to_path_buf(),
        UpdateExePath: root.join("Update"),
        PackagesDir: root.join("packages"),
        CurrentBinaryDir: root.join("current"),
        ManifestPath: root.join("current/sq.version"),
        IsPortable: true,
    };
    fs::create_dir(&config.CurrentBinaryDir).unwrap();
    fs::write(&config.UpdateExePath, []).unwrap();
    fs::write(&config.ManifestPath, manifest("0.1.0", CHANNEL)).unwrap();
    let name = offered_name();
    let path = root.join(&name);
    write_package(&path, &manifest("0.2.0", CHANNEL), payload(CHANNEL));
    let (_, hash) = velopack::misc::calculate_sha1_sha256(&path).unwrap();
    let size = path.metadata().unwrap().len();
    let feed = format!(
        r#"{{"Assets":[{{"PackageId":"{ID}","Version":"0.2.0","Type":"Full","FileName":"{name}","Size":{size},"SHA256":"{hash}"}}]}}"#
    );
    fs::write(root.join(feed_name()), feed).unwrap();
    let packages = config.PackagesDir.clone();
    let manager = UpdateManager::new(FileSource::new(root), None, Some(config)).unwrap();
    Program::new(manager, packages).unwrap()
}

pub(crate) fn expecting(mut program: Program, restart: bool) -> Program {
    program.launch = if restart {
        |_, _, asked| {
            assert!(asked);
            true
        }
    } else {
        |_, _, asked| {
            assert!(!asked);
            true
        }
    };
    program
}

#[test]
fn the_unpacked_build_cannot_install_and_bad_feeds_are_not_updates() {
    assert!(Program::installed().is_none());
    let folder = TempDir::new().unwrap();
    let mut program = offered(folder.path());
    assert!(format!("{program:?}").contains("Idle"));
    let index = folder.path().join(feed_name());
    let good = fs::read_to_string(&index).unwrap();
    for (text, reason) in [
        (String::new(), Failure::Check),
        (r#"{"Assets":[]}"#.to_owned(), Failure::Empty),
        (good.replace(ID, "Other"), Failure::Invalid),
        (good.replace("0.2.0", "0.3.0-beta.1"), Failure::Invalid),
        (
            good.replace("-full.nupkg", "-foreign-full.nupkg"),
            Failure::Invalid,
        ),
        (
            good.replace("Solganis.Desilt-0", "../Solganis.Desilt-0"),
            Failure::Invalid,
        ),
        (good.replace("SHA256", "SHA1"), Failure::Invalid),
    ] {
        fs::write(&index, text).unwrap();
        assert_eq!(check(&program.manager).unwrap_err(), reason);
    }
    fs::write(&index, good.replace("0.2.0", "0.0.9")).unwrap();
    assert!(check(&program.manager).unwrap().is_none());
    program.download(&Context::default());
    assert!(matches!(program.phase, Phase::Idle));
    assert!(!program.install(false));
}

fn finish(program: &mut Program, automatic: bool) {
    let context = Context::default();
    if let Phase::Checking(job) = &program.phase {
        job.wait();
    } else if let Phase::Downloading { job, .. } = &program.phase {
        job.wait();
    }
    program.poll(&context, automatic);
}

#[test]
fn a_changed_package_is_refused_on_reuse_and_before_install() {
    let folder = TempDir::new().unwrap();
    let mut program = offered(folder.path());
    let context = Context::default();
    program.start_auto(&context);
    finish(&mut program, false);
    assert!(matches!(program.phase(), Phase::Available(_)));
    program.start_auto(&context);
    finish(&mut program, true);
    assert!(matches!(program.phase(), Phase::Ready(_)));
    let path = program.packages.join(offered_name());
    let mut bytes = fs::read(&path).unwrap();
    bytes[0] ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(!program.install(true));
    assert!(matches!(program.phase(), Phase::Failed(Failure::Invalid)));
    program.check(&context);
    finish(&mut program, true);
    finish(&mut program, true);
    assert!(matches!(program.phase(), Phase::Failed(Failure::Invalid)));
    fs::remove_file(path).unwrap();
    fs::write(folder.path().join(offered_name()), "bad").unwrap();
    program.start_auto(&context);
    finish(&mut program, true);
    finish(&mut program, true);
    assert!(matches!(program.phase(), Phase::Failed(Failure::Download)));
}

#[test]
fn the_cached_update_needs_a_matching_package_manifest_even_with_a_good_hash() {
    let folder = TempDir::new().unwrap();
    let program = offered(folder.path());
    let mut asset = check(&program.manager).unwrap().unwrap().TargetFullRelease;
    let path = folder.path().join(&asset.FileName);
    asset.Version = "0.4.0".to_owned();
    assert_eq!(
        package::verify(folder.path(), &asset, CHANNEL),
        Err(Failure::Invalid)
    );
    fs::write(&path, "bad").unwrap();
    assert_eq!(
        package::verify(folder.path(), &asset, CHANNEL),
        Err(Failure::Invalid)
    );
    asset.Size = 3;
    asset.SHA256 = velopack::misc::calculate_sha1_sha256(&path).unwrap().1;
    assert_eq!(
        package::verify(folder.path(), &asset, CHANNEL),
        Err(Failure::Invalid)
    );
}

#[test]
fn a_windows_update_targeting_the_previous_executable_is_rejected() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/program/manifest-only.nupkg");
    let mut bundle = velopack::bundle::load_bundle_from_file(&path).unwrap();
    let manifest = bundle.read_manifest().unwrap();
    assert!(!package::matches_manifest(&manifest, "0.2.0", "unknown"));
    assert!(!package::valid_payload(
        "unknown",
        &bundle.get_file_names().unwrap()
    ));
    assert_eq!(manifest.main_exe, "desilt-gui.exe");
    assert!(!package::matches_manifest(&manifest, "0.2.0", "win"));
}

#[rstest::rstest]
fn packages_require_the_right_channel_manifest_and_payload(
    #[values("win", "linux-x64", "linux-arm64", "osx-x64", "osx-arm64")] channel: &str,
) {
    let folder = TempDir::new().unwrap();
    let version = "0.2.0";
    let file = match channel {
        "win" => format!("Solganis.Desilt-{version}-full.nupkg"),
        _ => format!("Solganis.Desilt-{version}-{channel}-full.nupkg"),
    };
    assert_eq!(package::name(version, channel), file);
    let path = folder.path().join(&file);
    let verify = |xml: &str, files: &[&str]| {
        write_package(&path, xml, files);
        let asset = VelopackAsset {
            FileName: file.clone(),
            PackageId: ID.to_owned(),
            Version: version.to_owned(),
            SHA256: velopack::misc::calculate_sha1_sha256(&path).unwrap().1,
            Size: path.metadata().unwrap().len(),
            ..Default::default()
        };
        package::verify(folder.path(), &asset, channel)
    };
    let xml = manifest(version, channel);
    let files = payload(channel);
    assert_eq!(verify(&xml, files), Ok(()));
    for field in ["machineArchitecture", "channel", "os", "mainExe", "id"] {
        let tag = format!("<{field}>");
        let wrong = xml.replace(&tag, &format!("{tag}wrong-"));
        assert_eq!(verify(&wrong, files), Err(Failure::Invalid), "{field}");
    }
    assert_eq!(
        verify(&manifest("0.3.0", channel), files),
        Err(Failure::Invalid)
    );
    for index in 0..files.len() {
        let mut wrong = files.to_vec();
        wrong[index] = "lib/app/unexpected";
        assert_eq!(
            verify(&xml, &wrong),
            Err(Failure::Invalid),
            "{}",
            files[index]
        );
    }
}

#[test]
fn failed_installer_does_not_quit_and_a_second_check_does_not_start() {
    let folder = TempDir::new().unwrap();
    let mut program = offered(folder.path());
    let context = Context::default();
    program.check(&context);
    program.start_auto(&context);
    finish(&mut program, true);
    program.check(&context);
    finish(&mut program, true);
    assert!(!program.install(true));
    finish(&mut program, true);
    assert!(matches!(program.phase(), Phase::Failed(Failure::Install)));
    for failure in [
        Failure::Check,
        Failure::Download,
        Failure::Empty,
        Failure::Install,
        Failure::Invalid,
    ] {
        assert_ne!(failure.message(), "");
    }
}

#[test]
fn a_dead_worker_leaves_a_retryable_status_and_progress_is_bounded() {
    let folder = TempDir::new().unwrap();
    let mut program = offered(folder.path());
    let context = Context::default();
    let (release_check, hold_check) = mpsc::channel::<()>();
    program.phase = Phase::Checking(Job::start(context.clone(), move || {
        hold_check.recv_timeout(Duration::from_secs(10)).unwrap();
        panic!("test failure")
    }));
    program.poll(&context, true);
    assert!(matches!(program.phase(), Phase::Checking(_)));
    release_check.send(()).unwrap();
    finish(&mut program, true);
    assert!(matches!(program.phase(), Phase::Failed(Failure::Check)));
    let (sender, progress) = mpsc::channel();
    let (release, hold) = mpsc::channel::<()>();
    let job = Job::start(context.clone(), move || {
        hold.recv_timeout(Duration::from_secs(10)).unwrap();
        panic!("test interrupted transfer")
    });
    program.phase = Phase::Downloading {
        job,
        progress,
        percent: 0,
    };
    sender.send(120).unwrap();
    program.poll(&context, true);
    assert!(matches!(
        program.phase(),
        Phase::Downloading { percent: 100, .. }
    ));
    release.send(()).unwrap();
    finish(&mut program, true);
    assert!(matches!(program.phase(), Phase::Failed(Failure::Download)));
}

#[cfg(unix)]
#[test]
fn a_replaced_manifest_is_rejected_before_velopack_starts() {
    let tree = TempDir::new().unwrap();
    let root = tree.path();
    let config = VelopackLocatorConfig {
        RootAppDir: root.to_path_buf(),
        UpdateExePath: root.join("Update"),
        PackagesDir: root.join("packages"),
        CurrentBinaryDir: root.join("current"),
        ManifestPath: root.join("sq.version"),
        IsPortable: true,
    };
    fs::write(
        &config.ManifestPath,
        manifest(env!("CARGO_PKG_VERSION"), CHANNEL),
    )
    .unwrap();
    assert_eq!(unix::checked_manifest(&config), Some(()));
    fs::write(&config.ManifestPath, manifest("0.0.0", CHANNEL)).unwrap();
    assert_eq!(unix::checked_manifest(&config), None);
}

fn verify_installation(command: &mut Command, expected: &Path) {
    let log = tempfile::NamedTempFile::new().unwrap();
    let mut child = command
        .env("DESILT_TEST_PACKAGES", expected)
        .stdin(Stdio::null())
        .stdout(log.as_file().try_clone().unwrap())
        .stderr(log.as_file().try_clone().unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut finished = child.try_wait().unwrap();
    while finished.is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        finished = child.try_wait().unwrap();
    }
    child.kill().ok();
    let status = child.wait().unwrap();
    let report = fs::read_to_string(log.path()).unwrap();
    assert!(finished.is_some(), "installation check timed out: {report}");
    assert!(
        status.success() && report.contains("1 passed"),
        "{status}: {report}"
    );
}

#[test]
fn installed_program_uses_the_package_directory_of_its_own_profile() {
    use std::env;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    const TEST: &str =
        "program::checks::installed_program_uses_the_package_directory_of_its_own_profile";
    // Velopack removes its startup environment variables. Only the isolated child may run it.
    if let Some(expected) = env::var_os("DESILT_TEST_PACKAGES") {
        let installed = Program::installed();
        if expected == "absent" {
            assert!(installed.is_none());
        } else {
            let program = installed.unwrap();
            assert!(matches!(program.phase(), Phase::Idle));
            assert_eq!(
                program.packages.canonicalize().unwrap(),
                PathBuf::from(expected)
            );
            assert_eq!(
                program.manager.get_current_version_as_string(),
                env!("CARGO_PKG_VERSION")
            );
        }
        return;
    }
    let tree = TempDir::new().unwrap();
    let root = tree.path().canonicalize().unwrap();
    #[cfg(windows)]
    let (exe, updater, metadata, packages) = (
        root.join("current/desilt.exe"),
        root.join("Update.exe"),
        root.join("current/sq.version"),
        root.join("packages"),
    );
    #[cfg(target_os = "linux")]
    let (exe, updater, metadata, packages) = (
        root.join("usr/bin/desilt"),
        root.join("usr/bin/UpdateNix"),
        root.join("usr/bin/sq.version"),
        root.join("data/desilt/packages").join(CHANNEL),
    );
    #[cfg(target_os = "macos")]
    let (exe, updater, metadata, packages) = (
        root.join("Desilt.app/Contents/MacOS/desilt"),
        root.join("Desilt.app/Contents/MacOS/UpdateMac"),
        root.join("Desilt.app/Contents/Resources/sq.version"),
        root.join("Library/Application Support/desilt/packages")
            .join(CHANNEL),
    );
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::create_dir_all(metadata.parent().unwrap()).unwrap();
    fs::create_dir_all(&packages).unwrap();
    fs::copy(env::current_exe().unwrap(), &exe).unwrap();
    let mut child = Command::new(&exe);
    child
        .args(["--exact", TEST])
        .current_dir(&root)
        .env("HOME", &root)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("LOCALAPPDATA", root.join("data"));
    fs::write(metadata, manifest(env!("CARGO_PKG_VERSION"), CHANNEL)).unwrap();
    let absent = Path::new("absent");
    #[cfg(windows)]
    verify_installation(&mut child, absent);
    fs::write(&updater, []).unwrap();
    #[cfg(target_os = "linux")]
    {
        let image = root.join("Desilt.AppImage");
        fs::write(&image, []).unwrap();
        fs::set_permissions(&image, fs::Permissions::from_mode(0o700)).unwrap();
        child.env("APPIMAGE", image).env("APPDIR", &root);
    }
    #[cfg(unix)]
    {
        fs::set_permissions(&updater, fs::Permissions::from_mode(0o600)).unwrap();
        verify_installation(&mut child, absent);
        fs::set_permissions(&updater, fs::Permissions::from_mode(0o700)).unwrap();
        let unsafe_home = root.join("[profile]");
        child
            .env("HOME", &unsafe_home)
            .env("XDG_DATA_HOME", &unsafe_home);
        verify_installation(&mut child, absent);
        child
            .env("HOME", &root)
            .env("XDG_DATA_HOME", root.join("data"));
    }
    #[cfg(target_os = "linux")]
    {
        child.env("APPDIR", root.join("different"));
        verify_installation(&mut child, absent);
        child.env("APPDIR", &root);
    }
    verify_installation(&mut child, &packages);
}
