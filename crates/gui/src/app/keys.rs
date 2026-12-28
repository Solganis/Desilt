//! Keys that do what a button of the window does.

use eframe::egui::{Context, Event, Key, Modifiers};

use super::{App, State};

/// A held key repeats, and a repeat is no press: F5 held down would scan and stop in turns.
fn is_pressed(context: &Context, modifiers: Modifiers, key: Key) -> bool {
    context.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| {
            !matches!(
                event,
                Event::Key { key: pressed, pressed: true, repeat: false, modifiers: held, .. }
                    if *pressed == key && held.matches_logically(modifiers)
            )
        });
        input.events.len() < before
    })
}

impl App {
    /// An open dialog keeps every key, and the search that is typed into keeps Ctrl+A and Delete.
    pub(super) fn read_keys(&mut self, context: &Context) {
        if self.dialog.is_some() {
            return;
        }
        let pressed = |modifiers, key| is_pressed(context, modifiers, key);
        if pressed(Modifiers::COMMAND, Key::Q) {
            self.quit(context);
        }
        let is_scanning = matches!(self.state, State::Scanning { .. });
        let is_running = is_scanning || matches!(self.state, State::Cleaning { .. });
        let is_stop_asked = (is_scanning && pressed(Modifiers::NONE, Key::F5))
            || (is_running && pressed(Modifiers::NONE, Key::Escape));
        if is_stop_asked {
            self.stop();
        }
        let can_scan = !is_running && !matches!(self.state, State::NoRules(_));
        let is_scan_asked = can_scan && pressed(Modifiers::NONE, Key::F5);
        let mut is_clean_asked = false;
        if let State::Done(found) = &mut self.state
            && !context.text_edit_focused()
        {
            if pressed(Modifiers::COMMAND, Key::A) {
                found.tick_all_shown();
            }
            is_clean_asked = found.has_files_to_clean() && pressed(Modifiers::NONE, Key::Delete);
        }
        if is_scan_asked {
            self.start_scan(context.clone());
        } else if is_clean_asked {
            self.ask();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use desilt_core::environment::Environment;
    use eframe::egui::accesskit::Role;
    use eframe::egui::{self, ViewportCommand};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{is_done, two_files, window};
    use super::super::{Dialog, Outcome};
    use super::*;
    use crate::testing::{asked, run_until, shown};

    /// What Windows says is held with Ctrl down.
    const CTRL: Modifiers = Modifiers::CTRL.plus(Modifiers::COMMAND);

    fn scanned() -> (tempfile::TempDir, Harness<'static, App>) {
        let (directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        harness.run();
        harness.key_press(Key::F5);
        run_until(&mut harness, is_done);
        (directory, harness)
    }

    /// What the summary says of the ticked rules and of what was found.
    fn ticked(harness: &Harness<'static, App>) -> String {
        shown(harness, " · Found ").concat()
    }

    fn typed(harness: &Harness<'static, App>) -> String {
        let search = harness.get_by_role(Role::TextInput);
        search.value().unwrap_or_default()
    }

    #[test]
    fn f5_scans_and_stops_a_scan_that_runs_and_escape_stops_one_too() {
        let (_directory, mut harness) = scanned();
        let found_by_the_key = is_done(harness.state());
        let slow = |app: &mut App| {
            let (release, released) = mpsc::channel::<()>();
            let stop = Arc::new(AtomicBool::new(false));
            let seen = Arc::clone(&stop);
            app.start(egui::Context::default(), stop, move || {
                released.recv().ok();
                Outcome {
                    scanned: Vec::new(),
                    unexamined: Vec::new(),
                }
            });
            (release, seen)
        };

        let stopped: Vec<bool> = [Key::F5, Key::Escape]
            .into_iter()
            .map(|key| {
                let (release, stop) = slow(harness.state_mut());
                harness.run_steps(2);
                harness.key_press(key);
                harness.run_steps(2);
                let was_asked_to_stop = stop.load(Ordering::Relaxed);
                release.send(()).unwrap();
                run_until(&mut harness, |app| matches!(app.state, State::Stopped));
                was_asked_to_stop
            })
            .collect();
        harness.key_press(Key::Escape);
        harness.run();
        let after_escape_at_rest = matches!(harness.state().state, State::Stopped);
        harness.key_press(Key::F5);
        run_until(&mut harness, is_done);

        assert!(found_by_the_key && after_escape_at_rest);
        assert_eq!(stopped, [true, true]);
        harness.get_by_label("Scan again");
    }

    #[test]
    fn ctrl_a_ticks_and_unticks_every_rule_shown_and_delete_asks_before_cleaning() {
        let (_directory, mut harness) = scanned();
        let at_first = ticked(&harness);

        harness.key_press(Key::Delete);
        harness.run();
        let asked_with_ticks = matches!(harness.state().dialog, Some(Dialog::Confirm(_)));
        harness.key_press(Key::F5);
        harness.key_press_modifiers(CTRL, Key::A);
        harness.run();
        let behind_the_dialog = (is_done(harness.state()), ticked(&harness));
        harness.get_by_label("Cancel").click();
        harness.run();
        harness.key_press_modifiers(CTRL, Key::A);
        harness.run();
        let all = ticked(&harness);
        harness.key_press_modifiers(CTRL, Key::A);
        harness.run();
        let none = ticked(&harness);
        harness.key_press(Key::Delete);
        harness.run();

        assert!(asked_with_ticks);
        assert_eq!(behind_the_dialog, (true, at_first.clone()));
        assert_ne!(all, at_first);
        assert!(none.starts_with("0 files in 0 rules · "), "{none}");
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn key_held_down_scans_no_second_time_and_asks_nothing() {
        let (_directory, mut harness) = scanned();
        let at_first = ticked(&harness);
        harness.key_press_modifiers(CTRL, Key::A);
        harness.run();
        let all = ticked(&harness);

        harness.key_down(Key::Delete);
        harness.run();
        let asked_by_the_press = matches!(harness.state().dialog, Some(Dialog::Confirm(_)));
        harness.key_down(Key::F5);
        harness.run();
        harness.get_by_label("Cancel").click();
        harness.run();
        harness.key_down(Key::Delete);
        harness.key_down(Key::F5);
        harness.run_steps(2);
        run_until(&mut harness, is_done);
        harness.run();

        assert!(asked_by_the_press);
        assert_ne!(all, at_first);
        assert_eq!(
            ticked(&harness),
            all,
            "a new scan would give the ticks of a first one"
        );
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn search_that_is_typed_into_keeps_ctrl_a_and_delete() {
        let (_directory, mut harness) = scanned();
        let at_first = ticked(&harness);

        harness.get_by_role(Role::TextInput).focus();
        harness.run();
        harness.get_by_role(Role::TextInput).type_text("tmp");
        harness.run();
        let written = typed(&harness);
        harness.key_press_modifiers(CTRL, Key::A);
        harness.key_press(Key::Delete);
        harness.run();

        assert_eq!(written, "tmp");
        assert_eq!(
            (typed(&harness), ticked(&harness)),
            (String::new(), at_first)
        );
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn f5_scans_while_the_search_is_typed_into() {
        let (_directory, mut harness) = scanned();
        let at_first = ticked(&harness);
        harness.key_press_modifiers(CTRL, Key::A);
        harness.run();
        let all = ticked(&harness);

        harness.get_by_role(Role::TextInput).focus();
        harness.run();
        harness.key_press(Key::F5);
        harness.run_steps(2);
        run_until(&mut harness, is_done);
        harness.run();

        assert_ne!(all, at_first);
        assert_eq!(
            ticked(&harness),
            at_first,
            "a new scan gives the ticks of a first one"
        );
    }

    #[test]
    fn ctrl_q_asks_the_window_to_close_and_a_window_without_rules_scans_on_no_key() {
        let (_directory, mut harness) = scanned();
        let app = App::new(Vec::new(), Environment::default(), None);
        let absent = app.bases.clone();
        let mut without_rules = window(app.with_bases(absent));
        without_rules.run();

        // One frame for the key, so that what it asked of the window is in the last frame.
        let quit = Event::Key {
            key: Key::Q,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: CTRL,
        };
        harness.input_mut().events.push(quit);
        harness.step();
        let closing = asked(&harness);
        without_rules.key_press(Key::F5);
        without_rules.key_press(Key::Delete);
        without_rules.run();

        assert_eq!(closing, [ViewportCommand::Close]);
        assert!(matches!(without_rules.state().state, State::NoRules(_)));
    }
}
