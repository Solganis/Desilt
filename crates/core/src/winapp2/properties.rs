//! Properties of the parser: entries that are written out come back, and no text makes it fail.

use proptest::prelude::*;

use super::parse;
use crate::base::Base;
use crate::rule::{
    Category, Detection, Exclusion, FileMask, FileTarget, Hive, Origin, PathTemplate, Recursion,
    RegistryKey, RegistryTarget, Rule,
};

const NAME: &str = "[A-Za-z0-9\u{e9}\u{416}\u{65e5}]([A-Za-z0-9\u{e9}\u{416}\u{65e5} _.()&+=;\\[\\]-]{0,16}[A-Za-z0-9\u{e9}\u{416}\u{65e5})])?";
const TEXT: &str = "[A-Za-z0-9\u{e9}\u{416}\u{65e5}]([A-Za-z0-9\u{e9}\u{416}\u{65e5} =;,.'()\\[\\]%|-]{0,24}[A-Za-z0-9\u{e9}\u{416}\u{65e5}.])?";
const PATH: &str = "[A-Za-z%\u{e9}\u{416}\u{65e5}]([A-Za-z0-9\u{e9}\u{416}\u{65e5} %*?._:\\\\-]{0,18}[A-Za-z0-9\u{e9}\u{416}\u{65e5}%*\\\\])?";
const MASK: &str = "[A-Za-z0-9\u{e9}\u{416}\u{65e5}*?._-]([A-Za-z0-9\u{e9}\u{416}\u{65e5}*?._ -]{0,6}[A-Za-z0-9\u{e9}\u{416}\u{65e5}*?._-])?";
const SUBKEY: &str = "[A-Za-z0-9\u{e9}\u{416}\u{65e5}]([A-Za-z0-9\u{e9}\u{416}\u{65e5} ._{}\\\\-]{0,18}[A-Za-z0-9\u{e9}\u{416}\u{65e5}}])?";
const VALUE_NAME: &str = "[A-Za-z0-9\u{e9}\u{416}\u{65e5}]([A-Za-z0-9\u{e9}\u{416}\u{65e5} ._;=-]{0,10}[A-Za-z0-9\u{e9}\u{416}\u{65e5}])?";
const FLAGS: [&str; 2] = ["RECURSE", "REMOVESELF"];

/// What the parsers of the values give is held against the text they were given, so that
/// writer and parser cannot agree on a value that neither kept as it was.
fn path() -> impl Strategy<Value = PathTemplate> {
    PATH.prop_filter_map("a `%` is left open", |raw| {
        let path: PathTemplate = raw.parse().ok()?;
        assert_eq!(path.as_str(), raw);
        Some(path)
    })
}

/// One in ten spells a flag, which is a mask like any other wherever a mask is looked for.
fn mask() -> impl Strategy<Value = FileMask> {
    let raw = prop_oneof![9 => MASK, 1 => "RECURSE|removeself|Recurse"];
    raw.prop_map(|raw| {
        let mask: FileMask = raw.parse().unwrap();
        assert_eq!(mask.as_str(), raw);
        mask
    })
}

fn masks() -> impl Strategy<Value = Vec<FileMask>> {
    prop::collection::vec(mask(), 1..4)
}

fn key() -> impl Strategy<Value = RegistryKey> {
    let hive = prop::sample::select(vec![
        ("HKCR", Hive::ClassesRoot),
        ("HKCU", Hive::CurrentUser),
        ("HKLM", Hive::LocalMachine),
        ("HKU", Hive::Users),
        ("hkcu", Hive::CurrentUser),
        ("Hklm", Hive::LocalMachine),
    ]);
    (hive, SUBKEY).prop_map(|((spelled, hive), subkey)| {
        let key: RegistryKey = format!("{spelled}\\{subkey}").parse().unwrap();
        assert_eq!((key.hive(), key.subkey()), (hive, subkey.as_str()));
        key
    })
}

fn file_target() -> impl Strategy<Value = FileTarget> {
    let recursion = prop::sample::select(vec![
        Recursion::Flat,
        Recursion::Recurse,
        Recursion::RemoveSelf,
    ]);
    let parts = (path(), masks(), recursion);
    // One mask that spells a flag, with no flag after it, is read as the flag by design.
    let parts = parts.prop_filter("reads as a flag", |(_, masks, recursion)| {
        let spells_a_flag = |mask: &FileMask| {
            let mut flags = FLAGS.iter();
            flags.any(|flag| mask.as_str().eq_ignore_ascii_case(flag))
        };
        *recursion != Recursion::Flat || masks.len() > 1 || !masks.iter().any(spells_a_flag)
    });
    parts.prop_map(|(directory, masks, recursion)| FileTarget {
        directory,
        masks,
        recursion,
    })
}

fn registry_target() -> impl Strategy<Value = RegistryTarget> {
    (key(), prop::option::of(VALUE_NAME)).prop_map(|(key, value)| RegistryTarget { key, value })
}

fn exclusion() -> impl Strategy<Value = Exclusion> {
    prop_oneof![
        (path(), mask()).prop_map(|(directory, name)| Exclusion::File { directory, name }),
        (path(), masks()).prop_map(|(directory, masks)| Exclusion::Path { directory, masks }),
        key().prop_map(Exclusion::Registry),
    ]
}

fn rule() -> impl Strategy<Value = Rule> {
    let category = prop_oneof![
        any::<u32>().prop_map(Category::LangSecRef),
        TEXT.prop_map(Category::Section),
    ];
    let detection = prop_oneof![
        key().prop_map(Detection::RegistryKey),
        path().prop_map(Detection::Path),
    ];
    let parts = (
        NAME,
        prop::option::of(category),
        prop::collection::vec(detection, 1..4),
        prop::option::of(TEXT),
        prop::collection::vec(file_target(), 0..4),
        prop::collection::vec(registry_target(), 0..3),
        prop::collection::vec(exclusion(), 0..3),
    );
    let parts = parts.prop_filter("an entry needs a target", |parts| {
        !parts.4.is_empty() || !parts.5.is_empty()
    });
    parts.prop_map(
        |(name, category, detections, warning, file_targets, registry_targets, exclusions)| Rule {
            name,
            category,
            detections,
            warning,
            developer_filter: None,
            format: crate::rule::RuleFormat::Ini,
            file_targets,
            registry_targets,
            exclusions,
            origin: Origin::Base(Base::Winapp2),
        },
    )
}

fn key_text(key: &RegistryKey) -> String {
    let hive = match key.hive() {
        Hive::ClassesRoot => "HKCR",
        Hive::CurrentUser => "HKCU",
        Hive::LocalMachine => "HKLM",
        Hive::Users => "HKU",
    };
    format!("{hive}\\{}", key.subkey())
}

fn masks_text(masks: &[FileMask]) -> String {
    let masks: Vec<&str> = masks.iter().map(FileMask::as_str).collect();
    masks.join(";")
}

/// The entry in the syntax of Winapp2, its keys numbered from one.
fn written(rule: &Rule) -> String {
    let mut lines = vec![format!("[{}]", rule.name)];
    lines.extend(rule.category.iter().map(|category| match category {
        Category::LangSecRef(code) => format!("LangSecRef={code}"),
        Category::Section(section) => format!("Section={section}"),
    }));
    let (mut keys, mut paths) = (0, 0);
    lines.extend(rule.detections.iter().map(|detection| match detection {
        Detection::RegistryKey(key) => {
            keys += 1;
            format!("Detect{keys}={}", key_text(key))
        }
        Detection::Path(path) => {
            paths += 1;
            format!("DetectFile{paths}={}", path.as_str())
        }
    }));
    lines.extend(
        rule.warning
            .iter()
            .map(|warning| format!("Warning={warning}")),
    );
    lines.extend((1..).zip(&rule.file_targets).map(|(number, target)| {
        let flag = match target.recursion {
            Recursion::Flat => "",
            Recursion::Recurse => "|RECURSE",
            Recursion::RemoveSelf => "|REMOVESELF",
        };
        let (directory, masks) = (target.directory.as_str(), masks_text(&target.masks));
        format!("FileKey{number}={directory}|{masks}{flag}")
    }));
    lines.extend((1..).zip(&rule.registry_targets).map(|(number, target)| {
        let value = target.value.iter().map(|value| format!("|{value}"));
        let value: String = value.collect();
        format!("RegKey{number}={}{value}", key_text(&target.key))
    }));
    lines.extend((1..).zip(&rule.exclusions).map(|(number, exclusion)| {
        let excluded = match exclusion {
            Exclusion::File { directory, name } => {
                format!("FILE|{}|{}", directory.as_str(), name.as_str())
            }
            Exclusion::Path { directory, masks } => {
                format!("PATH|{}|{}", directory.as_str(), masks_text(masks))
            }
            Exclusion::Registry(key) => format!("REG|{}", key_text(key)),
        };
        format!("ExcludeKey{number}={excluded}")
    }));
    lines.join("\n")
}

/// Lines that look like a rule file here and there, among lines of anything.
fn any_text() -> impl Strategy<Value = String> {
    let key = "(FileKey|RegKey|Detect|DetectFile|ExcludeKey|Warning|Default|LangSecRef|Section|\
               DetectOS|Other)[0-9]{0,3} ?= ?[^\\n]{0,24}";
    let line = prop_oneof![
        any::<String>(),
        "\\[[^\\n]{0,12}\\]?",
        key,
        "; ?[^\\n]{0,12}"
    ];
    let ending = prop::sample::select(vec!["\n", "\r\n", "\n\n"]);
    let lines = prop::collection::vec((line, ending), 0..40);
    lines.prop_map(|lines| {
        let lines = lines.into_iter();
        lines.map(|(line, ending)| line + ending).collect()
    })
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 128,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn entries_that_are_written_out_are_read_back_as_they_were(
        rules in prop::collection::vec(rule(), 0..6),
        has_mark in any::<bool>(),
        is_spaced in any::<bool>(),
    ) {
        // A key and its value may stand apart from the sign between them and from the margins.
        let spaced = |line: &str| match line.split_once('=') {
            Some((key, value)) if is_spaced && !line.starts_with('[') => {
                format!("  {key} =\t{value} ")
            }
            _ => line.to_owned(),
        };
        let entries = rules.iter().map(|rule| {
            let lines: Vec<String> = written(rule).lines().map(spaced).collect();
            lines.join("\n")
        });
        let entries: Vec<String> = entries.collect();
        let mark = if has_mark { "\u{feff}; Version: 1\n" } else { "" };
        let source = format!("{mark}{}\n", entries.join("\r\n\r\n"));

        let outcome = parse(&source);

        prop_assert_eq!(&outcome.diagnostics, &[]);
        prop_assert_eq!(outcome.entry_count, rules.len());
        prop_assert_eq!(outcome.rules, rules);
    }

    #[test]
    fn line_that_is_wrong_takes_out_its_own_entry_and_no_other(
        rules in prop::collection::vec(rule(), 1..5),
        place in any::<prop::sample::Index>(),
        wrong in prop::sample::select(vec![
            "Bogus=1",
            "FileKey77=%Temp%|*.tmp",
            "RegKey77=HKCU\\Software\\Any",
            "ExcludeKey77=FILE|%Temp%|a.tmp",
            "Section3=Games",
            "DetectOS=10.0",
            "Default=perhaps",
            "LangSecRef=many",
            "neither a key nor a header",
        ]),
    ) {
        let place = place.index(rules.len());
        let mut entries: Vec<String> = rules.iter().map(written).collect();
        let lines = |entry: &String| entry.lines().count() + 1;
        let line_of_the_wrong: usize = entries[..=place].iter().map(lines).sum();
        entries[place] = format!("{}\n{wrong}", entries[place]);

        let outcome = parse(&entries.join("\n\n"));

        let mut expected = rules.clone();
        let taken_out = expected.remove(place);
        prop_assert_eq!(outcome.entry_count, rules.len());
        prop_assert_eq!(outcome.rules, expected);
        let told = outcome.diagnostics.iter();
        let told: Vec<_> = told.map(|told| (told.line, told.entry.as_deref())).collect();
        prop_assert_eq!(told, [(line_of_the_wrong, Some(taken_out.name.as_str()))]);
    }

    #[test]
    fn any_text_is_read_without_a_failure_and_every_rule_it_gives_is_whole(source in any_text()) {
        let outcome = parse(&source);

        let lines = source.lines().count();
        prop_assert!(outcome.rules.len() <= outcome.entry_count);
        prop_assert_eq!(outcome.skipped_entries(), outcome.entry_count - outcome.rules.len());
        for diagnostic in &outcome.diagnostics {
            prop_assert!((1..=lines).contains(&diagnostic.line), "{diagnostic}");
        }
        for rule in &outcome.rules {
            let has_target = !rule.file_targets.is_empty() || !rule.registry_targets.is_empty();
            prop_assert!(has_target && !rule.detections.is_empty(), "{rule:?}");
            prop_assert!(!rule.name.is_empty() && rule.name == rule.name.trim());
        }
    }
}
