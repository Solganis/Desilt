//! The rule bases the program knows by name.

use crate::rule::Origin;
use crate::winapp2::{self, ParseOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Base {
    #[cfg(unix)]
    System,
    #[cfg(unix)]
    Applications,
    Winapp2,
    /// The set its authors call dangerous and ask not to pass on without their word.
    Winapp3,
    /// Caches of developer tools, written for this program and published nowhere else.
    Developer,
}

/// How far the program stands behind the rules of a base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Its junk rules were looked through when the program was built, so that one of them may
    /// start with its tick.
    Reviewed,
    /// Nothing of it starts with a tick: what it deletes takes time and a network to get back.
    Plain,
    /// Its authors call it dangerous.
    Dangerous,
}

impl Base {
    pub const ALL: [Self; 3] = [Self::Winapp2, Self::Winapp3, Self::Developer];

    #[cfg(windows)]
    pub const DESKTOP: [Self; 3] = Self::ALL;
    #[cfg(unix)]
    pub const DESKTOP: [Self; 3] = [Self::System, Self::Applications, Self::Developer];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            #[cfg(unix)]
            Self::System => "System caches",
            #[cfg(unix)]
            Self::Applications => "Application caches",
            Self::Winapp2 => "Winapp2",
            Self::Winapp3 => "Winapp3",
            Self::Developer => "Developer",
        }
    }

    #[must_use]
    pub fn trust(self) -> Trust {
        match self {
            #[cfg(unix)]
            Self::System => Trust::Reviewed,
            #[cfg(unix)]
            Self::Applications => Trust::Plain,
            Self::Winapp2 => Trust::Reviewed,
            Self::Winapp3 => Trust::Dangerous,
            Self::Developer => Trust::Plain,
        }
    }

    /// The base a rule file says it is in the comments it opens with, when they name the file of
    /// one. Those of Winapp3 name Winapp2.ini too, and a file that names the dangerous base is
    /// that one whatever else it names.
    #[must_use]
    pub fn said_by(source: &str) -> Option<Self> {
        let lines = source.trim_start_matches('\u{feff}').lines().map(str::trim);
        let opening = lines.take_while(|line| line.is_empty() || line.starts_with(';'));
        let opening: Vec<String> = opening.map(str::to_ascii_lowercase).collect();
        let is_named = |base: &Self| {
            let file = format!("{}.ini", base.name().to_ascii_lowercase());
            opening.iter().any(|line| line.contains(&file))
        };
        let most_wary_first = [Self::Winapp3, Self::Developer, Self::Winapp2];
        most_wary_first.into_iter().find(is_named)
    }

    /// The rules of a file of this base, each marked as coming from it.
    #[must_use]
    pub fn parse(self, source: &str) -> ParseOutcome {
        let mut read = winapp2::parse(source);
        for rule in &mut read.rules {
            rule.origin = Origin::Base(self);
        }
        read
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::class::Class;
    use crate::layer;

    #[test]
    fn rules_of_a_base_are_marked_as_its_and_each_base_has_its_own_trust() {
        let source =
            "[Some Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Some|*\n\n[Broken *]\nBogus=1\n";

        let read = Base::ALL.map(|base| base.parse(source));

        for (base, read) in Base::ALL.into_iter().zip(&read) {
            assert_eq!(read.rules.len(), 1);
            assert_eq!(read.rules[0].origin, Origin::Base(base));
            assert_eq!(read.diagnostics.len(), 1);
        }
        assert_eq!(
            Base::ALL.map(Base::name),
            ["Winapp2", "Winapp3", "Developer"]
        );
        let trusts = [Trust::Reviewed, Trust::Dangerous, Trust::Plain];
        assert_eq!(Base::ALL.map(Base::trust), trusts);
        #[cfg(unix)]
        assert_eq!(
            Base::DESKTOP.map(Base::trust),
            [Trust::Reviewed, Trust::Plain, Trust::Plain]
        );
    }

    #[test]
    fn native_application_catalogs_detect_each_cache_once_and_keep_its_directory() {
        use std::collections::HashSet;

        use crate::rule::{Detection, Recursion};

        for source in [
            include_str!("../../../rules/linux/Applications.ini"),
            include_str!("../../../rules/macos/Applications.ini"),
        ] {
            let read = winapp2::parse(source);
            assert_eq!(read.diagnostics, []);
            assert_eq!(layer::duplicate_name(&read.rules), None);
            let mut seen = HashSet::new();
            for rule in &read.rules {
                assert_eq!(Class::of(rule), Class::Junk, "{}", rule.name);
                assert_eq!(
                    rule.detections.len(),
                    rule.file_targets.len(),
                    "{}",
                    rule.name
                );
                for target in &rule.file_targets {
                    let path = target.directory.as_str();
                    assert!(seen.insert(path), "{path}");
                    let detection = Detection::Path(target.directory.clone());
                    assert!(rule.detections.contains(&detection), "{path}");
                    assert_ne!(target.recursion, Recursion::RemoveSelf, "{path}");
                    let parts: Vec<_> = path.split('/').collect();
                    assert!(
                        matches!(parts[0], "%Home%" | "%Config%" | "%Cache%"),
                        "{path}"
                    );
                    assert!(parts.len() >= 3 && !parts.contains(&".."), "{path}");
                    assert!(!parts[1].contains(['*', '?']), "{path}");
                }
            }
        }
    }

    #[test]
    fn rules_for_developer_tools_that_come_with_the_program_are_whole_and_name_caches_only() {
        let source = include_str!("../../../rules/Developer.ini");
        let shipped = include_str!("../../../rules/Winapp2.ini");
        let read = Base::Developer.parse(source);
        let mut beside = Base::Winapp2.parse(shipped).rules;
        let left_out = layer::lay_beside(&mut beside, read.rules.clone());

        assert_eq!(read.diagnostics, []);
        assert_eq!((read.rules.len(), read.entry_count, left_out), (24, 24, 0));
        assert_eq!(Base::said_by(source), Some(Base::Developer));
        let mut header = source.lines();
        assert_eq!(header.next(), Some("; Version: 261227"));
        assert_eq!(header.next(), Some("; # of entries: 24"));
        let roots = [
            r"%UserProfile%\.rustup\downloads",
            r"%AppData%\Code\logs\",
            r"%DesiltProject%\",
            r"%LocalAppData%\",
            r"%UserProfile%\.cargo\registry\cache\",
            r"%UserProfile%\.gradle\daemon\",
        ];
        for rule in &read.rules {
            let name = &rule.name;
            assert!(rule.developer_filter.is_some(), "{name}");
            assert_eq!(Class::of(rule), Class::Junk, "{name}");
            assert!(
                rule.warning.is_some() && !rule.detections.is_empty(),
                "{name}"
            );
            assert!(
                rule.registry_targets.is_empty() && rule.exclusions.is_empty(),
                "{name}"
            );
            assert!(!rule.file_targets.is_empty(), "{name}");
            for target in &rule.file_targets {
                let directory = target.directory.as_str();
                let is_at_a_known_place = roots.iter().any(|root| directory.starts_with(root));
                assert!(is_at_a_known_place, "{name}: {directory}");
            }
        }
    }

    #[test]
    fn base_a_file_says_it_is_is_read_from_the_comments_it_opens_with_and_from_nowhere_else() {
        let main = "\u{feff}; Version: 260915\r\n; # of entries: 4,068\r\n;\r\n\
                    ; Winapp2.ini is fully licensed under the CC-BY-SA-4.0 license agreement.\r\n\
                    \r\n[A *]\r\nFileKey1=C:\\Winapp3.ini|*\r\n";
        let further = "; Version: 251007\n;\n; WINAPP3.ini is fully licensed.\n\
                       ; This is the advanced version of Winapp2.ini, a.k.a. Winapp3.ini.\n\
                       [A *]\n";
        let own = "; Version: 261013\n; Developer.ini comes with Desilt.\n[A *]\n";
        let unnamed = "; Version: 7\n; for every developer of Winapp2\n[Winapp3.ini *]\n";
        let all = "; Developer.ini and Winapp2.ini, taken from Winapp3.ini\n";

        let said = [main, further, own, unnamed, ""].map(Base::said_by);
        assert_eq!(Base::said_by(all), Some(Base::Winapp3));

        let expected = [
            Some(Base::Winapp2),
            Some(Base::Winapp3),
            Some(Base::Developer),
            None,
            None,
        ];
        assert_eq!(said, expected);
    }
}
