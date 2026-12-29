//! A screen that says one thing in the middle of the window: a mark, a title, lines, a button.

use std::borrow::Cow;
use std::time::Duration;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    Align, Label, Layout, Pos2, Rect, RichText, Role, ScrollArea, Sense, TextFormat, TextStyle, Ui,
    UiBuilder, Vec2, WidgetInfo,
};

use crate::draw::{sign, spinner};
use crate::label::glyph;
use crate::theme::{self, Palette, icon};
use crate::widgets::{Kind, LARGE_BUTTON, large_button, large_button_width, link};

const WIDTH: f32 = 520.0;
const MARGIN: f32 = 24.0;
const FOOTER_HEIGHT: f32 = 52.0;
const MARK: f32 = 28.0;
/// The sign of the program over the screen the window opens on.
const SIGN: f32 = 56.0;
/// Between two counters, and between two buttons.
const COUNTER_GAP: f32 = 40.0;
const BUTTON_GAP: f32 = 8.0;
const BAR_WIDTH: f32 = 408.0;
/// Nothing else asks for frames while work runs, so the bar asks for one this often.
const REFRESH: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    /// The sign of the program.
    Sign,
    /// Turns for as long as it is shown.
    Spinner,
    Check,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Muted,
    /// Muted and smaller.
    Aside,
    /// After a warning sign.
    Caution,
}

#[derive(Debug)]
struct Footer {
    left: Option<String>,
    right: String,
    action: &'static str,
}

#[derive(Debug)]
pub struct Screen<'text> {
    mark: Mark,
    title: Cow<'text, str>,
    /// A number over what it counts.
    counters: Vec<(String, &'static str)>,
    /// The thousandths of the work done.
    progress: Option<u16>,
    lines: Vec<(Tone, Cow<'text, str>)>,
    buttons: Vec<(Kind, &'static str, Option<String>)>,
    is_enabled: bool,
    footer: Option<Footer>,
    below: Vec<(Tone, Cow<'text, str>)>,
}

impl<'text> Screen<'text> {
    pub fn new(mark: Mark, title: impl Into<Cow<'text, str>>) -> Self {
        Self {
            mark,
            title: title.into(),
            counters: Vec::new(),
            progress: None,
            lines: Vec::new(),
            buttons: Vec::new(),
            is_enabled: true,
            footer: None,
            below: Vec::new(),
        }
    }

    pub fn line(mut self, tone: Tone, text: impl Into<Cow<'text, str>>) -> Self {
        self.lines.push((tone, text.into()));
        self
    }

    /// A line for each of `texts`, which can be none.
    pub fn lines(mut self, tone: Tone, texts: impl IntoIterator<Item = String>) -> Self {
        let texts = texts.into_iter();
        self.lines
            .extend(texts.map(|text| (tone, Cow::Owned(text))));
        self
    }

    pub fn counter(mut self, value: String, counted: &'static str) -> Self {
        self.counters.push((value, counted));
        self
    }

    /// A bar under the counters, filled by `done` of `all`.
    pub fn progress(mut self, done: usize, all: usize) -> Self {
        let wide = |count: usize| u128::try_from(count).unwrap_or(u128::MAX);
        let thousandths = wide(done.min(all)) * 1000 / wide(all.max(1));
        let thousandths = u16::try_from(thousandths).unwrap_or(1000);
        self.progress = Some(thousandths);
        let value = if done > 0 && all > 0 && thousandths < 10 {
            "<1%".to_owned()
        } else {
            format!("{}%", thousandths / 10)
        };
        self.counter(value, "progress")
    }

    pub fn button(mut self, kind: Kind, name: &'static str) -> Self {
        self.buttons.push((kind, name, None));
        self
    }

    pub fn button_with_hint(mut self, kind: Kind, name: &'static str, hint: String) -> Self {
        self.buttons.push((kind, name, Some(hint)));
        self
    }

    /// The buttons are shown and take no press.
    pub fn switched_off(mut self) -> Self {
        self.is_enabled = false;
        self
    }

    /// A small line under the buttons.
    pub fn footnote(mut self, text: impl Into<Cow<'text, str>>) -> Self {
        self.below.push((Tone::Aside, text.into()));
        self
    }

    /// A line under the buttons for each of `texts`, which can be none.
    pub fn below(mut self, tone: Tone, texts: impl IntoIterator<Item = String>) -> Self {
        let texts = texts.into_iter();
        self.below
            .extend(texts.map(|text| (tone, Cow::Owned(text))));
        self
    }

    /// A footer action follows the main buttons in keyboard order.
    pub fn footer(mut self, left: Option<String>, right: String, action: &'static str) -> Self {
        self.footer = Some(Footer {
            left,
            right,
            action,
        });
        self
    }

    /// Says which of the buttons was pressed, by its place.
    pub fn show(&self, ui: &mut Ui) -> Option<usize> {
        let id = ui.scope_id().with("screen");
        let known: Option<f32> = ui.data(|data| data.get_temp(id));
        let mut room = ui.available_rect_before_wrap();
        let footer = self.footer.as_ref().map(|footer| {
            let mut rect = room.shrink2(Vec2::new(MARGIN, 0.0));
            rect.min.y = (room.bottom() - FOOTER_HEIGHT).max(room.top());
            room.max.y = rect.top();
            (footer, rect)
        });
        let width = (room.width() - 2.0 * MARGIN).min(WIDTH);
        // The height of the column is the one it had in the pass before.
        let above = ((room.height() - known.unwrap_or_default()) / 2.0).max(MARGIN);
        let whole_room = ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(room.height());
        let scrolled = whole_room.show(ui, |ui| {
            let top_left = Pos2::new(room.center().x - width / 2.0, ui.cursor().top() + above);
            let column = Rect::from_min_size(top_left, Vec2::new(width, room.height()));
            let centered = Layout::top_down(Align::Center);
            let builder = UiBuilder::new().max_rect(column).layout(centered);
            let shown = ui.scope_builder(builder, |ui| self.fill(ui));
            ui.add_space(MARGIN);
            (shown.inner, shown.response.rect.height())
        });
        let (is_pressed, height) = scrolled.inner;
        if known.is_none_or(|known| (known - height).abs() > 0.5) {
            ui.data_mut(|data| data.insert_temp(id, height));
            ui.ctx().request_discard("a screen learned its height");
        }
        let manage = footer.is_some_and(|(footer, rect)| footer.show(ui, rect));
        is_pressed.or(manage.then_some(self.buttons.len()))
    }

    fn fill(&self, ui: &mut Ui) -> Option<usize> {
        let palette = Palette::of(ui.ctx().theme());
        ui.spacing_mut().item_spacing.y = 8.0;
        crate::motion::status(ui, |ui| self.show_status(ui, palette));
        let pressed = self.show_buttons(ui);
        if !self.below.is_empty() {
            ui.add_space(12.0);
        }
        for (tone, text) in &self.below {
            say(ui, *tone, text, palette);
        }
        pressed
    }

    fn show_status(&self, ui: &mut Ui, palette: Palette) {
        match self.mark {
            Mark::None => {}
            Mark::Sign => {
                let (place, _) = ui.allocate_exact_size(Vec2::splat(SIGN), Sense::hover());
                sign(ui.painter(), place, palette.accent);
                ui.add_space(8.0);
            }
            Mark::Spinner => {
                spinner(ui, MARK);
                ui.add_space(8.0);
            }
            Mark::Check => {
                glyph(ui, icon::CHECK, MARK, palette.accent);
                ui.add_space(4.0);
            }
            Mark::Warning => {
                glyph(ui, icon::WARNING, MARK, palette.caution);
                ui.add_space(4.0);
            }
        }
        line(
            ui,
            RichText::new(crate::locale::tr(self.title.as_ref())).font(theme::strong(22.0)),
        );
        if !self.counters.is_empty() {
            ui.add_space(4.0);
            self.show_counters(ui, palette);
            ui.add_space(4.0);
        }
        if let Some(thousandths) = self.progress {
            crate::widgets::progress_bar(ui, BAR_WIDTH, thousandths);
            ui.ctx().request_repaint_after(REFRESH);
        }
        for (tone, text) in &self.lines {
            let tone = match (self.mark, *tone) {
                (Mark::Warning, Tone::Caution) => Tone::Plain,
                _ => *tone,
            };
            say(ui, tone, text, palette);
        }
    }

    /// The counters side by side in the middle of the column, each a number over a word or two.
    fn show_counters(&self, ui: &mut Ui, palette: Palette) {
        let (strong, small) = (theme::strong(20.0), TextStyle::Small.resolve(ui.style()));
        let painter = ui.painter();
        let sizes = self.counters.iter().map(|(value, counted)| {
            let value = painter.layout_no_wrap(value.clone(), strong.clone(), palette.text);
            let counted = painter.layout_no_wrap(
                crate::locale::tr(counted).to_owned(),
                small.clone(),
                palette.text,
            );
            let width = value.size().x.max(counted.size().x);
            Vec2::new(width, value.size().y + 2.0 + counted.size().y)
        });
        let mut sizes: Vec<Vec2> = sizes.collect();
        // Reserve equal columns so the values don't slide as the number of digits changes.
        let gap = if self.progress.is_some() {
            12.0
        } else {
            COUNTER_GAP
        };
        let count = f32::from(u16::try_from(sizes.len()).unwrap_or(u16::MAX));
        let room = ui.available_width();
        let ideal = (BAR_WIDTH.min(room) + gap) / count - gap;
        let widest = sizes.iter().map(|size| size.x).fold(ideal, f32::max);
        if (widest + gap) * count - gap <= room {
            for size in &mut sizes {
                size.x = widest;
            }
        }
        let width = sizes.iter().map(|size| size.x + gap).sum::<f32>() - gap;
        let height = sizes.iter().map(|size| size.y).fold(0.0, f32::max);
        let (row, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let mut left = row.left();
        for ((value, counted), size) in self.counters.iter().zip(sizes) {
            let place = Rect::from_min_size(Pos2::new(left, row.top()), size);
            let stacked = Layout::top_down(Align::Center);
            let mut pair = ui.new_child(UiBuilder::new().max_rect(place).layout(stacked));
            pair.spacing_mut().item_spacing.y = 2.0;
            pair.label(RichText::new(value).font(strong.clone()));
            pair.label(
                RichText::new(crate::locale::tr(counted))
                    .small()
                    .color(palette.text_muted),
            );
            left += size.x + gap;
        }
    }

    /// The buttons side by side in the middle of the column.
    fn show_buttons(&self, ui: &mut Ui) -> Option<usize> {
        if self.buttons.is_empty() {
            return None;
        }
        ui.add_space(16.0);
        let widths = self.buttons.iter();
        let widths = widths.map(|(_, name, _)| large_button_width(ui, name) + BUTTON_GAP);
        let row = Vec2::new(widths.sum::<f32>() - BUTTON_GAP, LARGE_BUTTON.y);
        let in_a_row = Layout::left_to_right(Align::Center);
        let shown = ui.allocate_ui_with_layout(row, in_a_row, |ui| {
            ui.spacing_mut().item_spacing.x = BUTTON_GAP;
            let add_buttons = |ui: &mut Ui| {
                let buttons = self.buttons.iter();
                let presses = buttons.map(|(kind, name, hint)| {
                    let response = large_button(ui, *kind, name);
                    if let Some(hint) = hint {
                        crate::label::described_tip(&response, hint);
                    }
                    response.clicked()
                });
                let presses: Vec<bool> = presses.collect();
                presses.iter().position(|&is_pressed| is_pressed)
            };
            ui.add_enabled_ui(self.is_enabled, add_buttons).inner
        });
        shown.inner
    }
}

impl Footer {
    fn show(&self, ui: &mut Ui, rect: Rect) -> bool {
        let palette = Palette::of(ui.ctx().theme());
        let layout = Layout::right_to_left(Align::Center);
        let mut row = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
        row.spacing_mut().item_spacing.x = 6.0;
        let pressed = link(&mut row, self.action).clicked();
        row.label(RichText::new("·").color(palette.text_muted));
        row.label(RichText::new(&self.right).color(palette.text_muted));
        if let Some(last) = &self.left {
            row.add_space(12.0);
            row.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(last).color(palette.text_muted)).truncate());
            });
        }
        pressed
    }
}

/// A line after a warning sign that wraps, each of its lines at `side` of the room.
pub fn caution(ui: &mut Ui, text: &str, side: Align, palette: Palette) {
    caution_within(ui, text, side, palette, usize::MAX);
}

/// As `caution`, and what does not fit `rows` lines is left out for an ellipsis.
pub fn caution_within(ui: &mut Ui, text: &str, side: Align, palette: Palette, rows: usize) {
    let body = TextStyle::Body.resolve(ui.style());
    let mut signed = LayoutJob::default();
    signed.wrap.max_rows = rows;
    let sign = TextFormat::simple(theme::icon_font(14.0), palette.caution);
    signed.append(icon::WARNING, 0.0, sign);
    signed.append(text, 6.0, TextFormat::simple(body, palette.text));
    let line = ui.add(Label::new(signed).wrap().halign(side));
    line.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
}

fn say(ui: &mut Ui, tone: Tone, text: &str, palette: Palette) {
    let text = RichText::new(crate::locale::tr(text));
    let text = match tone {
        Tone::Plain => text,
        Tone::Muted => text.color(palette.text_muted),
        Tone::Aside => text.small().color(palette.text_muted),
        Tone::Caution => {
            caution(ui, text.text(), Align::Center, palette);
            return;
        }
    };
    line(ui, text);
}

/// A text that wraps in the column with each of its lines in the middle.
fn line(ui: &mut Ui, text: RichText) {
    ui.add(Label::new(text).wrap().halign(Align::Center));
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use eframe::egui::epaint::ClippedShape;
    use eframe::egui::{Shape, Vec2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use rstest::rstest;

    use super::*;
    use crate::testing::{filled, inked, painted, themed};

    const LONG: &str = "Caches, temporary files, logs and crash reports, found by 4,058 Winapp2 \
                        rules · Nothing is deleted until you choose";

    type Shown = (Screen<'static>, u32);

    fn screen(mark: Mark) -> Screen<'static> {
        let screen = Screen::new(mark, "Scan for junk files").line(Tone::Plain, LONG);
        screen.line(Tone::Muted, "Muted").line(Tone::Aside, "Aside")
    }

    fn window(screen: Screen<'static>, size: Vec2) -> Harness<'static, Shown> {
        let show = |ui: &mut Ui, (screen, presses): &mut Shown| {
            let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
            let pressed = ui.scope_builder(whole_window, |ui| screen.show(ui));
            *presses += u32::from(pressed.inner.is_some());
        };
        let sized = Harness::builder().with_size(size);
        let mut harness = sized.build_ui_state(themed(show), (screen, 0));
        harness.run_steps(3);
        harness
    }

    #[test]
    fn screen_stands_in_the_middle_of_the_window_and_wraps_in_its_column() {
        let size = Vec2::new(1280.0, 720.0);
        let harness = window(screen(Mark::None).button(Kind::Primary, "Scan"), size);

        let title = harness.get_by_label("Scan for junk files").rect();
        let long = harness.get_by_label(LONG).rect();
        let scan = harness.get_by_label("Scan").rect();
        let middle = size / 2.0;
        assert!((title.center().x - middle.x).abs() < 1.0, "{title:?}");
        assert!((scan.center().x - middle.x).abs() < 1.0, "{scan:?}");
        assert!(long.width() <= 520.0 && long.height() > 30.0, "{long:?}");
        assert!(long.width() > 400.0, "{long:?}");
        let (above, below) = (title.top(), size.y - scan.bottom());
        assert!((above - below).abs() < 1.5, "{above} above, {below} below");
    }

    #[test]
    fn screen_that_takes_the_place_of_another_stands_in_the_middle_in_its_first_frame() {
        let size = Vec2::new(800.0, 600.0);
        let mut harness = window(screen(Mark::None).button(Kind::Primary, "Scan"), size);
        let button_before = harness.get_by_label("Scan").rect();

        harness.state_mut().0 = screen(Mark::Warning).footnote("A footnote");
        harness.step();

        let title = harness.get_by_label("Scan for junk files").rect();
        let footnote = harness.get_by_label("A footnote").rect();
        let (above, below) = (title.top() - 28.0 - 4.0 - 8.0, size.y - footnote.bottom());
        assert!((above - below).abs() < 1.5, "{above} above, {below} below");
        assert!(button_before.center().y > 300.0 && harness.query_by_label("Scan").is_none());
    }

    #[test]
    fn screen_taller_than_the_window_keeps_its_margin_and_can_be_scrolled_to_its_end() {
        let size = Vec2::new(760.0, 420.0);
        let long = "cannot read a rule file whose path goes on and on ".repeat(60);
        let tall = Screen::new(Mark::Warning, "No rules loaded").line(Tone::Muted, long);
        let mut harness = window(tall.footnote("A footnote"), size);
        let title = harness.get_by_label("No rules loaded").rect();
        let out_of_sight = harness.get_by_label("A footnote").rect();

        harness.get_by_label("A footnote").scroll_to_me();
        harness.run_steps(4);

        let footnote = harness.get_by_label("A footnote").rect();
        assert!(
            (title.top() - MARGIN - 28.0 - 4.0 - 8.0).abs() < 1.0,
            "{title:?}"
        );
        assert!(out_of_sight.top() > size.y, "{out_of_sight:?}");
        assert!(footnote.bottom() <= size.y - MARGIN + 1.0, "{footnote:?}");
        assert!(painted(&harness).contains(&"A footnote".to_owned()));
    }

    #[test]
    fn screen_keeps_to_a_narrow_window_and_its_button_is_pressed() {
        let size = Vec2::new(400.0, 420.0);
        let mut harness = window(screen(Mark::Check).button(Kind::Primary, "Scan"), size);

        harness.get_by_label("Scan").click();
        harness.run_steps(2);

        let long = harness.get_by_label(LONG).rect();
        assert!(
            long.left() >= MARGIN && long.right() <= size.x - MARGIN,
            "{long:?}"
        );
        assert_eq!(harness.state().1, 1);
        assert!(harness.query_by_label(icon::CHECK).is_none());
    }

    #[test]
    fn button_that_is_switched_off_takes_no_press_and_a_footnote_stands_last() {
        let size = Vec2::new(800.0, 600.0);
        let off = screen(Mark::Spinner).button(Kind::Secondary, "Stop");
        let mut harness = window(off.switched_off(), size);

        harness.get_by_label("Stop").click();
        harness.run_steps(2);
        let is_off = harness.get_by_label("Stop").accesskit_node().is_disabled();
        let with_a_footnote = window(screen(Mark::Warning).footnote("A footnote"), size);

        assert!(is_off && harness.state().1 == 0);
        let footnote = with_a_footnote.get_by_label("A footnote").rect();
        let aside = with_a_footnote.get_by_label("Aside").rect();
        assert!(footnote.top() > aside.bottom() + 12.0, "{footnote:?}");
        assert!(with_a_footnote.query_by_role(Role::Button).is_none());
        assert!(harness.query_by_label("A footnote").is_none());
    }

    #[test]
    fn narrow_counters_keep_their_natural_widths_when_equal_columns_would_overflow() {
        let total = "1,234,567,890";
        let screen = Screen::new(Mark::None, "Results")
            .counter(total.to_owned(), "files found")
            .counter("3".into(), "rules");
        let size = Vec2::new(300.0, 380.0);
        let harness = window(screen, size);
        let visible = crate::testing::painted_whole(&harness);
        for text in [total, "files found", "3", "rules"] {
            assert!(visible.iter().any(|label| label == text), "{visible:?}");
        }
        let files = harness.get_by_label(total).rect();
        let rules = harness.get_by_label("rules").rect();
        assert!(rules.left() - files.right() >= COUNTER_GAP - 1.0);
        assert!(files.left() >= MARGIN - 1.0 && rules.right() <= size.x - MARGIN + 1.0);
    }

    #[test]
    fn counters_stand_side_by_side_and_a_press_names_its_button() {
        let screen = Screen::new(Mark::Check, String::from("Deleted 2 files, 3.0 KiB"))
            .counter("1,104".to_owned(), "files deleted")
            .counter("1.9 GiB".to_owned(), "size of deleted files")
            .line(Tone::Caution, "1 file could not be deleted and was kept")
            .button(Kind::Secondary, "Open log")
            .button(Kind::Primary, "Scan again");
        let show = |ui: &mut Ui, (screen, pressed): &mut (Screen<'static>, Vec<usize>)| {
            let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
            let shown = ui.scope_builder(whole_window, |ui| screen.show(ui));
            pressed.extend(shown.inner);
        };
        let sized = Harness::builder().with_size(Vec2::new(1280.0, 720.0));
        let mut harness = sized.build_ui_state(themed(show), (screen, Vec::new()));
        harness.run_steps(3);
        let palette = Palette::of(harness.ctx.theme());

        let rect_of = |name: &str| harness.get_by_label(name).rect();
        let (files, deleted) = (rect_of("1,104"), rect_of("files deleted"));
        let (size, caption) = (rect_of("1.9 GiB"), rect_of("size of deleted files"));
        let (open, again) = (rect_of("Open log"), rect_of("Scan again"));
        let kept = rect_of("1 file could not be deleted and was kept");
        let sign = inked(
            &harness,
            &format!("{}1 file could not be deleted and was kept", icon::WARNING),
        );
        harness.get_by_label("Scan again").click();
        harness.run();
        harness.get_by_label("Open log").click();
        harness.run();

        assert_eq!(harness.state().1, [1, 0]);
        assert!(
            (files.center().x - deleted.center().x).abs() < 0.6,
            "{files:?}"
        );
        assert!(
            (size.center().x - caption.center().x).abs() < 0.6,
            "{size:?}"
        );
        assert!(deleted.top() >= files.bottom() && caption.top() >= size.bottom());
        let (first, second) = (files.union(deleted), size.union(caption));
        assert!(
            second.left() - first.right() >= COUNTER_GAP - 0.6,
            "{first:?} {second:?}"
        );
        assert!((f32::midpoint(files.center().x, size.center().x) - 640.0).abs() < 1.0);
        assert!(
            (again.left() - open.right() - 8.0).abs() < 0.6,
            "{open:?} {again:?}"
        );
        assert!((open.union(again).center().x - 640.0).abs() < 1.0);
        assert!((kept.center().x - 640.0).abs() < 1.0 && kept.top() > caption.bottom());
        assert_eq!(sign, [(palette.caution, 14.0)]);
    }

    #[rstest]
    #[case::normal(1280.0, 720.0)]
    #[case::compact(760.0, 420.0)]
    fn idle_footer_keeps_cleanup_and_rules_at_opposite_edges(
        #[case] width: f32,
        #[case] height: f32,
    ) {
        let last = "Last cleanup · 14 Oct 2026 · 101.5 GiB";
        let screen = Screen::new(Mark::Sign, "Scan for junk files")
            .line(Tone::Muted, "Nothing is deleted until you choose")
            .button(Kind::Primary, "Scan")
            .footer(Some(last.to_owned()), "4,924 rules".to_owned(), "Manage");
        let show = |ui: &mut Ui, (screen, pressed): &mut (Screen<'static>, Vec<usize>)| {
            let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
            pressed.extend(ui.scope_builder(whole_window, |ui| screen.show(ui)).inner);
        };
        let sized = Harness::builder().with_size(Vec2::new(width, height));
        let mut harness = sized.build_ui_state(themed(show), (screen, Vec::new()));
        harness.run_steps(3);

        let scan = harness.get_by_label("Scan").rect();
        let count = harness.get_by_label("4,924 rules").rect();
        let manage = harness.get_by_role_and_label(Role::Link, "Manage").rect();
        let cleanup = harness.get_by_label(last).rect();
        let all = crate::testing::painted_whole(&harness);
        for label in ["Scan", last, "4,924 rules", "Manage"] {
            assert!(all.iter().any(|text| text == label), "{label}: {all:?}");
        }
        let sign = |shape: &ClippedShape| match &shape.shape {
            Shape::Mesh(mesh) => Some(mesh.calc_bounds().size()),
            _ => None,
        };
        let has_the_sign = harness
            .output()
            .shapes
            .iter()
            .filter_map(sign)
            .eq([Vec2::splat(56.0)]);
        harness.get_by_role_and_label(Role::Link, "Manage").click();
        harness.run();
        harness.get_by_label("Scan").click();
        harness.run();

        assert_eq!(harness.state().1, [1, 0]);
        assert_eq!(scan.size(), Vec2::new(200.0, 44.0));
        assert!(has_the_sign && cleanup.top() > scan.bottom());
        assert!(cleanup.right() < count.left() && count.right() < manage.left());
        assert!((cleanup.left() - MARGIN).abs() <= 1.0);
        assert!((width - manage.right() - MARGIN).abs() <= 1.0);
        for rect in [count, cleanup, manage] {
            assert!(
                (rect.center().y - (height - FOOTER_HEIGHT / 2.0)).abs() <= 1.0,
                "{rect:?}"
            );
        }
    }

    #[rstest]
    #[case::a_quarter(1, 4, 25.0, 102.0)]
    #[case::two_thirds(2, 3, 66.0, 271.728)]
    #[case::nothing_to_do(0, 0, 0.0, 0.0)]
    #[case::started(1, 500, 0.0, 0.816)]
    #[case::more_than_all(7, 4, 100.0, 408.0)]
    #[case::a_share_a_float_holds_a_hair_under(29, 100, 29.0, 118.32)]
    #[case::all_of_the_most_there_can_be(usize::MAX, usize::MAX, 100.0, 408.0)]
    #[case::half_of_the_most_there_can_be(usize::MAX / 2, usize::MAX, 49.0, 203.592)]
    fn progress_bar_stands_under_the_counters_and_tells_how_much_is_done(
        #[case] done: usize,
        #[case] all: usize,
        #[case] percent: f64,
        #[case] width: f32,
    ) {
        let working = Screen::new(Mark::None, "Scanning")
            .counter("1,104".to_owned(), "files found")
            .progress(done, all)
            .line(Tone::Aside, "1 of 4 rules checked");
        let harness = window(working, Vec2::new(1280.0, 720.0));
        let palette = Palette::of(harness.ctx.theme());

        let bar = harness.get_by_role(Role::ProgressIndicator);
        let counted = harness.get_by_label("files found").rect();
        let said = harness.get_by_label("1 of 4 rules checked").rect();

        assert_eq!(bar.accesskit_node().numeric_value(), Some(percent));
        let bar = bar.rect();
        assert_eq!((bar.width(), bar.height()), (408.0, 12.0));
        let percent = if done > 0 && percent == 0.0 {
            "<1%".to_owned()
        } else {
            format!("{percent}%")
        };
        assert!(crate::testing::painted_whole(&harness).contains(&percent));
        assert!((bar.center().x - 640.0).abs() < 1.0, "{bar:?}");
        assert!(bar.top() > counted.bottom() && said.top() > bar.bottom());
        let track = palette.line.lerp_to_gamma(palette.text_muted, 0.2);
        assert!(filled(&harness, track).contains(&bar));
        let done = filled(&harness, palette.accent);
        if width == 0.0 {
            assert_eq!(done, []);
            return;
        }
        assert_eq!(done.len(), 1);
        let (left, wide) = (done[0].left() - bar.left(), done[0].width() - width);
        assert!(left.abs() < 0.01 && wide.abs() < 0.01, "{done:?}");
    }

    #[test]
    fn progress_bar_keeps_to_a_narrow_column_and_asks_for_a_frame_now_and_then() {
        let working = Screen::new(Mark::None, "Deleting files").progress(1, 2);
        let show = |ui: &mut Ui, screen: &mut Screen<'static>| {
            let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
            ui.scope_builder(whole_window, |ui| screen.show(ui));
        };
        let narrow = Harness::builder().with_size(Vec2::new(300.0, 420.0));
        let mut harness = narrow.build_ui_state(themed(show), working);
        harness.run_steps(3);
        let delays = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::clone(&delays);
        harness.ctx.set_request_repaint_callback(move |info| {
            asked.lock().unwrap().push(info.delay);
        });

        harness.step();

        let bar = harness.get_by_role(Role::ProgressIndicator).rect();
        assert_eq!(bar.width(), 300.0 - 2.0 * MARGIN);
        assert_eq!(*delays.lock().unwrap(), [REFRESH]);
    }

    #[test]
    fn caution_within_some_lines_takes_no_more_room_than_they_do() {
        let show = |ui: &mut Ui, rows: &mut usize| {
            let palette = Palette::of(ui.ctx().theme());
            ui.set_max_width(200.0);
            caution_within(ui, LONG, Align::Min, palette, *rows);
        };
        let height = |rows: usize| {
            let sized = Harness::builder().with_size(Vec2::new(400.0, 300.0));
            let mut harness = sized.build_ui_state(themed(show), rows);
            harness.run();
            harness.get_by_label(LONG).rect().height()
        };

        let (one, two, whole) = (height(1), height(2), height(usize::MAX));

        assert!(one < two && two < whole, "{one} {two} {whole}");
        assert!((two - 2.0 * one).abs() < 4.0, "{one} {two}");
    }
}
