//! An entry that is not understood completely is left out and reported as a [`Diagnostic`].

use std::collections::HashMap;
use std::fmt;

use crate::rule::{
    Category, Detection, DeveloperFilter, Exclusion, FileMask, FileTarget, Recursion,
    RegistryTarget, Rule, ValueError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseOutcome<T = Rule> {
    pub rules: Vec<T>,
    pub diagnostics: Vec<Diagnostic>,
    pub entry_count: usize,
}

impl<T> ParseOutcome<T> {
    #[must_use]
    pub fn skipped_entries(&self) -> usize {
        self.entry_count.saturating_sub(self.rules.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub entry: Option<String>,
    pub problem: Problem,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "line {}", self.line)?;
        if let Some(entry) = &self.entry {
            write!(formatter, " [{entry}]")?;
        }
        write!(formatter, ": {}", self.problem)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("`{0}` is not a comment, an entry header or a `key=value` pair")]
    UnrecognizedLine(String),
    #[error("`{0}` is not a well formed `[name]` entry header")]
    MalformedHeader(String),
    #[error("key `{0}` comes before the first entry header")]
    KeyOutsideEntry(String),
    #[error("key `{0}` is not known")]
    UnknownKey(String),
    #[error("key `{0}` is not supported yet")]
    UnsupportedKey(String),
    #[error("key `{0}` sets something an earlier key of the entry already set")]
    RepeatedKey(String),
    #[error("key `{0}` breaks the numbering of its kind, which has to go 1, 2, 3 without gaps")]
    OutOfSequence(String),
    #[error("`{key}={value}`: {reason}")]
    InvalidValue {
        key: String,
        value: String,
        reason: InvalidValue,
    },
    #[error("the entry has no `FileKey` and no `RegKey`")]
    NoTargets,
    #[error("the entry has no `Detect` and no `DetectFile`")]
    NoDetections,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidValue {
    #[error("expected `directory|masks`, optionally followed by `|RECURSE` or `|REMOVESELF`")]
    FileKeyShape,
    #[error("a flag follows the directory with no masks in between")]
    FlagWithoutMasks,
    #[error("the flag is neither `RECURSE` nor `REMOVESELF`")]
    UnknownFlag,
    #[error("expected `key` or `key|value name`")]
    RegKeyShape,
    #[error("the registry value name is empty")]
    EmptyValueName,
    #[error("expected `FILE|directory|name`, `PATH|directory|masks` or `REG|key`")]
    ExcludeKeyShape,
    #[error("expected a whole number")]
    NotANumber,
    #[error("expected `True` or `False`")]
    NotABoolean,
    #[error("unknown Developer filter")]
    UnknownFilter,
    #[error(transparent)]
    Value(#[from] ValueError),
}

#[must_use]
pub fn parse(source: &str) -> ParseOutcome {
    parse_with(source, std::convert::identity)
}

/// Apply the same validation while retaining only the parts each consumer needs.
#[must_use]
pub fn parse_with<T>(source: &str, keep: impl FnMut(Rule) -> T) -> ParseOutcome<T> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut parser = Parser {
        keep,
        rules: Vec::new(),
        diagnostics: Vec::new(),
        entry_count: 0,
        current: None,
    };
    for (index, line) in source.lines().enumerate() {
        parser.feed(index + 1, line.trim());
    }
    parser.finish()
}

struct Parser<T, F> {
    keep: F,
    rules: Vec<T>,
    diagnostics: Vec<Diagnostic>,
    entry_count: usize,
    current: Option<Entry>,
}

impl<T, F: FnMut(Rule) -> T> Parser<T, F> {
    fn feed(&mut self, line: usize, text: &str) {
        if text.is_empty() || text.starts_with(';') {
            return;
        }
        if text.starts_with('[') {
            self.open_entry(line, text);
        } else if let Some((key, value)) = text.split_once('=') {
            self.assign(line, key.trim_end(), value.trim_start());
        } else {
            self.reject(line, Problem::UnrecognizedLine(text.to_owned()));
        }
    }

    fn open_entry(&mut self, line: usize, header: &str) {
        self.close_entry();
        self.entry_count += 1;
        let name = header
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .map(|inner| inner.trim().trim_end_matches('*').trim_end())
            .filter(|name| !name.is_empty());
        if let Some(name) = name {
            self.current = Some(Entry::new(line, name));
        } else {
            self.reject(line, Problem::MalformedHeader(header.to_owned()));
            let mut entry = Entry::new(line, header);
            entry.rejected = true;
            self.current = Some(entry);
        }
    }

    fn assign(&mut self, line: usize, key: &str, value: &str) {
        let Some(entry) = self.current.as_mut() else {
            self.reject(line, Problem::KeyOutsideEntry(key.to_owned()));
            return;
        };
        if let Err(problem) = entry.assign(key, value) {
            self.reject(line, problem);
        }
    }

    fn reject(&mut self, line: usize, problem: Problem) {
        let entry = self.current.as_mut().map(|entry| {
            entry.rejected = true;
            entry.rule.name.clone()
        });
        self.diagnostics.push(Diagnostic {
            line,
            entry,
            problem,
        });
    }

    fn close_entry(&mut self) {
        let Some(entry) = self.current.take() else {
            return;
        };
        if entry.rejected {
            return;
        }
        let rule = entry.rule;
        let problem = if rule.file_targets.is_empty() && rule.registry_targets.is_empty() {
            Problem::NoTargets
        } else if rule.detections.is_empty() {
            Problem::NoDetections
        } else {
            self.rules.push((self.keep)(rule));
            return;
        };
        self.diagnostics.push(Diagnostic {
            line: entry.header_line,
            entry: Some(rule.name),
            problem,
        });
    }

    fn finish(mut self) -> ParseOutcome<T> {
        self.close_entry();
        ParseOutcome {
            rules: self.rules,
            diagnostics: self.diagnostics,
            entry_count: self.entry_count,
        }
    }
}

struct Entry {
    header_line: usize,
    rejected: bool,
    last_numbers: HashMap<Key, Option<u32>>,
    rule: Rule,
}

impl Entry {
    fn new(header_line: usize, name: &str) -> Self {
        Self {
            header_line,
            rejected: false,
            last_numbers: HashMap::new(),
            rule: Rule::new(name),
        }
    }

    fn assign(&mut self, raw_key: &str, value: &str) -> Result<(), Problem> {
        let (key, number) =
            Key::classify(raw_key).ok_or_else(|| Problem::UnknownKey(raw_key.to_owned()))?;
        if key.is_repeatable() && !self.continues_numbering(key, number) {
            return Err(Problem::OutOfSequence(raw_key.to_owned()));
        }
        let invalid = |reason| Problem::InvalidValue {
            key: raw_key.to_owned(),
            value: value.to_owned(),
            reason,
        };
        let repeated = || Problem::RepeatedKey(raw_key.to_owned());
        let rule = &mut self.rule;
        match key {
            Key::File => rule.file_targets.push(file_target(value).map_err(invalid)?),
            Key::Registry => rule
                .registry_targets
                .push(registry_target(value).map_err(invalid)?),
            Key::Exclude => rule.exclusions.push(exclusion(value).map_err(invalid)?),
            Key::Detect => rule
                .detections
                .push(registry_detection(value).map_err(invalid)?),
            Key::DetectFile => rule
                .detections
                .push(path_detection(value).map_err(invalid)?),
            Key::LangSecRef => {
                let code = value
                    .parse()
                    .map_err(|_| invalid(InvalidValue::NotANumber))?;
                set_once(&mut rule.category, Category::LangSecRef(code)).ok_or_else(repeated)?;
            }
            Key::Section => {
                set_once(&mut rule.category, Category::Section(value.to_owned()))
                    .ok_or_else(repeated)?;
            }
            Key::Warning => set_once(&mut rule.warning, value.to_owned()).ok_or_else(repeated)?,
            Key::Filter => {
                let filter =
                    developer_filter(value).ok_or_else(|| invalid(InvalidValue::UnknownFilter))?;
                set_once(&mut rule.developer_filter, filter).ok_or_else(repeated)?;
            }
            Key::Default => {
                if !value.eq_ignore_ascii_case("true") && !value.eq_ignore_ascii_case("false") {
                    return Err(invalid(InvalidValue::NotABoolean));
                }
            }
            Key::Unsupported => return Err(Problem::UnsupportedKey(raw_key.to_owned())),
        }
        Ok(())
    }

    fn continues_numbering(&mut self, key: Key, number: Option<u32>) -> bool {
        let accepted = match (self.last_numbers.get(&key), number) {
            (None, None) => key.may_be_unnumbered(),
            (None, Some(1)) => true,
            (Some(Some(last)), Some(next)) => last.checked_add(1) == Some(next),
            _ => false,
        };
        self.last_numbers.insert(key, number);
        accepted
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    File,
    Registry,
    Exclude,
    Detect,
    DetectFile,
    LangSecRef,
    Section,
    Warning,
    Filter,
    Default,
    Unsupported,
}

impl Key {
    fn classify(raw: &str) -> Option<(Self, Option<u32>)> {
        let base = raw.trim_end_matches(|character: char| character.is_ascii_digit());
        let digits = &raw[base.len()..];
        let key = match base.to_ascii_lowercase().as_str() {
            "filekey" => Self::File,
            "regkey" => Self::Registry,
            "excludekey" => Self::Exclude,
            "detect" => Self::Detect,
            "detectfile" => Self::DetectFile,
            "langsecref" => Self::LangSecRef,
            "section" => Self::Section,
            "warning" => Self::Warning,
            "desiltfilter" => Self::Filter,
            "default" => Self::Default,
            "detectos" | "specialdetect" => Self::Unsupported,
            _ => return None,
        };
        if digits.is_empty() {
            return Some((key, None));
        }
        let number = digits.parse().ok()?;
        key.is_repeatable().then_some((key, Some(number)))
    }

    fn is_repeatable(self) -> bool {
        matches!(
            self,
            Self::File | Self::Registry | Self::Exclude | Self::Detect | Self::DetectFile
        )
    }

    fn may_be_unnumbered(self) -> bool {
        matches!(self, Self::Detect | Self::DetectFile)
    }
}

fn set_once<T>(slot: &mut Option<T>, value: T) -> Option<()> {
    if slot.is_some() {
        return None;
    }
    *slot = Some(value);
    Some(())
}

fn developer_filter(value: &str) -> Option<DeveloperFilter> {
    Some(match value {
        "CargoArchive" => DeveloperFilter::CargoArchive,
        "GoBuild" => DeveloperFilter::GoBuild,
        "GradleLog" => DeveloperFilter::GradleLog,
        "IdeCache" => DeveloperFilter::IdeCache,
        "IdeLog" => DeveloperFilter::IdeLog,
        "IdeTemp" => DeveloperFilter::IdeTemp,
        "NpmCache" => DeveloperFilter::NpmCache,
        "NpmLog" => DeveloperFilter::NpmLog,
        "CodeLog" => DeveloperFilter::CodeLog,
        "Nuget" => DeveloperFilter::Nuget,
        "Rustup" => DeveloperFilter::Rustup,
        "Project" => DeveloperFilter::Project,
        "Npx" => DeveloperFilter::Npx,
        "PipHttp" => DeveloperFilter::PipHttp,
        "Sccache" => DeveloperFilter::Sccache,
        "Vcpkg" => DeveloperFilter::Vcpkg,
        "YarnClassic" => DeveloperFilter::YarnClassic,
        _ => return None,
    })
}

fn file_target(value: &str) -> Result<FileTarget, InvalidValue> {
    let segments: Vec<&str> = value.split('|').collect();
    let (directory, masks, recursion) = match segments.as_slice() {
        [_, flag] if recursion_flag(flag).is_ok() => return Err(InvalidValue::FlagWithoutMasks),
        [directory, masks] => (directory, masks, Recursion::Flat),
        [directory, masks, flag] => (directory, masks, recursion_flag(flag)?),
        _ => return Err(InvalidValue::FileKeyShape),
    };
    Ok(FileTarget {
        directory: directory.parse()?,
        masks: file_masks(masks)?,
        recursion,
    })
}

fn recursion_flag(flag: &str) -> Result<Recursion, InvalidValue> {
    if flag.eq_ignore_ascii_case("RECURSE") {
        Ok(Recursion::Recurse)
    } else if flag.eq_ignore_ascii_case("REMOVESELF") {
        Ok(Recursion::RemoveSelf)
    } else {
        Err(InvalidValue::UnknownFlag)
    }
}

fn file_masks(value: &str) -> Result<Vec<FileMask>, ValueError> {
    value.split(';').map(str::parse).collect()
}

fn registry_target(value: &str) -> Result<RegistryTarget, InvalidValue> {
    let segments: Vec<&str> = value.split('|').collect();
    match segments.as_slice() {
        [key] => Ok(RegistryTarget {
            key: key.parse()?,
            value: None,
        }),
        [_, ""] => Err(InvalidValue::EmptyValueName),
        [key, name] => Ok(RegistryTarget {
            key: key.parse()?,
            value: Some((*name).to_owned()),
        }),
        _ => Err(InvalidValue::RegKeyShape),
    }
}

fn exclusion(value: &str) -> Result<Exclusion, InvalidValue> {
    let segments: Vec<&str> = value.split('|').collect();
    match segments.as_slice() {
        ["FILE", directory, name] => Ok(Exclusion::File {
            directory: directory.parse()?,
            name: name.parse()?,
        }),
        ["PATH", directory, masks] => Ok(Exclusion::Path {
            directory: directory.parse()?,
            masks: file_masks(masks)?,
        }),
        ["REG", key] => Ok(Exclusion::Registry(key.parse()?)),
        _ => Err(InvalidValue::ExcludeKeyShape),
    }
}

fn registry_detection(value: &str) -> Result<Detection, InvalidValue> {
    Ok(Detection::RegistryKey(value.parse()?))
}

fn path_detection(value: &str) -> Result<Detection, InvalidValue> {
    Ok(Detection::Path(value.parse()?))
}

/// The edition a rule file says it is in the comments it opens with: `; Version: 260915`.
#[must_use]
pub fn version(source: &str) -> Option<&str> {
    let opening = source.lines().map(str::trim_start);
    let comments = opening.take_while(|line| line.starts_with(';') || line.is_empty());
    let mut versions = comments.filter_map(|line| {
        let said = line.trim_start_matches([';', ' ']);
        said.strip_prefix("Version:")
    });
    versions
        .next()
        .map(str::trim)
        .filter(|version| !version.is_empty())
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::base::Base;
    use crate::rule::{Origin, PathTemplate, RegistryKey};

    const HEADER: &str = "[Entry *]\nDetectFile=%AppData%\\Entry";

    fn path(raw: &str) -> PathTemplate {
        raw.parse().unwrap()
    }

    fn mask(raw: &str) -> FileMask {
        raw.parse().unwrap()
    }

    fn registry_key(raw: &str) -> RegistryKey {
        raw.parse().unwrap()
    }

    fn flat_target(directory: &str, file_mask: &str) -> FileTarget {
        FileTarget {
            directory: path(directory),
            masks: vec![mask(file_mask)],
            recursion: Recursion::Flat,
        }
    }

    fn rule_with_one_target(name: &str, detected_by: &str, directory: &str) -> Rule {
        Rule {
            detections: vec![Detection::Path(path(detected_by))],
            file_targets: vec![flat_target(directory, "*.tmp")],
            ..Rule::new(name)
        }
    }

    fn single_rule(source: &str) -> Rule {
        let outcome = parse(source);
        assert_eq!(outcome.diagnostics, []);
        let [rule] = outcome.rules.try_into().unwrap();
        rule
    }

    fn single_problem(source: &str) -> Problem {
        let outcome = parse(source);
        assert_eq!(outcome.rules, []);
        let [diagnostic] = outcome.diagnostics.try_into().unwrap();
        diagnostic.problem
    }

    #[test]
    fn empty_source_yields_nothing() {
        let outcome = parse("");

        assert_eq!(outcome.rules, []);
        assert_eq!(outcome.diagnostics, []);
        assert_eq!(outcome.entry_count, 0);
        assert_eq!(outcome.skipped_entries(), 0);
    }

    #[test]
    fn skipped_entries_never_goes_below_zero() {
        let outcome = ParseOutcome {
            rules: vec![Rule::new("Stray")],
            diagnostics: vec![],
            entry_count: 0,
        };

        assert_eq!(outcome.skipped_entries(), 0);
    }

    #[test]
    fn complete_entry_becomes_a_rule() {
        let rule = single_rule(
            r"[Example App *]
LangSecRef=3021
Detect=HKCU\Software\Example
DetectFile=%AppData%\Example
Warning=Removes saved sessions.
FileKey1=%AppData%\Example\Cache|*.tmp;*.log|RECURSE
RegKey1=HKCU\Software\Example\Recent
ExcludeKey1=FILE|%AppData%\Example\Cache\|keep.log
",
        );

        let expected = Rule {
            name: "Example App".to_owned(),
            category: Some(Category::LangSecRef(3021)),
            detections: vec![
                Detection::RegistryKey(registry_key(r"HKCU\Software\Example")),
                Detection::Path(path(r"%AppData%\Example")),
            ],
            warning: Some("Removes saved sessions.".to_owned()),
            developer_filter: None,
            format: crate::rule::RuleFormat::Ini,
            file_targets: vec![FileTarget {
                directory: path(r"%AppData%\Example\Cache"),
                masks: vec![mask("*.tmp"), mask("*.log")],
                recursion: Recursion::Recurse,
            }],
            registry_targets: vec![RegistryTarget {
                key: registry_key(r"HKCU\Software\Example\Recent"),
                value: None,
            }],
            exclusions: vec![Exclusion::File {
                directory: path(r"%AppData%\Example\Cache\"),
                name: mask("keep.log"),
            }],
            origin: Origin::Base(Base::Winapp2),
        };
        assert_eq!(rule, expected);
    }

    #[rstest]
    #[case::no_flag(r"FileKey1=%Temp%|*.tmp", Recursion::Flat)]
    #[case::recurse(r"FileKey1=%Temp%|*.tmp|RECURSE", Recursion::Recurse)]
    #[case::remove_self(r"FileKey1=%Temp%|*.tmp|REMOVESELF", Recursion::RemoveSelf)]
    #[case::mixed_case_flag(r"FileKey1=%Temp%|*.tmp|Recurse", Recursion::Recurse)]
    #[case::mixed_case_remove_self(r"FileKey1=%Temp%|*.tmp|RemoveSelf", Recursion::RemoveSelf)]
    fn file_key_flag_sets_the_recursion(#[case] line: &str, #[case] recursion: Recursion) {
        let rule = single_rule(&format!("{HEADER}\n{line}"));

        let expected = FileTarget {
            directory: path("%Temp%"),
            masks: vec![mask("*.tmp")],
            recursion,
        };
        assert_eq!(rule.file_targets, [expected]);
    }

    #[test]
    fn reg_key_with_a_value_name_targets_that_value_only() {
        let rule = single_rule(&format!(
            "{HEADER}\nRegKey1=HKCU\\Software\\Example|Recent Files"
        ));

        let expected = RegistryTarget {
            key: registry_key(r"HKCU\Software\Example"),
            value: Some("Recent Files".to_owned()),
        };
        assert_eq!(rule.registry_targets, [expected]);
    }

    #[test]
    fn section_names_the_category() {
        let rule = single_rule(&format!("{HEADER}\nSection=Games\nFileKey1=%Temp%|*.tmp"));

        assert_eq!(rule.category, Some(Category::Section("Games".to_owned())));
    }

    #[test]
    fn every_repeatable_key_keeps_file_order() {
        let rule = single_rule(
            r"[Entry *]
Detect1=HKCU\Software\First
Detect2=HKLM\Software\Second
DetectFile1=%AppData%\Third
DetectFile2=%AppData%\Fourth
FileKey1=%Temp%\First|*.tmp
FileKey2=%Temp%\Second|*.tmp
FileKey3=%Temp%\Third|*.tmp
RegKey1=HKCU\Software\First
RegKey2=HKCU\Software\Second
ExcludeKey1=FILE|%Temp%\First\|keep.log
ExcludeKey2=PATH|%Temp%\Second\|*.db;*.ini
ExcludeKey3=REG|HKCU\Software\Kept
",
        );

        let expected = Rule {
            detections: vec![
                Detection::RegistryKey(registry_key(r"HKCU\Software\First")),
                Detection::RegistryKey(registry_key(r"HKLM\Software\Second")),
                Detection::Path(path(r"%AppData%\Third")),
                Detection::Path(path(r"%AppData%\Fourth")),
            ],
            file_targets: vec![
                flat_target(r"%Temp%\First", "*.tmp"),
                flat_target(r"%Temp%\Second", "*.tmp"),
                flat_target(r"%Temp%\Third", "*.tmp"),
            ],
            registry_targets: vec![
                RegistryTarget {
                    key: registry_key(r"HKCU\Software\First"),
                    value: None,
                },
                RegistryTarget {
                    key: registry_key(r"HKCU\Software\Second"),
                    value: None,
                },
            ],
            exclusions: vec![
                Exclusion::File {
                    directory: path(r"%Temp%\First\"),
                    name: mask("keep.log"),
                },
                Exclusion::Path {
                    directory: path(r"%Temp%\Second\"),
                    masks: vec![mask("*.db"), mask("*.ini")],
                },
                Exclusion::Registry(registry_key(r"HKCU\Software\Kept")),
            ],
            ..Rule::new("Entry")
        };
        assert_eq!(rule, expected);
    }

    #[test]
    fn single_detect_keys_may_go_without_a_number() {
        let rule = single_rule(
            "[Entry *]\nDetect=HKCU\\Software\\Entry\nDetectFile=%AppData%\\Entry\nFileKey1=%Temp%|*.tmp",
        );

        let expected = [
            Detection::RegistryKey(registry_key(r"HKCU\Software\Entry")),
            Detection::Path(path(r"%AppData%\Entry")),
        ];
        assert_eq!(rule.detections, expected);
    }

    #[test]
    fn comments_blank_lines_indentation_and_default_key_change_nothing() {
        let plain = single_rule(&format!("{HEADER}\nFileKey1=%Temp%|*.tmp\n"));
        let noisy = single_rule(
            "\u{feff}; header comment\r\n\r\n  [Entry *]  \r\n; inner comment\r\nDefault=False\r\n\r\n\tDetectFile = %AppData%\\Entry\r\nFileKey1 = %Temp%|*.tmp\r\n",
        );

        assert_eq!(
            noisy,
            rule_with_one_target("Entry", r"%AppData%\Entry", "%Temp%")
        );
        assert_eq!(noisy, plain);
    }

    #[rstest]
    #[case::star_after_space("[Named *]")]
    #[case::star_without_space("[Named*]")]
    #[case::no_star("[Named]")]
    #[case::spaces_inside_the_brackets("[  Named *  ]")]
    fn entry_name_drops_the_trailing_star(#[case] header: &str) {
        let rule = single_rule(&format!(
            "{header}\nDetectFile=%AppData%\\Entry\nFileKey1=%Temp%|*.tmp"
        ));

        assert_eq!(rule.name, "Named");
    }

    #[test]
    fn key_names_ignore_letter_case() {
        let rule = single_rule(
            "[Entry *]\ndetectfile=%AppData%\\Entry\nfilekey1=%Temp%|*.tmp\nLANGSECREF=3025\ndefault=TRUE",
        );

        let expected = Rule {
            category: Some(Category::LangSecRef(3025)),
            ..rule_with_one_target("Entry", r"%AppData%\Entry", "%Temp%")
        };
        assert_eq!(rule, expected);
    }

    #[rstest]
    #[case::file_key_without_masks(r"FileKey1=%Temp%", InvalidValue::FileKeyShape)]
    #[case::unknown_filter("DesiltFilter=Future", InvalidValue::UnknownFilter)]
    #[case::file_key_with_four_parts(
        r"FileKey1=%Temp%|*.*|*.*|RECURSE",
        InvalidValue::FileKeyShape
    )]
    #[case::flag_in_place_of_masks(r"FileKey1=%Temp%|REMOVESELF", InvalidValue::FlagWithoutMasks)]
    #[case::lowercase_flag_in_place_of_masks(
        r"FileKey1=%Temp%|recurse",
        InvalidValue::FlagWithoutMasks
    )]
    #[case::misspelled_flag(r"FileKey1=%Temp%|*.tmp|RECURS", InvalidValue::UnknownFlag)]
    #[case::trailing_mask_separator(r"FileKey1=%Temp%|*.tmp;", ValueError::EmptyMask.into())]
    #[case::directory_in_mask(r"FileKey1=%Temp%|sub\*.tmp", ValueError::MaskWithSeparator.into())]
    #[case::unclosed_variable(r"FileKey1=%Temp\Logs|*.tmp", ValueError::UnterminatedVariable.into())]
    #[case::empty_directory(r"FileKey1=|*.tmp", ValueError::EmptyPath.into())]
    #[case::control_character_in_mask("FileKey1=%Temp%|bad\0name", ValueError::ControlCharacter.into())]
    #[case::control_character_in_directory("FileKey1=%Temp%\\a\0b|*.tmp", ValueError::ControlCharacter.into())]
    #[case::empty_value_name(r"RegKey1=HKCU\Software\Example|", InvalidValue::EmptyValueName)]
    #[case::reg_key_with_three_parts(
        r"RegKey1=HKCU\Software\Example|a|b",
        InvalidValue::RegKeyShape
    )]
    #[case::whole_hive_target(r"RegKey1=HKCU", ValueError::MissingSubkey.into())]
    #[case::whole_hive_target_with_value(r"RegKey1=HKLM\|Name", ValueError::MissingSubkey.into())]
    #[case::unknown_hive(r"RegKey1=HKXX\Software", ValueError::UnknownHive.into())]
    #[case::legacy_two_part_exclusion(
        r"ExcludeKey1=FILE|%Temp%\keep.log",
        InvalidValue::ExcludeKeyShape
    )]
    #[case::unknown_exclusion_kind(r"ExcludeKey1=DIR|%Temp%\|*.log", InvalidValue::ExcludeKeyShape)]
    #[case::lowercase_exclusion_kind(
        r"ExcludeKey1=file|%Temp%\|keep.log",
        InvalidValue::ExcludeKeyShape
    )]
    #[case::exclusion_of_a_whole_hive(r"ExcludeKey1=REG|HKCU", ValueError::MissingSubkey.into())]
    #[case::exclusion_without_masks(r"ExcludeKey1=PATH|%Temp%\|", ValueError::EmptyMask.into())]
    #[case::exclusion_file_in_broken_path(r"ExcludeKey1=FILE|%Temp\|keep.log", ValueError::UnterminatedVariable.into())]
    #[case::exclusion_file_without_name(r"ExcludeKey1=FILE|%Temp%\|", ValueError::EmptyMask.into())]
    #[case::exclusion_path_in_broken_path(r"ExcludeKey1=PATH|%Temp\|*.log", ValueError::UnterminatedVariable.into())]
    #[case::detect_of_a_whole_hive(r"Detect=HKCU", ValueError::MissingSubkey.into())]
    #[case::detect_of_a_registry_value(r"Detect=HKLM\Software\Example|Value", ValueError::PipeInRegistryPath.into())]
    #[case::detect_file_with_pipe(r"DetectFile=%WinDir%|SIGVERIF.TXT", ValueError::ForbiddenPathCharacter.into())]
    #[case::lang_sec_ref_as_text(r"LangSecRef=Games", InvalidValue::NotANumber)]
    #[case::default_as_text(r"Default=Maybe", InvalidValue::NotABoolean)]
    #[case::default_empty(r"Default=", InvalidValue::NotABoolean)]
    fn broken_value_leaves_the_entry_out(#[case] line: &str, #[case] reason: InvalidValue) {
        let (key, value) = line.split_once('=').unwrap();

        let problem = single_problem(&format!("[Entry *]\n{line}"));

        let expected = Problem::InvalidValue {
            key: key.to_owned(),
            value: value.to_owned(),
            reason,
        };
        assert_eq!(problem, expected);
    }

    #[rstest]
    #[case::unknown_key("Bogus=1", Problem::UnknownKey("Bogus".to_owned()))]
    #[case::number_on_a_single_use_key("Section2=Games", Problem::UnknownKey("Section2".to_owned()))]
    #[case::key_made_of_digits("123=x", Problem::UnknownKey("123".to_owned()))]
    #[case::number_too_large_to_read("FileKey99999999999=%Temp%|*.tmp", Problem::UnknownKey("FileKey99999999999".to_owned()))]
    #[case::detect_os("DetectOS=6.1|", Problem::UnsupportedKey("DetectOS".to_owned()))]
    #[case::special_detect("SpecialDetect=DET_CHROME", Problem::UnsupportedKey("SpecialDetect".to_owned()))]
    #[case::no_equals_sign("just some text", Problem::UnrecognizedLine("just some text".to_owned()))]
    #[case::file_key_without_number("FileKey=%Temp%|*.tmp", Problem::OutOfSequence("FileKey".to_owned()))]
    #[case::reg_key_without_number("RegKey=HKCU\\Software\\Entry", Problem::OutOfSequence("RegKey".to_owned()))]
    #[case::exclude_key_without_number("ExcludeKey=REG|HKCU\\Software\\Entry", Problem::OutOfSequence("ExcludeKey".to_owned()))]
    #[case::numbering_starts_at_two("FileKey2=%Temp%|*.tmp", Problem::OutOfSequence("FileKey2".to_owned()))]
    #[case::numbering_starts_at_zero("FileKey0=%Temp%|*.tmp", Problem::OutOfSequence("FileKey0".to_owned()))]
    fn broken_line_leaves_the_entry_out(#[case] line: &str, #[case] expected: Problem) {
        let problem = single_problem(&format!("[Entry *]\n{line}"));

        assert_eq!(problem, expected);
    }

    #[rstest]
    #[case::gap("FileKey1=%Temp%|*.tmp\nFileKey3=%Temp%|*.log", "FileKey3")]
    #[case::same_number_twice("FileKey1=%Temp%|*.tmp\nFileKey1=%Temp%|*.log", "FileKey1")]
    #[case::going_backwards(
        "RegKey1=HKCU\\Software\\A\nRegKey2=HKCU\\Software\\B\nRegKey1=HKCU\\Software\\C",
        "RegKey1"
    )]
    #[case::second_unnumbered_detect(
        "Detect=HKCU\\Software\\A\nDetect=HKCU\\Software\\B",
        "Detect"
    )]
    #[case::number_after_unnumbered(
        "DetectFile=%AppData%\\A\nDetectFile2=%AppData%\\B",
        "DetectFile2"
    )]
    #[case::unnumbered_after_number(
        "DetectFile1=%AppData%\\A\nDetectFile=%AppData%\\B",
        "DetectFile"
    )]
    fn numbering_that_does_not_go_up_by_one_leaves_the_entry_out(
        #[case] lines: &str,
        #[case] offending_key: &str,
    ) {
        let problem = single_problem(&format!("[Entry *]\n{lines}"));

        assert_eq!(problem, Problem::OutOfSequence(offending_key.to_owned()));
    }

    #[test]
    fn each_kind_of_key_is_numbered_on_its_own() {
        let rule = single_rule(
            "[Entry *]\nDetectFile1=%AppData%\\Entry\nFileKey1=%Temp%|*.tmp\nRegKey1=HKCU\\Software\\Entry\nDetect1=HKCU\\Software\\Entry\nFileKey2=%Temp%|*.log",
        );

        assert_eq!(rule.file_targets.len(), 2);
        assert_eq!(rule.registry_targets.len(), 1);
        assert_eq!(rule.detections.len(), 2);
    }

    #[rstest]
    #[case::two_category_keys("LangSecRef=3021\nSection=Games", "Section")]
    #[case::same_category_key_twice("LangSecRef=3021\nLangSecRef=3022", "LangSecRef")]
    #[case::two_warnings("Warning=First.\nWarning=Second.", "Warning")]
    fn second_value_for_a_single_use_slot_leaves_the_entry_out(
        #[case] lines: &str,
        #[case] repeated_key: &str,
    ) {
        let problem = single_problem(&format!("[Entry *]\n{lines}"));

        assert_eq!(problem, Problem::RepeatedKey(repeated_key.to_owned()));
    }

    #[rstest]
    #[case::nothing_to_remove("DetectFile=%AppData%\\Entry\nLangSecRef=3021", Problem::NoTargets)]
    #[case::nothing_at_all("LangSecRef=3021", Problem::NoTargets)]
    #[case::file_target_without_detection("FileKey1=%Temp%|*.tmp", Problem::NoDetections)]
    #[case::registry_target_without_detection(
        "RegKey1=HKCU\\Software\\Entry",
        Problem::NoDetections
    )]
    fn incomplete_entry_is_left_out(#[case] lines: &str, #[case] problem: Problem) {
        let outcome = parse(&format!("; comment\n[Entry *]\n{lines}"));

        let expected = Diagnostic {
            line: 2,
            entry: Some("Entry".to_owned()),
            problem,
        };
        assert_eq!(outcome.rules, []);
        assert_eq!(outcome.diagnostics, [expected]);
        assert_eq!(outcome.skipped_entries(), 1);
    }

    #[test]
    fn lines_before_the_first_header_are_reported_without_an_entry() {
        let outcome = parse(&format!(
            "FileKey1=%Temp%\\Stray|*.tmp\nstray text\n{HEADER}\nFileKey1=%Temp%|*.tmp"
        ));

        let expected = [
            Diagnostic {
                line: 1,
                entry: None,
                problem: Problem::KeyOutsideEntry("FileKey1".to_owned()),
            },
            Diagnostic {
                line: 2,
                entry: None,
                problem: Problem::UnrecognizedLine("stray text".to_owned()),
            },
        ];
        assert_eq!(outcome.diagnostics, expected);
        assert_eq!(
            outcome.rules,
            [rule_with_one_target("Entry", r"%AppData%\Entry", "%Temp%")]
        );
        assert_eq!(outcome.skipped_entries(), 0);
    }

    #[rstest]
    #[case::bracket_never_closed("[Broken")]
    #[case::name_is_only_a_star("[ * ]")]
    #[case::empty_name("[]")]
    fn keys_under_a_malformed_header_join_no_other_entry(#[case] header: &str) {
        let outcome = parse(&format!(
            r"[First *]
DetectFile=%AppData%\First
FileKey1=%Temp%\First|*.tmp
{header}
DetectFile2=%AppData%\Leaked
FileKey2=%SystemDrive%\Leaked|*.*|REMOVESELF
RegKey1=HKCU\Software\Leaked
ExcludeKey1=REG|HKCU\Software\Leaked
Warning=Leaked.
Section=Leaked
[Last *]
DetectFile=%AppData%\Last
FileKey1=%Temp%\Last|*.tmp
"
        ));

        let expected_diagnostics = [
            Diagnostic {
                line: 4,
                entry: None,
                problem: Problem::MalformedHeader(header.to_owned()),
            },
            Diagnostic {
                line: 5,
                entry: Some(header.to_owned()),
                problem: Problem::OutOfSequence("DetectFile2".to_owned()),
            },
            Diagnostic {
                line: 6,
                entry: Some(header.to_owned()),
                problem: Problem::OutOfSequence("FileKey2".to_owned()),
            },
        ];
        let expected_rules = [
            rule_with_one_target("First", r"%AppData%\First", r"%Temp%\First"),
            rule_with_one_target("Last", r"%AppData%\Last", r"%Temp%\Last"),
        ];
        assert_eq!(outcome.rules, expected_rules);
        assert_eq!(outcome.diagnostics, expected_diagnostics);
        assert_eq!(outcome.entry_count, 3);
        assert_eq!(outcome.skipped_entries(), 1);
    }

    #[test]
    fn broken_entry_reports_every_broken_line_and_changes_no_neighbour() {
        let outcome = parse(
            r"[First *]
DetectFile=%AppData%\First
FileKey1=%Temp%\First|*.tmp

[Broken *]
DetectFile=%AppData%\Leaked
FileKey1=%Temp%\Broken
RegKey1=HKCU
FileKey2=%SystemDrive%\Leaked|*.*|REMOVESELF
RegKey2=HKCU\Software\Leaked
ExcludeKey1=REG|HKCU\Software\Leaked
Warning=Leaked.
Section=Leaked

[Last *]
DetectFile=%AppData%\Last
FileKey1=%Temp%\Last|*.tmp
",
        );

        let expected_diagnostics = [
            Diagnostic {
                line: 7,
                entry: Some("Broken".to_owned()),
                problem: Problem::InvalidValue {
                    key: "FileKey1".to_owned(),
                    value: r"%Temp%\Broken".to_owned(),
                    reason: InvalidValue::FileKeyShape,
                },
            },
            Diagnostic {
                line: 8,
                entry: Some("Broken".to_owned()),
                problem: Problem::InvalidValue {
                    key: "RegKey1".to_owned(),
                    value: "HKCU".to_owned(),
                    reason: ValueError::MissingSubkey.into(),
                },
            },
        ];
        let expected_rules = [
            rule_with_one_target("First", r"%AppData%\First", r"%Temp%\First"),
            rule_with_one_target("Last", r"%AppData%\Last", r"%Temp%\Last"),
        ];
        assert_eq!(outcome.diagnostics, expected_diagnostics);
        assert_eq!(outcome.rules, expected_rules);
        assert_eq!(outcome.entry_count, 3);
        assert_eq!(outcome.skipped_entries(), 1);
    }

    #[test]
    fn diagnostic_text_names_the_line_the_entry_and_the_problem() {
        let inside = Diagnostic {
            line: 7,
            entry: Some("Entry".to_owned()),
            problem: Problem::InvalidValue {
                key: "RegKey1".to_owned(),
                value: "HKCU".to_owned(),
                reason: ValueError::MissingSubkey.into(),
            },
        };
        let outside = Diagnostic {
            line: 1,
            entry: None,
            problem: Problem::KeyOutsideEntry("FileKey1".to_owned()),
        };

        assert_eq!(
            inside.to_string(),
            "line 7 [Entry]: `RegKey1=HKCU`: the registry path names a whole hive, not a key inside it"
        );
        assert_eq!(
            outside.to_string(),
            "line 1: key `FileKey1` comes before the first entry header"
        );
    }

    #[test]
    fn edition_is_read_from_the_comments_a_rule_file_opens_with() {
        let upstream = "; Version: 260915\r\n; # of entries: 4,068\r\n;\r\n[Rule *]\r\n";
        let lower_down = ";   Version:  v1 \n\n; About\n[Rule *]\n";
        let after_a_rule = "; About\n[Rule *]\n; Version: 7\n";

        assert_eq!(version(upstream), Some("260915"));
        assert_eq!(version(lower_down), Some("v1"));
        assert_eq!(version(after_a_rule), None);
        assert_eq!(version("; Version:\n"), None);
        assert_eq!(version(""), None);
    }
}
