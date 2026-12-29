//! What becomes of a `CleanerML` file: the rules of its options and what was left out.

use rstest::rstest;

use super::*;
#[cfg(windows)]
use crate::environment::Environment;
#[cfg(windows)]
use crate::registry::SystemRegistry;
#[cfg(windows)]
use crate::scan::Scanner;
#[cfg(windows)]
use crate::testing::Tree;

const EDITOR: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<cleaner id="editor" os="windows">
  <label>Editor</label>
  <description>Text editor</description>
  <running type="exe">editor.exe</running>
  <running type="exe" os="linux">editor</running>
  <running type="pathname">~/.config/editor/lock</running>
  <var name="profile">
    <value os="windows">%AppData%\Editor</value>
    <value os="windows">$LocalAppData/Editor/</value>
    <value os="linux">~/.config/editor</value>
  </var>
  <option id="cache">
    <label>Cache</label>
    <description>Delete the cache</description>
    <action command="delete" search="walk.files" path="$$profile$$/Cache/"/>
    <action command="delete" search="walk.top" path="~/EditorTemp"/>
    <action command="delete" search="glob" path="${Temp}\editor-*.log" type="f"/>
    <action command="delete" search="file" path="${Temp}\editor.pid"/>
    <action command="delete" search="walk.all" path="/var/cache" os="linux"/>
  </option>
  <option id="history">
    <label>History</label>
    <warning>Forgets what you opened.</warning>
    <action command="delete" search="file" path="$$profile$$\history.db"/>
    <action command="sqlite.vacuum" search="file" path="$$profile$$\places.sqlite"/>
    <action command="delete" search="walk.files" path="$$profile$$\Logs" regex="\.log$"/>
  </option>
  <option id="recent">
    <label>Recent</label>
    <action command="winreg" path="HKCU\Software\Editor\Recent"/>
  </option>
  <option id="unix" os="!windows">
    <label>Trash</label>
    <action command="delete" search="walk.all" path="~/.trash"/>
  </option>
</cleaner>
"#;

fn windows(source: &str) -> Read {
    parse_for(source, Platform::Windows)
}

fn target(directory: &str, mask: &str, recursion: Recursion) -> FileTarget {
    let mut directory: PathTemplate = directory.parse().unwrap();
    directory.syntax = Syntax::Glob;
    let mut mask: FileMask = mask.parse().unwrap();
    if recursion == Recursion::Flat && Wildcard::is_pattern(mask.as_str()) {
        mask.syntax = Syntax::Glob;
    }
    FileTarget {
        directory,
        masks: vec![mask],
        recursion,
    }
}

/// A cleaner for Windows with one option of these actions.
fn cleaner(inside: &str) -> String {
    format!("<cleaner id=\"c\"><label>C</label>{inside}</cleaner>")
}

fn option(actions: &str) -> String {
    cleaner(&format!(
        "<option id=\"o\"><label>O</label>{actions}</option>"
    ))
}

/// Why the one action of an option was left out.
fn refusal(action: &str) -> String {
    let read = windows(&option(action));
    assert_eq!((read.rules.len(), read.left_out.len()), (0, 2), "{read:?}");
    assert_eq!(read.left_out[1].why, Why::NothingToDo);
    read.left_out[0].why.to_string()
}

#[test]
fn options_become_rules_named_after_the_cleaner_with_the_actions_that_delete_files() {
    let read = windows(EDITOR);

    let names: Vec<&str> = read.rules.iter().map(|rule| rule.name.as_str()).collect();
    assert_eq!(names, ["Editor Cache", "Editor History"]);
    let cache = [
        target(r"%AppData%\Editor\Cache", "*", Recursion::Recurse),
        target(r"%LocalAppData%\Editor\Cache", "*", Recursion::Recurse),
        target(r"%UserProfile%\EditorTemp", "*", Recursion::RemoveSelf),
        target("%Temp%", "editor-*.log", Recursion::Flat),
        target("%Temp%", "editor.pid", Recursion::Flat),
    ];
    assert_eq!(read.rules[0].file_targets, cache);
    let history = [
        target(r"%AppData%\Editor", "history.db", Recursion::Flat),
        target(r"%LocalAppData%\Editor", "history.db", Recursion::Flat),
    ];
    assert_eq!(read.rules[1].file_targets, history);
    let closed = "Close Editor and related processes including editor.exe before cleaning (running status not verified)";
    assert_eq!(read.rules[0].warning.as_deref(), Some(closed));
    let warned = format!("Forgets what you opened.\n{closed}");
    assert_eq!(read.rules[1].warning.as_deref(), Some(warned.as_str()));
    let detected: Vec<Detection> = history
        .iter()
        .map(|target| Detection::Path(target.directory.clone()))
        .collect();
    assert_eq!(read.rules[1].detections, detected);
    assert_eq!(read.rules[0].detections.len(), 4);
}

#[test]
fn what_is_left_out_is_told_with_its_line_and_the_rule_it_belongs_to() {
    let read = windows(EDITOR);

    let told: Vec<String> = read.left_out.iter().map(ToString::to_string).collect();
    let vacuum = "line 26 [Editor History]: the command `sqlite.vacuum` is not one this program \
                  carries out, only `delete` is";
    let regex = "line 27 [Editor History]: the action narrows what it deletes with `regex`, \
                 which this program cannot follow";
    let winreg = "line 31 [Editor Recent]: the command `winreg` is not one this program \
                  carries out, only `delete` is";
    let nothing = "line 29 [Editor Recent]: none of its actions is one this program carries out";
    assert_eq!(told, [vacuum, regex, winreg, nothing]);
}

#[rstest]
#[case::no_xml("<cleaner", "line 1 [file]: the file is not XML: ")]
#[case::another_root(
    "<rules/>",
    "line 1 [cleaner]: the file does not open with a `cleaner`"
)]
#[case::another_system(
    "<cleaner id=\"trash\" os=\"linux\"/>",
    "line 1 [trash]: the cleaner does not support this operating system"
)]
fn file_that_is_no_cleaner_for_windows_gives_no_rule_and_says_why(
    #[case] source: &str,
    #[case] told: &str,
) {
    let read = windows(source);

    assert_eq!((read.rules.len(), read.left_out.len()), (0, 1));
    let said = read.left_out[0].to_string();
    assert!(said.starts_with(told), "{said}");
    assert!(read.left_out[0].why.is_of_the_file());
    assert!(!Why::NothingToDo.is_of_the_file());
}

#[rstest]
#[case::windows("windows", true)]
#[case::another("linux", false)]
#[case::not_windows("!windows", false)]
#[case::not_another("!linux", true)]
#[case::one_of_several("linux, Windows", true)]
#[case::none_of_several("linux,darwin", false)]
#[case::not_any_of_several("!linux, !darwin", true)]
#[case::named_and_denied("windows, !windows", false)]
fn systems_an_element_names_say_whether_it_is_for_windows(#[case] os: &str, #[case] is: bool) {
    let action = "<action command=\"delete\" search=\"walk.files\" path=\"C:\\T\"/>";
    let source = cleaner(&format!("<option id=\"o\" os=\"{os}\">{action}</option>"));

    let read = windows(&source);

    assert_eq!(read.rules.len(), usize::from(is), "{os}");
    assert_eq!(read.left_out.is_empty(), is);
}

#[rstest]
#[case::another_search(
    r#"<action command="delete" search="deep" path="C:\T"/>"#,
    "the search `deep` is not one this program carries out"
)]
#[case::no_search(
    r#"<action command="delete" path="C:\T"/>"#,
    "the search `` is not one this program carries out"
)]
#[case::no_command(
    r#"<action search="file" path="C:\T\a"/>"#,
    "the command `` is not one"
)]
#[case::only_directories(
    r#"<action command="delete" search="walk.all" path="C:\T" type="d"/>"#,
    "the action narrows what it deletes with `type`"
)]
#[case::names_that_do_not_fit(
    r#"<action command="delete" search="walk.files" path="C:\T" nregex="keep"/>"#,
    "the action narrows what it deletes with `nregex`"
)]
#[case::whole_paths_that_fit(
    r#"<action command="delete" search="walk.files" path="C:\T" wholeregex="x"/>"#,
    "the action narrows what it deletes with `wholeregex`"
)]
#[case::whole_paths_that_do_not_fit(
    r#"<action command="delete" search="walk.files" path="C:\T" nwholeregex="x"/>"#,
    "the action narrows what it deletes with `nwholeregex`"
)]
#[case::no_path(
    r#"<action command="delete" search="file"/>"#,
    "the action has no path"
)]
#[case::a_file_without_a_directory(
    r#"<action command="delete" search="file" path="lonely.txt"/>"#,
    "the path `lonely.txt` names no file in a directory"
)]
#[case::a_file_with_a_wildcard(
    r#"<action command="delete" search="file" path="C:\T\*.log"/>"#,
    r"a single file is asked for by a name with a wildcard, `C:\T\*.log`"
)]
#[case::a_set_in_brackets(
    r#"<action command="delete" search="glob" path="C:\T\log[0-9].txt"/>"#,
    r"the pattern `C:\T\log[0-9].txt` has a set of characters in brackets"
)]
#[case::a_variable_that_is_not_set(
    r#"<action command="delete" search="walk.files" path="$$nowhere$$\T"/>"#,
    "the variable `nowhere` is not defined for this operating system"
)]
#[case::a_variable_that_is_not_closed(
    r#"<action command="delete" search="walk.files" path="C:\T$$open"/>"#,
    r"a variable of the path `C:\T$$open` is not closed with `$$`"
)]
#[case::a_built_in_variable_that_is_not_closed(
    r#"<action command="delete" search="walk.files" path="C:\T\$$ProgramFiles"/>"#,
    "is not closed with `$$`"
)]
#[case::a_file_that_ends_as_a_directory_does(
    r#"<action command="delete" search="file" path="C:\T\keep.txt\"/>"#,
    r"the path `C:\T\keep.txt\` ends as a directory does where a file is asked for"
)]
#[case::a_pattern_that_ends_as_a_directory_does(
    r#"<action command="delete" search="glob" path="C:\T\*/"/>"#,
    "ends as a directory does where a file is asked for"
)]
#[case::a_path_no_rule_can_hold(
    r#"<action command="delete" search="walk.files" path="C:\T&lt;\x"/>"#,
    r"the path `C:\T<\x` cannot be used: "
)]
#[case::a_name_no_rule_can_hold(
    r#"<action command="delete" search="file" path="C:\T\a&#9;b"/>"#,
    "cannot be used: "
)]
fn action_that_cannot_be_followed_whole_is_left_out_and_says_why(
    #[case] action: &str,
    #[case] told: &str,
) {
    let said = refusal(action);

    assert!(said.contains(told), "{said}");
}

#[test]
fn unknown_variable_attributes_and_glob_filenames_do_not_widen_a_file_action() {
    let source = cleaner(
        r#"
        <running type="exe">editor.exe</running>
        <running type="exe">editor.exe</running>
        <var name="bad"><value regex="foo">C:\Cache</value></var>
        <var name="mask"><value search="glob">*.log</value></var>
        <option id="logs">
          <action command="delete" search="file" path="$$bad$$\a.log"/>
          <action command="delete" search="file" path="C:\Cache\$$mask$$"/>
          <action command="delete" search="file" path="C:\Cache\editor.log"/>
        </option>"#,
    );
    let read = windows(&source);
    assert_eq!(read.left_out[0].why, Why::Variable("bad".into()));
    assert_eq!(
        read.left_out[1].why,
        Why::WildcardInAFile(r"C:\Cache\*.log".into())
    );
    assert_eq!(read.left_out.len(), 2);
    let [rule]: [_; 1] = read.rules.try_into().unwrap();
    assert_eq!(rule.file_targets.len(), 1);
    assert_eq!(
        rule.warning.as_deref(),
        Some("Close editor.exe before cleaning (running status not verified)")
    );
}

#[test]
fn variable_of_several_values_stands_for_each_and_one_that_is_looked_up_for_none() {
    let vars = r#"<var name="a"><value>C:\A1</value><value>C:\A2</value></var>
                  <var name="b"><value search="glob">B*</value><value os="linux">x</value></var>
                  <var name="looked_up"><value search="winreg" path="HKCU\X" name="Y"/></var>
                  <var name="elsewhere"><value os="linux">/opt</value></var>
                  <option id="o"><label>O</label>
                    <action command="delete" search="walk.files" path="$$a$$\$$b$$\Cache"/>
                    <action command="delete" search="walk.files" path="$$ProgramFiles$$\P"/>
                    <action command="delete" search="file" path="$$CommonProgramFiles$$\P\a.tmp"/>
                    <action command="delete" search="walk.files" path="$$looked_up$$\T"/>
                    <action command="delete" search="walk.files" path="$$elsewhere$$\T"/>
                  </option>"#;

    let read = windows(&cleaner(vars));

    let directories: Vec<&str> = read.rules[0]
        .file_targets
        .iter()
        .map(|target| target.directory.as_str())
        .collect();
    let expected = [
        r"C:\A1\B*\Cache",
        r"C:\A2\B*\Cache",
        r"%ProgramFiles%\P",
        r"%CommonProgramFiles%\P",
    ];
    assert_eq!(directories, expected);
    let whys: Vec<&Why> = read.left_out.iter().map(|left| &left.why).collect();
    let unset = |name: &str| Why::Variable(name.to_owned());
    assert_eq!(whys, [&unset("looked_up"), &unset("elsewhere")]);
}

#[test]
#[cfg(windows)]
fn glob_matches_each_component_and_a_literal_file_cannot_expand_to_several_paths() {
    let tree = Tree::new();
    let intended = tree.file(r"One.dir\normal.log", 1);
    let hidden = tree.file(r"One.dir\.hidden.log", 2);
    let readme = tree.file(r"One.dir\README", 3);
    let other = tree.file(r"Other\normal.log", 4);
    let hidden_folder = tree.file(r".folder\normal.log", 5);
    let actions = r#"<action command="delete" search="glob" path="$$ProgramFiles$$\*.*\*.*"/>
                     <action command="delete" search="file" path="$$CommonProgramFiles$$\*\normal.log"/>"#;
    let read = windows(&option(actions));
    assert!(matches!(
        read.left_out.as_slice(),
        [LeftOut {
            why: Why::WildcardInAFile(_),
            ..
        }]
    ));
    let root = tree.root.to_str().unwrap();
    let environment = Environment::default()
        .with("ProgramFiles", [root, root])
        .with("CommonProgramFiles", [root]);
    let scanner = Scanner::new(environment, SystemRegistry).identifying();
    let rule = &read.rules[0];
    assert!(scanner.applies(rule));
    let listed = scanner.scan(rule);
    assert_eq!(listed.problems, []);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed.file(0).unwrap().path(), intended);
    assert_eq!(scanner.clean(rule).len(), 1);
    assert!(!intended.exists());
    assert!(hidden.exists() && readme.exists() && other.exists() && hidden_folder.exists());

    let dotted = windows(&option(
        r#"<action command="delete" search="glob" path="$$CommonProgramFiles$$\One.dir\.*.log"/>"#,
    ));
    let found = scanner.scan(&dotted.rules[0]);
    assert_eq!(found.problems, []);
    assert_eq!(found.file(0).unwrap().path(), hidden);
}

#[test]
fn directory_goes_with_its_files_only_where_the_action_asks_for_all_of_it() {
    let actions = r#"<action command="delete" search="walk.top" path="C:\Top\"/>
                     <action command="delete" search="walk.top" path="C:\Files" type="f"/>
                     <action command="delete" search="walk.all" path="C:\All"/>
                     <action command="delete" search="walk.files" path="C:\"/>
                     <action command="delete" search="file" path="C:\pagefile.old"/>"#;

    let read = windows(&option(actions));

    let expected = [
        target(r"C:\Top", "*", Recursion::RemoveSelf),
        target(r"C:\Files", "*", Recursion::Recurse),
        target(r"C:\All", "*", Recursion::Recurse),
        target(r"C:\", "*", Recursion::Recurse),
        target(r"C:\", "pagefile.old", Recursion::Flat),
    ];
    assert_eq!(read.rules[0].file_targets, expected);
    assert_eq!((read.left_out, read.rules[0].detections.len()), (vec![], 4));
}

#[test]
fn file_and_rule_past_what_a_cleaner_can_be_are_refused() {
    let var = |name: char| format!("<var name=\"{name}\"><value>1</value><value>2</value></var>");
    let vars: String = ('a'..='f').map(var).collect();
    let path = r"C:\$$a$$\$$b$$\$$c$$\$$d$$\$$e$$\$$f$$";
    let action = format!("<action command=\"delete\" search=\"walk.files\" path=\"{path}\"/>");
    let many = format!(
        "{vars}<option id=\"o\"><label>O</label>{}</option>",
        action.repeat(17)
    );
    let large = format!(
        "<cleaner id=\"c\">{}</cleaner>",
        " ".repeat(4 * 1024 * 1024)
    );
    let crowded = cleaner(&"<var name=\"x\"/>".repeat(100_000));

    let (many, large, crowded) = (windows(&cleaner(&many)), windows(&large), windows(&crowded));

    assert_eq!(many.rules[0].file_targets.len(), 1024);
    let whys: Vec<&Why> = many.left_out.iter().map(|left| &left.why).collect();
    assert_eq!(whys, [&Why::TooManyTargets]);
    let said = "the rule would have more than 1024 targets";
    assert_eq!(many.left_out[0].why.to_string(), said);
    let told = [large, crowded].map(|read| {
        assert_eq!((read.rules.len(), read.left_out.len()), (0, 1));
        assert!(read.left_out[0].why.is_of_the_file());
        read.left_out[0].to_string()
    });
    assert_eq!(
        told[0],
        "line 1 [file]: the file is larger than 4194304 bytes"
    );
    let crowded = &told[1];
    assert!(
        crowded.contains("[file]: the file is not XML: "),
        "{crowded}"
    );
}

#[test]
fn variables_that_stand_for_too_many_paths_are_refused() {
    let var = |name: char| format!("<var name=\"{name}\"><value>1</value><value>2</value></var>");
    let vars: String = ('a'..='g').map(var).collect();
    let path = |names: &str| {
        let parts: Vec<String> = names.chars().map(|name| format!("$${name}$$")).collect();
        parts.join("\\")
    };
    let action = |names: &str| {
        let path = path(names);
        format!("<action command=\"delete\" search=\"walk.files\" path=\"C:\\{path}\"/>")
    };
    let options = format!(
        "<option id=\"six\"><label>Six</label>{}</option>\
         <option id=\"seven\"><label>Seven</label>{}</option>",
        action("abcdef"),
        action("abcdefg")
    );

    let read = windows(&cleaner(&format!("{vars}{options}")));

    assert_eq!(read.rules.len(), 1);
    assert_eq!(read.rules[0].file_targets.len(), 64);
    assert_eq!(read.left_out[0].why, Why::TooManyPaths);
    let said = "the variables of the path stand for more than 64 paths";
    assert_eq!(read.left_out[0].why.to_string(), said);
}

#[rstest]
#[case::the_profile("~", "%UserProfile%")]
#[case::below_the_profile("~/Temp/", r"%UserProfile%\Temp\")]
#[case::a_name_that_begins_with_a_tilde(r"~temp\x", r"~temp\x")]
#[case::a_variable(r"$AppData\T", r"%AppData%\T")]
#[case::a_variable_in_braces(r"C:\${Name}s\T", r"C:\%Name%s\T")]
#[case::a_variable_at_the_end(r"C:\T\$Sub", r"C:\T\%Sub%")]
#[case::a_dollar_that_names_nothing(r"C:\cost$\T", r"C:\cost$\T")]
#[case::as_the_rules_spell_it(r"%LocalAppData%\T", r"%LocalAppData%\T")]
#[case::two_separators_where_parts_meet(r"C:\A/\B//C\", r"C:\A\B\C\")]
#[case::a_share(r"\\server\share\\T", r"\\server\share\T")]
#[case::a_drive(r"C:\", r"C:\")]
#[case::nothing_but_separators("//", r"\\")]
fn path_is_put_into_the_spelling_of_the_rules(#[case] path: &str, #[case] spelled: &str) {
    assert_eq!(paths::windows(path), spelled);
}

#[test]
fn cleaner_and_option_without_a_label_go_by_their_ids_or_by_what_they_are() {
    let action = r#"<action command="delete" search="walk.files" path="C:\T"/>"#;
    let by_ids =
        format!("<cleaner id=\"c\"><option id=\"o\"><label> </label>{action}</option></cleaner>");
    let by_nothing = format!("<cleaner><option>{action}</option></cleaner>");

    let names = [by_ids, by_nothing].map(|source| windows(&source).rules[0].name.clone());

    assert_eq!(names, ["c o", "cleaner option"]);
    assert_eq!(windows(&cleaner("")).rules, []);
}

#[test]
fn unix_options_use_only_applicable_values_actions_and_processes() {
    let source = r#"<cleaner id="App" os="unix">
        <running type="exe" os="linux">editor</running>
        <running type="exe" os="windows">editor.exe</running>
        <var name="base">
            <value os="linux" search="glob">$XDG_CACHE_HOME/editor/Profile *</value>
            <value os="linux">~/.var/app/org.example.App/cache/Default</value>
            <value os="macos">~/Library/Caches/App</value>
            <value os="windows">C:\App</value>
        </var>
        <option id="Cache">
            <action command="delete" search="walk.files" path="$$base$$/Cache"/>
            <action command="delete" search="glob" path="~/.cache/extra/*.bak" os="unix,!linux"/>
            <action command="delete" search="walk.all" path="C:\Wrong" os="windows"/>
        </option>
        <option id="Logs" os="darwin"><action command="delete" search="file" path="~/Library/Logs/App.log"/></option>
        <option id="Other"><action command="winreg" os="windows"/></option>
    </cleaner>"#;
    let linux = parse_for(source, Platform::Linux);
    assert!(linux.left_out.is_empty(), "{linux:?}");
    assert_eq!(linux.rules.len(), 1);
    let rule = &linux.rules[0];
    assert_eq!(rule.name, "App Cache");
    assert_eq!(
        rule.file_targets,
        [
            target("%Cache%/editor/Profile */Cache", "*", Recursion::Recurse),
            target(
                "%Home%/.var/app/org.example.App/cache/Default/Cache",
                "*",
                Recursion::Recurse
            ),
        ]
    );
    assert!(
        rule.warning
            .as_deref()
            .unwrap()
            .starts_with("Close editor before")
    );
    assert_eq!(
        crate::reviewed::scope(rule),
        crate::reviewed::Scope::Explicit
    );
    let mac = parse_for(source, Platform::Mac);
    assert!(mac.left_out.is_empty(), "{mac:?}");
    assert_eq!(mac.rules.len(), 2);
    assert_eq!(mac.rules[0].warning, None);
    assert_eq!(
        mac.rules[0].file_targets,
        [
            target("%Home%/Library/Caches/App/Cache", "*", Recursion::Recurse),
            target("%Home%/.cache/extra", "*.bak", Recursion::Flat),
        ]
    );
    assert_eq!(mac.rules[1].name, "App Logs");
    assert_eq!(windows(source).left_out[0].why, Why::WrongPlatform);
}

#[test]
fn linux_paths_map_only_known_user_directories_and_reject_broad_or_filtered_actions() {
    let source = option(
        r#"
        <action command="delete" search="file" path="${HOME}/.cache/Editor/index"/>
        <action command="delete" search="walk.top" path="$HOME/app/tmp/" type="f"/>
        <action command="delete" search="glob" path="${XDG_CONFIG_HOME}/Code//Cache/*.tmp"/>
        <action command="delete" search="walk.all" path="$XDG_DATA_HOME$/Example/cache"/>
        <action command="delete" search="walk.top" path="~/app/tmp" days="30"/>
        <action command="process" path="something"/>
        <action command="delete" search="walk.files" path="~/app"><filter/></action>
    "#,
    );
    let read = parse_for(&source, Platform::Linux);
    assert_eq!(
        read.rules[0].file_targets,
        [
            target("%Home%/.cache/Editor", "index", Recursion::Flat),
            target("%Home%/app/tmp", "*", Recursion::Recurse),
            target("%Config%/Code/Cache", "*.tmp", Recursion::Flat),
            target("%Data%/Example/cache", "*", Recursion::Recurse),
        ]
    );
    assert_eq!(read.left_out.len(), 3);
    assert_eq!(read.left_out[0].why, Why::Filter("days".into()));
    assert_eq!(read.left_out[1].why, Why::Command("process".into()));
    assert_eq!(read.left_out[2].why, Why::Filter("filter".into()));
    for path in [
        "~/",
        "$HOME/*",
        "/etc",
        "/",
        "$XDG_CACHE_HOME/",
        "$HOME/../other",
        "~/dir/./file",
        "~/a/**/b",
        "~other/tmp",
        "$UNKNOWN/x",
        "~/%Temp%/x",
        "~/a/$USER",
        "~/tmp\\other",
        "relative/path",
    ] {
        let action = format!(r#"<action command="delete" search="walk.top" path="{path}"/>"#);
        let skipped = parse_for(&option(&action), Platform::Linux);
        assert!(skipped.rules.is_empty(), "{path}");
        assert_eq!(skipped.left_out[0].why, Why::UnsupportedPath(path.into()));
    }
}

#[test]
fn unsupported_value_or_path_cannot_leave_part_of_a_multi_value_action() {
    let source = cleaner(
        r#"<var name="cache"><value>~/ok</value><value>/system</value></var>
        <var name="logs"><value>~/logs</value><value search="winreg">~/other</value></var>
        <option id="one">
            <action command="delete" search="walk.all" path="$$cache$$/files"/>
            <action command="delete" search="walk.all" path="$$logs$$/files"/>
        </option>"#,
    );
    let read = parse_for(&source, Platform::Linux);
    assert_eq!(read.rules, []);
    assert_eq!(
        read.left_out[0].why,
        Why::UnsupportedPath("/system/files".into())
    );
    assert_eq!(read.left_out[1].why, Why::Variable("logs".into()));
    assert_eq!(read.left_out[2].why, Why::NothingToDo);
}

#[test]
fn glob_variables_must_occupy_whole_path_components() {
    let source = cleaner(
        r#"<var name="p"><value search="glob">Profile *</value><value>Default</value></var>
        <option id="cache">
            <action command="delete" search="walk.files" path="~/Editor/$$p$$-copy/Cache"/>
            <action command="delete" search="walk.files" path="~/Editor/old-$$p$$/Cache"/>
            <action command="delete" search="walk.files" path="~/Editor/$$p$$$$p$$/Cache"/>
            <action command="delete" search="walk.files" path="~/Editor/$$p$$/Cache"/>
        </option>"#,
    );
    for platform in [Platform::Linux, Platform::Mac, Platform::Windows] {
        let read = parse_for(&source, platform);
        assert_eq!(read.rules.len(), 1);
        let expected = if platform == Platform::Windows {
            [
                r"%UserProfile%\Editor\Profile *\Cache",
                r"%UserProfile%\Editor\Default\Cache",
            ]
        } else {
            [
                "%Home%/Editor/Profile */Cache",
                "%Home%/Editor/Default/Cache",
            ]
        };
        assert_eq!(
            read.rules[0].file_targets,
            expected.map(|folder| target(folder, "*", Recursion::Recurse)),
            "{platform:?}"
        );
        assert_eq!(read.left_out.len(), 3);
        assert!(
            read.left_out
                .iter()
                .all(|left| left.why.to_string().contains("whole path component"))
        );
    }
}

#[test]
fn windows_builtin_variables_reject_conflicting_declarations() {
    for name in ["ProgramFiles", "CommonProgramFiles"] {
        for value in [
            r#"<value search="winreg">C:\Demo</value>"#,
            r"<value>C:\Demo</value>",
        ] {
            let xml = cleaner(&format!(
                r#"<var name="{name}">{value}</var>
                <option id="cache">
                    <action command="delete" search="file" path="$${name}$$/Demo/index"/>
                    <action command="delete" search="file" path="${name}/Demo/index"/>
                    <action command="delete" search="file" path="${{{name}}}/Demo/index"/>
                    <action command="delete" search="file" path="%{name}%/Demo/index"/>
                    <action command="delete" search="file" path="~/Editor/cache"/>
                </option>"#
            ));
            let read = windows(&xml);
            assert_eq!(
                read.rules[0].file_targets,
                [target(r"%UserProfile%\Editor", "cache", Recursion::Flat)]
            );
            assert_eq!(read.left_out.len(), 4);
            assert!(
                read.left_out
                    .iter()
                    .all(|left| matches!(&left.why, Why::Reserved(conflict) if conflict == name))
            );
        }
    }
}

#[test]
fn whitespace_in_a_variable_cannot_select_the_trimmed_directory() {
    let xml = cleaner(
        r#"<var name="folder"><value>~/Editor/Cache </value></var>
        <option id="cache">
            <action command="delete" search="walk.files" path="$$folder$$"/>
            <action command="delete" search="file" path="$$folder$$/index"/>
        </option>"#,
    );
    for platform in [Platform::Linux, Platform::Mac] {
        let parsed = parse_for(&xml, platform);
        assert_eq!(parsed.left_out, []);
        assert_eq!(
            parsed.rules[0].file_targets,
            [
                target("%Home%/Editor/Cache ", "*", Recursion::Recurse),
                target("%Home%/Editor/Cache ", "index", Recursion::Flat),
            ]
        );
    }
    let windows = windows(&xml);
    assert_eq!(windows.rules, []);
    assert_eq!(windows.left_out.len(), 3);
}

#[test]
fn duplicate_options_are_checked_after_platform_filtering() {
    let source = r#"<cleaner id="Editor">
        <running type="pathname">~/Editor/lock</running>
        <option id="Cache"><action command="delete" search="walk.files" path="~/Editor/Cache"/></option>
        <option id="cache"><action command="delete" search="walk.files" path="~/Editor/Other" os="linux"/></option>
    </cleaner>"#;
    let linux = parse_for(source, Platform::Linux);
    assert_eq!(linux.rules, []);
    assert_eq!(
        linux.left_out,
        [LeftOut {
            line: 4,
            part: "Editor".to_owned(),
            why: Why::Duplicate("Editor cache".to_owned()),
        }]
    );
    let mac = parse_for(source, Platform::Mac);
    assert_eq!(mac.left_out, []);
    assert_eq!(mac.rules.len(), 1);
    assert_eq!(
        mac.rules[0].warning.as_deref(),
        Some("Close Editor before cleaning (running status not verified)")
    );
}
