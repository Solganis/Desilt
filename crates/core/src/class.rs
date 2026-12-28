//! What the name of a rule says it removes. Nothing here looks at what the rule's lines touch.

use std::fmt;
use std::str::FromStr;

use crate::rule::Rule;

/// The last words of the name of a rule that removes what a program makes again.
const JUNK_ENDINGS: [&str; 6] = [
    "Caches",
    "Cache",
    "Telemetry",
    "Logs",
    "Temporary Files",
    "Crash Reports",
];

/// Words that mark what a person made or would miss, wherever they stand in the name.
const PERSONAL_WORDS: [&str; 19] = [
    "Autofill",
    "Backups",
    "Bookmark",
    "Chat",
    "Cookies",
    "Credentials",
    "History",
    "Passwords",
    "Permissions",
    "Preferences",
    "Recent",
    "Recycle",
    "Saved",
    "Session",
    "Storage",
    "Sync",
    "Synced",
    "Tabs",
    "Unsaved",
];

/// Words of a name whose logs are a record nobody can make again. Such a rule is not junk.
const RECORD_WORDS: [&str; 1] = ["Event"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// The name ends with a junk word and has neither a personal word nor a record word.
    Junk,
    /// The name has a personal word.
    Personal,
    /// The name is that of a program and tells nothing of what goes.
    Unsorted,
}

impl Class {
    pub const ALL: [Self; 3] = [Self::Junk, Self::Personal, Self::Unsorted];

    #[must_use]
    pub fn of(rule: &Rule) -> Self {
        Self::of_name(&rule.name)
    }

    fn of_name(name: &str) -> Self {
        let is_separator = |character: char| !character.is_alphanumeric();
        let words: Vec<&str> = name
            .split(is_separator)
            .filter(|word| !word.is_empty())
            .collect();
        let ends_with = |ending: &&str| {
            let ending: Vec<&str> = ending.split(' ').collect();
            words.ends_with(&ending)
        };
        let has_one_of = |known: &[&str]| words.iter().any(|word| known.contains(word));
        if has_one_of(&PERSONAL_WORDS) {
            Self::Personal
        } else if JUNK_ENDINGS.iter().any(ends_with) && !has_one_of(&RECORD_WORDS) {
            Self::Junk
        } else {
            Self::Unsorted
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Junk => "junk",
            Self::Personal => "personal",
            Self::Unsorted => "unsorted",
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.pad(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a class of rules, the classes are junk, personal and unsorted")]
pub struct UnknownClass(String);

impl FromStr for Class {
    type Err = UnknownClass;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let named = |class: &Self| class.as_str().eq_ignore_ascii_case(text.trim());
        let class = Self::ALL.into_iter().find(named);
        class.ok_or_else(|| UnknownClass(text.to_owned()))
    }
}

#[cfg(test)]
mod tests {

    use rstest::rstest;

    use super::*;
    use crate::winapp2;

    #[rstest]
    #[case::browser_caches("Mozilla Firefox Caches", Class::Junk)]
    #[case::one_cache("NVIDIA Shader Cache", Class::Junk)]
    #[case::telemetry("Google Chrome Telemetry", Class::Junk)]
    #[case::logs("Windows Logs", Class::Junk)]
    #[case::event_logs("Windows Event Logs", Class::Unsorted)]
    #[case::security_event_logs("Windows Security Event Logs", Class::Unsorted)]
    #[case::temporary_files("Windows Temporary Files", Class::Junk)]
    #[case::crash_reports("Lunascape Phoebe Crash Reports", Class::Junk)]
    #[case::chat_logs("Pidgin Chat Logs", Class::Personal)]
    #[case::passwords("Mozilla Firefox Saved Usernames & Passwords", Class::Personal)]
    #[case::cookies("Mozilla Firefox Web Browsing Cookies", Class::Personal)]
    #[case::word_behind_a_slash("Jitsi Chat/File History", Class::Personal)]
    #[case::word_behind_a_dash("Notepad++ - Backups & Unsaved Files", Class::Personal)]
    #[case::credentials("Windows Credential Manager Saved Credentials", Class::Personal)]
    #[case::web_storage("Google Chrome Web Storage", Class::Personal)]
    #[case::program_name("Telegram Desktop", Class::Unsorted)]
    #[case::program_named_like_a_log("EurekaLog", Class::Unsorted)]
    #[case::program_named_like_a_dump("CCDump", Class::Unsorted)]
    #[case::program_named_temp("Core Temp", Class::Unsorted)]
    #[case::other_letter_case("Ashampoo ANALOG", Class::Unsorted)]
    #[case::junk_word_not_last("Cache Cleaner Pro", Class::Unsorted)]
    #[case::temporary_without_files("Windows Temporary", Class::Unsorted)]
    #[case::nothing("", Class::Unsorted)]
    fn name_decides_the_class(#[case] name: &str, #[case] expected: Class) {
        assert_eq!(Class::of_name(name), expected);
    }

    #[test]
    fn class_is_shown_and_read_by_its_lower_case_name() {
        for class in Class::ALL {
            assert_eq!(class.to_string().parse(), Ok(class));
        }
        assert_eq!(format!("[{:<9}]", Class::Junk), "[junk     ]");
        assert_eq!(" JUNK ".parse(), Ok(Class::Junk));
        let unknown = "trash".parse::<Class>().unwrap_err();
        assert_eq!(
            unknown.to_string(),
            "`trash` is not a class of rules, the classes are junk, personal and unsorted"
        );
    }

    /// Fails when the rule file brings a junk name that nobody has looked at.
    #[test]
    fn junk_rules_of_the_shipped_rule_file_are_the_reviewed_ones() {
        let rules = winapp2::parse(include_str!("../../../rules/Winapp2.ini")).rules;
        let of_class = |class| {
            let rules = rules.iter().filter(move |rule| Class::of(rule) == class);
            rules.map(|rule| rule.name.as_str())
        };
        let mut junk: Vec<&str> = of_class(Class::Junk).collect();
        junk.sort_unstable();
        let reviewed = include_str!("../../../rules/reviewed-junk.txt");

        assert_eq!(junk, reviewed.lines().collect::<Vec<_>>());
        assert_eq!(junk.len(), 137);
        assert_eq!(
            (rules.len(), of_class(Class::Personal).count()),
            (4058, 880)
        );
    }
}
