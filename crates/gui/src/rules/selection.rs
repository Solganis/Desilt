//! Checkbox explanations follow the scan's initial choice until the user changes it.

use desilt_core::class::Class;
use desilt_core::reviewed::Scope;

use super::{Scanned, is_looked_through};
use crate::settings::Profile;
use crate::widgets::Ticked;

#[derive(Debug, Clone, Copy)]
pub(super) enum SelectionSource {
    Profile(Profile),
    User,
}

impl Scanned {
    pub(super) fn has_cache_name(&self) -> bool {
        self.name
            .as_bytes()
            .windows(5)
            .any(|part| part.eq_ignore_ascii_case(b"cache"))
    }

    pub(super) fn tick_state(&self) -> Ticked {
        if self.picked.is_some() || (self.is_ticked && self.skipped > 0) {
            Ticked::Partly
        } else if self.is_ticked {
            Ticked::Yes
        } else {
            Ticked::No
        }
    }

    pub(super) fn selection_hint(&self, tick: Ticked) -> &'static str {
        if self.scan.is_empty() {
            return "No files found";
        }
        let SelectionSource::Profile(profile) = self.selection_source else {
            return match tick {
                Ticked::Yes => "Selected manually",
                Ticked::No => "Deselected manually",
                Ticked::Partly => "Partially selected · Manual changes",
            };
        };
        match tick {
            Ticked::Yes if self.has_cache_name() => "Automatically selected · Reviewed cache rule",
            Ticked::Yes => "Automatically selected · Reviewed rule",
            Ticked::Partly => "Partially selected · Only ordinary caches",
            Ticked::No if self.developer => "Developer rules require manual selection",
            Ticked::No if self.class == Class::Personal => {
                "Not automatically selected · Personal data"
            }
            Ticked::No if self.class == Class::Unsorted => {
                "Not automatically selected · Unclassified"
            }
            Ticked::No if self.is_held_back => "New or changed rule · Select manually",
            Ticked::No if self.scope == Scope::Explicit || !is_looked_through(self.origin) => {
                "Requires manual selection"
            }
            Ticked::No if profile == Profile::Manual => "Not selected · Manual profile",
            Ticked::No if self.scope == Scope::BrowserCache => "No ordinary browser caches found",
            Ticked::No => "Not selected · Caches only profile",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use desilt_core::base::Base;
    use desilt_core::rule::Rule;
    use eframe::egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::rules::testing::{found, scan, window};
    use crate::testing::painted_whole;

    #[test]
    fn selection_hints_follow_rule_file_and_bulk_changes() {
        let mut view = window(found(&[]), false);
        let rule = |name| {
            view.get_by_role_and_label(Role::CheckBox, name)
                .rect()
                .center()
        };
        let cache = rule("App Caches");
        let logs = rule("App Logs");
        let cookies = rule("App Cookies");
        let tool = rule("Tool");
        let mut check = |at, text: &str| {
            view.hover_at(at);
            view.run_steps(36);
            let labels = painted_whole(&view);
            assert!(
                labels.iter().any(|label| label == text),
                "{text} {labels:?}"
            );
        };
        check(cache, "Automatically selected · Reviewed cache rule");
        check(logs, "Automatically selected · Reviewed rule");
        check(cookies, "Not automatically selected · Personal data");
        check(tool, "Not automatically selected · Unclassified");
        view.get_by_role_and_label(Role::CheckBox, "App Caches")
            .click();
        view.run();
        view.hover_at(cache);
        view.run_steps(36);
        assert!(painted_whole(&view).contains(&"Deselected manually".to_owned()));
        view.state_mut().0.tick_all_shown();
        view.run_steps(3);
        assert!(painted_whole(&view).contains(&"Selected manually".to_owned()));
        let shared = Path::new(r"C:\Cache").join("app.log");
        view.state_mut().0.toggle_file(0, &shared);
        view.run_steps(3);
        assert!(painted_whole(&view).contains(&"Partially selected · Manual changes".to_owned()));
        view.hover_at(logs);
        view.run_steps(36);
        assert!(painted_whole(&view).contains(&"Deselected manually".to_owned()));
    }

    #[test]
    fn selection_hint_distinguishes_the_profile_from_required_consent() {
        let row = |name: &str, profile, reviewed| {
            let listed = scan("Temp", &[("preview.tmp", 12)], vec![]);
            Scanned::of(0, &Rule::new(name), listed)
                .looked_through(reviewed)
                .with_profile(profile)
        };
        let hint = |row: Scanned| row.selection_hint(row.tick_state());
        assert_eq!(
            hint(row("App Caches", Profile::Manual, true)),
            "Not selected · Manual profile"
        );
        assert_eq!(
            hint(row("App Logs", Profile::Caches, true)),
            "Not selected · Caches only profile"
        );
        assert_eq!(
            hint(row("App Caches", Profile::Reviewed, false)),
            "New or changed rule · Select manually"
        );
        assert_eq!(
            hint(row("Windows Temporary Files", Profile::Reviewed, true)),
            "Requires manual selection"
        );
        let source = "[npm Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Cache|*\n";
        let developer = Base::Developer.parse(source).rules.remove(0);
        let listed = scan("Temp", &[("entry", 1)], vec![]);
        assert_eq!(
            hint(Scanned::of(0, &developer, listed)),
            "Developer rules require manual selection"
        );
        let empty = Scanned::of(0, &developer, scan("Temp", &[], vec![]));
        assert_eq!(hint(empty), "No files found");
    }
}
