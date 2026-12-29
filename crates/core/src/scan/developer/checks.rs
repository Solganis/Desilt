use std::collections::BTreeSet;
use std::fs;
#[cfg(windows)]
use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};

use crate::base::Base;
use crate::environment::Environment;
use crate::registry::SystemRegistry;
use crate::rule::Rule;
#[cfg(windows)]
use crate::scan::ScanProblem;
use crate::scan::Scanner;
#[cfg(windows)]
use crate::testing::Tree;
#[cfg(unix)]
use unix::Tree;

#[cfg(unix)]
mod unix;

const SOURCE: &str = include_str!("../../../../../rules/Developer.ini");
const INSTALL: &str = r"npm-cache\_npx\0123456789abcdef";
const ARTIFACTS: [(&str, &str); 8] = [
    ("target", ".rustc_info.json"),
    ("node_modules", ".package-lock.json"),
    (".venv", "pyvenv.cfg"),
    ("__pycache__", "module.pyc"),
    (".pytest_cache", "CACHEDIR.TAG"),
    (".ruff_cache", "CACHEDIR.TAG"),
    ("build", "test.obj"),
    ("dist", "package.whl"),
];

fn developer(tree: &Tree) -> (Scanner<SystemRegistry>, Vec<Rule>) {
    let root = tree.root.to_str().unwrap();
    let environment = Environment::default()
        .with("UserProfile", [root])
        .with("AppData", [root])
        .with(
            "DesiltProject",
            [tree.path("Project").display().to_string()],
        )
        .with("LocalAppData", [root]);
    let scanner = Scanner::new(environment, SystemRegistry).identifying();
    (scanner, Base::Developer.parse(SOURCE).rules)
}

fn days_old(path: &Path, days: u64) {
    #[cfg(windows)]
    let file = fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap();
    #[cfg(unix)]
    let file = fs::File::open(path).unwrap();
    let old = SystemTime::now() - Duration::from_secs(days * 86_400);
    let times = fs::FileTimes::new().set_accessed(old).set_modified(old);
    #[cfg(windows)]
    let times = times.set_created(old);
    file.set_times(times).unwrap();
}

fn installation(tree: &Tree) -> Vec<PathBuf> {
    let files = [
        "package.json",
        "package-lock.json",
        r"node_modules\tool\index.js",
    ]
    .map(|name| tree.file(&format!(r"{INSTALL}\{name}"), 3));
    for path in &files {
        days_old(path, 91);
    }
    for name in [r"node_modules\tool", "node_modules"] {
        days_old(&tree.path(&format!(r"{INSTALL}\{name}")), 91);
    }
    files.to_vec()
}

#[test]
fn shipped_rules_only_list_recognised_entries_and_leave_sibling_data_alone() {
    let tree = Tree::new();
    let normal = [
        r".cargo\registry\cache\index.crates.io-1949cf8c6b5b557f\example-1.0.0.crate",
        r".gradle\daemon\9.4.0\daemon-345.out.log",
        r"JetBrains\PyCharm2026.3\caches\foo\cache.dat",
        r"JetBrains\CLion2026.3\log\idea.log.1",
        r"JetBrains\IdeaIC2025.1\log\idea.3.log.gz",
        r"JetBrains\Rider2025.2\tmp\file.tmp",
        r"npm-cache\_logs\2026-10-14T10_11_12_345Z-debug-0.log",
    ];
    let mut expected = BTreeSet::new();
    let installed = installation(&tree);
    #[cfg(windows)]
    expected.extend(installed);
    for name in normal {
        let file = tree.file(name, 2);
        days_old(&file, 15);
        expected.insert(file);
    }
    for name in [
        format!(r"go-build\aa\{}-a", "a".repeat(64)),
        format!(r"go-build\aa\{}-d", "a".repeat(64)),
        format!(r"vcpkg\archives\bb\{}.zip", "b".repeat(64)),
        format!(r"Mozilla\sccache\cache\c\c\{}", "c".repeat(64)),
        format!(
            r"npm-cache\_cacache\content-v2\sha512\dd\ee\{}",
            "f".repeat(124)
        ),
        format!(r"npm-cache\_cacache\index-v5\ab\cd\{}", "9".repeat(60)),
        format!(
            r"Yarn\Cache\v6\npm-tool-1.0.0-{}-integrity\node_modules\tool\index.js",
            "c".repeat(40)
        ),
        format!(r"pip\cache\http-v2\a\a\a\a\a\{}.body", "a".repeat(56)),
        format!(r"pip\cache\http\a\a\a\a\a\{}", "a".repeat(56)),
    ] {
        expected.insert(tree.file(&name, 1));
    }
    for name in [
        format!(r"NuGet\v3-cache\{}$index\list_example.dat", "a".repeat(40)),
        r"Code\logs\20261018T201200\main.log".into(),
        format!(r".rustup\downloads\{}.partial", "b".repeat(64)),
    ] {
        let file = tree.file(&name, 7);
        days_old(&file, 35);
        expected.insert(file);
    }
    for (dir, _) in ARTIFACTS {
        tree.directory(&format!(r"Project\{dir}"));
    }
    let retained = [
        r".cargo\registry\src\index.crates.io-1949cf8c6b5b557f\pkg\.cargo-ok",
        r".cargo\registry\src\index.crates.io-1949cf8c6b5b557f\pkg\Cargo.toml",
        r".cargo\registry\cache\index.crates.io-1949cf8c6b5b557f\backup",
        r".cargo\credentials.toml",
        r"ccache\ccache.conf",
        r"uv\cache\.lock",
        r"uv\cache\archive-v0\mod.py",
        r"Yarn\Berry\cache\tool.zip",
        r"Yarn\Cache\v6\npm-backup\notes.txt",
        r"go-build\fuzz\corpus\case",
        r"go-build\aa\personal-d",
        r"go-build\README",
        r"vcpkg\archives\bb\notes.zip",
        r"Mozilla\sccache\config",
        r"JetBrains\TeamBackup2020.1\caches\notes",
        r"JetBrains\PyCharm2026.3\LocalHistory\records",
        r"JetBrains\CLion2026.3\log\idea.log",
        r"JetBrains\CLion2026.3\log\dump.zip",
        r"JetBrains\CLion2026.3\log\idea.private.log",
        r"JetBrains\Rider2025.2\tmp\fresh.tmp",
        r"npm-cache\_cacache\content-v2\sha512\dd\ee\private",
        r"npm-cache\_logs\my-debug-0.log",
        r"pip\cache\wheels\app.whl",
        r".gradle\daemon\9.4.0\daemon-2.out.log",
        r".gradle\caches\app.jar",
    ]
    .map(|name| tree.file(name, 1));
    let (scanner, rules) = developer(&tree);
    let scans = scanner.scan_all(&rules);
    let actual: BTreeSet<_> = scans
        .iter()
        .flat_map(|(_, scan)| scan.files().map(|file| file.path()))
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(scans.len(), rules.len());
    for (rule, listed) in scans {
        assert_eq!(listed.problems, []);
        let cleaned = scanner.clean_listed(rule, &listed, &AtomicBool::new(false));
        assert_eq!(cleaned.problems, []);
        assert_eq!(cleaned.len(), listed.len(), "{}", rule.name);
    }
    assert!(expected.iter().all(|path| !path.exists()));
    assert!(retained.iter().all(|path| path.exists()));
    #[cfg(unix)]
    assert!(installed.iter().all(|path| path.is_file()));
}

#[test]
fn a_recent_write_or_an_ide_start_after_the_scan_prevents_removal() {
    let tree = Tree::new();
    let log = tree.file(r".gradle\daemon\8.0\daemon-45.out.log", 3);
    days_old(&log, 16);
    let resized = tree.file(r".gradle\daemon\8.0\daemon-46.out.log", 3);
    days_old(&resized, 16);
    let file = tree.file(r"JetBrains\PyCharm2026.3\caches\data", 3);
    let (scanner, rules) = developer(&tree);
    let scans = scanner.scan_all(&rules);
    assert_eq!(scans.iter().map(|(_, scan)| scan.len()).sum::<usize>(), 3);
    fs::write(&log, "new").unwrap();
    fs::write(&resized, "extra data").unwrap();
    let fresh = tree.file(r".gradle\daemon\8.0\daemon-47.out.log", 3);
    tree.file(r"JetBrains\PyCharm2026.3\.port", 1);
    for (rule, listed) in scans {
        let result = scanner.clean_listed(rule, &listed, &AtomicBool::new(false));
        assert_eq!(result.len(), 0);
        assert_eq!(result.unlisted, listed.len(), "{}", rule.name);
    }
    for path in [file, log, resized, fresh] {
        assert!(path.is_file());
    }
}

#[cfg(windows)]
#[test]
fn npx_requires_a_complete_old_install_without_links_locks_or_unreadable_children() {
    let tree = Tree::new();
    let files = installation(&tree);
    let (scanner, rules) = developer(&tree);
    let rule = rules.iter().find(|rule| rule.name == "npx Caches").unwrap();
    let listed = scanner.scan(rule);
    assert_eq!(listed.len(), 3);
    fs::write(&files[2], "new").unwrap();
    let cleaned = scanner.clean_listed(rule, &listed, &AtomicBool::new(false));
    assert_eq!(cleaned.len(), 0);
    assert!(files.iter().all(|path| path.is_file()));
    days_old(&files[2], 95);
    let access = fs::FileTimes::new().set_accessed(SystemTime::now());
    fs::File::options()
        .write(true)
        .open(&files[2])
        .unwrap()
        .set_times(access)
        .unwrap();
    assert_eq!(scanner.scan(rule).len(), 0);
    days_old(&files[2], 95);
    assert_eq!(scanner.scan(rule).len(), 3);
    let lock = tree.file(&format!(r"{INSTALL}\concurrency.lock"), 1);
    days_old(&lock, 95);
    assert_eq!(scanner.scan(rule).len(), 0);
    fs::remove_file(lock).unwrap();
    let held = format!(r"{INSTALL}\node_modules\tool");
    let denied = tree.deny_listing(&held);
    let unread = scanner.scan(rule);
    drop(denied);
    assert_eq!(unread.len(), 0);
    assert_eq!(
        unread.problems,
        [ScanProblem::Unreadable(tree.path(INSTALL))]
    );
    let outside = tree.directory("outside");
    tree.junction(&format!(r"{held}\linked"), &outside);
    days_old(&tree.path(&held), 95);
    assert_eq!(scanner.scan(rule).len(), 0);
}

fn project_artifacts(tree: &Tree) -> Vec<PathBuf> {
    let mut artifacts = Vec::new();
    for (folder, name) in ARTIFACTS {
        let file = tree.file(&format!(r"Project\{folder}\{name}"), 3);
        days_old(&file, 94);
        days_old(file.parent().unwrap(), 94);
        artifacts.push(file);
    }
    artifacts
}

#[cfg(windows)]
#[test]
fn project_artifacts_need_an_old_manifest_and_recognized_contents() {
    let tree = Tree::new();
    let (scanner, rules) = developer(&tree);
    let manifest = tree.file(r"Project\pyproject.toml", 1);
    let artifacts = project_artifacts(&tree);
    let count = || {
        scanner
            .scan_all(&rules)
            .iter()
            .map(|(_, scan)| scan.len())
            .sum::<usize>()
    };
    assert_eq!(count(), 0);
    days_old(&manifest, 95);
    assert_eq!(count(), 6);
    for marker in ["package.json", "Cargo.toml"] {
        days_old(&tree.file(&format!(r"Project\{marker}"), 1), 95);
    }
    assert_eq!(count(), 8);
    let denied = tree.deny_listing(r"Project\target");
    assert_eq!(count(), 7);
    drop(denied);
    let parent = tree.deny_listing("Project");
    assert_eq!(count(), 0);
    drop(parent);
    let nested = tree.file(r"Project\target\debug\object.o", 5);
    days_old(&nested, 95);
    days_old(nested.parent().unwrap(), 95);
    days_old(&tree.path(r"Project\target"), 95);
    let inside = tree.deny_listing(r"Project\target\debug");
    assert_eq!(count(), 7);
    drop(inside);
    assert!(!crate::platform::project_marker("Backup", "Cargo.toml"));
    let listed = scanner.scan_all(&rules);
    fs::write(&manifest, b"updated").unwrap();
    for (rule, files) in listed {
        let removed = scanner.clean_listed(rule, &files, &AtomicBool::new(false));
        assert!(removed.is_empty());
    }
    assert!(artifacts.iter().all(|file| file.exists()));
    days_old(&manifest, 95);
    let secret = tree.file(r"Project\.venv\.ENV", 1);
    days_old(&secret, 95);
    days_old(secret.parent().unwrap(), 95);
    assert_eq!(count(), 8);
}

#[cfg(windows)]
#[test]
fn absent_or_linked_projects_do_not_block_unrelated_roots() {
    let tree = Tree::new();
    let root = tree.directory("Project");
    let outside = tree.directory("other");
    let link = tree.junction("Link", &outside);
    let cache = tree.file(r"Cache\A", 1);
    let scan = crate::scan::fixture::scanner(&tree).projects(&[
        root,
        link,
        tree.path("Gone"),
        tree.path("wild*"),
    ]);
    let rule = crate::scan::fixture::rule(r"FileKey1=%Root%\Cache|*|RECURSE");
    assert_eq!(scan.unexamined(), &[] as &[PathBuf]);
    assert_eq!(scan.scan(&rule).len(), 1);
    let verbatim = fs::canonicalize(cache).unwrap();
    let scan = scan.excluding(&[verbatim]);
    assert!(scan.scan(&rule).is_empty());
    let scan = scan.excluding(&[fs::canonicalize(tree.path("Cache")).unwrap()]);
    assert!(scan.scan(&rule).is_empty());
}
