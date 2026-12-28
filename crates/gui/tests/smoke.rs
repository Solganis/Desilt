//! Runs the real executable. The smoke runs open a window for a moment and need a desktop.

#![cfg(windows)]
#![expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should fail the test"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// Gives the window a minute, then ends it, so that a run that hangs fails instead of waiting.
/// Always with `--rules`: from `target` the program would find the rules of this checkout and
/// scan the machine. Its local data is the working directory: the settings of whoever runs
/// the tests, and the rule bases they downloaded, are not its own.
fn run(working_directory: &Path, arguments: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_desilt"))
        .current_dir(working_directory)
        .env("LOCALAPPDATA", working_directory)
        .args(arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut polls = 0..1200;
    let has_exited = polls.any(|_| {
        sleep(Duration::from_millis(50));
        child.try_wait().unwrap().is_some()
    });
    child.kill().ok();
    let output = child.wait_with_output().unwrap();
    assert!(
        has_exited,
        "the window did not close in a minute: {output:?}"
    );
    output
}

fn contents(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    let entries = fs::read_dir(directory).unwrap().map(Result::unwrap);
    entries
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect()
}

fn fixture() -> TempDir {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    fs::create_dir_all(root.join("Cache")).unwrap();
    for name in ["a.tmp", "b.tmp", "c.tmp"] {
        fs::write(root.join("Cache").join(name), name).unwrap();
    }
    let rules = format!(
        "[Program Caches *]\nDetectFile={0}\nFileKey1={0}\\Cache|*.tmp\n",
        root.display()
    );
    fs::write(root.join("rules.ini"), rules).unwrap();
    let nothing = format!(
        "[Empty *]\nDetectFile={0}\nFileKey1={0}\\Nothing|*\n",
        root.display()
    );
    fs::write(root.join("nothing.ini"), nothing).unwrap();
    directory
}

#[test]
fn gui_reports_the_packaged_program_name_and_version() {
    let directory = TempDir::new().unwrap();
    let output = run(directory.path(), &["--version"]);

    assert!(output.status.success());
    let expected = format!("desilt {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(output.stdout, expected.as_bytes());
}

#[test]
fn smoke_run_opens_the_window_scans_reports_and_exits_and_changes_no_file() {
    let directory = fixture();
    let root = directory.path();
    let before = contents(&root.join("Cache"));

    let output = run(root, &["--rules", "rules.ini", "--smoke", "4"]);

    let report = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = report.lines().collect();
    assert!(output.status.success(), "{output:?}");
    assert!(lines[0].starts_with("the window first drew "), "{report}");
    assert!(lines[1].ends_with(" ms, 1 rules, 3 files"), "{report}");
    assert!(
        lines[2].starts_with("the window had the files of the largest rule in order "),
        "{report}"
    );
    assert!(
        lines[3].starts_with("jumped through 3 rows from top to bottom in 4 frames"),
        "{report}"
    );
    assert_eq!(contents(&root.join("Cache")), before);
    assert_eq!(before.len(), 3);
}

/// The sign shows in the tray for a moment, and keys nobody uses are held for as long. On a
/// machine where a program does hold them the run says so and this fails.
#[test]
fn smoke_run_of_a_window_that_sits_in_the_tray_still_exits() {
    let directory = fixture();
    let root = directory.path();
    fs::create_dir(root.join("desilt")).unwrap();
    let settings = "tray=On\ntray_keys=Ctrl+Alt+Shift+F10\n";
    fs::write(root.join("desilt").join("settings.txt"), settings).unwrap();

    let output = run(root, &["--rules", "rules.ini", "--smoke", "4"]);

    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(report.contains(" ms, 1 rules, 3 files"), "{report}");
    assert!(
        report
            .trim_end()
            .ends_with("in the tray, holding Ctrl+Alt+Shift+F10"),
        "{report}"
    );
}

/// Three runs of a moment each. The first has no place and writes where Windows put it, so it is
/// the exit that writes. The others write back the place they were given, maximized in the last:
/// a window that was not moved there, or not maximized, would write something else.
#[test]
fn smoke_run_opens_the_window_where_it_stood_and_keeps_that_place() {
    let directory = fixture();
    let root = directory.path();
    fs::create_dir(root.join("desilt")).unwrap();
    let file = root.join("desilt").join("settings.txt");
    let placements = [
        "",
        "window=200 150 1000 750 Normal\n",
        "window=200 150 1000 750 Maximized\n",
    ];

    let written = placements.map(|placement| {
        fs::write(&file, placement).unwrap();
        let output = run(root, &["--rules", "rules.ini", "--smoke", "4"]);
        assert!(output.status.success(), "{output:?}");
        fs::read_to_string(&file).unwrap()
    });

    let [first, normal, maximized] = &written;
    let placed_by_windows = first.strip_prefix("look=System\nwindow=");
    assert!(
        placed_by_windows.is_some_and(|line| line.ends_with(" Normal\n")),
        "{first}"
    );
    assert_eq!(normal, &format!("look=System\n{}", placements[1]));
    assert_eq!(maximized, &format!("look=System\n{}", placements[2]));
}

/// The name a start of the program over `home` listens on: FNV-1a of the folder, as
/// `instance.rs` has it.
fn listened_on(home: &Path) -> String {
    let folded = home.to_string_lossy().to_lowercase();
    let hash = folded
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("desilt-{hash:016x}")
}

fn is_listened_on(name: &str) -> bool {
    let pipes = fs::read_dir(r"\\.\pipe\").unwrap();
    let mut names = pipes.filter_map(Result::ok).map(|pipe| pipe.file_name());
    names.any(|pipe| pipe.to_string_lossy() == name)
}

fn within_a_minute(mut is_so: impl FnMut() -> bool) -> bool {
    (0..1200).any(|_| {
        sleep(Duration::from_millis(50));
        is_so()
    })
}

/// Ends a start of the program when a test is done with it, also when the test fails on the way.
struct Started(Child);

impl Drop for Started {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// Wait for the main window on this test's desktop. The pipe can be ready before it appears.
#[expect(
    unsafe_code,
    reason = "target WM_CLOSE at the test child's own top-level window"
)]
fn request_close(child: &Child) -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    use windows_sys::w;

    let mut window = null_mut();
    loop {
        // SAFETY: The title is terminated. Start at the desktop or continue from the last match.
        window = unsafe { FindWindowExW(null_mut(), window, std::ptr::null(), w!("Desilt")) };
        if window.is_null() {
            return false;
        }
        let mut owner = 0;
        // SAFETY: The owner is writable. WM_CLOSE carries no pointers.
        unsafe {
            GetWindowThreadProcessId(window, &raw mut owner);
            if owner == child.id() && IsWindowVisible(window) != 0 {
                return PostMessageW(window, WM_CLOSE, 0, 0) != 0;
            }
        }
    }
}

/// A window stays open for a moment: the first start is no smoke run and is asked to close.
/// The second ends only once the first has answered that it shows its window.
#[test]
fn second_start_over_the_same_data_ends_at_once_and_the_first_goes_on() {
    let directory = fixture();
    let root = directory.path();
    let start = || {
        let mut program = Command::new(env!("CARGO_BIN_EXE_desilt"));
        let program = program.current_dir(root).env("LOCALAPPDATA", root);
        let program = program.args(["--rules", "rules.ini"]);
        program.stdout(Stdio::null()).stderr(Stdio::null());
        Started(program.spawn().unwrap())
    };
    let name = listened_on(&root.join("desilt"));
    let has_ended = |started: &mut Started| started.0.try_wait().unwrap().is_some();

    let mut first = start();
    assert!(
        within_a_minute(|| is_listened_on(&name)),
        "no instance pipe"
    );
    let mut second = start();
    assert!(
        within_a_minute(|| has_ended(&mut second)),
        "second instance stayed open"
    );
    assert!(!has_ended(&mut first), "first instance exited early");
    assert!(
        within_a_minute(|| request_close(&first.0)),
        "main window missing"
    );
    assert!(
        within_a_minute(|| has_ended(&mut first)),
        "first instance ignored close"
    );
    let codes = [&mut second, &mut first].map(|started| started.0.wait().unwrap().code());
    assert_eq!(codes, [Some(0), Some(0)]);
}

/// The installer starts the program with these around an install, an update and an uninstall,
/// gives it 15 to 30 seconds and may not show a window.
#[test]
fn starts_of_the_installer_end_at_once_without_a_window_and_touch_no_data() {
    let directory = TempDir::new().unwrap();
    let hooks = ["install", "updated", "obsolete", "uninstall"];

    let codes = hooks.map(|hook| {
        let argument = format!("--veloapp-{hook}");
        let started = Instant::now();
        let output = run(directory.path(), &[&argument, "0.1.0"]);
        let is_quick = started.elapsed() < Duration::from_secs(5);
        (
            hook,
            output.status.code(),
            is_quick,
            output.stdout,
            output.stderr,
        )
    });

    let expected = hooks.map(|hook| (hook, Some(0), true, Vec::new(), Vec::new()));
    assert_eq!(codes, expected);
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn smoke_run_that_finds_nothing_exits_with_a_report_of_no_rows() {
    let directory = fixture();

    let output = run(
        directory.path(),
        &["--rules", "nothing.ini", "--smoke", "4"],
    );

    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(
        report.contains(
            " ms, 0 rules, 0 files\nthe window put no rule in order\njumped through 0 rows"
        ),
        "{report}"
    );
}

#[test]
fn smoke_run_without_its_rule_file_fails_and_says_which_file() {
    let directory = TempDir::new().unwrap();

    let output = run(directory.path(), &["--rules", "absent.ini", "--smoke", "1"]);

    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert!(said.contains("cannot read `absent.ini`: "), "{said}");
}
