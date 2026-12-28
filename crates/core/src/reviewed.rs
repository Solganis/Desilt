//! The junk rules of the rule base the program was built with, as they were looked through.

use std::sync::OnceLock;

use crate::base::Base;
use crate::rule::{Category, Origin, Rule, RuleFormat};
use crate::winapp2;

/// Written by `tools/reviewed_junk.py`, in the order of the names.
const ENTRIES: &str = include_str!("../../../rules/reviewed-junk.ini");

/// A matching entry is necessary but does not make every target a disposable cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Ordinary,
    BrowserCache,
    Explicit,
}

#[must_use]
pub fn scope(rule: &Rule) -> Scope {
    // An imported XML option can combine cache targets with personal data.
    if rule.format == RuleFormat::CleanerMl {
        return Scope::Explicit;
    }
    if rule.origin != Origin::Base(Base::Winapp2) {
        return Scope::Ordinary;
    }
    if rule.warning.is_some()
        || matches!(
            rule.name.as_str(),
            "Nuclear Dawn Cache"
                | "Windows Logs"
                | "Windows Temporary Files"
                | "Microsoft NuGet Package Cache"
        )
    {
        return Scope::Explicit;
    }
    let browser = match &rule.category {
        Some(Category::LangSecRef(code)) => matches!(
            code, 3006 | 3026 | 3027 | 3029 | 3030 | 3032..=3035 | 3037..=3039 | 3043 | 3044
        ),
        Some(Category::Section(name)) => {
            name.to_ascii_lowercase().contains("browser") || name == "SeaMonkey Internet Suite"
        }
        None => false,
    };
    if !browser {
        Scope::Ordinary
    } else if rule.name.ends_with(" Caches") {
        Scope::BrowserCache
    } else {
        Scope::Explicit
    }
}

/// Match a cache root at the profile boundary. A directory named Cache inside site data is not one.
#[must_use]
pub fn browser_cache(directory: &std::path::Path) -> bool {
    let cache = |part: &str| {
        [
            "Cache",
            "Code Cache",
            "GPUCache",
            "GrShaderCache",
            "GraphiteDawnCache",
            "ShaderCache",
            "DawnGraphiteCache",
            "DawnWebGPUCache",
            "DawnCache",
        ]
        .iter()
        .any(|name| part.eq_ignore_ascii_case(name))
    };
    let mut parts = directory.iter();
    while let Some(parent) = parts.next() {
        let is = |name: &str| parent.eq_ignore_ascii_case(name);
        let chromium = is("User Data") || is("EBWebView") || is("ChromiumViewer");
        if !(chromium || is("Profiles") || is("Opera Software")) {
            continue;
        }
        let Some(child) = parts.next().and_then(|part| part.to_str()) else {
            return false;
        };
        if chromium && cache(child) {
            return true;
        }
        let Some(folder) = parts.next().and_then(|part| part.to_str()) else {
            return false;
        };
        if is("Profiles") {
            return folder.eq_ignore_ascii_case("cache2")
                || folder.eq_ignore_ascii_case("shader-cache");
        }
        let profile = child.eq_ignore_ascii_case("Default")
            || child.eq_ignore_ascii_case("Guest Profile")
            || child.eq_ignore_ascii_case("System Profile")
            || child
                .strip_prefix("Profile ")
                .is_some_and(|n| n.parse::<u32>().is_ok());
        return cache(folder) && (profile || is("Opera Software") && child.starts_with("Opera"));
    }
    false
}

/// Whether the rule equals, field for field, a junk rule of the base the program was built with.
#[must_use]
pub fn holds(rule: &Rule) -> bool {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    #[cfg(unix)]
    if rule.origin == crate::rule::Origin::Base(crate::base::Base::System) {
        return crate::native::reviewed(rule);
    }
    let reviewed = RULES.get_or_init(|| winapp2::parse(ENTRIES).rules);
    let found = reviewed.binary_search_by(|known| known.name.as_str().cmp(&rule.name));
    found.is_ok_and(|place| reviewed[place] == *rule)
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::class::Class;
    use crate::rule::Origin;

    fn shipped() -> Vec<Rule> {
        winapp2::parse(include_str!("../../../rules/Winapp2.ini")).rules
    }

    #[test]
    fn every_reviewed_browser_rule_is_limited_and_warned_targets_need_consent() {
        let rules = shipped();
        let mut ordinary: Vec<_> = rules
            .iter()
            .filter(|rule| holds(rule) && scope(rule) == Scope::Ordinary)
            .map(|rule| rule.name.as_str())
            .collect();
        ordinary.sort_unstable();
        assert_eq!(
            ordinary,
            [
                "Intel Shader Cache",
                "Microsoft DirectX Shader Cache",
                "NVIDIA Shader Cache",
                "OEM Logs",
                "The Sims 3 Cache",
                "Windows Font Cache"
            ]
        );
        let warned: Vec<_> = rules.iter().filter(|rule| rule.warning.is_some()).collect();
        assert_eq!(warned.len(), 5);
        assert!(warned.iter().all(|rule| scope(rule) == Scope::Explicit));
        for name in [
            "Google Chrome Caches",
            "Microsoft Edge Caches",
            "Mozilla Firefox Caches",
        ] {
            let rule = rules.iter().find(|rule| rule.name == name).unwrap();
            assert_eq!(scope(rule), Scope::BrowserCache);
        }
    }

    /// Fails when `rules/reviewed-junk.ini` was not written anew after the rule file changed.
    #[test]
    fn reviewed_entries_are_the_junk_rules_of_the_shipped_rule_file_in_the_order_of_their_names() {
        let is_junk = |rule: &Rule| Class::of(rule) == Class::Junk;
        let mut junk: Vec<Rule> = shipped().into_iter().filter(is_junk).collect();
        junk.sort_by(|one, other| one.name.cmp(&other.name));

        let reviewed = winapp2::parse(ENTRIES);

        assert_eq!(reviewed.diagnostics, []);
        assert_eq!(reviewed.rules.len(), 137);
        assert!(reviewed.rules == junk, "run tools/reviewed_junk.py");
    }

    #[test]
    fn only_a_junk_rule_of_the_shipped_rule_file_as_it_stands_there_holds() {
        let rules = shipped();
        let junk = rules.iter().find(|rule| Class::of(rule) == Class::Junk);
        let junk = junk.unwrap();
        let personal = rules.iter().find(|rule| Class::of(rule) == Class::Personal);
        let (mut narrowed, mut renamed) = (junk.clone(), junk.clone());
        let (mut own, mut warned) = (junk.clone(), junk.clone());
        narrowed.file_targets.pop();
        renamed.name = "Other Caches".to_owned();
        own.origin = Origin::OwnOverBase;
        warned.warning = Some("Mind this.".to_owned());

        let held = rules.iter().filter(|rule| holds(rule)).count();

        assert_eq!(held, 137);
        assert!(holds(junk) && !junk.file_targets.is_empty());
        for other in [personal.unwrap(), &narrowed, &renamed, &own, &warned] {
            assert!(!holds(other), "{}", other.name);
        }
    }
}
