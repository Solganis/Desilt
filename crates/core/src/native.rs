//! Native per-user rule bases and desktop locations for Linux and macOS.

use std::borrow::Cow;
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::base::Base;
use crate::environment::Environment;
use crate::platform::{HOST, Platform};
use crate::rule::Rule;

fn absolute(key: &str) -> Option<PathBuf> {
    env::var_os(key).map(PathBuf::from).filter(|path| {
        path.is_absolute()
            && path.parent().is_some()
            && path.to_str().is_some_and(|s| {
                !s.contains(['*', '?', '%', '\\']) && !s.contains(char::is_control)
            })
    })
}

#[must_use]
pub fn local_data() -> Option<OsString> {
    Some(data_home(HOST, &absolute("HOME")?, absolute).into_os_string())
}

fn data_home(platform: Platform, home: &Path, location: fn(&str) -> Option<PathBuf>) -> PathBuf {
    match platform {
        Platform::Mac => home.join("Library/Application Support"),
        _ => location("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
    }
}

pub(crate) fn environment() -> Environment {
    environment_for(HOST, absolute)
}

fn environment_for(platform: Platform, location: fn(&str) -> Option<PathBuf>) -> Environment {
    let Some(home) = location("HOME") else {
        return Environment::default();
    };
    let cache = platform.cache(&home, location("XDG_CACHE_HOME").as_deref());
    let config = match platform {
        Platform::Mac => home.join("Library/Application Support"),
        _ => location("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
    };
    let data = data_home(platform, &home, location);
    let paths = [
        ("Home", home.as_path()),
        ("UserProfile", &home),
        ("Cache", &cache),
        ("LocalAppData", &cache),
        ("Config", &config),
        ("Data", &data),
        ("AppData", &config),
    ];
    paths
        .into_iter()
        .fold(Environment::default(), |env, (key, path)| {
            env.with(key, path.to_str())
        })
}

#[must_use]
pub fn bundled(base: Base) -> Option<Cow<'static, str>> {
    bundled_for(HOST, base)
}

fn bundled_for(platform: Platform, base: Base) -> Option<Cow<'static, str>> {
    match base {
        Base::System => Some(Cow::Borrowed(if platform == Platform::Mac {
            include_str!("../../../rules/macos/System.ini")
        } else {
            include_str!("../../../rules/linux/System.ini")
        })),
        Base::Applications => Some(Cow::Borrowed(if platform == Platform::Mac {
            include_str!("../../../rules/macos/Applications.ini")
        } else {
            include_str!("../../../rules/linux/Applications.ini")
        })),
        Base::Developer => Some(Cow::Owned(developer(platform))),
        Base::Winapp2 | Base::Winapp3 => None,
    }
}

pub(crate) fn reviewed(rule: &Rule) -> bool {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    let known = RULES.get_or_init(|| {
        let text = bundled(Base::System).unwrap_or_default();
        Base::System.parse(&text).rules
    });
    known.contains(rule)
}

fn developer(os: Platform) -> String {
    let mut source = include_str!("../../../rules/Developer.ini")
        .replace('\\', "/")
        .replace("%LocalAppData%/npm-cache", "%Home%/.npm")
        .replace("%LocalAppData%/pip/cache", "%Cache%/pip")
        .replace("%LocalAppData%/Mozilla/sccache/cache", "%Cache%/sccache")
        .replace("%LocalAppData%/Yarn/Cache", "%Cache%/yarn")
        .replace(
            "%LocalAppData%/NuGet/v3-cache",
            "%Home%/.local/share/NuGet/http-cache",
        )
        .replace(
            "%LocalAppData%/JetBrains/*20??.*/caches",
            "%Cache%/JetBrains/*20??.*/caches",
        );
    if os == Platform::Mac {
        source = source
            .replace(
                "%LocalAppData%/JetBrains/*20??.*/log",
                "%Home%/Library/Logs/JetBrains/*20??.*",
            )
            .replace(
                "%Home%/.local/share/NuGet/http-cache",
                "%Cache%/NuGet/http-cache",
            );
    }
    source
}

pub const OPENER: &str = if cfg!(target_os = "macos") {
    "/usr/bin/open"
} else {
    "xdg-open"
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_layouts_require_a_home_and_keep_their_own_rules_and_cache_locations() {
        use crate::base::Trust;
        let home = |key: &str| (key == "HOME").then(|| PathBuf::from("/users/test"));
        assert_eq!(Base::Applications.trust(), Trust::Plain);
        assert_eq!(bundled(Base::Winapp2), None);
        assert_eq!(bundled(Base::Winapp3), None);
        for (os, counts, config, data, logs) in [
            (
                Platform::Linux,
                [6, 37],
                ".config",
                ".local/share",
                "%LocalAppData%/JetBrains/",
            ),
            (
                Platform::Mac,
                [5, 42],
                "Library/Application Support",
                "Library/Application Support",
                "%Home%/Library/Logs/JetBrains/",
            ),
        ] {
            assert_eq!(environment_for(os, |_| None), Environment::default());
            let environment = environment_for(os, home);
            for (key, suffix) in [("Config", config), ("Data", data)] {
                let template = format!("%{key}%/item").parse().unwrap();
                assert_eq!(
                    environment.expand(&template).unwrap(),
                    [Path::new("/users/test").join(suffix).join("item")]
                );
            }
            for (base, count) in [Base::System, Base::Applications].into_iter().zip(counts) {
                let text = bundled_for(os, base).unwrap();
                assert_eq!(base.parse(&text).rules.len(), count);
            }
            assert!(bundled_for(os, Base::Developer).unwrap().contains(logs));
        }
    }

    #[test]
    fn bundled_rules_parse_and_only_exact_system_rules_can_be_preselected() {
        let system = if cfg!(target_os = "macos") { 5 } else { 6 };
        let apps = if cfg!(target_os = "macos") { 42 } else { 37 };
        for (base, count) in Base::DESKTOP.into_iter().zip([system, apps, 24]) {
            let source = bundled(base).unwrap();
            let parsed = base.parse(&source);
            assert!(
                parsed.diagnostics.is_empty(),
                "{base:?}: {:?}",
                parsed.diagnostics
            );
            assert_eq!(parsed.rules.len(), count);
            for rule in parsed.rules {
                assert_eq!(reviewed(&rule), base == Base::System);
                let mut changed = rule;
                changed.file_targets.clear();
                assert!(!reviewed(&changed));
            }
        }
    }
}
