use std::collections::HashMap;
#[cfg(windows)]
use std::env;
#[cfg(windows)]
use std::path::Prefix;
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
use known_folders::{KnownFolder, get_known_folder_path};

#[cfg(windows)]
use crate::machine;
use crate::rule::{PathTemplate, Rule};

/// A variable can have several values. `%ProgramFiles%` has both `Program Files` directories.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    variables: HashMap<String, Vec<String>>,
}

impl Environment {
    #[cfg(unix)]
    #[must_use]
    pub fn from_system() -> Self {
        crate::native::environment()
    }

    #[cfg(windows)]
    #[must_use]
    pub fn from_system() -> Self {
        let variable = |name: &str| env::var(name).ok();
        let folder = |folder| {
            get_known_folder_path(folder)?
                .into_os_string()
                .into_string()
                .ok()
        };
        let mut environment = Self::default();
        for name in [
            "SystemDrive",
            "WinDir",
            "UserProfile",
            "AppData",
            "LocalAppData",
            "ProgramData",
            "Public",
            "Temp",
            "UserName",
        ] {
            environment.set(name, [variable(name)]);
        }
        environment.set(
            "CommonProgramFiles",
            [
                variable("CommonProgramFiles"),
                variable("CommonProgramW6432"),
            ],
        );
        environment.set(
            "ProgramFiles",
            [
                variable("ProgramW6432"),
                variable("ProgramFiles"),
                variable("ProgramFiles(x86)"),
            ],
        );
        let folders = [
            ("LocalLowAppData", KnownFolder::LocalAppDataLow),
            ("Documents", KnownFolder::Documents),
            ("Desktop", KnownFolder::Desktop),
            ("Downloads", KnownFolder::Downloads),
            ("Pictures", KnownFolder::Pictures),
            ("Music", KnownFolder::Music),
            ("Videos", KnownFolder::Videos),
        ];
        for (name, known) in folders {
            environment.set(name, [folder(known)]);
        }
        let drives = machine::fixed_drives().into_iter().map(Some);
        environment.set("FixedDrive", drives);
        environment.set("UserSid", [machine::account()]);
        environment
    }

    #[must_use]
    pub fn with<V: Into<String>>(
        mut self,
        name: &str,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        self.set(name, values.into_iter().map(|value| Some(value.into())));
        self
    }

    #[cfg(unix)]
    #[must_use]
    pub fn with_removed_accounts(self, _: &[Rule]) -> Self {
        self
    }

    #[cfg(windows)]
    /// Reads the Recycle Bin of every fixed drive where a rule names `%RemovedSid%`. A scan asks for it.
    #[must_use]
    pub fn with_removed_accounts(mut self, rules: &[Rule]) -> Self {
        let is_asked_for = rules.iter().any(|rule| rule.names_variable("RemovedSid"));
        let values = |name: &str| self.variables.get(name).into_iter().flatten();
        let drives = values("fixeddrive").map(String::as_str);
        let own = values("usersid").next().filter(|_| is_asked_for);
        let removed = own.map(|own| machine::removed_accounts(drives, own));
        self.set("RemovedSid", removed.into_iter().flatten().map(Some));
        self
    }

    pub fn expand(&self, template: &PathTemplate) -> Result<Vec<PathBuf>, ExpandError> {
        let mut texts = vec![String::new()];
        #[cfg(windows)]
        let pattern = template.as_str();
        #[cfg(unix)]
        let pattern = template.as_str().replace('\\', "/");
        for (index, piece) in pattern.split('%').enumerate() {
            if index % 2 == 0 {
                for text in &mut texts {
                    text.push_str(piece);
                }
            } else {
                let values = self
                    .variables
                    .get(&piece.to_ascii_lowercase())
                    .ok_or_else(|| ExpandError::UnknownVariable(piece.to_owned()))?;
                texts = texts
                    .iter()
                    .flat_map(|text| values.iter().map(move |value| format!("{text}{value}")))
                    .collect();
            }
        }
        texts.iter().map(|text| absolute(text)).collect()
    }

    pub fn values(&self) -> impl Iterator<Item = &str> {
        self.variables.values().flatten().map(String::as_str)
    }

    fn set(&mut self, name: &str, values: impl IntoIterator<Item = Option<String>>) {
        let mut distinct: Vec<String> = Vec::new();
        for value in values.into_iter().flatten() {
            if !value.is_empty() && !distinct.contains(&value) {
                distinct.push(value);
            }
        }
        let name = name.to_ascii_lowercase();
        if distinct.is_empty() {
            self.variables.remove(&name);
        } else {
            self.variables.insert(name, distinct);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExpandError {
    #[error("variable `%{0}%` has no value on this machine")]
    UnknownVariable(String),
    #[cfg_attr(windows, error("`{0}` does not start at a drive or a network share"))]
    #[cfg_attr(unix, error("`{0}` must be an absolute path"))]
    NotAbsolute(String),
    #[error("`{0}` has `..` or `:` inside the path")]
    UnsafeComponent(String),
}

#[cfg(unix)]
fn absolute(text: &str) -> Result<PathBuf, ExpandError> {
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err(ExpandError::NotAbsolute(text.to_owned()));
    }
    if text.starts_with("//")
        || text.contains(char::is_control)
        || path
            .components()
            .any(|part| !matches!(part, Component::RootDir | Component::Normal(_)))
    {
        return Err(ExpandError::UnsafeComponent(text.to_owned()));
    }
    Ok(path.to_owned())
}

#[cfg(windows)]
fn absolute(text: &str) -> Result<PathBuf, ExpandError> {
    let not_absolute = || ExpandError::NotAbsolute(text.to_owned());
    let mut components = Path::new(text).components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(not_absolute());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..)) {
        return Err(not_absolute());
    }
    if !matches!(components.next(), Some(Component::RootDir) | None) {
        return Err(not_absolute());
    }
    if let Prefix::UNC(server, share) = prefix.kind()
        && [server, share]
            .iter()
            .any(|part| *part == "." || *part == "..")
    {
        return Err(ExpandError::UnsafeComponent(text.to_owned()));
    }
    let drive_colons = usize::from(matches!(prefix.kind(), Prefix::Disk(_)));
    if text.matches(':').count() != drive_colons {
        return Err(ExpandError::UnsafeComponent(text.to_owned()));
    }
    let mut path = PathBuf::from(prefix.as_os_str());
    path.push(r"\");
    for component in components {
        let Component::Normal(name) = component else {
            return Err(ExpandError::UnsafeComponent(text.to_owned()));
        };
        path.push(name);
    }
    Ok(path)
}

#[cfg(unix)]
#[test]
fn unix_expansion_deduplicates_and_rejects_unsafe_variable_values() {
    let template: PathTemplate = "%Home%/cache".parse().unwrap();
    let home = Environment::default().with("Home", ["", "/home/test", "/home/test"]);
    assert_eq!(
        home.expand(&template).unwrap(),
        [Path::new("/home/test/cache")]
    );
    let unset = home.with("HOME", ["", "", ""]);
    assert_eq!(
        unset.expand(&template),
        Err(ExpandError::UnknownVariable("Home".to_owned()))
    );
    for path in ["relative", "/tmp/../home", "//shared", "/tmp/\nchild"] {
        let environment = Environment::default().with("Home", [path]);
        let result = environment.expand(&template);
        let expanded = format!("{path}/cache");
        let expected = if path.starts_with('/') {
            ExpandError::UnsafeComponent(expanded)
        } else {
            ExpandError::NotAbsolute(expanded)
        };
        assert_eq!(result, Err(expected));
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::testing::Tree;

    fn template(raw: &str) -> PathTemplate {
        raw.parse().unwrap()
    }

    fn environment() -> Environment {
        Environment::default()
            .with("SystemDrive", ["C:"])
            .with("LocalAppData", [r"C:\Users\Tester\AppData\Local"])
            .with(
                "ProgramFiles",
                [r"C:\Program Files", r"C:\Program Files (x86)"],
            )
            .with("UserName", ["Tester"])
            .with("Share", [r"\\server\profiles\tester"])
            .with("Relative", ["Cache"])
            .with("DriveRelative", ["C:Cache"])
            .with("Parent", [r"C:\Users\..\Windows"])
            .with("OtherDrive", ["D:"])
            .with("Verbatim", [r"\\?\C:\Users"])
            .with("Device", [r"\\.\PhysicalDrive0"])
    }

    fn paths(texts: &[&str]) -> Vec<PathBuf> {
        texts.iter().map(PathBuf::from).collect()
    }

    #[rstest]
    #[case::one_variable(r"%LocalAppData%\Vendor\Cache", &[r"C:\Users\Tester\AppData\Local\Vendor\Cache"])]
    #[case::variable_name_ignores_letter_case(r"%LOCALAPPDATA%\Cache", &[r"C:\Users\Tester\AppData\Local\Cache"])]
    #[case::variable_in_the_middle(r"%LocalAppData%\History\%UserName%", &[r"C:\Users\Tester\AppData\Local\History\Tester"])]
    #[case::no_variable(r"C:\Windows\Temp", &[r"C:\Windows\Temp"])]
    #[case::bare_drive_means_its_root("%SystemDrive%", &[r"C:\"])]
    #[case::drive_with_separator(r"%SystemDrive%\", &[r"C:\"])]
    #[case::trailing_separator_is_dropped(r"%LocalAppData%\Cache\", &[r"C:\Users\Tester\AppData\Local\Cache"])]
    #[case::forward_slashes_become_backslashes("C:/Windows/Temp", &[r"C:\Windows\Temp"])]
    #[case::single_dot_components_are_dropped(r"C:\Windows\.\Temp\.", &[r"C:\Windows\Temp"])]
    #[case::wildcards_stay(r"%LocalAppData%\Chrome*\User Data\?", &[r"C:\Users\Tester\AppData\Local\Chrome*\User Data\?"])]
    #[case::network_share(r"%Share%\AppData", &[r"\\server\profiles\tester\AppData"])]
    #[case::several_values(r"%ProgramFiles%\Vendor", &[r"C:\Program Files\Vendor", r"C:\Program Files (x86)\Vendor"])]
    fn template_expands_to_absolute_paths(#[case] raw: &str, #[case] expected: &[&str]) {
        assert_eq!(environment().expand(&template(raw)), Ok(paths(expected)));
    }

    #[test]
    fn every_combination_of_values_is_produced() {
        let environment = Environment::default()
            .with("Root", [r"C:\A", r"C:\B"])
            .with("Leaf", ["x", "y"]);

        let expanded = environment.expand(&template(r"%Root%\%Leaf%"));

        assert_eq!(
            expanded,
            Ok(paths(&[r"C:\A\x", r"C:\A\y", r"C:\B\x", r"C:\B\y"]))
        );
    }

    #[rstest]
    #[case::unknown_variable(r"%Nope%\Cache", ExpandError::UnknownVariable("Nope".to_owned()))]
    #[case::empty_variable_name(r"%%\Cache", ExpandError::UnknownVariable(String::new()))]
    #[case::relative(r"%Relative%\Logs", ExpandError::NotAbsolute(r"Cache\Logs".to_owned()))]
    #[case::rooted_without_drive(r"\Windows\Temp", ExpandError::NotAbsolute(r"\Windows\Temp".to_owned()))]
    #[case::drive_relative(r"%DriveRelative%\Logs", ExpandError::NotAbsolute(r"C:Cache\Logs".to_owned()))]
    #[case::verbatim_prefix(r"%Verbatim%\Tester", ExpandError::NotAbsolute(r"\\?\C:\Users\Tester".to_owned()))]
    #[case::device_namespace("%Device%", ExpandError::NotAbsolute(r"\\.\PhysicalDrive0".to_owned()))]
    #[case::parent_from_a_value(r"%Parent%\Temp", ExpandError::UnsafeComponent(r"C:\Users\..\Windows\Temp".to_owned()))]
    #[case::parent_from_the_template(r"%LocalAppData%\..\..\Documents", ExpandError::UnsafeComponent(r"C:\Users\Tester\AppData\Local\..\..\Documents".to_owned()))]
    #[case::second_drive_inside_the_path(r"%LocalAppData%\%OtherDrive%\Windows", ExpandError::UnsafeComponent(r"C:\Users\Tester\AppData\Local\D:\Windows".to_owned()))]
    #[case::stream_name(r"C:\Cache\file:stream", ExpandError::UnsafeComponent(r"C:\Cache\file:stream".to_owned()))]
    #[case::parent_as_a_share_name(r"\\server\..\Cache", ExpandError::UnsafeComponent(r"\\server\..\Cache".to_owned()))]
    #[case::parent_as_a_server_name(r"\\..\share\Cache", ExpandError::UnsafeComponent(r"\\..\share\Cache".to_owned()))]
    #[case::dot_as_a_share_name(r"\\server\.\Cache", ExpandError::UnsafeComponent(r"\\server\.\Cache".to_owned()))]
    #[case::colon_in_a_share_name(r"\\server\share:bad\Cache", ExpandError::UnsafeComponent(r"\\server\share:bad\Cache".to_owned()))]
    #[case::colon_below_a_share(r"%Share%\C:\Windows", ExpandError::UnsafeComponent(r"\\server\profiles\tester\C:\Windows".to_owned()))]
    fn template_that_leads_somewhere_unsafe_is_refused(
        #[case] raw: &str,
        #[case] expected: ExpandError,
    ) {
        assert_eq!(environment().expand(&template(raw)), Err(expected));
    }

    #[test]
    fn values_lists_every_value_of_every_variable() {
        let environment = Environment::default()
            .with("One", [r"C:\A"])
            .with("Two", [r"C:\B", r"C:\C"]);

        let mut values: Vec<&str> = environment.values().collect();
        values.sort_unstable();

        assert_eq!(values, [r"C:\A", r"C:\B", r"C:\C"]);
    }

    #[test]
    fn with_drops_empty_and_repeated_values() {
        let environment = Environment::default().with("Name", ["", r"C:\A", r"C:\A", r"C:\B"]);

        let expanded = environment.expand(&template("%Name%"));

        assert_eq!(expanded, Ok(paths(&[r"C:\A", r"C:\B"])));
    }

    #[test]
    fn with_replaces_an_earlier_variable_and_removes_one_left_without_values() {
        let environment = Environment::default()
            .with("Name", [r"C:\Old"])
            .with("NAME", [r"C:\New"])
            .with("Gone", [r"C:\Gone"])
            .with("gone", [""]);

        assert_eq!(
            environment.expand(&template("%Name%")),
            Ok(paths(&[r"C:\New"]))
        );
        assert_eq!(
            environment.expand(&template("%Gone%")),
            Err(ExpandError::UnknownVariable("Gone".to_owned()))
        );
    }

    #[rstest]
    #[case("SystemDrive")]
    #[case("WinDir")]
    #[case("UserProfile")]
    #[case("AppData")]
    #[case("LocalAppData")]
    #[case("LocalLowAppData")]
    #[case("ProgramData")]
    #[case("ProgramFiles")]
    #[case("CommonProgramFiles")]
    #[case("Public")]
    #[case("Documents")]
    #[case("Desktop")]
    #[case("Downloads")]
    #[case("Pictures")]
    #[case("Music")]
    #[case("Videos")]
    #[case("Temp")]
    fn system_variable_is_an_existing_directory(#[case] name: &str) {
        let expanded = Environment::from_system()
            .expand(&template(&format!("%{name}%")))
            .unwrap();

        assert_ne!(expanded, Vec::<PathBuf>::new());
        for path in expanded {
            assert!(path.is_dir(), "{name} gave {}", path.display());
        }
    }

    #[test]
    fn system_has_its_fixed_drives_and_the_account_of_the_user() {
        let environment = Environment::from_system();

        let drives = environment.expand(&template("%FixedDrive%")).unwrap();
        let of_the_account = template(r"%SystemDrive%\$Recycle.Bin\%UserSid%");
        let folders = environment.expand(&of_the_account).unwrap();

        let system = PathBuf::from(format!(r"{}\", env::var("SystemDrive").unwrap()));
        assert!(drives.contains(&system), "{drives:?}");
        let [folder] = folders.try_into().unwrap();
        let id = folder.file_name().unwrap().to_str().unwrap();
        assert!(id.starts_with("S-1-"), "{id}");
    }

    #[test]
    fn removed_accounts_are_added_from_the_drives_and_the_account_the_environment_has() {
        let tree = Tree::new();
        tree.directory(r"C\$Recycle.Bin\S-1-5-21-7-8-9-1001");
        tree.directory(r"D\$Recycle.Bin\S-1-5-21-7-8-9-500");
        let drives = ["C", "D"].map(|drive| tree.path(drive).display().to_string());
        let drives = Environment::default().with("FixedDrive", drives);
        let own = machine::account().unwrap();
        let folders = template(r"C:\%RemovedSid%");

        let source = "[Asking]\nDetect=HKCU\\A\nFileKey1=%FixedDrive%\\%RemovedSid%|*\n\n[Other]\nDetect=HKCU\\A\nFileKey1=C:\\Cache|*\n";
        let [asking, other] = crate::winapp2::parse(source).rules.try_into().unwrap();
        let found = |environment: &Environment, rules: &[Rule]| {
            let environment = environment.clone().with_removed_accounts(rules);
            environment.expand(&folders)
        };

        let stale = drives.clone().with("RemovedSid", ["S-1-5-21-7-8-9-1001"]);
        let of_the_user = stale.clone().with("UserSid", [own]);
        let asked_for = found(&of_the_user, &[other.clone(), asking.clone()]);
        let not_asked_for = found(&of_the_user, &[other]);
        let without_an_account = found(&stale, &[asking]);

        let expected = [r"C:\S-1-5-21-7-8-9-1001", r"C:\S-1-5-21-7-8-9-500"].map(PathBuf::from);
        assert_eq!(asked_for.unwrap(), expected);
        let unknown = ExpandError::UnknownVariable("RemovedSid".to_owned());
        assert_eq!(not_asked_for, Err(unknown.clone()));
        assert_eq!(without_an_account, Err(unknown));
    }

    #[test]
    fn system_program_files_covers_both_directories() {
        let expanded = Environment::from_system()
            .expand(&template("%ProgramFiles%"))
            .unwrap();

        let expected: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .map(|name| PathBuf::from(env::var(name).unwrap()))
            .collect();
        assert_eq!(expanded, expected);
    }

    #[test]
    fn system_user_name_is_the_name_of_the_current_user() {
        let environment = Environment::from_system();

        let expanded = environment.expand(&template(r"C:\Users\%UserName%"));

        assert_eq!(
            expanded,
            Ok(vec![
                Path::new(r"C:\Users").join(env::var("UserName").unwrap())
            ])
        );
    }
}
