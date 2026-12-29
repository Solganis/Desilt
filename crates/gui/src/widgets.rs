//! The controls of the window. Each tells a screen reader, and the tests, its name.

use std::sync::Arc;

use eframe::egui::{
    Align, Align2, Color32, CornerRadius, Direction, Frame, Galley, Id, Key, Layout, Margin,
    Modifiers, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextEdit,
    TextStyle, Ui, UiBuilder, Vec2, WidgetInfo, accesskit,
};

use crate::draw::{focus_ring, shows_focus};
use crate::label::tip;
use crate::text::grouped;
use crate::theme::{self, Palette, icon};

pub const BUTTON_HEIGHT: f32 = 32.0;
const BUTTON_PADDING: f32 = 16.0;
/// The height of a button in the middle of a screen, and the width it takes at least.
pub const LARGE_BUTTON: Vec2 = Vec2::new(200.0, 44.0);
pub const FIELD_HEIGHT: f32 = 28.0;
/// What the window keeps free at its sides.
pub const EDGE: f32 = 16.0;
pub const SEARCH_WIDTH: f32 = 120.0;
/// What a segment keeps free before its text and after its count.
const SEGMENT_PADDING: f32 = 8.0;
const RADIUS: u8 = 4;
const TICK: f32 = 16.0;
pub const TABLE_TICK_WIDTH: f32 = EDGE + TICK + 8.0;
const SWITCH: Vec2 = Vec2::new(36.0, 20.0);
/// The arrow of the column a table is sorted by, and with the gap beside it.
const ARROW: f32 = 10.0;
const ARROW_ROOM: f32 = ARROW + 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one thing to do next.
    Primary,
    Secondary,
    /// What cannot be taken back.
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ticked {
    No,
    /// Some of what the box stands for is ticked.
    Partly,
    Yes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Title {
    Plain,
    /// The table is in the order of this column and no press changes that.
    Ordered,
    /// A press sorts the table by this column.
    Sortable,
    Sorted,
}

fn click_target(ui: &mut Ui, size: Vec2) -> (Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    (
        rect,
        response.on_hover_cursor(eframe::egui::CursorIcon::PointingHand),
    )
}

/// A button with a text. In a part of the window that is switched off it takes no press.
pub fn button(ui: &mut Ui, kind: Kind, text: &str) -> Response {
    labeled(
        ui,
        kind,
        text,
        Vec2::new(0.0, BUTTON_HEIGHT),
        BUTTON_PADDING,
    )
}

/// How wide `button` draws a button with this text.
pub fn button_width(ui: &Ui, text: &str) -> f32 {
    let text = crate::locale::tr(text);
    let font = TextStyle::Button.resolve(ui.style());
    let label = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER);
    label.size().x + 2.0 * BUTTON_PADDING
}

/// The button of a screen, the one thing the window asks for there.
pub fn large_button(ui: &mut Ui, kind: Kind, text: &str) -> Response {
    labeled(ui, kind, text, LARGE_BUTTON, BUTTON_PADDING)
}

/// How wide `large_button` draws a button with this text.
pub fn large_button_width(ui: &Ui, text: &str) -> f32 {
    button_width(ui, text).max(LARGE_BUTTON.x)
}

/// A destination in settings or the list of cleaning logs.
pub fn page_button(ui: &mut Ui, text: &str, size: Vec2) -> Response {
    navigation_button(ui, crate::locale::tr(text), size, true)
}

pub fn rule_button(ui: &mut Ui, name: &str) -> Response {
    navigation_button(
        ui,
        name,
        Vec2::new(ui.available_width(), FIELD_HEIGHT),
        false,
    )
}

fn navigation_button(ui: &mut Ui, text: &str, size: Vec2, framed: bool) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    let (rect, response) = click_target(ui, size);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), text));
    let (background, line, padding, font) = if framed {
        (
            palette.sunk,
            Stroke::new(1.0, palette.line),
            12.0,
            theme::strong(14.0),
        )
    } else {
        (
            Color32::TRANSPARENT,
            Stroke::NONE,
            8.0,
            TextStyle::Body.resolve(ui.style()),
        )
    };
    let fill = lit(&response, [background, palette.hovered, palette.pressed]);
    let ink = lit(
        &response,
        [palette.text, palette.accent, palette.accent_pressed],
    );
    let painter = ui.painter();
    painter.rect(rect, RADIUS, fill, line, StrokeKind::Inside);
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        font,
        Color32::PLACEHOLDER,
    );
    job.wrap = eframe::egui::text::TextWrapping::truncate_at_width(
        (rect.width() - padding - 26.0).max(0.0),
    );
    let label = painter.layout_job(job);
    let truncated = label.elided;
    let start = rect.left_center() + Vec2::new(padding, -label.size().y / 2.0);
    painter.galley_with_override_text_color(start, label, ink);
    let tip = rect.right_center() - Vec2::new(13.0, 0.0);
    let arrow = [tip + Vec2::new(-4.0, -4.0), tip, tip + Vec2::new(-4.0, 4.0)];
    painter.add(Shape::line(
        arrow.to_vec(),
        Stroke::new(
            1.5,
            if framed || response.hovered() {
                palette.accent
            } else {
                palette.text_muted
            },
        ),
    ));
    if shows_focus(&response) {
        focus_ring(
            painter,
            if framed { rect } else { rect.shrink(4.0) },
            RADIUS,
            palette,
        );
    }
    if truncated {
        crate::label::tip(response, text)
    } else {
        response
    }
}

/// A secondary button of the height of a field.
pub fn small_button(ui: &mut Ui, text: &str) -> Response {
    labeled(
        ui,
        Kind::Secondary,
        text,
        Vec2::new(0.0, FIELD_HEIGHT),
        12.0,
    )
}

/// `least` is the width the button takes at least, and its height.
fn labeled(ui: &mut Ui, kind: Kind, text: &str, least: Vec2, padding: f32) -> Response {
    let text = crate::locale::tr(text);
    let palette = Palette::of(ui.ctx().theme());
    let is_enabled = ui.is_enabled();
    let font = TextStyle::Button.resolve(ui.style());
    let label = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, palette.text);
    let size = Vec2::new((label.size().x + 2.0 * padding).max(least.x), least.y);
    let (rect, response) = click_target(ui, size);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, is_enabled, text));
    let clear = Color32::TRANSPARENT;
    let (fill, ink, line) = match (is_enabled, kind) {
        (false, _) => (palette.sunk, palette.text_muted, clear),
        (true, Kind::Primary) => {
            let fills = [
                palette.accent,
                palette.accent_hovered,
                palette.accent_pressed,
            ];
            (lit(&response, fills), palette.on_accent, clear)
        }
        (true, Kind::Secondary) => {
            let fills = [clear, palette.hovered, palette.pressed];
            let border = lit(
                &response,
                [palette.line, palette.text_muted, palette.text_muted],
            );
            (lit(&response, fills), palette.text, border)
        }
        (true, Kind::Danger) => {
            let fills = [
                palette.danger,
                palette.danger_hovered,
                palette.danger_pressed,
            ];
            (lit(&response, fills), palette.on_danger, clear)
        }
    };
    let painter = ui.painter();
    let (corners, line) = (CornerRadius::same(RADIUS), Stroke::new(1.0, line));
    painter.rect(rect, corners, fill, line, StrokeKind::Inside);
    painter.galley_with_override_text_color(rect.center() - label.size() / 2.0, label, ink);
    if shows_focus(&response) {
        focus_ring(painter, rect, RADIUS, palette);
    }
    response
}

pub fn progress_bar(ui: &mut Ui, width: f32, thousandths: u16) {
    let palette = Palette::of(ui.ctx().theme());
    let size = Vec2::new(width.min(ui.available_width()), 12.0);
    let (track, response) = ui.allocate_exact_size(size, Sense::hover());
    let value = thousandths.min(1000);
    response.widget_info(|| {
        let mut info = WidgetInfo::new(Role::ProgressIndicator);
        info.value = Some(f64::from(value / 10));
        info
    });
    let background = palette.line.lerp_to_gamma(palette.text_muted, 0.2);
    let painter = ui.painter();
    painter.rect_filled(track, RADIUS, background);
    if value > 0 {
        // egui's rounded progress bar paints a full cap even at zero.
        let mut fill = track;
        fill.max.x = track.left() + track.width() * f32::from(value) / 1000.0;
        painter.rect_filled(fill, RADIUS, palette.accent);
    }
}

/// The first color at rest, the second under the pointer, the third while pressed.
pub fn lit(response: &Response, [rest, hovered, pressed]: [Color32; 3]) -> Color32 {
    if response.is_pointer_button_down_on() {
        pressed
    } else if response.hovered() {
        hovered
    } else {
        rest
    }
}

/// A few choices side by side on a sunk ground, the chosen one raised. Says which was pressed.
pub fn choice(ui: &mut Ui, names: &[&str], chosen: usize) -> Option<usize> {
    let palette = Palette::of(ui.ctx().theme());
    let ground = Frame::new()
        .fill(palette.sunk)
        .corner_radius(RADIUS)
        .inner_margin(Margin::same(2));
    let shown = ground.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = CHOICE_GAP;
        // The row opens as high as the choices, a lower one let them hang below the middle.
        ui.spacing_mut().interact_size.y = FIELD_HEIGHT - 4.0;
        let add_all = |ui: &mut Ui| {
            let places = names.iter().enumerate();
            let presses = places.map(|(place, name)| {
                one_of(ui, crate::locale::tr(name), place == chosen).clicked()
            });
            let presses: Vec<bool> = presses.collect();
            presses.iter().position(|&is_pressed| is_pressed)
        };
        ui.horizontal(add_all).inner
    });
    shown.inner
}

fn choice_text(ui: &Ui, name: &str, is_on: bool) -> Arc<Galley> {
    let font = if is_on {
        theme::strong(14.0)
    } else {
        TextStyle::Body.resolve(ui.style())
    };
    ui.painter()
        .layout_no_wrap(name.to_owned(), font, Color32::PLACEHOLDER)
}

const CHOICE_PADDING: f32 = 12.0;
const CHOICE_GAP: f32 = 2.0;

pub fn choice_width(ui: &Ui, names: &[&str], chosen: usize) -> f32 {
    names
        .iter()
        .enumerate()
        .fold(CHOICE_GAP, |width, (i, name)| {
            let label = choice_text(ui, crate::locale::tr(name), i == chosen);
            width + label.size().x + 2.0 * CHOICE_PADDING + CHOICE_GAP
        })
}

fn one_of(ui: &mut Ui, name: &str, is_on: bool) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    let label = choice_text(ui, name, is_on);
    let size = Vec2::new(label.size().x + 2.0 * CHOICE_PADDING, FIELD_HEIGHT - 4.0);
    let (rect, response) = click_target(ui, size);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, is_on, name));
    let painter = ui.painter();
    let corners = CornerRadius::same(RADIUS - 1);
    let clear = Color32::TRANSPARENT;
    let ink = if is_on {
        let line = Stroke::new(1.0, palette.line);
        painter.rect(rect, corners, palette.background, line, StrokeKind::Inside);
        palette.text
    } else {
        let fills = [clear, palette.hovered, palette.pressed];
        painter.rect_filled(rect, corners, lit(&response, fills));
        lit(&response, [palette.text_muted, palette.text, palette.text])
    };
    painter.galley_with_override_text_color(rect.center() - label.size() / 2.0, label, ink);
    if shows_focus(&response) {
        focus_ring(painter, rect, RADIUS - 1, palette);
    }
    response
}

/// A text in the accent color that takes a press, as a link does.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let text = crate::locale::tr(text);
    let palette = Palette::of(ui.ctx().theme());
    let label = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::strong(14.0), palette.accent);
    let (rect, response) = click_target(ui, label.size());
    response.widget_info(|| WidgetInfo::labeled(Role::Link, true, text));
    let inks = [
        palette.accent,
        palette.accent_hovered,
        palette.accent_pressed,
    ];
    let painter = ui.painter();
    painter.galley_with_override_text_color(rect.min, label, lit(&response, inks));
    if shows_focus(&response) {
        focus_ring(painter, rect, 2, palette);
    }
    response
}

/// The cross that closes a dialog, drawn in lines as the one of the bar is.
pub fn close_button(ui: &mut Ui) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    let (rect, response) = click_target(ui, Vec2::splat(BUTTON_HEIGHT));
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, crate::locale::tr("Close")));
    let fills = [Color32::TRANSPARENT, palette.hovered, palette.pressed];
    let ink = lit(&response, [palette.text_muted, palette.text, palette.text]);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(RADIUS), lit(&response, fills));
    let cross = Rect::from_center_size(rect.center(), Vec2::splat(10.0));
    let line = Stroke::new(1.0, ink);
    painter.line_segment([cross.left_top(), cross.right_bottom()], line);
    painter.line_segment([cross.right_top(), cross.left_bottom()], line);
    if shows_focus(&response) {
        focus_ring(painter, rect, RADIUS, palette);
    }
    tip(response, crate::locale::tr("Close"))
}

/// An icon to press, which says its name when the pointer rests on it.
pub fn icon_button(ui: &mut Ui, glyph: &str, name: &str, size: Vec2) -> Response {
    let name = crate::locale::tr(name);
    tip(icon_control(ui, glyph, name, size), name)
}

pub fn info_button(ui: &mut Ui, name: &str) -> Response {
    let name = crate::locale::tr(name);
    let response = icon_control(ui, icon::INFO, name, Vec2::splat(26.0));
    crate::label::info_tip(&response, name);
    response
}

fn icon_control(ui: &mut Ui, glyph: &str, name: &str, size: Vec2) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    let (rect, response) = click_target(ui, size);
    let is_enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, is_enabled, name));
    let fills = [Color32::TRANSPARENT, palette.hovered, palette.pressed];
    let ink = lit(&response, [palette.text_muted, palette.text, palette.text]);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(RADIUS), lit(&response, fills));
    let font = theme::icon_font(16.0);
    painter.text(rect.center(), Align2::CENTER_CENTER, glyph, font, ink);
    if shows_focus(&response) {
        focus_ring(painter, rect, RADIUS, palette);
    }
    response
}

/// A box in the middle of `target`, all of which takes the press. `name` says what it ticks.
pub fn tick_box(ui: &mut Ui, target: Vec2, ticked: Ticked, name: &str) -> Response {
    tick_control(ui, target, target.x / 2.0, ticked, name, None)
}

pub fn table_tick_box(ui: &mut Ui, height: f32, ticked: Ticked, name: &str) -> Response {
    let size = Vec2::new(TABLE_TICK_WIDTH, height);
    tick_control(ui, size, EDGE + TICK / 2.0, ticked, name, None)
}

/// Both actions take the same space so that toggling never moves the next column title.
pub fn labeled_tick_box(ui: &mut Ui, height: f32, ticked: Ticked, actions: [&str; 2]) -> Response {
    let [(select, on), (deselect, off)] = actions.map(|action| {
        let name = crate::locale::tr(action);
        let label =
            ui.painter()
                .layout_no_wrap(name.to_owned(), theme::strong(12.0), Color32::PLACEHOLDER);
        (name, label)
    });
    let width = on.size().x.max(off.size().x);
    let (name, label) = if ticked == Ticked::Yes {
        (deselect, off)
    } else {
        (select, on)
    };
    let size = Vec2::new(TABLE_TICK_WIDTH + width + 8.0, height);
    tick_control(ui, size, EDGE + TICK / 2.0, ticked, name, Some(label))
}

fn tick_control(
    ui: &mut Ui,
    size: Vec2,
    center_x: f32,
    ticked: Ticked,
    name: &str,
    label: Option<Arc<Galley>>,
) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    let (rect, response) = click_target(ui, size);
    let (is_enabled, is_ticked) = (ui.is_enabled(), ticked == Ticked::Yes);
    let info = || WidgetInfo::selected(Role::CheckBox, is_enabled, is_ticked, name);
    response.widget_info(info);
    if ticked == Ticked::Partly {
        let mixed = |node: &mut accesskit::Node| node.set_toggled(accesskit::Toggled::Mixed);
        ui.ctx().accesskit_node_builder(response.id, mixed);
    }
    let center = rect.left_center() + Vec2::new(center_x, 0.0);
    let mark = Rect::from_center_size(center, Vec2::splat(TICK));
    let painter = ui.painter();
    let mut focus = mark;
    if let Some(label) = label {
        let inset = (size.y - FIELD_HEIGHT) / 2.0;
        let mut group = rect.shrink2(Vec2::new(0.0, inset));
        group.min.x = mark.left() - 8.0;
        let fill = lit(
            &response,
            [Color32::TRANSPARENT, palette.hovered, palette.pressed],
        );
        painter.rect_filled(group, RADIUS, fill);
        let ink = lit(
            &response,
            [
                palette.accent,
                palette.accent_hovered,
                palette.accent_pressed,
            ],
        );
        let start = rect.left_center() + Vec2::new(TABLE_TICK_WIDTH, header_offset(&label));
        painter.galley_with_override_text_color(start, label, ink);
        focus = group.shrink(3.0);
    }
    let corners = CornerRadius::same(3);
    let filled = lit(
        &response,
        [
            palette.accent,
            palette.accent_hovered,
            palette.accent_hovered,
        ],
    );
    let ink = Stroke::new(1.5, palette.on_accent);
    match ticked {
        Ticked::No => {
            let fills = [Color32::TRANSPARENT, palette.hovered, palette.hovered];
            let line = lit(&response, [palette.text_muted, palette.text, palette.text]);
            let line = Stroke::new(1.5, line);
            painter.rect(
                mark,
                corners,
                lit(&response, fills),
                line,
                StrokeKind::Inside,
            );
        }
        Ticked::Partly => {
            painter.rect_filled(mark, corners, filled);
            let dash = Rect::from_center_size(mark.center(), Vec2::new(8.0, 2.0));
            painter.rect_filled(dash, CornerRadius::ZERO, palette.on_accent);
        }
        Ticked::Yes => {
            painter.rect_filled(mark, corners, filled);
            let at = |x: f32, y: f32| mark.min + Vec2::new(x, y);
            let check = vec![at(4.5, 8.5), at(7.0, 11.0), at(11.5, 5.5)];
            painter.add(Shape::line(check, ink));
        }
    }
    if shows_focus(&response) {
        focus_ring(painter, focus, 3, palette);
    }
    response
}

/// A switch with its knob at the right and its ground filled while it is on. `name` says what
/// it switches.
pub fn switch(ui: &mut Ui, is_on: bool, name: &str) -> Response {
    let name = crate::locale::tr(name);
    let palette = Palette::of(ui.ctx().theme());
    let (rect, response) = click_target(ui, SWITCH);
    paint_switch(ui, &response, rect, is_on, name);
    if shows_focus(&response) {
        focus_ring(ui.painter(), rect, 10, palette);
    }
    response
}

/// One hit area and keyboard stop for both the caption and the switch.
pub fn switch_row(ui: &mut Ui, name: &str, is_on: bool) -> Response {
    let name = crate::locale::tr(name);
    let palette = Palette::of(ui.ctx().theme());
    let size = Vec2::new(ui.available_width(), BUTTON_HEIGHT);
    let (row, response) = click_target(ui, size);
    let rect = Rect::from_center_size(row.right_center() - Vec2::new(SWITCH.x / 2.0, 0.0), SWITCH);
    let ink = lit(
        &response,
        [palette.text, palette.accent, palette.accent_pressed],
    );
    ui.painter().text(
        row.left_center(),
        Align2::LEFT_CENTER,
        name,
        TextStyle::Body.resolve(ui.style()),
        ink,
    );
    paint_switch(ui, &response, rect, is_on, name);
    if shows_focus(&response) {
        focus_ring(ui.painter(), row, RADIUS, palette);
    }
    response
}

fn paint_switch(ui: &Ui, response: &Response, rect: Rect, is_on: bool, name: &str) {
    let palette = Palette::of(ui.ctx().theme());
    let is_enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, is_enabled, is_on, name));
    let painter = ui.painter();
    let round = CornerRadius::same(10);
    let reach = rect.width() / 2.0 - rect.height() / 2.0;
    if is_on {
        let fills = [
            palette.accent,
            palette.accent_hovered,
            palette.accent_pressed,
        ];
        painter.rect_filled(rect, round, lit(response, fills));
        let knob = rect.center() + Vec2::new(reach, 0.0);
        painter.circle_filled(knob, 6.0, palette.on_accent);
    } else {
        let fills = [Color32::TRANSPARENT, palette.hovered, palette.pressed];
        let ink = lit(response, [palette.text_muted, palette.text, palette.text]);
        let line = Stroke::new(1.5, ink);
        painter.rect(rect, round, lit(response, fills), line, StrokeKind::Inside);
        let knob = rect.center() - Vec2::new(reach, 0.0);
        painter.circle_filled(knob, 5.0, ink);
    }
}

pub struct Segment {
    label: Arc<Galley>,
    count: Arc<Galley>,
    selected: bool,
}

impl Segment {
    pub fn new(ui: &Ui, selected: bool, text: &str, count: usize) -> Self {
        let palette = Palette::of(ui.ctx().theme());
        let (font, ink) = if selected {
            (theme::strong(14.0), palette.text)
        } else {
            (TextStyle::Body.resolve(ui.style()), palette.text_muted)
        };
        let painter = ui.painter();
        let label = painter.layout_no_wrap(crate::locale::tr(text).to_owned(), font, ink);
        let small = TextStyle::Small.resolve(ui.style());
        let count = painter.layout_no_wrap(grouped(count), small, palette.text_muted);
        Self {
            label,
            count,
            selected,
        }
    }

    pub fn width(&self) -> f32 {
        self.label.size().x + 6.0 + self.count.size().x + 2.0 * SEGMENT_PADDING
    }

    pub fn stacked_width(&self) -> f32 {
        self.label.size().x.max(self.count.size().x) + 2.0 * SEGMENT_PADDING
    }

    pub fn show(self, ui: &mut Ui, stacked: bool) -> Response {
        let label = self.label.size();
        let count = self.count.size();
        let size = if stacked {
            Vec2::new(self.stacked_width(), label.y + count.y + 4.0)
        } else {
            Vec2::new(self.width(), FIELD_HEIGHT)
        };
        let (rect, response) = click_target(ui, size);
        response.widget_info(|| {
            let name = format!("{} {}", self.label.text(), self.count.text());
            WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), self.selected, name)
        });
        let palette = Palette::of(ui.ctx().theme());
        let idle = if self.selected {
            palette.selected
        } else {
            Color32::TRANSPARENT
        };
        let hover = if self.selected {
            palette.selected
        } else {
            palette.hovered
        };
        let fill = lit(&response, [idle, hover, palette.pressed]);
        let painter = ui.painter();
        painter.rect_filled(rect, RADIUS, fill);
        let (label_at, count_at) = if stacked {
            (
                rect.center_top() + Vec2::new(-label.x / 2.0, 2.0),
                rect.center_bottom() - Vec2::new(count.x / 2.0, count.y + 2.0),
            )
        } else {
            (
                rect.left_center() + Vec2::new(SEGMENT_PADDING, -label.y / 2.0),
                rect.right_center() - Vec2::new(SEGMENT_PADDING + count.x, count.y / 2.0),
            )
        };
        painter.galley(label_at, self.label, palette.text);
        painter.galley(count_at, self.count, palette.text_muted);
        if shows_focus(&response) {
            focus_ring(painter, rect, RADIUS, palette);
        }
        response
    }
}

/// A line to type in with a magnifier before it. Ctrl+F puts the keyboard on it, Esc empties it.
pub fn search(ui: &mut Ui, id: Id, query: &mut String, hint: &'static str) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::F)) {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    let has_text_to_drop = !query.is_empty() && ui.input(|input| input.key_pressed(Key::Escape));
    if has_text_to_drop {
        query.clear();
    }
    let magnifier = RichText::new(icon::SEARCH).font(theme::icon_font(14.0));
    let frame = Frame::new()
        .inner_margin(Margin::symmetric(7, 3))
        .corner_radius(RADIUS)
        .fill(ui.visuals().text_edit_bg_color())
        .stroke(Stroke::new(1.0, palette.line));
    let field = TextEdit::singleline(query)
        .id(id)
        .prefix(magnifier.color(palette.text_muted))
        .hint_text(RichText::new(crate::locale::tr(hint)).color(palette.text_muted))
        .frame(frame)
        .desired_width(SEARCH_WIDTH)
        .min_size(Vec2::new(SEARCH_WIDTH, FIELD_HEIGHT))
        .align(Align2::LEFT_CENTER);
    let mut response = ui.add(field);
    // A field outlines its focus also after a press of the pointer, as those of Windows do.
    if response.has_focus() {
        focus_ring(ui.painter(), response.rect, RADIUS, palette);
    }
    if has_text_to_drop {
        response.mark_changed();
    }
    response
}

// At 12 points the visible letters sit a pixel above the center of the line box.
fn header_offset(label: &Galley) -> f32 {
    1.0 - label.size().y / 2.0
}

/// The title over a column. The one a table is sorted by is darker and has an arrow.
pub fn column_title(ui: &mut Ui, text: &str, title: Title) -> Response {
    let text = crate::locale::tr(text);
    let palette = Palette::of(ui.ctx().theme());
    let is_sorted = matches!(title, Title::Ordered | Title::Sorted);
    let ink = if is_sorted {
        palette.text
    } else {
        palette.text_muted
    };
    let label = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::strong(12.0), ink);
    let arrow = if is_sorted { ARROW_ROOM } else { 0.0 };
    let mut size = label.size() + Vec2::new(arrow, 0.0);
    let sortable = matches!(title, Title::Sortable | Title::Sorted);
    let ((rect, response), kind) = if sortable {
        size.y = FIELD_HEIGHT;
        (click_target(ui, size), Role::Button)
    } else {
        (ui.allocate_exact_size(size, Sense::hover()), Role::Label)
    };
    response.widget_info(|| WidgetInfo::labeled(kind, ui.is_enabled(), text));
    // The arrow stands on the side the column grows to: after a name, before a number.
    let grows_left = ui.layout().main_dir() == Direction::RightToLeft;
    let (label_x, arrow_x) = if grows_left {
        (rect.right() - label.size().x, rect.left() + ARROW / 2.0)
    } else {
        (rect.left(), rect.right() - ARROW / 2.0)
    };
    let painter = ui.painter();
    let label_at = eframe::egui::pos2(label_x, rect.center().y + header_offset(&label));
    let ink = if sortable {
        lit(&response, [ink, palette.accent, palette.accent_pressed])
    } else {
        ink
    };
    painter.galley_with_override_text_color(label_at, label, ink);
    if is_sorted {
        let arrow_at = eframe::egui::pos2(arrow_x, rect.center().y);
        let font = theme::icon_font(ARROW);
        painter.text(
            arrow_at,
            Align2::CENTER_CENTER,
            icon::EXPAND_MORE,
            font,
            ink,
        );
    }
    if shows_focus(&response) {
        // The cell of a table would cut the outline off at its edge.
        let whole_layer = ui.ctx().layer_painter(ui.layer_id());
        let focus = rect.shrink2(Vec2::new(0.0, 4.0));
        let unclipped = whole_layer.with_clip_rect(focus.expand(4.0));
        focus_ring(&unclipped, focus, RADIUS, palette);
    }
    response
}

/// What is added stands at the right of the room there is, `edge` away from its end.
pub fn to_the_right<R>(ui: &mut Ui, edge: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let from_the_right = Layout::right_to_left(Align::Center);
    let added = ui.with_layout(from_the_right, |ui| {
        ui.add_space(edge);
        add(ui)
    });
    added.inner
}

/// A row of exactly `height` across the width there is, with a layout of its own.
pub fn strip<R>(ui: &mut Ui, height: f32, layout: Layout, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = Vec2::new(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut row = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    add(&mut row)
}

#[cfg(test)]
mod tests {
    use eframe::egui::Pos2;
    use eframe::egui::accesskit::{Role, Toggled};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;
    use crate::testing::{filled, inked, outlined, outlined_whole, placed, shown, themed};

    const CELL: Vec2 = Vec2::new(44.0, 32.0);

    #[derive(Debug)]
    struct Pressed {
        primary: u32,
        off: u32,
        small: u32,
        back: u32,
        ticked: Ticked,
        chosen: usize,
        query: String,
        query_changes: u32,
        sorted_by: &'static str,
    }

    fn controls() -> Harness<'static, Pressed> {
        let show = |ui: &mut Ui, pressed: &mut Pressed| {
            pressed.primary += u32::from(button(ui, Kind::Primary, "Go").clicked());
            ui.add_enabled_ui(false, |ui| {
                let off = button(ui, Kind::Secondary, "Halt").clicked();
                pressed.off += u32::from(off);
            });
            pressed.small += u32::from(small_button(ui, "Clear").clicked());
            let back = icon_button(ui, icon::ARROW_BACK, "Back", Vec2::splat(32.0));
            pressed.back += u32::from(back.clicked());
            if tick_box(ui, CELL, pressed.ticked, "Everything").clicked() {
                pressed.ticked = match pressed.ticked {
                    Ticked::No => Ticked::Partly,
                    Ticked::Partly => Ticked::Yes,
                    Ticked::Yes => Ticked::No,
                };
            }
            for (choice, text) in ["All", "Junk"].into_iter().enumerate() {
                if Segment::new(ui, pressed.chosen == choice, text, 1200 * choice + 14)
                    .show(ui, false)
                    .clicked()
                {
                    pressed.chosen = choice;
                }
            }
            let field = search(ui, Id::unique("find"), &mut pressed.query, "Find a rule");
            pressed.query_changes += u32::from(field.changed());
            strip(ui, 32.0, Layout::left_to_right(Align::Center), |ui| {
                column_title(ui, "Class", Title::Plain);
                for name in ["Rule", "Files"] {
                    let title = if pressed.sorted_by == name {
                        Title::Sorted
                    } else {
                        Title::Sortable
                    };
                    if column_title(ui, name, title).clicked() {
                        pressed.sorted_by = name;
                    }
                }
                to_the_right(ui, 16.0, |ui| column_title(ui, "Size", Title::Ordered));
            });
        };
        let pressed = Pressed {
            primary: 0,
            off: 0,
            small: 0,
            back: 0,
            ticked: Ticked::No,
            chosen: 0,
            query: String::new(),
            query_changes: 0,
            sorted_by: "Rule",
        };
        let mut harness = Harness::new_ui_state(themed(show), pressed);
        harness.run();
        harness
    }

    fn is_on(harness: &Harness<'_, Pressed>, role: Role, name: &str) -> bool {
        let node = harness.get_by_role_and_label(role, name);
        node.accesskit_node().toggled() == Some(Toggled::True)
    }

    #[test]
    fn button_is_pressed_by_its_name_and_one_that_is_switched_off_is_not() {
        let mut harness = controls();

        harness.get_by_label("Go").click();
        harness.get_by_label("Halt").click();
        harness.get_by_label("Clear").click();
        harness.get_by_label("Back").click();
        harness.run();

        let pressed = harness.state();
        assert_eq!(
            (pressed.primary, pressed.off, pressed.small, pressed.back),
            (1, 0, 1, 1)
        );
        assert!(harness.get_by_label("Halt").accesskit_node().is_disabled());
        let heights = ["Go", "Halt", "Clear", "Back"].map(|name| harness.get_by_label(name).rect());
        assert_eq!(
            heights.map(|rect| rect.height()),
            [BUTTON_HEIGHT, BUTTON_HEIGHT, FIELD_HEIGHT, 32.0]
        );
    }

    #[test]
    fn button_shows_its_kind_and_the_pointer_on_it_in_its_color() {
        let mut harness = controls();
        let palette = Palette::of(harness.ctx.theme());
        let (go, halt) = (
            harness.get_by_label("Go").rect(),
            harness.get_by_label("Halt").rect(),
        );
        let lines_at_rest = outlined(&harness, palette.line);
        let fills_at_rest = (
            filled(&harness, palette.accent),
            filled(&harness, palette.sunk),
        );

        harness.hover_at(go.center());
        harness.run();
        let under_the_pointer = filled(&harness, palette.accent_hovered);
        harness.drag_at(go.center());
        harness.run();
        let pressed = filled(&harness, palette.accent_pressed);
        harness.drop_at(go.center());
        harness.get_by_label("Clear").hover();
        harness.run();

        assert_eq!(fills_at_rest, (vec![go], vec![halt]));
        assert_eq!((under_the_pointer, pressed), (vec![go], vec![go]));
        let clear = harness.get_by_label("Clear").rect();
        let field = harness.get_by_role(Role::TextInput).rect();
        assert_eq!(lines_at_rest, [clear, field]);
        assert_eq!(filled(&harness, palette.hovered), [clear]);
        assert_eq!(filled(&harness, palette.accent), [go]);
        let rings_before = outlined(&harness, palette.accent);
        harness.get_by_label("Go").focus();
        harness.run();
        assert_eq!(
            (rings_before, outlined(&harness, palette.accent)),
            (Vec::new(), vec![go.expand(2.0)])
        );
    }

    #[test]
    fn tick_box_and_segment_show_their_state_in_their_fill() {
        let mut harness = controls();
        let palette = Palette::of(harness.ctx.theme());
        let marks = |harness: &Harness<'_, Pressed>, color| {
            let rects = filled(harness, color).into_iter();
            rects
                .filter(|rect| rect.size() == Vec2::splat(TICK))
                .count()
        };
        let all = harness.get_by_label("All 14").rect();
        let unticked = (
            marks(&harness, palette.accent),
            outlined(&harness, palette.text_muted).len(),
        );
        let selected_at_first = filled(&harness, palette.selected);

        harness.get_by_role(Role::CheckBox).focus();
        harness.run();
        harness.key_press(Key::Space);
        harness.run();
        let partly = (
            marks(&harness, palette.accent),
            outlined(&harness, palette.text_muted).len(),
        );
        let dashes = filled(&harness, palette.on_accent).into_iter();
        let dashes = dashes
            .filter(|rect| rect.size() == Vec2::new(8.0, 2.0))
            .count();
        let rings_on_the_box = outlined(&harness, palette.accent).len();
        harness.get_by_label("Junk 1,214").click();
        harness.run();

        assert_eq!((unticked, partly, dashes), ((0, 1), (1, 0), 1));
        assert_eq!(selected_at_first, [all]);
        let junk = harness.get_by_label("Junk 1,214").rect();
        assert_eq!(filled(&harness, palette.selected), [junk]);
        assert_eq!(
            harness.output().platform_output.cursor_icon,
            eframe::egui::CursorIcon::PointingHand
        );
        assert_eq!(
            (rings_on_the_box, outlined(&harness, palette.accent).len()),
            (1, 0)
        );
    }

    #[test]
    fn controls_are_reached_and_pressed_from_the_keyboard() {
        let mut harness = controls();

        for (name, key) in [
            ("Go", Key::Enter),
            ("Back", Key::Enter),
            ("Everything", Key::Space),
            ("Junk 1,214", Key::Space),
            ("Files", Key::Enter),
        ] {
            harness.get_by_label(name).focus();
            harness.run();
            harness.key_press(key);
            harness.run();
        }

        let pressed = harness.state();
        assert_eq!((pressed.primary, pressed.back), (1, 1));
        assert_eq!((pressed.ticked, pressed.chosen), (Ticked::Partly, 1));
        assert_eq!(pressed.sorted_by, "Files");
        assert!(harness.get_by_label("Files").is_focused());
    }

    #[test]
    fn switch_says_how_it_stands_and_shows_it_in_its_fill_and_a_key_or_a_press_turns_it() {
        let show = |ui: &mut Ui, is_on: &mut bool| {
            if switch(ui, *is_on, "Use it").clicked() {
                *is_on = !*is_on;
            }
        };
        let mut harness = Harness::builder().build_ui_state(themed(show), false);
        harness.run();
        let palette = Palette::of(harness.ctx.theme());
        let place = harness.get_by_role(Role::CheckBox).rect();
        let stands = |harness: &Harness<'_, bool>| {
            let node = harness.get_by_role_and_label(Role::CheckBox, "Use it");
            node.accesskit_node().toggled() == Some(Toggled::True)
        };
        let off = (
            stands(&harness),
            filled(&harness, palette.accent),
            outlined(&harness, palette.text_muted),
        );

        harness.get_by_role(Role::CheckBox).focus();
        harness.run();
        harness.key_press(Key::Space);
        harness.run();
        let on = (stands(&harness), filled(&harness, palette.accent));
        let rings = outlined(&harness, palette.accent).len();
        harness.get_by_role(Role::CheckBox).click();
        harness.run();

        assert_eq!(place.size(), SWITCH);
        assert_eq!(off, (false, Vec::new(), vec![place]));
        assert_eq!(on, (true, vec![place]));
        assert_eq!(rings, 1);
        assert!(!*harness.state());
        assert_eq!(filled(&harness, palette.hovered), [place]);
    }

    #[test]
    fn tick_box_takes_a_press_anywhere_in_its_cell_and_says_when_it_is_ticked() {
        let mut harness = controls();
        let cell = harness.get_by_role(Role::CheckBox).rect();
        let was_ticked = is_on(&harness, Role::CheckBox, "Everything");

        harness.get_by_role(Role::CheckBox).click();
        harness.run();
        let partly = (
            harness.state().ticked,
            is_on(&harness, Role::CheckBox, "Everything"),
        );
        let node = harness.get_by_role(Role::CheckBox);
        assert_eq!(node.accesskit_node().toggled(), Some(Toggled::Mixed));
        let corner = cell.right_bottom() - Vec2::splat(2.0);
        harness.hover_at(corner);
        harness.drag_at(corner);
        harness.drop_at(corner);
        harness.run();
        let ticked = (
            harness.state().ticked,
            is_on(&harness, Role::CheckBox, "Everything"),
        );
        harness.get_by_role(Role::CheckBox).click();
        harness.run();

        assert_eq!(cell.size(), CELL);
        assert_eq!((was_ticked, partly), (false, (Ticked::Partly, false)));
        assert_eq!(ticked, (Ticked::Yes, true));
        assert_eq!(harness.state().ticked, Ticked::No);
        assert!(!is_on(&harness, Role::CheckBox, "Everything"));
    }

    #[test]
    fn segment_holds_its_text_and_its_count_on_one_line_between_its_paddings() {
        let harness = controls();
        let segment = harness.get_by_label("Junk 1,214").rect();

        let (text, count) = (placed(&harness, "Junk")[0], placed(&harness, "1,214")[0]);

        assert!(
            (text.left() - segment.left() - SEGMENT_PADDING).abs() < 0.5,
            "{text:?}"
        );
        assert!(
            (segment.right() - count.right() - SEGMENT_PADDING).abs() < 0.5,
            "{count:?}"
        );
        assert!(
            (count.left() - text.right() - 6.0).abs() < 0.5,
            "{segment:?}"
        );
        for part in [text, count] {
            assert!(
                (part.center().y - segment.center().y).abs() < 0.5,
                "{part:?}"
            );
        }
    }

    #[test]
    fn press_on_a_segment_chooses_it_and_it_shows_its_count() {
        let mut harness = controls();
        let at_first =
            ["All 14", "Junk 1,214"].map(|name| is_on(&harness, Role::RadioButton, name));

        harness.get_by_label("Junk 1,214").click();
        harness.run();

        assert_eq!(at_first, [true, false]);
        assert_eq!(harness.state().chosen, 1);
        assert!(is_on(&harness, Role::RadioButton, "Junk 1,214"));
        assert!(!is_on(&harness, Role::RadioButton, "All 14"));
    }

    #[test]
    fn search_is_reached_by_ctrl_f_takes_what_is_typed_and_is_emptied_by_esc() {
        let mut harness = controls();
        let field = harness.get_by_role(Role::TextInput).rect();
        let palette = Palette::of(harness.ctx.theme());
        let ring = field.expand(2.0);
        let is_ringed_unfocused = outlined(&harness, palette.accent).contains(&ring);
        let is_lined_unfocused = outlined(&harness, palette.line).contains(&field);
        // A press of the pointer hides the outline of a button's focus, and must not hide this one.
        let nowhere = Pos2::new(700.0, 500.0);
        harness.drag_at(nowhere);
        harness.drop_at(nowhere);
        harness.run();

        harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
        harness.run();
        let is_focused = harness.get_by_role(Role::TextInput).is_focused();
        let rings = outlined_whole(&harness, palette.accent);
        assert!(!is_ringed_unfocused && rings.contains(&ring));
        assert!(is_lined_unfocused && outlined(&harness, palette.line).contains(&field));
        harness.get_by_role(Role::TextInput).type_text("edge");
        harness.run();
        let typed = (harness.state().query.clone(), harness.state().query_changes);
        harness.key_press(Key::Escape);
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();

        assert!(is_focused);
        assert_eq!(typed, ("edge".to_owned(), 1));
        assert_eq!(
            (
                harness.state().query.as_str(),
                harness.state().query_changes
            ),
            ("", 2)
        );
        assert_eq!(field.size(), Vec2::new(120.0, 28.0));
    }

    #[test]
    fn title_of_a_column_that_sorts_takes_a_press_and_a_plain_one_is_a_text() {
        let mut harness = controls();
        let rule_sorted = harness.get_by_label("Rule").rect().width();

        harness.get_by_role_and_label(Role::Button, "Files").click();
        harness.run();

        assert_eq!(harness.state().sorted_by, "Files");
        harness.get_by_role_and_label(Role::Label, "Class");
        harness.get_by_role_and_label(Role::Label, "Size");
        let field = harness.get_by_role(Role::TextInput).rect();
        let class = harness.get_by_label("Class").rect();
        let window = harness.ctx.content_rect().shrink(8.0);
        assert!(
            (class.center().y - field.bottom() - 4.0 - 16.0).abs() < 0.5,
            "{class:?}"
        );
        let size = harness.get_by_label("Size").rect();
        assert!(
            (window.right() - 16.0 - size.right()).abs() < 0.5,
            "{size:?}"
        );
        let rule_plain = harness.get_by_label("Rule").rect().width();
        assert_eq!(rule_sorted - rule_plain, 14.0);
        let palette = Palette::of(harness.ctx.theme());
        let arrows = inked(&harness, icon::EXPAND_MORE);
        assert_eq!(arrows, [(palette.accent, 10.0), (palette.text, 10.0)]);
        harness.hover_at(field.center());
        harness.run();
        assert_eq!(
            inked(&harness, icon::EXPAND_MORE),
            [(palette.text, 10.0); 2]
        );
        let (size, files) = (
            harness.get_by_label("Size").rect(),
            harness.get_by_label("Files").rect(),
        );
        assert!(
            size.left() > files.right() && size.height() < 20.0,
            "{size:?}"
        );
    }
    #[test]
    fn truncated_navigation_button_reveals_the_full_caption_on_hover() {
        let caption = "Manage application and browser exclusions";
        let draw = move |ui: &mut Ui, (): &mut ()| {
            page_button(ui, caption, Vec2::new(120.0, FIELD_HEIGHT));
        };
        let mut harness = Harness::new_ui_state(themed(draw), ());
        harness.run();
        assert_eq!(shown(&harness, caption), Vec::<String>::new());
        harness.get_by_role_and_label(Role::Button, caption).hover();
        harness.run_steps(40);
        assert_eq!(shown(&harness, caption), [caption]);
        let labels = placed(&harness, caption);
        assert_eq!(labels.len(), 2);
        assert!(labels[0].width() < 120.0 && labels[1].width() > 120.0);
    }

    #[test]
    fn icon_button_says_its_name_in_a_dark_box_under_the_pointer() {
        let mut harness = controls();
        let palette = Palette::of(harness.ctx.theme());
        let boxes_at_rest = filled(&harness, palette.text).len();

        harness.get_by_label("Back").hover();
        harness.run_steps(40);

        assert_eq!(shown(&harness, "Back"), ["Back"]);
        assert_eq!(
            (boxes_at_rest, filled(&harness, palette.text).len()),
            (0, 1)
        );
    }

    #[test]
    fn danger_button_is_filled_with_the_danger_token_until_it_is_switched_off() {
        let show = |ui: &mut Ui, is_on: &mut bool| {
            ui.add_enabled_ui(*is_on, |ui| button(ui, Kind::Danger, "Delete 2 files"));
        };
        let mut harness = Harness::new_ui_state(themed(show), true);
        harness.run();
        let palette = Palette::of(harness.ctx.theme());
        let place = harness.get_by_label("Delete 2 files").rect();

        let on = (
            filled(&harness, palette.danger),
            inked(&harness, "Delete 2 files"),
        );
        *harness.state_mut() = false;
        harness.run();
        let off = (
            filled(&harness, palette.danger),
            filled(&harness, palette.sunk),
        );

        assert_eq!((on.0, on.1), (vec![place], vec![(palette.on_danger, 14.0)]));
        assert_eq!((off.0, off.1), (Vec::new(), vec![place]));
        assert!((place.height() - BUTTON_HEIGHT).abs() < f32::EPSILON);
    }

    #[test]
    fn one_of_a_few_choices_is_raised_and_a_press_names_another() {
        let show = |ui: &mut Ui, (chosen, links): &mut (usize, u32)| {
            if let Some(pressed) = choice(ui, &["System", "Light", "Dark"], *chosen) {
                *chosen = pressed;
            }
            *links += u32::from(link(ui, "About Desilt").clicked());
        };
        let mut harness = Harness::new_ui_state(themed(show), (0, 0));
        harness.run();
        let palette = Palette::of(harness.ctx.theme());

        let places = ["System", "Light", "Dark"].map(|name| harness.get_by_label(name).rect());
        let raised_first = filled(&harness, palette.background).contains(&places[0]);
        let ground = filled(&harness, palette.sunk);
        harness
            .get_by_role_and_label(Role::RadioButton, "Dark")
            .click();
        harness.run();
        let on = ["System", "Light", "Dark"].map(|name| {
            let option = harness.get_by_role_and_label(Role::RadioButton, name);
            option.accesskit_node().toggled() == Some(Toggled::True)
        });
        let rings = [
            (Role::RadioButton, "Light", 3.0),
            (Role::Link, "About Desilt", 2.0),
        ];
        let ringed = rings.map(|(role, name, _)| {
            harness.get_by_role_and_label(role, name).focus();
            harness.run();
            let around = harness.get_by_role_and_label(role, name).rect().expand(2.0);
            outlined_whole(&harness, palette.accent).contains(&around)
        });
        let at_rest = inked(&harness, "About Desilt");
        harness
            .get_by_role_and_label(Role::Link, "About Desilt")
            .click();
        harness.run();

        assert!(raised_first && ground.iter().any(|ground| ground.contains_rect(places[2])));
        assert_eq!((harness.state().0, on), (2, [false, false, true]));
        let dark = harness.get_by_label("Dark").rect();
        assert!(filled(&harness, palette.background).contains(&dark));
        assert!(outlined(&harness, palette.line).contains(&dark));
        assert!(
            (places[1].left() - places[0].right() - 2.0).abs() < 0.6,
            "{places:?}"
        );
        assert!((places[0].height() - 24.0).abs() < f32::EPSILON);
        assert_eq!(harness.state().1, 1);
        assert_eq!(ringed, [true, true]);
        assert_eq!(at_rest, [(palette.accent, 14.0)]);
        assert_eq!(
            inked(&harness, "About Desilt"),
            [(palette.accent_hovered, 14.0)]
        );
    }
}
