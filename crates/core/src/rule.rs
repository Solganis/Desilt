use std::str::FromStr;

use crate::base::Base;
use crate::wildcard::Syntax;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub category: Option<Category>,
    pub detections: Vec<Detection>,
    pub warning: Option<String>,
    pub developer_filter: Option<DeveloperFilter>,
    pub file_targets: Vec<FileTarget>,
    pub registry_targets: Vec<RegistryTarget>,
    pub exclusions: Vec<Exclusion>,
    pub origin: Origin,
    pub format: RuleFormat,
}

impl Rule {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            category: None,
            detections: Vec::new(),
            warning: None,
            developer_filter: None,
            file_targets: Vec::new(),
            registry_targets: Vec::new(),
            exclusions: Vec::new(),
            origin: Origin::Base(Base::Winapp2),
            format: RuleFormat::Ini,
        }
    }

    #[must_use]
    pub fn is_developer(&self) -> bool {
        self.origin == Origin::Base(Base::Developer) || self.developer_filter.is_some()
    }

    /// Whether a path of the rule has `%name%` in it, whatever the case of its letters.
    #[must_use]
    pub fn names_variable(&self, name: &str) -> bool {
        let named = format!("%{}%", name.to_ascii_lowercase());
        let detections = self
            .detections
            .iter()
            .filter_map(|detection| match detection {
                Detection::Path(template) => Some(template),
                Detection::RegistryKey(_) => None,
            });
        let exclusions = self
            .exclusions
            .iter()
            .filter_map(|exclusion| match exclusion {
                Exclusion::File { directory, .. } | Exclusion::Path { directory, .. } => {
                    Some(directory)
                }
                Exclusion::Registry(_) => None,
            });
        let targets = self.file_targets.iter().map(|target| &target.directory);
        let mut templates = detections.chain(targets).chain(exclusions);
        templates.any(|template| template.as_str().to_ascii_lowercase().contains(&named))
    }
}

/// Extra restrictions for the file targets of a Developer rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeveloperFilter {
    CargoArchive,
    GoBuild,
    GradleLog,
    IdeCache,
    IdeLog,
    IdeTemp,
    NpmCache,
    NpmLog,
    Npx,
    CodeLog,
    Nuget,
    Project,
    Rustup,
    PipHttp,
    Sccache,
    Vcpkg,
    YarnClassic,
}

/// The original format survives user overrides and changes to target matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleFormat {
    Ini,
    CleanerMl,
}

/// Where a rule comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Base(Base),
    /// The file of the user's own rules.
    Own,
    /// The file of the user's own rules, in place of a rule of a base with its name.
    OwnOverBase,
    /// The program itself, see `builtin`.
    BuiltIn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Category {
    LangSecRef(u32),
    Section(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
    RegistryKey(RegistryKey),
    Path(PathTemplate),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTarget {
    pub directory: PathTemplate,
    pub masks: Vec<FileMask>,
    pub recursion: Recursion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recursion {
    Flat,
    Recurse,
    /// Like `Recurse`, and the directory itself goes too.
    RemoveSelf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryTarget {
    pub key: RegistryKey,
    /// `None` removes the whole key.
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exclusion {
    File {
        directory: PathTemplate,
        name: FileMask,
    },
    Path {
        directory: PathTemplate,
        masks: Vec<FileMask>,
    },
    Registry(RegistryKey),
}

/// Still has `%Variable%` references and wildcards in it, so it is not a real path yet.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PathTemplate {
    text: String,
    pub(crate) syntax: Syntax,
}

impl PathTemplate {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl FromStr for PathTemplate {
    type Err = ValueError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.is_empty() {
            return Err(ValueError::EmptyPath);
        }
        if raw.contains(char::is_control) {
            return Err(ValueError::ControlCharacter);
        }
        if raw.contains(['|', '<', '>', '"']) {
            return Err(ValueError::ForbiddenPathCharacter);
        }
        if !raw.matches('%').count().is_multiple_of(2) {
            return Err(ValueError::UnterminatedVariable);
        }
        Ok(Self {
            text: raw.to_owned(),
            syntax: Syntax::Winapp2,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileMask {
    text: String,
    pub(crate) syntax: Syntax,
}

impl FileMask {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl FromStr for FileMask {
    type Err = ValueError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.is_empty() {
            return Err(ValueError::EmptyMask);
        }
        if raw.contains(char::is_control) {
            return Err(ValueError::ControlCharacter);
        }
        if raw.contains(['\\', '/']) {
            return Err(ValueError::MaskWithSeparator);
        }
        Ok(Self {
            text: raw.to_owned(),
            syntax: Syntax::Winapp2,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RegistryKey {
    hive: Hive,
    subkey: String,
}

impl RegistryKey {
    #[must_use]
    pub fn hive(&self) -> Hive {
        self.hive
    }

    #[must_use]
    pub fn subkey(&self) -> &str {
        &self.subkey
    }
}

impl FromStr for RegistryKey {
    type Err = ValueError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.contains(char::is_control) {
            return Err(ValueError::ControlCharacter);
        }
        if raw.contains('|') {
            return Err(ValueError::PipeInRegistryPath);
        }
        let (hive, subkey) = raw.split_once('\\').unwrap_or((raw, ""));
        let hive = hive.parse()?;
        let subkey = subkey.trim_end_matches('\\');
        if subkey.is_empty() {
            return Err(ValueError::MissingSubkey);
        }
        Ok(Self {
            hive,
            subkey: subkey.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hive {
    ClassesRoot,
    CurrentUser,
    LocalMachine,
    Users,
}

impl FromStr for Hive {
    type Err = ValueError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.to_ascii_uppercase().as_str() {
            "HKCR" => Ok(Self::ClassesRoot),
            "HKCU" => Ok(Self::CurrentUser),
            "HKLM" => Ok(Self::LocalMachine),
            "HKU" => Ok(Self::Users),
            _ => Err(ValueError::UnknownHive),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ValueError {
    #[error("the text contains a control character")]
    ControlCharacter,
    #[error("the registry path contains `|`")]
    PipeInRegistryPath,
    #[error("the path is empty")]
    EmptyPath,
    #[error("the path contains one of the characters | < > \"")]
    ForbiddenPathCharacter,
    #[error("the path has a `%` that no second `%` closes")]
    UnterminatedVariable,
    #[error("the file mask is empty")]
    EmptyMask,
    #[error("the file mask contains a path separator")]
    MaskWithSeparator,
    #[error("the registry path does not start with HKCR, HKCU, HKLM or HKU")]
    UnknownHive,
    #[error("the registry path names a whole hive, not a key inside it")]
    MissingSubkey,
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::winapp2;

    #[rstest]
    #[case::in_a_target("FileKey2=%removedsid%\\Cache|*", true)]
    #[case::in_a_detection("DetectFile=C:\\%RemovedSid%", true)]
    #[case::in_an_exclusion_of_a_file("ExcludeKey1=FILE|C:\\%RemovedSid%\\|a.txt", true)]
    #[case::in_an_exclusion_of_a_path("ExcludeKey1=PATH|C:\\%RemovedSid%\\|*.txt", true)]
    #[case::in_no_path("FileKey2=%RemovedSids%\\RemovedSid|*", false)]
    #[case::in_a_key_of_the_registry("ExcludeKey1=REG|HKCU\\Software\\%RemovedSid%", false)]
    fn rule_tells_whether_a_path_of_it_names_a_variable(
        #[case] lines: &str,
        #[case] expected: bool,
    ) {
        let kept = "Detect=HKCU\\Software\\App\nFileKey1=C:\\Cache|*";
        let source = format!("[Rule]\n{kept}\n{lines}\n");
        let read = winapp2::parse(&source);
        let [rule] = read.rules.try_into().unwrap();

        assert_eq!(read.diagnostics, []);
        assert_eq!(rule.names_variable("RemovedSid"), expected);
    }

    #[test]
    fn new_rule_has_a_name_and_nothing_else() {
        let expected = Rule {
            name: "Example".to_owned(),
            category: None,
            detections: vec![],
            warning: None,
            developer_filter: None,
            file_targets: vec![],
            registry_targets: vec![],
            exclusions: vec![],
            origin: Origin::Base(Base::Winapp2),
            format: RuleFormat::Ini,
        };

        assert_eq!(Rule::new("Example"), expected);
    }

    #[rstest]
    #[case::variable_and_wildcards(r"%LocalAppData%\Google\Chrome*\User Data\?")]
    #[case::drive_letter(r"C:\Windows\Temp")]
    #[case::trailing_separator(r"%SystemDrive%\")]
    fn path_template_keeps_valid_text_unchanged(#[case] raw: &str) {
        let template: PathTemplate = raw.parse().unwrap();

        assert_eq!(template.as_str(), raw);
    }

    #[rstest]
    #[case::empty("", ValueError::EmptyPath)]
    #[case::nul("C:\\Cache\0", ValueError::ControlCharacter)]
    #[case::tab("C:\\Cache\tLogs", ValueError::ControlCharacter)]
    #[case::pipe(r"%WinDir%|SIGVERIF.TXT", ValueError::ForbiddenPathCharacter)]
    #[case::angle_bracket(r"C:\Users\<username>", ValueError::ForbiddenPathCharacter)]
    #[case::quote("C:\\\"Temp\"", ValueError::ForbiddenPathCharacter)]
    #[case::variable_never_closed(r"%Package\LocalCache", ValueError::UnterminatedVariable)]
    #[case::variable_never_opened(r"AppData%\Logs", ValueError::UnterminatedVariable)]
    fn path_template_refuses_broken_text(#[case] raw: &str, #[case] expected: ValueError) {
        assert_eq!(raw.parse::<PathTemplate>(), Err(expected));
    }

    #[rstest]
    #[case::extension("*.log")]
    #[case::everything("*")]
    #[case::exact_name("Web Data")]
    fn file_mask_keeps_valid_text_unchanged(#[case] raw: &str) {
        let mask: FileMask = raw.parse().unwrap();

        assert_eq!(mask.as_str(), raw);
    }

    #[rstest]
    #[case::empty("", ValueError::EmptyMask)]
    #[case::nul("bad\0name", ValueError::ControlCharacter)]
    #[case::carriage_return("*.tmp\r", ValueError::ControlCharacter)]
    #[case::backslash(r"WaldoData\waldo.cache", ValueError::MaskWithSeparator)]
    #[case::forward_slash("logs/*.log", ValueError::MaskWithSeparator)]
    fn file_mask_refuses_broken_text(#[case] raw: &str, #[case] expected: ValueError) {
        assert_eq!(raw.parse::<FileMask>(), Err(expected));
    }

    #[rstest]
    #[case::classes_root(r"HKCR\.txt", Hive::ClassesRoot, ".txt")]
    #[case::current_user(r"HKCU\Software\Vendor\App", Hive::CurrentUser, r"Software\Vendor\App")]
    #[case::local_machine(r"HKLM\Software\Vendor", Hive::LocalMachine, r"Software\Vendor")]
    #[case::users(r"HKU\.DEFAULT\Software", Hive::Users, r".DEFAULT\Software")]
    #[case::lowercase_hive(r"hkcu\Software", Hive::CurrentUser, "Software")]
    #[case::trailing_separator(r"HKCU\Software\Valve\", Hive::CurrentUser, r"Software\Valve")]
    fn registry_key_splits_hive_from_subkey(
        #[case] raw: &str,
        #[case] hive: Hive,
        #[case] subkey: &str,
    ) {
        let key: RegistryKey = raw.parse().unwrap();

        assert_eq!(key.hive(), hive);
        assert_eq!(key.subkey(), subkey);
    }

    #[rstest]
    #[case::nul("HKCU\\Software\0", ValueError::ControlCharacter)]
    #[case::value_name_after_pipe(r"HKLM\Software\Vendor|Value", ValueError::PipeInRegistryPath)]
    #[case::unknown_hive(r"HKXX\Software", ValueError::UnknownHive)]
    #[case::not_a_registry_path(r"C:\Windows", ValueError::UnknownHive)]
    #[case::empty("", ValueError::UnknownHive)]
    #[case::hive_only("HKCU", ValueError::MissingSubkey)]
    #[case::hive_and_separator(r"HKLM\", ValueError::MissingSubkey)]
    fn registry_key_refuses_broken_text(#[case] raw: &str, #[case] expected: ValueError) {
        assert_eq!(raw.parse::<RegistryKey>(), Err(expected));
    }
}
