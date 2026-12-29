#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should fail the test"
)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn command(home: &Path) -> Command {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_desilt-cli"));
    cli.env("HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"));
    cli
}

fn cli(home: &Path, args: &[&str]) -> Output {
    command(home).args(args).output().unwrap()
}

fn assert_files(home: &Path, report: &str, expected: &[&str]) {
    let files = report.split_once("\nfiles:\n").unwrap().1;
    let mut actual: Vec<_> = files
        .lines()
        .take_while(|line| !line.is_empty())
        .filter(|line| !(line.starts_with("  [") && line.ends_with(']')))
        .map(|line| {
            let (size, file) = line.trim_start().split_once("  ").unwrap();
            assert!(
                size.ends_with('B') && Path::new(file).is_absolute(),
                "{line}"
            );
            Path::new(file)
        })
        .collect();
    let mut expected: Vec<_> = expected.iter().map(|file| home.join(file)).collect();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected, "{report}");
}

fn sample(home: &Path, relative: &str) {
    let file = home.join(relative);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, b"test").unwrap();
}

#[test]
fn native_bases_are_independent_and_confirmed_clean_writes_to_the_user_journal() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    #[cfg(target_os = "linux")]
    let (system, app, data, name) = (
        "cache/thumbnails/normal/image.png",
        "config/Code/Cache/Cache_Data/blob",
        "data",
        "Desktop Thumbnails Caches",
    );
    #[cfg(target_os = "macos")]
    let (system, app, data, name) = (
        "Library/Caches/com.apple.appstore/fsCachedData/image.png",
        "Library/Application Support/Code/Cache/Cache_Data/blob",
        "Library/Application Support",
        "Apple App Store Caches",
    );
    let system = home.join(system);
    let app = home.join(app);
    let developer = home.join(".cargo/registry/cache/host-1234567890abcdef/package.crate");
    for path in [&system, &app, &developer] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"test").unwrap();
    }
    let cli = |args: &[&str]| cli(&home, args);
    for (args, selected) in [
        (&["scan", "--files"][..], &system),
        (&["scan", "--files", "--base", "applications"], &app),
        (&["scan", "--files", "--base", "developer"], &developer),
    ] {
        let output = cli(args);
        assert!(output.status.success(), "{output:?}");
        let listing = String::from_utf8(output.stdout).unwrap();
        for path in [&system, &app, &developer] {
            assert_eq!(
                listing.contains(path.to_str().unwrap()),
                path == selected,
                "{listing}"
            );
        }
    }
    let blocked = cli(&[
        "clean",
        "--base",
        "developer",
        "--class",
        "junk",
        "--confirm",
    ]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("--rule"));
    assert!(cli(&["clean", "--rule", name]).status.success());
    assert!(system.is_file());
    let result = cli(&["clean", "--rule", name, "--confirm"]);
    assert!(result.status.success(), "{result:?}");
    assert!(!system.exists() && app.is_file() && developer.is_file());
    let mut logs = fs::read_dir(home.join(data).join("desilt/journal")).unwrap();
    let log = logs.next().unwrap().unwrap().path();
    assert!(fs::read_to_string(log).unwrap().contains("image.png"));
}

#[test]
fn application_catalogs_are_limited_to_rebuildable_caches() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    #[cfg(target_os = "linux")]
    let (selected, kept) = (
        [
            ".var/app/org.signal.Signal/config/Signal/Cache/Cache_Data/blob",
            "snap/firefox/common/.cache/mozilla/firefox/demo/cache2/entries/blob",
            "cache/kdenlive/84/videothumbs/frame.png",
            "cache/darktable/mipmaps-thumb.d/2/test.jpg",
        ],
        [
            ".var/app/org.signal.Signal/config/Signal/IndexedDB/message",
            ".var/app/org.signal.Signal/config/Signal/Cache/keep.txt",
            "snap/firefox/common/.cache/mozilla/firefox/demo/storage/site",
            "cache/kdenlive/84/proxy/video.mp4",
            "cache/darktable/mipmaps-thumb.d/2/test.raw",
        ],
    );
    #[cfg(target_os = "macos")]
    let (selected, kept) = (
        [
            "Library/Application Support/Signal/Cache/Cache_Data/blob",
            "Library/Caches/Arc/User Data/Profile 1/Cache/Cache_Data/blob",
            "Library/Application Support/Google/Chrome/Default/DawnGraphiteCache/test",
            "Library/Caches/com.apple.Safari/WebKitCache/Version 16/Records/blob",
        ],
        [
            "Library/Application Support/Signal/IndexedDB/message",
            "Library/Caches/Arc/User Data/Profile 1/Cache/keep.txt",
            "Library/Application Support/Arc/User Data/Profile 1/Network/Cookies",
            "Library/Application Support/Google/Chrome/Default/Service Worker/site",
            "Library/Caches/com.spotify.client/Data/download",
        ],
    );
    for file in selected.into_iter().chain(kept) {
        sample(&home, file);
    }
    let output = cli(&home, &["scan", "--files", "--base", "applications"]);
    assert!(output.status.success(), "{output:?}");
    let files = String::from_utf8(output.stdout).unwrap();
    assert_files(&home, &files, &selected);
}

#[test]
#[cfg(target_os = "linux")]
fn cleanerml_only_cleans_named_options_and_respects_xdg_paths_masks_and_links() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    let xml = home.join("editor.xml");
    fs::write(
        &xml,
        r#"<cleaner id="Editor" os="unix">
        <var name="profile">
            <value os="linux" search="glob">$XDG_CACHE_HOME/Editor/Profile *</value>
            <value os="windows">C:\Editor</value>
        </var>
        <option id="Cache">
            <action command="delete" search="glob" path="$$profile$$/Cache/*.tmp"/>
            <action command="delete" search="file" path="$$profile$$/Cache/index"/>
            <action command="delete" search="file" path="${XDG_DATA_HOME}/Editor/item.bin"/>
            <action command="delete" search="walk.files" path="$XDG_CONFIG_HOME/Editor/Cache"/>
            <action command="delete" search="walk.files" path="~/Editor" regex="tmp$"/>
            <action command="delete" search="file" path="~/Editor/keep" os="macos"/>
        </option>
        <option id="History">
            <action command="delete" search="file" path="$HOME/Editor/history"/>
        </option>
    </cleaner>"#,
    )
    .unwrap();
    let selected = [
        "cache/Editor/Profile 1/Cache/sample.tmp",
        "cache/Editor/Profile 2/Cache/index",
        "data/Editor/item.bin",
        "config/Editor/Cache/sub/file",
    ];
    let kept = [
        "cache/Editor/Profile 1/Cache/.hidden.tmp",
        "cache/Editor/Profile 1/Cache/other.TMP",
        "cache/Editor/Profile 1/Cookies",
        "cache/Editor/Other/Cache/index",
        "config/Editor/Cache/key4.db",
        "Editor/keep",
        "Editor/history",
    ];
    for file in selected.into_iter().chain(kept) {
        sample(&home, file);
    }
    std::os::unix::fs::symlink(home.join("Editor"), home.join("config/Editor/Cache/link")).unwrap();
    let run = |command: &str, selection: &[&str]| {
        let mut args = vec![command, "--own-rules", xml.to_str().unwrap()];
        args.extend_from_slice(selection);
        cli(&home, &args)
    };
    let scan = run("scan", &["--rule", "Editor Cache", "--files"]);
    assert!(scan.status.success(), "{scan:?}");
    let report = String::from_utf8(scan.stdout).unwrap();
    let (files, problems) = report.split_once("problems:").unwrap();
    assert!(
        problems.contains("key4.db") && problems.contains("protected"),
        "{problems}"
    );
    assert_files(&home, files, &selected);
    let blocked = run("clean", &["--class", "junk", "--confirm"]);
    assert!(!blocked.status.success());
    assert!(
        String::from_utf8_lossy(&blocked.stderr).contains("--rule"),
        "{blocked:?}"
    );
    assert!(selected.iter().all(|file| home.join(file).is_file()));
    let result = run("clean", &["--rule", "Editor Cache", "--confirm"]);
    assert!(result.status.success(), "{result:?}");
    assert!(selected.iter().all(|file| !home.join(file).exists()));
    assert!(kept.iter().all(|file| home.join(file).is_file()));
}

#[test]
#[cfg(target_os = "linux")]
fn overlapping_firefox_xdg_and_flatpak_paths_list_one_file() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    let cache = ".var/app/org.mozilla.firefox/cache";
    let file = format!("{cache}/mozilla/firefox/demo/cache2/entries/blob");
    sample(&home, &file);
    let native = "cache/mozilla/firefox/other/cache2/entries/data";
    sample(&home, native);
    let verify = |root: &str, expected: &[&str]| {
        let output = command(&home)
            .env("XDG_CACHE_HOME", home.join(root))
            .args([
                "scan",
                "--base",
                "applications",
                "--files",
                "--rule",
                "Mozilla Firefox Caches",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_files(&home, &String::from_utf8(output.stdout).unwrap(), expected);
    };
    verify("cache", &[&file, native]);
    verify(cache, &[&file]);
}

#[test]
fn cleanerml_override_requires_its_own_name_and_preserves_the_other_directory() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    let ini = home.join("base.ini");
    let xml = home.join("editor.xml");
    fs::write(
        &ini,
        "[Editor Cache *]\nDetectFile=%Home%/Editor/Cache\nFileKey1=%Home%/Editor/Cache|*\n",
    )
    .unwrap();
    fs::write(
        &xml,
        r#"<cleaner id="Editor">
        <var name="base"><value>~/Editor/Cache </value></var>
        <var name="profiles"><value search="glob">~/Editor/Profile *</value></var>
        <option id="Cache">
            <action command="delete" search="walk.files" path="$$base$$"/>
            <action command="delete" search="walk.files" path="$$profiles$$-copy/Cache"/>
            <action command="delete" search="file" path="~/Editor/index "/>
        </option>
    </cleaner>"#,
    )
    .unwrap();
    let selected = ["Editor/Cache /item", "Editor/index "];
    let kept = [
        "Editor/Cache/item",
        "Editor/Profile 1-copy/Cache/item",
        "Editor/index",
    ];
    for path in kept.into_iter().chain(selected) {
        sample(&home, path);
    }
    let run = |action: &str, args: &[&str]| {
        command(&home)
            .arg(action)
            .arg("--rules")
            .arg(&ini)
            .arg("--own-rules")
            .arg(&xml)
            .args(args)
            .output()
            .unwrap()
    };
    let preview = run("scan", &["--files"]);
    assert!(preview.status.success(), "{preview:?}");
    assert_files(
        &home,
        &String::from_utf8(preview.stdout).unwrap(),
        &selected,
    );
    let blocked = run("clean", &["--class", "junk", "--confirm"]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("--rule"));
    assert!(
        kept.iter()
            .chain(&selected)
            .all(|file| home.join(file).is_file())
    );
    let result = run("clean", &["--rule", "Editor Cache", "--confirm"]);
    assert!(result.status.success(), "{result:?}");
    for file in selected {
        assert_eq!(
            home.join(file).symlink_metadata().unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }
    assert!(kept.iter().all(|file| home.join(file).is_file()));
}

#[test]
fn confirmed_class_clean_reports_partial_results_when_a_base_is_a_link() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    let rules = home.join("rules.ini");
    let journal = home.join("chosen.log");
    let data = home.join("Editor");
    sample(&home, "Editor/kept.tmp");
    #[cfg(target_os = "linux")]
    let base = home.join("config");
    #[cfg(target_os = "macos")]
    let base = home.join("Library/Application Support");
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&data, &base).unwrap();
    fs::write(
        &rules,
        "[Editor Cache *]\nDetectFile=%Home%/Editor\nFileKey1=%Home%/Editor|*.tmp|RECURSE\n",
    )
    .unwrap();
    let output = command(&home)
        .args(["clean", "--class", "junk", "--confirm", "--journal"])
        .arg(&journal)
        .arg("--rules")
        .arg(&rules)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report = String::from_utf8(output.stdout).unwrap();
    let problems = report.split_once("\nproblems:\n").unwrap().1;
    assert!(
        problems.contains(&format!("cannot examine `{}`", base.display())),
        "{report}"
    );
    assert!(
        problems.contains(&format!("[Editor Cache] `{}` is protected", data.display())),
        "{report}"
    );
    assert!(report.contains(journal.to_str().unwrap()));
    assert!(
        fs::read_to_string(&journal)
            .unwrap()
            .contains("Editor Cache")
    );
    assert!(data.join("kept.tmp").is_file());
}

#[test]
fn without_a_home_confirmed_clean_requires_an_explicit_journal() {
    let tree = TempDir::new().unwrap();
    let home = tree.path().canonicalize().unwrap();
    sample(&home, "Editor/kept.tmp");
    let rules = home.join("rules.ini");
    let editor = home.join("Editor");
    fs::write(
        &rules,
        format!(
            "[Editor Cache *]\nDetectFile={0}\nFileKey1={0}|*.tmp\n",
            editor.display()
        ),
    )
    .unwrap();
    let output = command(&home)
        .env_remove("HOME")
        .args(["clean", "--rule", "Editor Cache", "--confirm", "--rules"])
        .arg(rules)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("name a file with --journal"), "{error}");
    assert_eq!(fs::read(editor.join("kept.tmp")).unwrap(), b"test");
}
