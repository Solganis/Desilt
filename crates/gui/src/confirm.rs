//! The dialog that asks before anything is deleted.

use eframe::egui::{
    Align, Align2, CollapsingHeader, Color32, Context, Id, Key, Label, Layout, Modifiers, Rect,
    Response, RichText, Role, ScrollArea, Sense, Stroke, TextStyle, Ui, UiBuilder, Vec2,
    WidgetInfo,
};

use crate::dialog;
use crate::draw::{focus_ring, shows_focus};
use crate::label::{Widths, fitted};
use crate::locale::{message, tr};
use crate::rules::{Plan, label_of};
use crate::screen::caution;
use crate::text::{END, counted, format_size};
use crate::theme::{self, Palette, icon};
use crate::widgets::{self, Kind, LARGE_BUTTON, button, strip};

const WIDTH: f32 = 552.0;
const ROW_HEIGHT: f32 = 28.0;
const NAMED: usize = 5;
const NAME_HEIGHT: f32 = 22.0;
const SIZE_WIDTH: f32 = 96.0;
const PERMANENT: &str = "Desilt deletes files permanently without using the Recycle Bin and \
                         keeps protected files such as saved passwords and keys";
const ONLY_LISTED: &str = "Desilt deletes only files from this scan and folders left empty where \
                           rules allow, skipping new, replaced or resized files";
const DANGEROUS: &str = "I agree to use rules the authors consider dangerous";
const APPS: &str = "You can leave apps open";
const SKIP: &str = "Desilt will skip inaccessible files";
const SELECTION: &str = "View selection";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Cancel,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    Confirm,
    Selection,
    Processes,
}

#[derive(Debug)]
pub struct Confirm {
    plan: Plan,
    running: Option<Vec<String>>,
    quarantine: bool,
    agreed: bool,
    page: Page,
    return_to: Option<Id>,
    is_new: bool,
    refusal: Option<String>,
}

impl Confirm {
    pub fn new(plan: Plan) -> Self {
        Self {
            plan,
            running: Some(Vec::new()),
            quarantine: false,
            agreed: false,
            page: Page::Confirm,
            return_to: None,
            is_new: true,
            refusal: None,
        }
    }

    pub fn prepare(mut self, quarantine: bool) -> Self {
        self.quarantine = quarantine;
        let rules = self.plan.rules.iter().map(|(name, _)| name.as_str());
        self.running = desilt_core::platform::processes()
            .ok()
            .map(|names| crate::application::active(rules, &names));
        self
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn refuse(&mut self, why: String) {
        self.refusal = Some(why);
        self.is_new = true;
    }

    /// `behind` is the part of the window under the bar.
    pub fn show(&mut self, ctx: &Context, behind: Rect) -> Option<Answer> {
        let opening = std::mem::take(&mut self.is_new);
        let page = self.page;
        let escaped = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        let (answer, first) = dialog::show(ctx, behind, WIDTH, opening, |ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.push_id(page, |ui| {
                if page == Page::Confirm {
                    self.fill(ui, behind.height(), opening)
                } else {
                    let back = self.details(ui, behind.height(), opening);
                    if back.clicked() || escaped {
                        self.page = Page::Confirm;
                    }
                    (None, back.id)
                }
            })
            .inner
        });
        if opening {
            let focus = if page == Page::Confirm {
                self.return_to.take().unwrap_or(first)
            } else {
                first
            };
            ctx.memory_mut(|memory| memory.request_focus(focus));
        }
        if page != self.page {
            self.is_new = true;
            ctx.request_repaint();
        }
        dialog::keep_focus(ctx, behind, first);
        if escaped && page == Page::Confirm {
            Some(Answer::Cancel)
        } else {
            answer
        }
    }

    fn fill(&mut self, ui: &mut Ui, height: f32, opening: bool) -> (Option<Answer>, Id) {
        let palette = Palette::of(ui.ctx().theme());
        let (title, hint) = if self.quarantine {
            (
                "Move {} to Desilt Trash?",
                "Space is freed when you empty Desilt Trash",
            )
        } else {
            (
                "Permanently delete {}?",
                "Files will bypass the Recycle Bin",
            )
        };
        let title = message(title, &[&counted(self.plan.files, "file")]);
        let start = ui.cursor().top();
        ui.label(RichText::new(title).font(theme::strong(20.0)));
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.label(RichText::new(tr(hint)).color(palette.text_muted));
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.add_space(10.0);
        let available = height - (ui.cursor().top() - start) - LARGE_BUTTON.y - 84.0;
        let navigation = scrolling(Page::Confirm, available, opening)
            .show(ui, |ui| {
                let mut first = None;
                if let Some(reason) = &self.refusal {
                    caution(
                        ui,
                        &message("Nothing was deleted: {}", &[reason]),
                        Align::Min,
                        palette,
                    );
                }
                match &self.running {
                    None => caution(
                        ui,
                        tr("Could not check running applications"),
                        Align::Min,
                        palette,
                    ),
                    Some(names) if !names.is_empty() => {
                        let count = counted(names.len(), "process");
                        let apps = summary_row(ui, APPS, &count, true, palette);
                        first = Some(apps.id);
                        if apps.clicked() {
                            self.return_to = Some(apps.id);
                            self.page = Page::Processes;
                        }
                    }
                    Some(_) => {}
                }
                let count = counted(self.plan.rules.len(), "rule");
                let selection = summary_row(ui, SELECTION, &count, false, palette);
                if selection.clicked() {
                    self.return_to = Some(selection.id);
                    self.page = Page::Selection;
                }
                if !self.plan.unreviewed.is_empty() {
                    ui.spacing_mut().icon_width = 21.0;
                    ui.spacing_mut().interact_size.y = 44.0;
                    ui.checkbox(
                        &mut self.agreed,
                        RichText::new(tr(DANGEROUS)).color(palette.caution),
                    );
                }
                first.unwrap_or(selection.id)
            })
            .inner;
        let allowed = self.plan.unreviewed.is_empty() || self.agreed;
        let (answer, cancel) = actions(ui, self.quarantine, allowed);
        // Tab may land behind the dialog on the next frame. A lost pointer focus defaults to Cancel.
        let wrap = !opening && ui.memory(|memory| memory.focused().is_some());
        (answer, if wrap { navigation } else { cancel })
    }

    fn details(&self, ui: &mut Ui, height: f32, opening: bool) -> Response {
        let palette = Palette::of(ui.ctx().theme());
        let processes = self.page == Page::Processes;
        let title = if processes {
            "Open apps"
        } else {
            "Selection details"
        };
        let back = ui
            .horizontal(|ui| {
                let back = button(ui, Kind::Secondary, "Back");
                ui.label(RichText::new(tr(title)).font(theme::strong(18.0)));
                back
            })
            .inner;
        let area = (height - 120.0).min(430.0);
        scrolling(self.page, area, opening)
            .auto_shrink([false, processes])
            .show(ui, |ui| {
                for (key, delta) in [(Key::PageDown, -area), (Key::PageUp, area)] {
                    if ui.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
                        ui.scroll_with_delta(Vec2::new(0.0, delta));
                    }
                }
                if processes {
                    for name in self.running.iter().flatten() {
                        ui.label(name);
                    }
                    ui.label(
                        RichText::new(tr("Closing apps may let you clean more files"))
                            .color(palette.text_muted),
                    );
                    if !self.plan.developer.is_empty() {
                        caution(
                            ui,
                            tr("Clearing caches may interrupt builds or installs"),
                            Align::Min,
                            palette,
                        );
                    }
                } else {
                    self.selection(ui, palette);
                }
            });
        back
    }

    fn selection(&self, ui: &mut Ui, palette: Palette) {
        if !self.plan.unreviewed.is_empty() {
            caution(ui, tr("Dangerous rules"), Align::Min, palette);
            for rule in &self.plan.unreviewed {
                ui.label(rule);
            }
        }
        let plan = &self.plan;
        group(ui, "Personal data", plan.personal.len(), |ui| {
            for (name, warning) in &plan.personal {
                ui.label(RichText::new(name).strong());
                if let Some(warning) = warning {
                    ui.label(RichText::new(warning).color(palette.text_muted));
                }
            }
        });
        for (name, rules) in [
            ("Files to review", &plan.restricted),
            ("Developer files", &plan.developer),
        ] {
            group(ui, name, rules.len(), |ui| {
                for rule in rules {
                    ui.label(rule);
                }
            });
        }
        self.show_classes(ui, palette);
        ui.add_space(12.0);
        self.show_rules(ui, palette);
        let (explanation, details) = if self.quarantine {
            (
                "Files in Desilt Trash still use disk space and can be restored or permanently \
                 deleted in History",
                "Only files on this drive with the same ID and size are moved, leaving folders \
                 in place",
            )
        } else {
            (PERMANENT, ONLY_LISTED)
        };
        ui.add(Label::new(tr(explanation)).wrap());
        ui.add(Label::new(RichText::new(tr(details)).small().color(palette.text_muted)).wrap());
    }

    /// A row for each class with a ticked rule: its rules, its files counted once, their size.
    fn show_classes(&self, ui: &mut Ui, palette: Palette) {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (class, rules, totals) in &self.plan.classes {
            let row = strip(ui, ROW_HEIGHT, Layout::left_to_right(Align::Center), |ui| {
                let cell = |ui: &mut Ui, width: f32, text: RichText| {
                    let size = Vec2::new(width, ROW_HEIGHT);
                    let (place, _) = ui.allocate_exact_size(size, Sense::hover());
                    let in_a_row = Layout::left_to_right(Align::Center);
                    let mut cell = ui.new_child(UiBuilder::new().max_rect(place).layout(in_a_row));
                    cell.label(text);
                };
                let muted = |text: String| RichText::new(text).color(palette.text_muted);
                let class = RichText::new(label_of(*class)).font(theme::strong(14.0));
                cell(ui, 110.0, class);
                cell(ui, 100.0, muted(counted(*rules, "rule")));
                cell(ui, 130.0, muted(counted(totals.files, "file")));
                let from_the_right = Layout::right_to_left(Align::Center);
                ui.with_layout(from_the_right, |ui| ui.label(format_size(totals.bytes)));
                ui.max_rect()
            });
            let under = Stroke::new(1.0, palette.line);
            ui.painter().hline(row.x_range(), row.bottom() - 0.5, under);
        }
    }

    /// The largest ticked rules with what each lists, and how many more there are.
    fn show_rules(&self, ui: &mut Ui, palette: Palette) {
        let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
        let muted = |text: String| RichText::new(text).small().color(palette.text_muted);
        let in_a_row = Layout::left_to_right(Align::Center);
        for (name, bytes) in self.plan.rules.iter().take(NAMED) {
            strip(ui, NAME_HEIGHT, in_a_row, |ui| {
                let room = Vec2::new(ui.available_width() - SIZE_WIDTH, NAME_HEIGHT);
                let (place, _) = ui.allocate_exact_size(room, Sense::hover());
                let mut cell = ui.new_child(UiBuilder::new().max_rect(place).layout(in_a_row));
                fitted(&mut cell, name, &small, palette.text, END, Sense::hover());
                let from_the_right = Layout::right_to_left(Align::Center);
                ui.with_layout(from_the_right, |ui| ui.label(muted(format_size(*bytes))));
            });
        }
        let more = self.plan.rules.len().saturating_sub(NAMED);
        if more > 0 {
            let more = format!("{} {}", tr("and"), counted(more, "more rule"));
            strip(ui, NAME_HEIGHT, in_a_row, |ui| ui.label(muted(more)));
        }
        ui.add_space(12.0);
        ui.spacing_mut().item_spacing.y = 12.0;
    }
}

fn scrolling(page: Page, height: f32, opening: bool) -> ScrollArea {
    let area = ScrollArea::vertical()
        .id_salt(page)
        .max_height(height.max(ROW_HEIGHT));
    if opening {
        area.vertical_scroll_offset(0.0)
    } else {
        area
    }
}

fn group(ui: &mut Ui, name: &str, count: usize, add: impl FnOnce(&mut Ui)) {
    if count > 0 {
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 36.0;
            CollapsingHeader::new(format!("{} ({count})", tr(name)))
                .id_salt(name)
                .show(ui, add);
        });
    }
}

fn summary_row(ui: &mut Ui, name: &str, count: &str, info: bool, palette: Palette) -> Response {
    let title = tr(name);
    let hint = tr(SKIP);
    let width = ui.available_width();
    let inset = if info { 38.0 } else { 0.0 };
    let painter = ui.painter();
    let tail = painter.layout_no_wrap(count.to_owned(), theme::strong(13.0), palette.accent);
    let available = (width - inset - tail.size().x - 38.0).max(1.0);
    let label = painter.layout(
        title.to_owned(),
        theme::strong(14.0),
        palette.text,
        available,
    );
    let detail = info.then(|| {
        painter.layout(
            hint.to_owned(),
            TextStyle::Body.resolve(ui.style()),
            palette.text_muted,
            available,
        )
    });
    let content = label.size().y + detail.as_ref().map_or(0.0, |text| text.size().y + 2.0);
    let size = Vec2::new(width, (content + 18.0).max(44.0));
    let (rect, response) = widgets::click_target(ui, size);
    response.widget_info(|| {
        let name = if info {
            format!("{title} · {hint} · {count}")
        } else {
            format!("{title} · {count}")
        };
        WidgetInfo::labeled(Role::Button, ui.is_enabled(), name)
    });
    let painter = ui.painter();
    let background = if info {
        palette.sunk
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(
        rect,
        6,
        widgets::lit(&response, [background, palette.hovered, palette.pressed]),
    );
    let start = rect.left_center() + Vec2::new(inset, -content / 2.0);
    let below = start + Vec2::new(0.0, label.size().y + 2.0);
    painter.galley(start, label, palette.text);
    if let Some(detail) = detail {
        painter.text(
            start - Vec2::new(26.0, 0.0),
            Align2::LEFT_TOP,
            icon::INFO,
            theme::icon_font(18.0),
            palette.accent,
        );
        painter.galley(below, detail, palette.text_muted);
    }
    let end = rect.right_center() - Vec2::new(28.0 + tail.size().x, tail.size().y / 2.0);
    painter.galley(end, tail, palette.accent);
    widgets::chevron(painter, rect, palette.accent);
    if shows_focus(&response) {
        focus_ring(painter, rect.shrink(2.0), 6, palette);
    }
    response
}

fn actions(ui: &mut Ui, trash: bool, allowed: bool) -> (Option<Answer>, Id) {
    strip(
        ui,
        LARGE_BUTTON.y,
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let size = Vec2::new((ui.available_width() - 12.0) / 2.0, LARGE_BUTTON.y);
            let cancel = widgets::labeled(ui, Kind::Secondary, "Cancel", size, 8.0);
            let (kind, label) = if trash {
                (Kind::Primary, "Move to Trash")
            } else {
                (Kind::Danger, "Delete permanently")
            };
            let submit = ui
                .add_enabled_ui(allowed, |ui| widgets::labeled(ui, kind, label, size, 8.0))
                .inner;
            let answer = if cancel.clicked() {
                Some(Answer::Cancel)
            } else if submit.clicked() && !ui.input(|input| input.key_pressed(Key::Enter)) {
                Some(Answer::Delete)
            } else {
                None
            };
            (answer, cancel.id)
        },
    )
}

#[cfg(test)]
mod tests;
