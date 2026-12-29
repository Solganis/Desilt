//! Runs the real executable. The smoke runs open a window for a moment and need a desktop.

#![expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should fail the test"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::process::Child;
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

use tempfile::TempDir;

/// Gives the window a minute, then ends it, so that a run that hangs fails instead of waiting.
/// Always with `--rules`: from `target` the program would find the rules of this checkout and
/// scan the machine. Its local data is the working directory: the settings of whoever runs
/// the tests, and the rule bases they downloaded, are not its own.
fn run(working_directory: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_desilt"));
    #[cfg(windows)]
    command.env("LOCALAPPDATA", working_directory);
    #[cfg(unix)]
    command
        .env("HOME", working_directory.canonicalize().unwrap())
        .env("XDG_DATA_HOME", working_directory.join("data"))
        .env("XDG_CONFIG_HOME", working_directory.join("config"))
        .env("XDG_CACHE_HOME", working_directory.join("cache"));
    let mut child = command
        .current_dir(working_directory)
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
    #[cfg(windows)]
    let rules = format!(
        "[Program Caches *]\nDetectFile={0}\nFileKey1={0}\\Cache|*.tmp\n",
        root.display()
    );
    #[cfg(unix)]
    let rules = "[Program Caches *]\nDetectFile=%Home%/Cache\nFileKey1=%Home%/Cache|*.tmp\n";
    fs::write(root.join("rules.ini"), rules).unwrap();
    #[cfg(windows)]
    let nothing = format!(
        "[Empty *]\nDetectFile={0}\nFileKey1={0}\\Nothing|*\n",
        root.display()
    );
    #[cfg(unix)]
    let nothing = "[Empty *]\nDetectFile=%Home%/Cache\nFileKey1=%Home%/Nothing|*\n";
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

/// Linux needs a real tray host and exercises this in the desktop matrix.
#[cfg(not(target_os = "linux"))]
#[rstest::rstest]
#[case("Ctrl+Alt+Shift+F10", "in the tray, holding Ctrl+Alt+Shift+F10")]
#[cfg_attr(target_os = "macos", case("", "in the tray"))]
#[cfg_attr(
    target_os = "macos",
    case(
        "Ctrl+NoSuchKey",
        "in the tray, without its keys: `Ctrl+NoSuchKey` names no keys"
    )
)]
#[cfg_attr(
    target_os = "macos",
    case(
        "Ctrl+F24",
        "in the tray, without its keys: Ctrl+F24 is not free, another program may hold it"
    )
)]
fn smoke_run_of_a_window_that_sits_in_the_tray_still_exits(
    #[case] keys: &str,
    #[case] expected: &str,
) {
    let directory = fixture();
    let root = directory.path();
    #[cfg(windows)]
    let data = root.join("desilt");
    #[cfg(target_os = "macos")]
    let data = root.join("Library/Application Support/desilt");
    fs::create_dir_all(&data).unwrap();
    fs::write(
        data.join("settings.txt"),
        format!("tray=On\ntray_keys={keys}\n"),
    )
    .unwrap();

    let output = run(root, &["--rules", "rules.ini", "--smoke", "4"]);

    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(report.contains(" ms, 1 rules, 3 files"), "{report}");
    assert!(report.lines().last() == Some(expected), "{report}");
}

/// Three runs of a moment each. The first has no place and writes where Windows put it, so it is
/// the exit that writes. The others write back the place they were given, maximized in the last:
/// a window that was not moved there, or not maximized, would write something else.
#[cfg(windows)]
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
#[cfg(windows)]
fn listened_on(home: &Path) -> String {
    let folded = home.to_string_lossy().to_lowercase();
    let hash = folded
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("desilt-{hash:016x}")
}

#[cfg(windows)]
fn is_listened_on(name: &str) -> bool {
    let pipes = fs::read_dir(r"\\.\pipe\").unwrap();
    let mut names = pipes.filter_map(Result::ok).map(|pipe| pipe.file_name());
    names.any(|pipe| pipe.to_string_lossy() == name)
}

#[cfg(windows)]
fn within_a_minute(mut is_so: impl FnMut() -> bool) -> bool {
    (0..1200).any(|_| {
        sleep(Duration::from_millis(50));
        is_so()
    })
}

/// Ends a start of the program when a test is done with it, also when the test fails on the way.
#[cfg(windows)]
struct Started(Child);

#[cfg(windows)]
impl Drop for Started {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

/// The named pipe exists before the native renderer is ready to display the window.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "address the test child's own visible top-level window"
)]
fn notify_window(
    child: &Child,
    original: &mut windows_sys::Win32::Foundation::HWND,
    minimized: bool,
    message: u32,
    parameter: usize,
) -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW,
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
        // SAFETY: The owner is writable and these window messages carry no pointers.
        unsafe {
            GetWindowThreadProcessId(window, &raw mut owner);
            if owner == child.id()
                && IsWindowVisible(window) != 0
                && (original.is_null() || *original == window)
            {
                *original = window;
                return (IsIconic(window) != 0) == minimized
                    && PostMessageW(window, message, parameter, 0) != 0;
            }
        }
    }
}

/// A window stays open for a moment: the first start is no smoke run and is asked to close.
/// The second ends only once the first has answered that it shows its window.
#[cfg(windows)]
#[test]
fn second_start_over_the_same_data_ends_at_once_and_the_first_goes_on() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SC_MINIMIZE, WM_CLOSE, WM_NULL, WM_SYSCOMMAND,
    };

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
    let mut window = std::ptr::null_mut();
    assert!(
        within_a_minute(|| is_listened_on(&name)),
        "no instance pipe"
    );
    assert!(
        within_a_minute(|| notify_window(
            &first.0,
            &mut window,
            false,
            WM_SYSCOMMAND,
            SC_MINIMIZE as usize
        )),
        "first instance never displayed a window"
    );
    assert!(
        within_a_minute(|| notify_window(&first.0, &mut window, true, WM_NULL, 0)),
        "first window did not minimize"
    );
    let mut second = start();
    assert!(
        within_a_minute(|| has_ended(&mut second)),
        "second instance stayed open"
    );
    assert!(!has_ended(&mut first), "first instance exited early");
    assert!(
        within_a_minute(|| notify_window(&first.0, &mut window, false, WM_CLOSE, 0)),
        "second start did not restore the first window"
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
#[cfg(windows)]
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
