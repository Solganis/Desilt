use eframe::egui::{self, Align, Id, Label, Layout, RichText, TextStyle, Ui};

use super::{Contents, Library, Picks, add};
use crate::job::Job;
use crate::label::{Widths, fitted_path};
use crate::locale::{Language, tr};
use crate::settings::{Preferences, Profile};
use crate::theme::{self, Palette};
use crate::widgets::{
    BUTTON_HEIGHT, FIELD_HEIGHT, Kind, button, button_width, choice, choice_width, small_button,
    strip, switch_row,
};

const LANGUAGE_WIDTH: f32 = 190.0;

impl Library {
    pub(super) fn options(&mut self, ui: &mut Ui, picks: Option<Picks>) {
        ui.spacing_mut().item_spacing.y = 4.0;
        let prefs = &mut self.preferences;
        language_picker(ui, &mut prefs.language);
        divide(ui);
        cleaning(ui, prefs);
        divide(ui);
        exclusions(ui, prefs, picks);
        divide(ui);
        self.developer(ui, picks);
    }

    fn developer(&mut self, ui: &mut Ui, picks: Option<Picks>) {
        let buttons = ["Managed caches", "Add project"];
        let count = if picks.is_some() { 2 } else { 1 };
        match actions(ui, "Developer", &buttons[..count]) {
            Some(0) => {
                let (user, cache) = (self.user.clone(), self.cache.clone());
                self.job = Some(Job::start(ui.ctx().clone(), move || {
                    let stores = user.as_deref().map_or_else(Vec::new, |home| {
                        desilt_core::platform::HOST.stores(home, cache.as_deref())
                    });
                    Contents {
                        managed: Some(stores),
                        ..Contents::default()
                    }
                }));
            }
            Some(_) => {
                if let Some(picks) = picks {
                    add(
                        &mut self.preferences.projects,
                        (picks.folder)(rfd::FileDialog::new()),
                    );
                }
            }
            None => {}
        }
        let guidance = if self.developer_enabled {
            "Desilt checks added projects for builds and dependencies inactive for 90 days"
        } else {
            "Enable Developer to find builds and dependencies with no activity for 90 days"
        };
        hint(ui, guidance);
        self.preferences
            .projects
            .retain(|path| keep(ui, &path.display().to_string()));
    }
}

fn language_picker(ui: &mut Ui, selected: &mut Language) {
    row(ui, "Language", LANGUAGE_WIDTH, |ui, caption| {
        ui.spacing_mut().interact_size.y = FIELD_HEIGHT;
        egui::ComboBox::from_id_salt("language")
            .width(LANGUAGE_WIDTH)
            .height(250.0)
            .selected_text(theme::language_name(ui.ctx(), *selected))
            .show_ui(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().interact_size.y = 19.0;
                ui.spacing_mut().button_padding.y = 0.0;
                for language in Language::ALL {
                    let name = theme::language_name(ui.ctx(), language);
                    if name == language.name() {
                        ui.selectable_value(selected, language, name);
                    } else {
                        let font = theme::required_font(language);
                        ui.add_enabled(false, egui::Button::selectable(false, name))
                            .on_disabled_hover_text(crate::locale::message(
                                "Required font: {}",
                                &[&font],
                            ));
                    }
                }
            })
            .response
            .labelled_by(caption);
    });
}

fn cleaning(ui: &mut Ui, prefs: &mut Preferences) {
    let profiles = Profile::ALL;
    let names = profiles.map(Profile::label);
    let index = profiles
        .iter()
        .position(|profile| *profile == prefs.profile)
        .unwrap_or_default();
    row(ui, "Profile", choice_width(ui, &names, index), |ui, _| {
        if let Some(index) = choice(ui, &names, index) {
            prefs.profile = profiles[index];
        }
    });
    hint(
        ui,
        "The profile sets the initial selection but never selects Developer rules",
    );
    ui.add_space(8.0);
    if switch_row(ui, "Group rules by application", prefs.grouped).clicked() {
        prefs.grouped = !prefs.grouped;
    }
    hint(ui, "Rules for the same app appear together in scan results");
    ui.add_space(8.0);
    if switch_row(ui, "Move files to Desilt Trash", prefs.quarantine).clicked() {
        prefs.quarantine = !prefs.quarantine;
    }
    hint(
        ui,
        "In History, restore files or delete them permanently to free up space",
    );
}

fn exclusions(ui: &mut Ui, prefs: &mut Preferences, picks: Option<Picks>) {
    let buttons = if picks.is_some() {
        &["Add file", "Add folder"][..]
    } else {
        &[]
    };
    if let Some(index) = actions(ui, "Exclusions", buttons)
        && let Some(picks) = picks
    {
        let pick = if index == 0 { picks.file } else { picks.folder };
        add(&mut prefs.paths, pick(rfd::FileDialog::new()));
    }
    hint(
        ui,
        "Exclude rules in the list or results, or right-click a file to exclude it",
    );
    prefs.rules.retain(|rule| keep(ui, rule));
    prefs
        .paths
        .retain(|path| keep(ui, &path.display().to_string()));
}

fn divide(ui: &mut Ui) {
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(8.0);
}

fn row<R>(ui: &mut Ui, name: &str, width: f32, add: impl FnOnce(&mut Ui, Id) -> R) -> R {
    strip(
        ui,
        BUTTON_HEIGHT,
        Layout::left_to_right(Align::Center),
        |ui| {
            let caption = ui.label(RichText::new(tr(name)).font(theme::strong(14.0)));
            ui.add_space((ui.available_width() - width).max(0.0));
            add(ui, caption.id)
        },
    )
}

fn actions(ui: &mut Ui, name: &str, buttons: &[&str]) -> Option<usize> {
    let gap = ui.spacing().item_spacing.x;
    let width = buttons
        .iter()
        .map(|text| button_width(ui, text) + gap)
        .sum::<f32>()
        - gap;
    row(ui, name, width.max(0.0), |ui, _| {
        let mut clicked = None;
        for (index, text) in buttons.iter().enumerate() {
            if button(ui, Kind::Secondary, text).clicked() {
                clicked = Some(index);
            }
        }
        clicked
    })
}

fn hint(ui: &mut Ui, text: &str) {
    let palette = Palette::of(ui.ctx().theme());
    ui.add(Label::new(RichText::new(tr(text)).size(13.0).color(palette.text_muted)).wrap());
}

fn keep(ui: &mut Ui, name: &str) -> bool {
    strip(
        ui,
        BUTTON_HEIGHT,
        Layout::right_to_left(Align::Center),
        |ui| {
            let remove = small_button(ui, "Remove").clicked();
            let palette = Palette::of(ui.ctx().theme());
            let widths = Widths::of(ui, TextStyle::Body.resolve(ui.style()));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                fitted_path(ui, name, &widths, palette.text);
            });
            !remove
        },
    )
}
