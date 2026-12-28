#![expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should fail the test"
)]

use std::fs;
use std::process::{Command, Output};

use tempfile::TempDir;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_desilt-cli"))
}

fn check(source: &str) -> Output {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("winapp2.ini");
    fs::write(&path, source).unwrap();
    cli().args(["rules", "check"]).arg(&path).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn well_formed_file_is_summarised() {
    let output = check(
        r"[First *]
LangSecRef=3021
Detect=HKCU\Software\First
FileKey1=%Temp%\First|*.tmp;*.log|RECURSE
FileKey2=%Temp%\First\Logs|*.*|REMOVESELF
ExcludeKey1=FILE|%Temp%\First\|keep.log

[Second *]
Section=Games
DetectFile=%AppData%\Second
RegKey1=HKCU\Software\Second|Recent
",
    );

    let expected = "\
entries                 2
rules loaded            2
  junk                  0
  personal              0
  unsorted              2
entries left out        0
detections              2
file targets            2
registry targets        1
exclusions              1
";
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), expected);
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn entry_that_is_left_out_is_explained() {
    let output = check(
        r"[Good *]
DetectFile=%AppData%\Good
FileKey1=%Temp%\Good|*.tmp

[Broken *]
FileKey1=%Temp%\Broken
",
    );

    let expected = "\
entries                 2
rules loaded            1
  junk                  0
  personal              0
  unsorted              1
entries left out        1
detections              1
file targets            1
registry targets        0
exclusions              0

problems:
  line 6 [Broken]: `FileKey1=%Temp%\\Broken`: expected `directory|masks`, optionally followed by `|RECURSE` or `|REMOVESELF`
";
    assert!(output.status.success());
    assert_eq!(text(&output.stdout), expected);
}

#[test]
fn program_calls_itself_desilt_cli() {
    let version = cli().arg("--version").output().unwrap();
    let help = cli().arg("--help").output().unwrap();

    let expected = format!("desilt-cli {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(text(&version.stdout), expected);
    let name = format!(
        "Usage: desilt-cli{} <COMMAND>",
        std::env::consts::EXE_SUFFIX
    );
    assert!(text(&help.stdout).contains(&name));
}

#[test]
fn missing_file_is_an_error() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("absent.ini");

    let output = cli().args(["rules", "check"]).arg(&path).output().unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert!(text(&output.stderr).contains("cannot read rule file"));
    assert!(text(&output.stderr).contains("absent.ini"));
}

#[test]
fn cleanerml_check_reports_skipped_actions_and_fails_when_none_can_run() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("rules.XML");
    let check = |source: &str| {
        fs::write(&path, source).unwrap();
        cli().args(["rules", "check"]).arg(&path).output().unwrap()
    };
    let good = check(
        r#"<cleaner id="Editor"><running type="pathname">~/Editor/lock</running><option id="Cache">
        <action command="delete" search="walk.files" path="~/Editor/Cache"/>
        <action command="delete" search="walk.all" path="~/Editor" regex="tmp$"/>
    </option></cleaner>"#,
    );
    assert!(good.status.success());
    let report = text(&good.stdout);
    assert!(report.contains("Editor Cache (targets: 1)"), "{report}");
    assert!(report.contains("Close Editor before cleaning"), "{report}");
    assert!(
        report.contains("line 3 [Editor Cache]") && report.contains("regex"),
        "{report}"
    );
    let unsupported = check(r#"<cleaner id="Other" os="unknown"/>"#);
    assert_eq!(unsupported.status.code(), Some(1));
    let report = text(&unsupported.stdout);
    assert!(
        report.contains("rules loaded: 0") && report.contains("operating system"),
        "{report}"
    );
}

#[test]
fn cleanerml_duplicate_names_stop_check_and_scan_before_an_override() {
    let tree = TempDir::new().unwrap();
    let xml = tree.path().join("editor.xml");
    let ini = tree.path().join("base.ini");
    fs::write(
        &ini,
        "[Editor Cache *]\nDetectFile=%Home%/Base\nFileKey1=%Home%/Base|*\n",
    )
    .unwrap();
    let source = r#"<cleaner id="Editor">
        <option id="Other"><action command="delete" search="file" path="~/Editor/a"/></option>
        <option id="first"><label>Cache</label>
            <action command="delete" search="walk.files" path="~/Editor/Cache"/>
        </option>
        <option id="second"><label>cache</label>
            <action command="delete" search="walk.files" path="~/Editor/Archive"/>
        </option></cleaner>"#;
    fs::write(&xml, source).unwrap();
    let check = || cli().args(["rules", "check"]).arg(&xml).output().unwrap();
    let result = check();
    assert_eq!(result.status.code(), Some(1));
    let report = text(&result.stdout);
    assert!(
        report.contains("rules loaded: 0")
            && report.contains("line 6")
            && report.contains("more than one rule"),
        "{report}"
    );
    let scan = cli()
        .args(["scan", "--rules"])
        .arg(&ini)
        .arg("--own-rules")
        .arg(&xml)
        .args(["--rule", "Editor Cache"])
        .env("HOME", tree.path())
        .env("USERPROFILE", tree.path())
        .output()
        .unwrap();
    assert_eq!(scan.status.code(), Some(1));
    assert!(text(&scan.stderr).contains("more than one rule"));
    assert_eq!(text(&scan.stdout), "");
    fs::write(
        &xml,
        source.replace(
            "path=\"~/Editor/Archive\"",
            "path=\"~/Editor/Archive\" os=\"other\"",
        ),
    )
    .unwrap();
    let result = check();
    assert!(result.status.success() && text(&result.stdout).contains("rules loaded: 2"));
}
