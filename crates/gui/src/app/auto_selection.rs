//! Explanation of the initial selection for this scan.

use eframe::egui::{Align, Context, Key, Layout, Modifiers, Rect, RichText};

use crate::dialog;
use crate::locale::tr;
use crate::settings::Profile;
use crate::theme::{self, Palette};
use crate::widgets::{BUTTON_HEIGHT, Kind, button, close_button, strip};

pub(super) enum Action {
    Close,
    Change,
}

pub(super) fn show(ctx: &Context, behind: Rect, new: bool, profile: Profile) -> Option<Action> {
    let palette = Palette::of(ctx.theme());
    let (close, change) = dialog::show(ctx, behind, 544.0, new, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let close = strip(
            ui,
            BUTTON_HEIGHT,
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(tr("Auto-selection")).font(theme::strong(18.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), close_button)
                    .inner
            },
        );
        if new {
            close.request_focus();
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.label(RichText::new(tr("Profile")).color(palette.text_muted));
            ui.label(RichText::new(tr(profile.label())).font(theme::strong(14.0)));
        });
        let explanation = match profile {
            Profile::Reviewed => {
                "Desilt preselects reviewed rules unless they require your approval"
            }
            Profile::Caches => "Desilt selects only eligible rules with “cache” in their name",
            Profile::Manual => "You choose what to clean · Nothing is selected automatically",
        };
        ui.label(tr(explanation));
        if profile != Profile::Manual {
            ui.label(tr("For browsers, only ordinary caches are preselected"));
            ui.label(tr(
                "Personal data, unclassified items and Developer rules require manual selection",
            ));
        }
        ui.add_space(8.0);
        let change = button(ui, Kind::Secondary, "Change profile");
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(
            RichText::new(tr("Changing the profile requires a new scan"))
                .small()
                .color(palette.text_muted),
        );
        (close, change)
    });
    dialog::keep_focus(ctx, behind, close.id);
    if close.clicked() || ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
        Some(Action::Close)
    } else {
        change.clicked().then_some(Action::Change)
    }
}

#[cfg(test)]
mod tests {
    use desilt_core::environment::Environment;
    use eframe::egui::{self, Key, Theme, accesskit::Role};
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::app::tests::{is_done, sized, two_files, window};
    use crate::app::{App, Dialog, State};
    use crate::locale::{self, Language};
    use crate::testing::{painted_whole, placed, run_until};

    #[test]
    fn auto_selection_opens_preferences_without_changing_the_current_selection() {
        let (_dir, rules) = two_files();
        let mut view = window(App::new(rules, Environment::default(), None));
        view.key_press(Key::F5);
        run_until(&mut view, is_done);
        view.get_by_role_and_label(Role::CheckBox, "Program Caches")
            .click();
        view.run();
        view.get_by_role_and_label(Role::CheckBox, "Program Cookies")
            .click();
        view.run();
        view.get_by_label("30 B selected");
        view.get_by_role_and_label(Role::Button, "How auto-selection works")
            .click();
        view.run();
        view.get_by_label("Reviewed");
        for key in [Key::Delete, Key::F5] {
            view.key_press(key);
            view.run();
            assert!(matches!(
                view.state().dialog,
                Some(Dialog::AutoSelection { .. })
            ));
        }
        view.key_press(Key::Escape);
        view.run();
        view.get_by_label("30 B selected");
        view.get_by_role_and_label(Role::Button, "How auto-selection works")
            .focus();
        view.run();
        assert!(
            painted_whole(&view)
                .iter()
                .any(|label| label == "How auto-selection works")
        );
        view.key_press(Key::Enter);
        view.run();
        view.get_by_label("Change profile").click();
        view.run();
        view.get_by_label("Preferences");
        view.get_by_label("Manual").click();
        view.run();
        view.get_by_label("Back to settings").click();
        view.run();
        assert!(matches!(view.state().state, State::Idle));
        view.key_press(Key::Escape);
        view.run();
        view.key_press(Key::F5);
        run_until(&mut view, is_done);
        view.get_by_label("0 B selected");
        view.get_by_role_and_label(Role::Button, "How auto-selection works")
            .click();
        view.run();
        view.get_by_label("Manual");
        let labels = painted_whole(&view);
        assert!(
            labels.iter().any(
                |label| label == "You choose what to clean · Nothing is selected automatically"
            )
        );
        assert!(!labels.iter().any(|label| label.contains("preselected")));
    }

    #[test]
    fn auto_selection_icon_explains_itself_on_hover_and_keeps_zero_counts() {
        let (_dir, rules) = two_files();
        let mut app = App::new(rules, Environment::default(), None);
        app.settings.preferences.profile = Profile::Manual;
        let mut view = window(app);
        view.key_press(Key::F5);
        run_until(&mut view, is_done);
        let hint = "How auto-selection works";
        let counts = "0 files in 0 rules · Found 3 files, 2.0 KiB in 3 rules";
        let labels = painted_whole(&view);
        assert!(labels.iter().any(|text| text == "0 B selected"));
        assert!(labels.iter().any(|text| text == counts));
        assert!(
            !labels
                .iter()
                .any(|text| text == "Auto-selection" || text == hint)
        );
        let info = view.get_by_role_and_label(Role::Button, hint);
        assert!(
            placed(&view, theme::icon::INFO)
                .iter()
                .any(|rect| info.rect().contains_rect(*rect))
        );
        let button = info.rect();
        info.hover();
        view.run_steps(40);
        assert!(painted_whole(&view).iter().any(|text| text == hint));
        let tip = placed(&view, hint)[0];
        assert!(tip.left() > button.right());
        assert!(tip.bottom() < placed(&view, counts)[0].top());
    }

    #[test]
    fn auto_selection_fits_the_small_window_in_every_language() {
        let (_dir, rules) = two_files();
        let mut view = sized(
            App::new(rules, Environment::default(), None),
            egui::vec2(760.0, 420.0),
        );
        view.key_press(Key::F5);
        run_until(&mut view, is_done);
        for (index, language) in Language::ALL.into_iter().enumerate() {
            let theme = if index % 2 == 0 {
                Theme::Light
            } else {
                Theme::Dark
            };
            view.ctx.set_theme(theme);
            view.state_mut().settings.preferences.language = language;
            view.run_steps(3);
            let caption = tr("How auto-selection works");
            let info = view.get_by_role_and_label(Role::Button, caption);
            let again = view.get_by_label(tr("Scan again")).rect();
            assert!(info.rect().right() < again.left(), "{language:?}");
            assert!(
                placed(&view, theme::icon::INFO)
                    .iter()
                    .any(|rect| info.rect().contains_rect(*rect))
            );
            let labels = painted_whole(&view);
            for title in ["Select all", "Rule"] {
                assert!(
                    labels.iter().any(|label| label == tr(title)),
                    "{language:?} {title}"
                );
            }
            for (profile, explanation) in [
                (
                    Profile::Reviewed,
                    "Desilt preselects reviewed rules unless they require your approval",
                ),
                (
                    Profile::Caches,
                    "Desilt selects only eligible rules with “cache” in their name",
                ),
            ] {
                view.state_mut().settings.preferences.profile = profile;
                view.get_by_role_and_label(Role::Button, caption).click();
                view.run();
                let labels = painted_whole(&view);
                let mut room = view.ctx.content_rect();
                room.min.y += crate::chrome::BAR_HEIGHT;
                for text in [
                    "Auto-selection",
                    "Profile",
                    profile.label(),
                    explanation,
                    "For browsers, only ordinary caches are preselected",
                    "Personal data, unclassified items and Developer rules require manual selection",
                    "Change profile",
                    "Changing the profile requires a new scan",
                ] {
                    let rects = placed(&view, tr(text));
                    assert!(
                        labels.iter().any(|label| label == tr(text))
                            && rects.last().is_some_and(|rect| room.contains_rect(*rect)),
                        "{language:?} {text} {rects:?} {labels:?}"
                    );
                }
                let close = view.get_all_by_label(tr("Close")).last().unwrap().rect();
                assert!(room.contains_rect(close));
                view.key_press(Key::Escape);
                view.run();
                assert!(view.state().dialog.is_none());
            }
        }
        locale::set(Language::English);
    }
}
