#![cfg(windows)]
#![expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should fail the test"
)]

use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const THREE_CLASSES: &str = r"[App Caches *]
DetectFile=%LocalAppData%\App
FileKey1=%LocalAppData%\App\Cache|*.tmp|RECURSE

[App Cookies *]
DetectFile=%LocalAppData%\App
FileKey1=%LocalAppData%\App\Cookies|*

[App *]
DetectFile=%LocalAppData%\App
FileKey1=%LocalAppData%\App\Data|*
";

const TWO_RULES: &str = r"[Chosen *]
DetectFile=%LocalAppData%\App
Warning=Removes the saved session.
FileKey1=%LocalAppData%\App\Cache|*.tmp|REMOVESELF

[Other *]
DetectFile=%LocalAppData%\App
FileKey1=%LocalAppData%\App\Logs|*.log
";

fn run(local_app_data: &Path, rules: &str, arguments: &[&str]) -> Output {
    let profile = TempDir::new().unwrap();
    let rule_file = local_app_data.join("rules.ini");
    fs::write(&rule_file, rules).unwrap();
    Command::new(env!("CARGO_BIN_EXE_desilt-cli"))
        .args(arguments)
        .arg("--rules")
        .arg(&rule_file)
        .env("LOCALAPPDATA", local_app_data)
        .env("USERPROFILE", profile.path())
        .output()
        .unwrap()
}

fn scan(local_app_data: &Path, rules: &str) -> Output {
    run(local_app_data, rules, &["scan"])
}

fn two_rule_fixture() -> (TempDir, BTreeMap<PathBuf, Option<Vec<u8>>>) {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    file(root, r"App\Cache\a.tmp", 10);
    file(root, r"App\Cache\Deep\b.tmp", 20);
    file(root, r"App\Cache\keep.txt", 5);
    file(root, r"App\Logs\c.log", 30);
    file(root, r"Unrelated\d.tmp", 50);
    fs::write(root.join("rules.ini"), TWO_RULES).unwrap();
    let before = snapshot(root);
    (directory, before)
}

fn three_class_fixture() -> (TempDir, BTreeMap<PathBuf, Option<Vec<u8>>>) {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    file(root, r"App\Cache\a.tmp", 10);
    file(root, r"App\Cache\Deep\b.tmp", 20);
    file(root, r"App\Cookies\c.db", 30);
    file(root, r"App\Data\d.bin", 40);
    fs::write(root.join("rules.ini"), THREE_CLASSES).unwrap();
    let before = snapshot(root);
    (directory, before)
}

fn squeezed(bytes: &[u8]) -> Vec<String> {
    let words = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    text(bytes).lines().map(words).collect()
}

fn file(root: &Path, relative: &str, size: usize) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![b'x'; size]).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn files_of_the_rules_that_apply_are_summarised_largest_first() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    file(root, r"Small\Cache\a.tmp", 100);
    file(root, r"Small\Cache\keep.tmp", 5000);
    file(root, r"Large\Logs\one.log", 1024);
    file(root, r"Large\Logs\Deep\two.log", 2048);
    file(root, r"Large\Logs\notes.txt", 9999);
    file(root, r"Absent Detection\Cache\c.tmp", 7);

    let output = scan(
        root,
        r"[Small *]
DetectFile=%LocalAppData%\Small
FileKey1=%LocalAppData%\Small\Cache|*.tmp
ExcludeKey1=FILE|%LocalAppData%\Small\Cache\|keep.tmp

[Not Installed *]
DetectFile=%LocalAppData%\Nowhere
FileKey1=%LocalAppData%\Absent Detection\Cache|*.tmp

[Large With A Long Name *]
DetectFile=%LocalAppData%\Large
FileKey1=%LocalAppData%\Large\Logs|*.log|RECURSE
FileKey2=%LocalAppData%\Large\Logs|one.*

[Applies But Empty *]
DetectFile=%LocalAppData%\Large
FileKey1=%LocalAppData%\Large\Nothing|*
FileKey2=%NoSuchVariable%\Large|*
",
    );

    let expected = "\
rule                    class        files         size
Large With A Long Name  unsorted         2      3.0 KiB
Small                   unsorted         1        100 B

rules chosen                  4
rules that apply              3
rules with files              2
files                         3
total size              3.0 KiB
  unsorted              3.0 KiB

problems:
  [Applies But Empty] `%NoSuchVariable%\\Large`: variable `%NoSuchVariable%` has no value on this machine
";
    assert_eq!(text(&output.stderr), "");
    assert_eq!(text(&output.stdout), expected);
    assert!(output.status.success());
}

#[test]
fn machine_with_nothing_to_clean_gets_only_the_totals() {
    let directory = TempDir::new().unwrap();

    let output = scan(
        directory.path(),
        "[Absent *]\nDetectFile=%LocalAppData%\\Nowhere\nFileKey1=%LocalAppData%\\Nowhere|*",
    );

    let expected = "\
rules chosen                  1
rules that apply              0
rules with files              0
files                         0
total size                  0 B
";
    assert_eq!(text(&output.stdout), expected);
    assert!(output.status.success());
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                entries.insert(path.clone(), None);
                pending.push(path);
            } else {
                let content = fs::read(&path).unwrap();
                entries.insert(path, Some(content));
            }
        }
    }
    entries
}

#[test]
fn scan_leaves_every_file_and_directory_as_it_was() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    file(root, r"App\Cache\a.tmp", 10);
    file(root, r"App\Cache\Deep\Deeper\b.tmp", 20);
    file(root, r"App\Cache\Empty\placeholder", 0);
    fs::remove_file(root.join(r"App\Cache\Empty\placeholder")).unwrap();
    file(root, r"App\Logs\c.log", 30);
    file(root, r"App\settings.ini", 40);
    file(root, r"Unrelated\d.tmp", 50);
    fs::write(
        root.join("rules.ini"),
        "[App *]\nDetectFile=%LocalAppData%\\App\nFileKey1=%LocalAppData%\\App\\Cache|*|REMOVESELF\nFileKey2=%LocalAppData%\\App\\Logs|*.log|RECURSE\nFileKey3=%LocalAppData%\\App|*.ini",
    )
    .unwrap();
    let before = snapshot(root);

    let output = Command::new(env!("CARGO_BIN_EXE_desilt-cli"))
        .args(["scan", "--rules"])
        .arg(root.join("rules.ini"))
        .env("LOCALAPPDATA", root)
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(text(&output.stdout).contains("files                         4"));
    assert_eq!(snapshot(root), before);
}

#[test]
fn clean_without_confirm_only_shows_what_would_go() {
    let (directory, before) = two_rule_fixture();
    let root = directory.path();

    let output = run(root, TWO_RULES, &["clean", "--rule", "Chosen"]);

    let expected = [
        "rule class files size",
        "Chosen unsorted 2 30 B",
        "",
        "rules chosen 1",
        "rules that apply 1",
        "rules with files 1",
        "files 2",
        "total size 30 B",
        "unsorted 30 B",
        "",
        "warnings:",
        "[Chosen] Removes the saved session.",
        "",
        "nothing was deleted, add --confirm to delete",
    ];
    assert_eq!(text(&output.stderr), "");
    assert_eq!(squeezed(&output.stdout), expected);
    assert!(output.status.success());
    assert_eq!(snapshot(root), before);
}

#[test]
fn clean_with_confirm_deletes_the_files_of_the_named_rule_and_nothing_else() {
    let (directory, mut expected) = two_rule_fixture();
    let root = directory.path();
    let journals = TempDir::new().unwrap();
    let journal = journals.path().join("deleted.txt");

    let output = run(
        root,
        TWO_RULES,
        &[
            "clean",
            "--rule",
            " chosen ",
            "--confirm",
            "--journal",
            journal.to_str().unwrap(),
        ],
    );

    for gone in [
        r"App\Cache\a.tmp",
        r"App\Cache\Deep\b.tmp",
        r"App\Cache\Deep",
    ] {
        assert!(expected.remove(&root.join(gone)).is_some());
    }
    assert_eq!(text(&output.stderr), "");
    assert_eq!(squeezed(&output.stdout)[1], "Chosen unsorted 2 30 B");
    let footer = format!(
        "the files counted above were deleted, the list is in `{}`",
        journal.display()
    );
    assert_eq!(squeezed(&output.stdout).last().unwrap(), &footer);
    let listed = text(&fs::read(&journal).unwrap());
    let listed: Vec<&str> = listed.lines().collect();
    assert!(listed[0].starts_with("deleted 20") && listed[0].ends_with('Z'));
    assert_eq!(listed[1..3], ["[Chosen]", "+ batch 1: about to delete 1"]);
    assert!(listed[3].starts_with("10\t") && listed[3].ends_with(r"\App\Cache\a.tmp"));
    let between = ["- batch 1: deleted 1", "+ batch 2: about to delete 1"];
    assert_eq!(listed[4..6], between);
    assert!(listed[6].starts_with("20\t") && listed[6].ends_with(r"\App\Cache\Deep\b.tmp"));
    let cache = listed[3]
        .strip_prefix("10\t")
        .unwrap()
        .strip_suffix(r"\a.tmp")
        .unwrap();
    let deep = format!(r"{cache}\Deep");
    assert_eq!(listed[7], "- batch 2: deleted 1");
    assert_eq!(listed[8], format!("+ remove empty folder: {deep}"));
    assert_eq!(listed[9], format!("- removed folder: {deep}"));
    assert_eq!(listed[10], format!("+ remove empty folder: {cache}"));
    assert_eq!(listed[11], format!("- kept folder: {cache}"));
    assert_eq!(listed[12..], ["= files: 2, bytes: 30"]);
    assert!(output.status.success());
    assert_eq!(snapshot(root), expected);
}

#[test]
fn base_directory_that_cannot_be_examined_is_reported_and_recursive_targets_are_refused() {
    const DELETE: u32 = 0x0001_0000;
    const SHARE_ALL: u32 = 7;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let (directory, expected) = two_rule_fixture();
    let root = directory.path();
    let could_rename_the_base = fs::OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)
        .unwrap();

    let journals = TempDir::new().unwrap();
    let journal = journals.path().join("deleted.txt");
    let listed = scan(root, TWO_RULES);
    let cleaned = run(
        root,
        TWO_RULES,
        &[
            "clean",
            "--rule",
            "Chosen",
            "--rule",
            "Other",
            "--confirm",
            "--journal",
            journal.to_str().unwrap(),
        ],
    );

    drop(could_rename_the_base);
    let lines = squeezed(&listed.stdout);
    let problems = lines.iter().position(|line| line == "problems:").unwrap();
    let base = format!(
        "cannot examine `{}`, so every recursive target was refused",
        root.display()
    );
    assert_eq!(text(&listed.stderr), "");
    assert_eq!(lines[1], "Other unsorted 1 30 B");
    assert_eq!(lines[problems + 1], base);
    assert!(lines[problems + 2].starts_with("[Chosen] `"));
    assert!(lines[problems + 2].ends_with(r"\App\Cache` is protected and no rule may clean it"));
    assert_eq!(lines[problems + 3], "");
    let lines = squeezed(&cleaned.stdout);
    let problems = lines.iter().position(|line| line == "problems:").unwrap();
    assert_eq!(lines[problems + 1], base);
    assert!(lines[problems + 2].starts_with("[Chosen] cannot read `"));
    assert!(lines[problems + 3].starts_with("[Other] cannot read `"));
    assert!(text(&fs::read(&journal).unwrap()).contains("[Chosen]\n! cannot read `"));
    assert_eq!(snapshot(root), expected);
}
#[test]
fn several_rules_can_be_named_and_scan_takes_the_same_selection() {
    let (directory, before) = two_rule_fixture();
    let root = directory.path();

    let both = run(
        root,
        TWO_RULES,
        &["clean", "--rule", "Other", "--rule", "Chosen"],
    );
    let one = run(root, TWO_RULES, &["scan", "--rule", "Other"]);

    assert_eq!(
        squeezed(&both.stdout)[..3],
        [
            "rule class files size",
            "Chosen unsorted 2 30 B",
            "Other unsorted 1 30 B"
        ]
    );
    assert_eq!(
        squeezed(&one.stdout)[..4],
        [
            "rule class files size",
            "Other unsorted 1 30 B",
            "",
            "rules chosen 1"
        ]
    );
    assert_eq!(snapshot(root), before);
}

#[test]
fn rule_that_does_not_apply_is_not_cleaned() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    file(root, r"App\Cache\a.tmp", 10);
    let rules =
        "[Absent *]\nDetectFile=%LocalAppData%\\Nowhere\nFileKey1=%LocalAppData%\\App\\Cache|*";

    let output = run(root, rules, &["clean", "--rule", "Absent", "--confirm"]);

    assert_eq!(squeezed(&output.stdout)[1], "rules that apply 0");
    assert_eq!(squeezed(&output.stdout)[0], "rules chosen 1");
    assert!(output.status.success());
    assert!(root.join(r"App\Cache\a.tmp").is_file());
}

#[test]
fn browser_rules_need_an_explicit_name_even_when_the_class_is_junk() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let name = r"Chrome\User Data\Default\History-journal";
    file(root, name, 5);
    let base = "[Chrome Caches *]\nLangSecRef=3029\nDetectFile=%LocalAppData%\\Chrome\nFileKey1=%LocalAppData%\\Chrome|*-journal|RECURSE";
    let refused = run(root, base, &["clean", "--class", "junk", "--confirm"]);
    assert!(!refused.status.success());
    assert!(text(&refused.stderr).contains("explicitly with --rule"));
    assert!(root.join(name).exists());
    assert!(!root.join("desilt").exists());
}

#[test]
fn developer_class_preview_is_safe_but_deleting_requires_an_explicit_rule_name() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let base = include_str!("../../../rules/Developer.ini");
    let name = r"npm-cache\_logs\2026-11-25T09_42_11_123Z-debug-0.log";
    file(root, name, 5);
    file(root, r"npm-cache\_logs\keep.log", 2);
    let selected = run(root, base, &["clean", "--class", "junk"]);
    assert!(selected.status.success());
    assert!(text(&selected.stdout).contains("npm Logs"));
    let refused = run(root, base, &["clean", "--class", "junk", "--confirm"]);
    assert!(!refused.status.success());
    assert!(text(&refused.stderr).contains("explicitly with --rule"));
    assert!(!root.join("desilt").exists());
    assert!(root.join(name).is_file());
    let named = run(root, base, &["clean", "--rule", "npm logs", "--confirm"]);
    assert!(named.status.success());
    assert!(!root.join(name).exists());
    assert!(root.join(r"npm-cache\_logs\keep.log").is_file());
}

#[test]
fn partial_clean_keeps_the_report_but_does_not_signal_success() {
    let (directory, _) = two_rule_fixture();
    let root = directory.path();
    let path = root.join(r"App\Cache\a.tmp");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let output = run(root, TWO_RULES, &["clean", "--rule", "Chosen", "--confirm"]);
    drop(held);
    assert_eq!(output.status.code(), Some(3));
    assert!(text(&output.stdout).contains("cannot delete"));
    assert!(path.exists());
    assert!(!root.join(r"App\Cache\Deep\b.tmp").exists());
}

#[test]
fn ambiguous_name_stops_cleaning_before_the_journal_is_created() {
    let (directory, _) = two_rule_fixture();
    let root = directory.path();
    let duplicate = TWO_RULES.replace("[Other *]", "[CHOSEN *]");
    fs::write(root.join("rules.ini"), &duplicate).unwrap();
    let before = snapshot(root);

    let result = run(
        root,
        &duplicate,
        &["clean", "--rule", "Chosen", "--confirm"],
    );

    assert!(!result.status.success());
    assert!(text(&result.stderr).contains("more than one selected rule"));
    assert_eq!(snapshot(root), before);
}

#[test]
fn unknown_rule_name_is_an_error_and_nothing_is_deleted() {
    let (directory, before) = two_rule_fixture();
    let root = directory.path();

    let output = run(
        root,
        TWO_RULES,
        &[
            "clean",
            "--rule",
            "Chosen",
            "--rule",
            "Missing",
            "--confirm",
        ],
    );

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert!(text(&output.stderr).contains("there is no rule named `Missing`"));
    assert_eq!(snapshot(root), before);
}

#[test]
fn clean_without_a_rule_or_a_class_is_refused() {
    let (directory, before) = two_rule_fixture();
    let root = directory.path();

    let output = run(root, TWO_RULES, &["clean", "--confirm"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("<--rule <NAME>|--class <CLASS>>"));
    assert_eq!(snapshot(root), before);
}

#[test]
fn class_that_does_not_exist_is_refused() {
    let (directory, _) = three_class_fixture();

    let output = run(
        directory.path(),
        THREE_CLASSES,
        &["scan", "--class", "trash"],
    );

    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("`trash` is not a class of rules"));
}

#[test]
fn scan_shows_the_class_of_each_rule_and_what_each_class_holds() {
    let (directory, before) = three_class_fixture();
    let root = directory.path();

    let output = scan(root, THREE_CLASSES);

    let expected = [
        "rule class files size",
        "App unsorted 1 40 B",
        "App Caches junk 2 30 B",
        "App Cookies personal 1 30 B",
        "",
        "rules chosen 3",
        "rules that apply 3",
        "rules with files 3",
        "files 4",
        "total size 100 B",
        "junk 30 B",
        "personal 30 B",
        "unsorted 40 B",
    ];
    assert_eq!(text(&output.stderr), "");
    assert_eq!(squeezed(&output.stdout), expected);
    assert_eq!(snapshot(root), before);
}

#[test]
fn files_are_listed_under_their_rules_largest_first() {
    let (directory, before) = three_class_fixture();
    let root = directory.path();

    let arguments = ["clean", "--class", "junk", "--class", "unsorted", "--files"];
    let output = run(root, THREE_CLASSES, &arguments);

    let lines = squeezed(&output.stdout);
    let files = lines.iter().position(|line| line == "files:").unwrap();
    let listed = &lines[files + 1..files + 6];
    assert_eq!(lines[files - 1], "");
    assert_eq!(
        (listed[0].as_str(), listed[2].as_str()),
        ("[App]", "[App Caches]")
    );
    assert!(listed[1].starts_with("40 B ") && listed[1].ends_with(r"\App\Data\d.bin"));
    assert!(listed[3].starts_with("20 B ") && listed[3].ends_with(r"\App\Cache\Deep\b.tmp"));
    assert!(listed[4].starts_with("10 B ") && listed[4].ends_with(r"\App\Cache\a.tmp"));
    assert_eq!(lines[files + 6], "");
    assert_eq!(
        lines.last().unwrap(),
        "nothing was deleted, add --confirm to delete"
    );
    assert_eq!(snapshot(root), before);
}

#[test]
fn class_chooses_the_rules_to_clean_and_except_leaves_one_out() {
    let (directory, mut expected) = three_class_fixture();
    let root = directory.path();
    let journals = TempDir::new().unwrap();
    let journal = |name: &str| journals.path().join(name);
    let clean = |extra: &[&str], name: &str| {
        let journal = journal(name);
        let mut arguments = vec!["clean", "--confirm", "--journal", journal.to_str().unwrap()];
        arguments.extend(extra);
        run(root, THREE_CLASSES, &arguments)
    };

    let excepted = clean(
        &["--class", "junk", "--except", "app caches"],
        "excepted.txt",
    );
    let after_excepted = snapshot(root);
    let cleaned = clean(&["--class", "junk", "--class", "personal"], "cleaned.txt");
    let again = clean(&["--class", "junk", "--class", "personal"], "again.txt");

    assert_eq!(squeezed(&excepted.stdout)[0], "rules chosen 0");
    assert_eq!(after_excepted, expected);
    assert_eq!(
        squeezed(&cleaned.stdout)[..3],
        [
            "rule class files size",
            "App Caches junk 2 30 B",
            "App Cookies personal 1 30 B"
        ]
    );
    for gone in [
        r"App\Cache\a.tmp",
        r"App\Cache\Deep\b.tmp",
        r"App\Cookies\c.db",
    ] {
        assert!(expected.remove(&root.join(gone)).is_some());
    }
    assert_eq!(snapshot(root), expected);
    let listed = text(&fs::read(journal("cleaned.txt")).unwrap());
    let listed: Vec<&str> = listed.lines().skip(1).collect();
    assert_eq!((listed[0], listed[8]), ("[App Caches]", "[App Cookies]"));
    assert!(listed[2].starts_with("10\t") && listed[5].starts_with("20\t"));
    let third = ("+ batch 3: about to delete 1", "- batch 3: deleted 1");
    assert_eq!((listed[9], listed[11]), third);
    assert!(listed[10].starts_with("30\t") && listed[10].ends_with(r"\App\Cookies\c.db"));
    assert_eq!(
        (listed[7], listed[12]),
        ("= files: 2, bytes: 30", "= files: 1, bytes: 30")
    );
    assert_eq!(listed.len(), 13);
    assert_eq!(squeezed(&again.stdout)[2], "rules with files 0");
    let again_listed = text(&fs::read(journal("again.txt")).unwrap());
    let again_listed: Vec<&str> = again_listed.lines().skip(1).collect();
    let nothing = "= files: 0, bytes: 0";
    assert_eq!(
        again_listed,
        ["[App Caches]", nothing, "[App Cookies]", nothing]
    );
    assert_eq!(
        text(&fs::read(journal("excepted.txt")).unwrap())
            .lines()
            .count(),
        1
    );
}

#[test]
fn journal_goes_to_the_local_data_directory_unless_a_file_is_named() {
    let (directory, _) = two_rule_fixture();
    let root = directory.path();

    let output = run(root, TWO_RULES, &["clean", "--rule", "Chosen", "--confirm"]);

    let journals: Vec<PathBuf> = fs::read_dir(root.join(r"desilt\journal"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let [journal] = journals.try_into().unwrap();
    let name = journal.file_name().unwrap().to_str().unwrap();
    let footer = format!(
        "the files counted above were deleted, the list is in `{}`",
        journal.display()
    );
    assert!(name.starts_with("clean-20") && name.ends_with("Z.txt"));
    assert_eq!(squeezed(&output.stdout).last().unwrap(), &footer);
    assert_eq!(text(&fs::read(&journal).unwrap()).lines().count(), 13);
}

#[test]
fn journal_that_cannot_be_created_stops_the_run_before_anything_is_deleted() {
    let (directory, before) = two_rule_fixture();
    let root = directory.path();
    let journals = TempDir::new().unwrap();
    let taken = journals.path().join("taken.txt");
    fs::write(&taken, "kept").unwrap();
    let absolute = format!(
        "[Chosen *]\nDetectFile={0}\\App\nFileKey1={0}\\App\\Cache|*.tmp",
        root.display()
    );
    fs::write(root.join("absolute.ini"), absolute).unwrap();
    let before = {
        let mut before = before;
        before.insert(
            root.join("absolute.ini"),
            Some(fs::read(root.join("absolute.ini")).unwrap()),
        );
        before
    };

    let onto_a_file = run(
        root,
        TWO_RULES,
        &[
            "clean",
            "--rule",
            "Chosen",
            "--confirm",
            "--journal",
            taken.to_str().unwrap(),
        ],
    );
    let nowhere_to_keep_it = Command::new(env!("CARGO_BIN_EXE_desilt-cli"))
        .args(["clean", "--rule", "Chosen", "--confirm", "--rules"])
        .arg(root.join("absolute.ini"))
        .env_remove("LOCALAPPDATA")
        .output()
        .unwrap();

    assert_eq!(onto_a_file.status.code(), Some(1));
    assert!(text(&onto_a_file.stderr).contains("cannot create the journal"));
    assert_eq!(nowhere_to_keep_it.status.code(), Some(1));
    assert!(text(&nowhere_to_keep_it.stderr).contains("name a file with --journal"));
    assert_eq!(fs::read(&taken).unwrap(), b"kept");
    assert_eq!(snapshot(root), before);
}

#[test]
fn missing_rule_file_is_an_error() {
    let directory = TempDir::new().unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_desilt-cli"))
        .args(["scan", "--rules"])
        .arg(directory.path().join("absent.ini"))
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert!(text(&output.stderr).contains("cannot read rule file"));
}

#[test]
fn cache_rule_of_a_browser_takes_the_caches_and_leaves_what_sites_keep_in_the_profile() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    let caches = [r"Cache\Cache_Data\f_000001", r"Code Cache\js\index"];
    let kept = [
        r"Service Worker\CacheStorage\ab12\index.txt",
        r"Service Worker\Database\000003.log",
        r"Service Worker\ScriptCache\index-dir\the-real-index",
        r"File System\000\p\00\00000001",
        r"GCM Store\Encryption\000003.log",
        r"Platform Notifications\000003.log",
        r"Download Service\EntryDB\LOG",
        r"Preferences",
    ];
    let profiles = ["Default", "Profile 1"];
    let in_profile =
        |profile: &str, name: &str| root.join(r"Browser\User Data").join(profile).join(name);
    for profile in profiles {
        for name in caches.iter().chain(&kept) {
            let path = in_profile(profile, name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{profile} {name}")).unwrap();
        }
    }
    file(root, r"Browser\User Data\Crashpad\settings.dat", 10);
    let rules = r"[Browser Caches *]
DetectFile=%LocalAppData%\Browser
FileKey1=%LocalAppData%\Browser\User Data\*\*Cache*|*|REMOVESELF
FileKey2=%LocalAppData%\Browser\User Data\*\Download Service|*|REMOVESELF
FileKey3=%LocalAppData%\Browser\User Data\*\File System|*|REMOVESELF
FileKey4=%LocalAppData%\Browser\User Data\*\GCM Store|*|REMOVESELF
FileKey5=%LocalAppData%\Browser\User Data\*\Platform Notifications|*|REMOVESELF
FileKey6=%LocalAppData%\Browser\User Data\*\Service Worker|*|REMOVESELF
";
    let journals = TempDir::new().unwrap();
    let journal = journals.path().join("deleted.txt");

    let listed = run(root, rules, &["scan"]);
    let cleaned = run(
        root,
        rules,
        &[
            "clean",
            "--rule",
            "Browser Caches",
            "--confirm",
            "--journal",
            journal.to_str().unwrap(),
        ],
    );

    assert!(listed.status.success() && cleaned.status.success());
    assert_eq!(squeezed(&listed.stdout)[1], "Browser Caches junk 4 124 B");
    for profile in profiles {
        for name in caches {
            assert!(!in_profile(profile, name).exists(), "{profile} {name}");
        }
        for name in kept {
            let left = fs::read_to_string(in_profile(profile, name));
            assert_eq!(left.unwrap(), format!("{profile} {name}"));
        }
    }
    let said = text(&listed.stdout);
    let stores = [
        "Download Service",
        "File System",
        "GCM Store",
        "Platform Notifications",
        "Service Worker",
    ];
    for store in stores {
        let told = format!(r"\{store}` is protected and no rule may clean it");
        assert!(said.contains(&told), "{store} is not told as kept: {said}");
    }
}

#[test]
fn several_rule_files_are_scanned_together_and_a_name_that_is_taken_is_told_as_left_out() {
    let (directory, mut expected) = two_rule_fixture();
    let root = directory.path();
    let further = root.join("further.ini");
    let source = r"[other *]
DetectFile=%LocalAppData%\App
FileKey1=%LocalAppData%\App\Cache|keep.txt

[Further *]
DetectFile=%LocalAppData%\App
FileKey1=%LocalAppData%\Unrelated|*.tmp
";
    fs::write(&further, source).unwrap();
    expected.insert(further.clone(), Some(source.as_bytes().to_vec()));

    // The file that `run` names comes after this one, so its `Other` finds the name taken.
    let listed = run(
        root,
        TWO_RULES,
        &["scan", "--rules", further.to_str().unwrap()],
    );

    let lines = squeezed(&listed.stdout);
    let rules = [
        "Further unsorted 1 50 B",
        "Chosen unsorted 2 30 B",
        "other unsorted 1 5 B",
    ];
    assert_eq!(lines[1..4], rules);
    assert!(!text(&listed.stdout).contains("c.log") && !text(&listed.stdout).contains("Other"));
    let left_out = format!(
        "left out of `{}`: 1 with the name of a rule before them\n",
        root.join("rules.ini").display()
    );
    assert_eq!(text(&listed.stderr), left_out);
    assert!(listed.status.success());
    assert_eq!(snapshot(root), expected);
}

#[test]
fn cleanerml_program_directories_are_expanded_once_each_without_unknown_variables() {
    let directory = TempDir::new().unwrap();
    let root = directory.path();
    for folder in ["App", "Native", "Common"] {
        file(root, &format!(r"{folder}\Cache\file.tmp"), 3);
    }
    let source = r#"<cleaner id="app"><label>App</label><option id="logs"><label>Logs</label>
        <action command="delete" search="glob" path="$$ProgramFiles$$\Cache\*.tmp"/>
        <action command="delete" search="file" path="$$CommonProgramFiles$$\Cache\file.tmp"/>
        </option></cleaner>"#;
    let own = root.join("cleaner.xml");
    fs::write(&own, source).unwrap();
    let base = root.join("rules.ini");
    fs::write(&base, TWO_RULES).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_desilt-cli"))
        .args(["scan", "--rules"])
        .arg(base)
        .arg("--own-rules")
        .arg(own)
        .args(["--rule", "App Logs"])
        .env("ProgramFiles", root.join("App"))
        .env("ProgramFiles(x86)", root.join("App"))
        .env("ProgramW6432", root.join("Native"))
        .env("CommonProgramFiles", root.join("Common"))
        .env("CommonProgramW6432", root.join("Common"))
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(text(&output.stderr), "");
    assert_eq!(squeezed(&output.stdout)[1], "App Logs junk 3 9 B");
    assert!(!text(&output.stdout).contains("problems:"));
}

#[test]
fn own_rules_in_cleanerml_find_and_clean_what_their_actions_name_and_tell_what_was_left_out() {
    let (directory, mut expected) = two_rule_fixture();
    let root = directory.path();
    let source = format!(
        "<cleaner id=\"app\"><label>App</label><option id=\"logs\"><label>Logs</label>\
         <action command=\"delete\" search=\"walk.files\" path=\"{0}\\App\\Logs\"/>\
         <action command=\"winreg\" path=\"HKCU\\Software\\App\"/></option></cleaner>",
        root.display()
    );
    let own = root.join("cleaner.xml");
    fs::write(&own, source).unwrap();
    expected.insert(own.clone(), Some(fs::read(&own).unwrap()));
    let own = own.to_str().unwrap();
    let journals = TempDir::new().unwrap();
    let journal = journals.path().join("deleted.txt");

    let listed = run(
        root,
        TWO_RULES,
        &["scan", "--own-rules", own, "--rule", "App Logs"],
    );
    let cleaned = run(
        root,
        TWO_RULES,
        &[
            "clean",
            "--own-rules",
            own,
            "--rule",
            "app logs",
            "--confirm",
            "--journal",
            journal.to_str().unwrap(),
        ],
    );

    assert_eq!(squeezed(&listed.stdout)[1], "App Logs junk 1 30 B");
    let left_out = format!(
        "left out of `{own}`: line 1 [App Logs]: the command `winreg` is not one this program \
         carries out, only `delete` is\n"
    );
    assert_eq!(text(&listed.stderr), left_out);
    assert!(listed.status.success() && cleaned.status.success());
    assert!(expected.remove(&root.join(r"App\Logs\c.log")).is_some());
    assert_eq!(snapshot(root), expected);
}
