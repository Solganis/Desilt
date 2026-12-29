//! Where the window stands: put back at the start, kept in the settings when it hides or closes.

use eframe::egui::{Context, ViewportCommand};

use super::App;
use crate::placement::Window;
use crate::settings::Shown;

impl App {
    /// The window the program draws in, moved where it stood when it last hid or closed.
    pub fn with_window(mut self, window: Option<Window>, context: &Context) -> Self {
        self.window = window;
        if let Some(window) = window {
            window.enable_native_resize();
        }
        if let (Some(window), Some(placement)) = (window, self.settings.window) {
            window.put(placement);
            if placement.shown() == Shown::Maximized {
                context.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
        }
        self
    }

    pub(super) fn keep_place(&mut self) {
        if let Some(told) = self.window.and_then(Window::placement) {
            self.settings.window = Some(told);
            self.keep();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use desilt_core::environment::Environment;
    use eframe::egui::{RawInput, ViewportEvent, ViewportId};
    use rstest::rstest;
    use tempfile::TempDir;

    use super::super::tests::{exit_window, two_files, window};
    use super::*;
    use crate::placement::testing::Hidden;
    use crate::settings::{self, Placement, Settings};
    use crate::tray::testing::{put, rest};

    fn placed(edges: [i32; 4], shown: Shown) -> Placement {
        Placement::new(edges, shown).unwrap()
    }

    fn app_with(settings: Settings) -> (TempDir, App) {
        let (directory, rules) = two_files();
        let app = App::new(rules, Environment::default(), None);
        let kept = Some(directory.path().join("settings.txt"));
        (directory, app.with_settings(settings, kept, settings::utc))
    }

    #[rstest]
    #[case::normal(Shown::Normal, vec![])]
    #[case::maximized(Shown::Maximized, vec![ViewportCommand::Maximized(true)])]
    fn window_is_put_where_it_stood_and_maximized_when_it_was(
        #[case] shown: Shown,
        #[case] asked: Vec<ViewportCommand>,
    ) {
        let hidden = Hidden::new(0);
        let stood = placed([200, 150, 1000, 750], shown);
        let settings = Settings {
            window: Some(stood),
            ..Settings::default()
        };
        let (_directory, app) = app_with(settings);
        let context = Context::default();

        let app = app.with_window(Some(hidden.0), &context);
        let mut output = context.run_ui(RawInput::default(), |_| {});
        output.textures_delta.clear();

        let of_the_window = output.viewport_output.get(&ViewportId::ROOT);
        let commands = of_the_window
            .iter()
            .flat_map(|output| output.commands.iter());
        let sizes = commands.filter(|command| matches!(command, ViewportCommand::Maximized(_)));
        assert_eq!(sizes.cloned().collect::<Vec<_>>(), asked);
        let edges = hidden.0.placement().map(Placement::edges);
        assert_eq!(edges, Some(stood.edges()));
        assert_eq!(app.settings.window, Some(stood));
    }

    #[test]
    fn missing_native_window_keeps_the_saved_placement_without_maximizing() {
        let stood = placed([200, 150, 1000, 750], Shown::Maximized);
        let (directory, app) = app_with(Settings {
            window: Some(stood),
            ..Settings::default()
        });
        let context = Context::default();
        let mut app = app.with_window(None, &context);
        app.keep_place();
        let mut output = context.run_ui(RawInput::default(), |_| {});
        output.textures_delta.clear();
        assert!(
            !output.viewport_output[&ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::Maximized(true))
        );
        assert_eq!(app.settings.window, Some(stood));
        assert!(!directory.path().join("settings.txt").exists());
    }

    #[test]
    fn place_of_a_window_that_hides_in_the_tray_or_closes_is_kept_in_the_settings() {
        let hidden = Hidden::new(0);
        let settings = Settings {
            tray: true,
            ..Settings::default()
        };
        let (directory, app) = app_with(settings);
        let app = app.with_tray(Some(put), rest, &Context::default());
        let mut harness = window(app.with_window(Some(hidden.0), &Context::default()));
        harness.run();
        let file = directory.path().join("settings.txt");
        let kept = || fs::read_to_string(&file).unwrap_or_default();
        hidden.0.put(placed([200, 150, 1000, 750], Shown::Normal));
        let before = kept();

        let viewport = harness.input_mut().viewports.get_mut(&ViewportId::ROOT);
        viewport.unwrap().events.push(ViewportEvent::Close);
        harness.step();
        let when_hidden = kept();
        hidden.0.put(placed([300, 200, 1300, 900], Shown::Normal));
        exit_window(harness.state_mut());
        let at_exit = kept();

        assert_eq!(before, "");
        assert!(
            when_hidden.ends_with("window=200 150 1000 750 Normal\n"),
            "{when_hidden}"
        );
        assert!(
            at_exit.ends_with("window=300 200 1300 900 Normal\n"),
            "{at_exit}"
        );
    }
}
