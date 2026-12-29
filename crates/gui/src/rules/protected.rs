//! Protected paths are read from the scan snapshot and never enter the selection.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use desilt_core::scan::{RuleScan, ScanProblem};
use eframe::egui::{
    Align, Context, Key, Layout, Modifiers, Rect, RichText, ScrollArea, Sense, TextStyle, Ui, Vec2,
};

use super::Found;
use crate::dialog;
use crate::label::{Widths, fitted, fitted_path, glyph};
use crate::text::{MIDDLE, counted};
use crate::theme::{self, Palette, icon};
use crate::widgets::{BUTTON_HEIGHT, FIELD_HEIGHT, close_button, small_button, strip};

const ROW: f32 = 32.0;
const FEEDBACK: Duration = Duration::from_millis(1500);

pub(super) fn paths(scan: &RuleScan) -> BTreeSet<(Option<&Path>, &Path)> {
    scan.problems
        .iter()
        .filter_map(|problem| {
            let ScanProblem::Protected(path) = problem else {
                return None;
            };
            let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
            Some((parent, path.as_path()))
        })
        .collect()
}

pub(super) fn summary(ui: &mut Ui, total: usize, palette: Palette) -> bool {
    strip(
        ui,
        FIELD_HEIGHT,
        Layout::left_to_right(Align::Center),
        |ui| {
            glyph(ui, icon::SHIELD, 16.0, palette.text_muted);
            ui.label(RichText::new(counted(total, "protected item")).color(palette.text));
            ui.add_space(4.0);
            small_button(ui, "View details").clicked()
        },
    )
}

#[derive(Debug)]
enum Row {
    Folder(PathBuf),
    Item(PathBuf),
}

#[derive(Debug)]
pub struct Protected {
    rows: Vec<Row>,
    count: usize,
    new: bool,
    copied: Option<(usize, f64)>,
}

impl Found {
    pub fn protected_items(&self) -> Option<Protected> {
        let rule = self.scanned.get(self.chosen()?.rule())?;
        let items = paths(&rule.scan);
        if items.is_empty() {
            return None;
        }
        let count = items.len();
        let mut rows = Vec::with_capacity(count);
        let mut previous = None;
        for (parent, path) in items {
            if let Some(folder) = parent
                && parent != previous
            {
                rows.push(Row::Folder(folder.to_owned()));
            }
            rows.push(Row::Item(path.to_owned()));
            previous = parent;
        }
        Some(Protected {
            rows,
            count,
            new: true,
            copied: None,
        })
    }
}

impl Protected {
    pub fn show(&mut self, ctx: &Context, behind: Rect) -> bool {
        let new = std::mem::take(&mut self.new);
        let palette = Palette::of(ctx.theme());
        let close = dialog::show(ctx, behind, 640.0, new, |ui| {
            let close = strip(
                ui,
                BUTTON_HEIGHT,
                Layout::left_to_right(Align::Center),
                |ui| {
                    glyph(ui, icon::SHIELD, 20.0, palette.accent);
                    ui.label(
                        RichText::new(counted(self.count, "protected item"))
                            .font(theme::strong(18.0)),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), close_button)
                        .inner
                },
            );
            if new {
                close.request_focus();
            }
            ui.add_space(8.0);
            let height = ((behind.height() - 118.0) / ROW).floor().clamp(1.0, 14.0) * ROW;
            let mut area = ScrollArea::vertical()
                .id_salt("protected items")
                .max_height(height)
                .auto_shrink([false, true]);
            if new {
                area = area.vertical_scroll_offset(0.0);
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            area.show_rows(ui, ROW, self.rows.len(), |ui, visible| {
                let page = (height - ROW).max(ROW);
                for (key, delta) in [(Key::PageDown, -page), (Key::PageUp, page)] {
                    if ui.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
                        ui.scroll_with_delta(Vec2::new(0.0, delta));
                    }
                }
                let folder = Widths::of(ui, theme::strong(14.0));
                let name = Widths::of(ui, TextStyle::Body.resolve(ui.style()));
                let now = ui.input(|input| input.time);
                if let Some((_, until)) = self.copied
                    && until > now
                {
                    ctx.request_repaint_after(Duration::from_secs_f64(until - now));
                }
                for index in visible {
                    ui.push_id(index, |ui| match &self.rows[index] {
                        Row::Folder(path) => {
                            strip(ui, ROW, Layout::left_to_right(Align::Center), |ui| {
                                fitted_path(
                                    ui,
                                    &path.to_string_lossy(),
                                    &folder,
                                    palette.text_muted,
                                );
                            });
                        }
                        Row::Item(path) => {
                            let copied = self
                                .copied
                                .is_some_and(|(row, until)| row == index && now < until);
                            if item(ui, path, &name, palette, copied) {
                                self.copied = Some((index, now + FEEDBACK.as_secs_f64()));
                                ctx.request_repaint();
                            }
                        }
                    });
                }
            });
            close
        });
        dialog::keep_focus(ctx, behind, close.id);
        close.clicked() || ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
    }
}

fn item(ui: &mut Ui, path: &Path, widths: &Widths, palette: Palette, copied: bool) -> bool {
    strip(ui, ROW, Layout::right_to_left(Align::Center), |ui| {
        let caption = if copied { "Copied" } else { "Copy path" };
        let button = ui
            .add_enabled_ui(path.to_str().is_some(), |ui| small_button(ui, caption))
            .inner;
        if button.gained_focus() {
            button.scroll_to_me(None);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(16.0);
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            fitted(ui, &name, widths, palette.text, MIDDLE, Sense::hover());
        });
        if button.clicked()
            && let Some(full) = path.to_str()
        {
            ui.ctx().copy_text(full.to_owned());
            return true;
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::rules::Scanned;
    use crate::testing::{painted_whole, themed};
    use desilt_core::rule::Rule;

    #[test]
    fn only_rules_with_protected_files_offer_a_keyboard_copy_action() {
        let mut found = crate::rules::testing::found(&[]);
        let context = Context::default();
        found.choose(0, &context);
        assert!(found.protected_items().is_none());
        found.choose(1, &context);
        let draw = |ui: &mut Ui, details: &mut Protected| {
            details.show(ui.ctx(), ui.ctx().content_rect());
        };
        let mut view = Harness::new_ui_state(themed(draw), found.protected_items().unwrap());
        view.run();
        view.get_by_label("Copy path").focus();
        view.run();
        assert!(view.get_by_label("Copy path").is_focused());
        view.key_press(Key::Enter);
        view.run_steps(2);
        assert!(painted_whole(&view).iter().any(|text| text == "Copied"));
    }

    #[test]
    fn protected_paths_group_by_parent_and_keep_equal_names_in_different_folders() {
        let first = Path::new("Profiles").join("A, {1}");
        let second = Path::new("Profiles").join("B");
        let entries = [
            second.join("Login Data"),
            first.join("Login Data-journal"),
            first.join("Login Data"),
            first.join("Login Data"),
            PathBuf::from("key4.db"),
        ];
        let problems = entries.into_iter().map(ScanProblem::Protected).collect();
        let rule = Scanned::of(0, &Rule::new("Profiles"), RuleScan::new(vec![], problems));
        let mut found = Found::new(vec![rule], &[]);
        assert!(found.protected_items().is_none());
        found.choose(0, &Context::default());
        let details = found.protected_items().unwrap();
        assert_eq!(details.count, 4);
        assert!(matches!(&details.rows[..],
            [Row::Item(single), Row::Folder(a), Row::Item(login), Row::Item(journal),
            Row::Folder(b), Row::Item(other)]
            if single == Path::new("key4.db") && a == &first && b == &second
            && login == &first.join("Login Data") && journal == &first.join("Login Data-journal")
            && other == &second.join("Login Data")));
    }
}
