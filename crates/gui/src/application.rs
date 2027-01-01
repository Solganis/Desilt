use desilt_core::base::Base;
use desilt_core::rule::{Origin, Rule};
use std::collections::BTreeSet;

const APPS: &[(&str, &[&str])] = &[
    ("Google Chrome", &["chrome.exe"]),
    ("Chrome", &["chrome.exe"]),
    ("Microsoft Edge", &["msedge.exe"]),
    ("Mozilla Firefox", &["firefox.exe"]),
    ("Firefox", &["firefox.exe"]),
    ("Brave", &["brave.exe"]),
    ("Opera", &["opera.exe"]),
    ("Visual Studio Code", &["code.exe"]),
    ("VS Code", &["code.exe"]),
    ("Visual Studio", &["devenv.exe", "msbuild.exe"]),
    (
        "JetBrains",
        &[
            "idea64.exe",
            "pycharm64.exe",
            "clion64.exe",
            "rider64.exe",
            "webstorm64.exe",
            "goland64.exe",
        ],
    ),
    ("Cargo", &["cargo.exe", "rustc.exe"]),
    ("Go Build", &["go.exe"]),
    ("Gradle", &["java.exe", "gradle.exe"]),
    ("npm", &["node.exe"]),
    ("npx", &["node.exe"]),
    ("Yarn", &["node.exe"]),
    ("pip", &["pip.exe", "python.exe"]),
    ("NuGet", &["nuget.exe", "dotnet.exe"]),
    ("Steam", &["steam.exe"]),
    ("Discord", &["discord.exe"]),
    ("Spotify", &["spotify.exe"]),
];

pub fn name(rule: &str) -> &str {
    let rule = rule.trim_end_matches(" *");
    APPS.iter()
        .find(|(app, _)| rule.starts_with(app))
        .map_or_else(
            || rule.split_once(' ').map_or(rule, |(first, _)| first),
            |(app, _)| app,
        )
}

pub fn active<'a>(rules: impl Iterator<Item = &'a str>, processes: &[String]) -> Vec<String> {
    let mut running = BTreeSet::new();
    for rule in rules {
        let app = name(rule);
        for process in processes {
            if app.eq_ignore_ascii_case(process.strip_suffix(".exe").unwrap_or(process))
                || APPS.iter().any(|(label, executables)| {
                    *label == app
                        && executables.iter().any(|exe| {
                            *exe == process || exe.strip_suffix(".exe") == Some(process.as_str())
                        })
                })
            {
                running.insert(process.as_str());
            }
        }
    }
    running.into_iter().map(str::to_owned).collect()
}

pub fn warning(rule: &Rule) -> Option<&str> {
    translated_warning(rule.origin, rule.warning.as_deref())
}

pub fn translated_warning(origin: Origin, warning: Option<&str>) -> Option<&str> {
    let warning = warning?;
    let source = match origin {
        Origin::BuiltIn => include_str!("../../../rules/Desilt.ini"),
        Origin::Base(Base::Developer) => include_str!("../../../rules/Developer.ini"),
        _ => return Some(warning),
    };
    let shipped = source
        .lines()
        .any(|line| line.strip_prefix("Warning=") == Some(warning));
    Some(if shipped {
        crate::locale::tr(warning)
    } else {
        warning
    })
}

pub fn describe(rule: &Rule) -> String {
    let targets = rule.file_targets.iter().map(|target| {
        let masks = target
            .masks
            .iter()
            .map(desilt_core::rule::FileMask::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        format!("{} · {masks}", target.directory.as_str())
    });
    let mut lines = vec![crate::locale::tr(effect(&rule.name)).to_owned()];
    lines.extend(warning(rule).map(str::to_owned));
    lines.extend(targets);
    lines.join("\n")
}

pub fn effect(rule: &str) -> &'static str {
    let name = rule.to_lowercase();
    if name.contains("cookie") || name.contains("session") {
        "Removing session data may sign you out"
    } else if name.contains("cache") {
        "Apps may need to rebuild or download these caches again"
    } else if name.contains("log") || name.contains("crash") {
        "These records help diagnose past failures"
    } else if name.contains("history") || name.contains("recent") {
        "Previously visited items may disappear from your history"
    } else {
        "Check the paths before cleaning because some files cannot be recreated"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shipped_warnings_are_translated() {
        use crate::locale::{self, Language};
        let mut rules = Base::Developer
            .parse(include_str!("../../../rules/Developer.ini"))
            .rules;
        #[cfg(windows)]
        rules.extend(desilt_core::builtin::rules());
        for language in Language::ALL {
            locale::set(language);
            for rule in &rules {
                let source = rule.warning.as_deref().unwrap();
                let translated = warning(rule).unwrap();
                assert_eq!(
                    translated == source,
                    language == Language::English,
                    "{language:?}: {}",
                    rule.name
                );
                assert!(describe(rule).contains(translated));
            }
        }
        let rule = &mut rules[0];
        rule.origin = Origin::Own;
        assert_eq!(warning(rule), rule.warning.as_deref());
        rule.origin = Origin::Base(Base::Developer);
        rule.warning = Some("Delete".into());
        assert_eq!(warning(rule), Some("Delete"));
        locale::set(Language::English);
    }

    #[test]
    fn matches_only_programs_related_to_the_selection() {
        let processes = ["chrome.exe", "node.exe", "word.exe", "editor.exe"].map(str::to_owned);
        let rules = [
            "Google Chrome Caches",
            "npm Logs",
            "Editor History",
            "npm Caches",
        ];
        assert_eq!(
            active(rules.into_iter(), &processes),
            ["chrome.exe", "editor.exe", "node.exe"]
        );
        for word in ["Cookies", "Cache", "Logs", "History", "Other"] {
            assert!(!effect(word).ends_with('.'));
        }
    }
}
