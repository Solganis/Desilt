use std::fs;

use super::*;
use crate::journal::testing::{flaky_journal, written};
use crate::managed::{Owner, Preview};

fn stub() -> (tempfile::TempDir, Program) {
    // The shared temporary directory on Unix is writable by other users.
    #[cfg(unix)]
    let root = tempfile::tempdir_in(std::env::home_dir().unwrap()).unwrap();
    #[cfg(windows)]
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let cache = platform::HOST.uv(home, None);
    fs::create_dir_all(&cache).unwrap();
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::PermissionsExt;
        let file = home.join(".local/bin/uv");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            r#"#!/bin/sh
if [ "$6" = prune ]; then echo called > "$0.pruned"; fi
IFS= read -r report < "$0.report" || exit 1
printf '%s\n' "$report"
"#,
        )
        .unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        file
    };
    #[cfg(windows)]
    let file = {
        let file = home.join("stub.cmd");
        fs::write(&file, "@echo off\r\nif \"%~6\"==\"prune\" echo called>\"%~f0.pruned\"\r\ntype \"%~f0.report\"\r\n").unwrap();
        file
    };
    let modified = stamp(&file).unwrap();
    let program = Program {
        tool: Tool::Uv,
        file,
        modified,
        cache: Some(cache),
    };
    (root, program)
}

#[test]
fn discovery_requires_trusted_directories_and_known_binary_names() {
    let (home, mut program) = stub();
    let root = home.path();
    assert_eq!(
        Program::in_home(Tool::Uv, Path::new("relative"), None),
        Err(Error::Missing)
    );
    assert_eq!(empty_directory(&root.join("absent")), Err(Error::Invalid));
    #[cfg(windows)]
    let conda = "Scripts/conda.exe";
    #[cfg(unix)]
    let conda = "bin/conda";
    let installation = root.join("miniconda3");
    let file = installation.join(conda);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::copy(&program.file, &file).unwrap();
    let command = Program::in_home(Tool::Conda, root, None).unwrap();
    assert_eq!(command.file, file);
    assert_eq!(command.cache, Some(installation.join("pkgs")));
    assert_eq!(stamp(&installation), Err(Error::Missing));
    let binary = format!("docker{}", std::env::consts::EXE_SUFFIX);
    let known = docker();
    assert_ne!(known, Vec::<PathBuf>::new());
    assert!(
        known
            .iter()
            .all(|path| path.is_absolute() && path.ends_with(&binary))
    );
    let preferred = root.join(&binary);
    let fallback = installation.join(&binary);
    let candidates = || vec![installation.clone(), preferred.clone(), fallback.clone()];
    let find = || locate(Tool::Docker, root, None, &candidates);
    assert_eq!(find(), None);
    fs::copy(&program.file, &fallback).unwrap();
    assert_eq!(find(), Some((fallback.clone(), None)));
    fs::copy(&program.file, &preferred).unwrap();
    assert_eq!(find(), Some((preferred, None)));
    program.tool = Tool::Ollama;
    assert_eq!(program.inventory("42"), Err(Error::Invalid));
}

#[cfg(windows)]
#[test]
fn windows_discovery_checks_known_folders_and_refuses_junctions() {
    let (home, stub) = stub();
    let profile = get_known_folder_path(KnownFolder::Profile).unwrap();
    assert_eq!(
        Program::find(Tool::Uv, &profile, Some(home.path())),
        Err(Error::Missing)
    );
    assert_eq!(
        Program::find(Tool::Ollama, &profile, None),
        Err(Error::Missing)
    );
    assert_eq!(
        locate(Tool::Uv, home.path(), Some(home.path()), &docker),
        None
    );
    let uv = home.path().join(".local/bin/uv.exe");
    fs::create_dir_all(uv.parent().unwrap()).unwrap();
    fs::copy(stub.file, &uv).unwrap();
    assert_eq!(
        Program::in_home(Tool::Uv, home.path(), None).unwrap().file,
        uv
    );
    let tree = crate::testing::Tree::new();
    let target = tree.directory("target");
    let junction = tree.junction("redirect", &target);
    assert_eq!(stamp(&junction), Err(Error::Missing));
}

#[cfg(unix)]
#[test]
fn a_non_executable_or_writable_binary_is_not_trusted() {
    use std::os::unix::fs::PermissionsExt;

    let (_home, program) = stub();
    for mode in [0o600, 0o722] {
        fs::set_permissions(&program.file, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(stamp(&program.file), Err(Error::Missing));
    }
}

#[test]
fn missing_output_a_timeout_and_invalid_utf8_never_produce_a_report() {
    let (home, program) = stub();
    let report = program.file.with_added_extension("report");
    fs::write(&report, [0xff, b'\n']).unwrap();
    let build = || program.command(home.path(), false).unwrap();
    assert_eq!(output(&mut build(), None, TIMEOUT), Err(Error::Invalid));
    assert_eq!(
        output(&mut build(), None, Duration::ZERO),
        Err(Error::Timeout)
    );
    assert_eq!(
        output(build().stdout(Stdio::null()), None, TIMEOUT),
        Err(Error::Invalid)
    );
}

#[test]
fn prune_needs_an_unchanged_preview_and_a_durable_request() {
    let stop = AtomicBool::new(false);
    for (refreshed, flushes, expected) in [
        (41, 3, Err(Error::Changed)),
        (42, 1, Err(Error::Record)),
        (42, 3, Ok(())),
    ] {
        let (home, program) = stub();
        let cache = platform::HOST.uv(home.path(), None);
        let report = program.file.with_added_extension("report");
        let marker = program.file.with_added_extension("pruned");
        fs::write(&report, "42\n").unwrap();
        #[cfg(unix)]
        assert_eq!(Program::find(Tool::Uv, home.path(), None).unwrap(), program);
        #[cfg(windows)]
        assert_eq!(
            Program::find(Tool::Uv, home.path(), None),
            Err(Error::Missing)
        );
        let preview = Preview {
            inventory: program.inspect(&stop).unwrap(),
            owner: Owner::Command(program),
        };
        assert_eq!(preview.inventory(), &Inventory::Cache(42));
        assert_eq!(preview.location(), Some(cache.as_path()));
        fs::write(&report, format!("{refreshed}\n")).unwrap();
        let log = flaky_journal(1024, flushes).unwrap();
        assert_eq!(preview.remove(None, &log, &stop), expected);
        assert_eq!(marker.is_file(), expected.is_ok());
        assert_eq!(
            written(&log).contains("managed: completed"),
            expected.is_ok()
        );
    }
}

#[test]
fn command_reports_are_checked_before_and_after_cleanup() {
    let (home, mut program) = stub();
    let stop = AtomicBool::new(false);
    let report = program.file.with_added_extension("report");
    assert_eq!(locate(Tool::Conda, home.path(), None, &docker), None);
    assert_eq!(locate(Tool::Ollama, home.path(), None, &docker), None);
    fs::write(&report, "unavailable\n").unwrap();
    let mut command = program.command(home.path(), false).unwrap();
    assert_eq!(
        output(&mut command, Some(&AtomicBool::new(true)), TIMEOUT),
        Err(Error::Changed)
    );
    assert_eq!(program.inspect(&stop), Err(Error::Invalid));
    program.tool = Tool::Conda;
    let empty = r#"{"success":true,"tarballs":{"warnings":[],"total_size":0,"pkgs_dirs":{}}}"#;
    fs::write(&report, format!("{empty}\n")).unwrap();
    assert_eq!(program.inspect(&stop), Ok(Inventory::Archives(0)));
    fs::write(&report, "{}\n").unwrap();
    assert_eq!(program.remove(&stop), Err(Error::Invalid));
    program.tool = Tool::Docker;
    program.cache = None;
    fs::write(&report, "Build Cache\t8MB\t3MB\n").unwrap();
    assert_eq!(
        program.inspect(&stop),
        Ok(Inventory::BuildCache("8MB".into()))
    );
    fs::remove_file(report).unwrap();
    assert_eq!(program.inspect(&stop), Err(Error::Invalid));
    program.modified = SystemTime::UNIX_EPOCH;
    assert_eq!(program.remove(&stop), Err(Error::Changed));
}

#[cfg(windows)]
#[test]
fn a_regular_file_cannot_substitute_for_the_output_pipe() {
    use std::os::windows::io::OwnedHandle;

    let file = tempfile::tempfile().unwrap();
    let mut output = ChildStdout::from(OwnedHandle::from(file));
    let error = read_ready(&mut output, &mut [0; 8]).unwrap_err();
    assert_ne!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert_ne!(error.kind(), std::io::ErrorKind::Interrupted);
}

#[test]
fn a_closed_output_pipe_is_not_success_while_the_tool_is_still_running() {
    #[cfg(unix)]
    use std::os::fd::OwnedFd as OwnedPipe;
    #[cfg(windows)]
    use std::os::windows::io::OwnedHandle as OwnedPipe;

    let (home, program) = stub();
    #[cfg(unix)]
    let wait = "#!/bin/sh\nread -r input\n";
    #[cfg(windows)]
    let wait = "@echo off\r\nset /p input=\r\n";
    fs::write(&program.file, wait).unwrap();
    let mut child = program
        .command(home.path(), false)
        .unwrap()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (pipe, writer) = std::io::pipe().unwrap();
    drop(writer);
    child.stdout = Some(ChildStdout::from(OwnedPipe::from(pipe)));
    let result = collect(&mut child, None, Duration::from_millis(50));
    let running = child.try_wait().unwrap().is_none();
    child.kill().ok();
    child.wait().unwrap();
    assert!(running);
    assert_eq!(result, Err(Error::Timeout));
}

#[test]
fn cancellation_closes_a_pipe_held_open_after_the_program_has_exited() {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::fd::OwnedFd as OwnedPipe;
    #[cfg(windows)]
    use std::os::windows::io::OwnedHandle as OwnedPipe;

    let (home, program) = stub();
    fs::write(program.file.with_added_extension("report"), "42\n").unwrap();
    let mut child = program
        .command(home.path(), false)
        .unwrap()
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    assert!(child.wait().unwrap().success());
    let (pipe, mut writer) = std::io::pipe().unwrap();
    child.stdout = Some(ChildStdout::from(OwnedPipe::from(pipe)));
    let stop = AtomicBool::new(false);
    let (done, closed) = std::sync::mpsc::channel();
    thread::scope(|scope| {
        let flag = &stop;
        let observer = scope.spawn(move || {
            thread::sleep(Duration::from_millis(50));
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
            closed.recv_timeout(Duration::from_secs(3)).unwrap();
            writer.write_all(b"tail").is_err()
        });
        let result = collect(&mut child, Some(&stop), Duration::from_secs(5));
        done.send(()).unwrap();
        assert_eq!(result, Err(Error::Changed));
        assert!(observer.join().unwrap());
    });
}

#[test]
fn a_command_cannot_return_more_than_the_inventory_limit() {
    let (home, program) = stub();
    let report = program.file.with_added_extension("report");
    let limit = usize::try_from(LIMIT).unwrap();
    let mut data = vec![b'1'; limit - 1];
    data.push(b'\n');
    fs::write(&report, &data).unwrap();
    let mut exact = program.command(home.path(), false).unwrap();
    assert_eq!(output(&mut exact, None, TIMEOUT).unwrap().as_bytes(), data);
    data.insert(0, b'1');
    fs::write(&report, &data).unwrap();
    let oversized = program
        .command(home.path(), false)
        .unwrap()
        .output()
        .unwrap();
    assert!(oversized.status.success());
    assert_eq!(oversized.stdout.len(), limit + 1);
    let mut command = program.command(home.path(), false).unwrap();
    assert_eq!(output(&mut command, None, TIMEOUT), Err(Error::Invalid));
}
