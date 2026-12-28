//! The frame of the window, drawn here as the one of the system is off: title bar, edges, border.

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Event, Id, LayerId, Layout, Order, Painter,
    PointerButton, Pos2, RawInput, Rect, ResizeDirection, Response, RichText, Role, Sense, Shape,
    Stroke, StrokeKind, TextStyle, Ui, UiBuilder, Vec2, ViewportCommand, WidgetInfo,
};

use crate::draw::{focus_ring_inside, shows_focus, sign};
use crate::label::tip;
use crate::theme::{CLOSE_HOVERED, CLOSE_PRESSED, Palette, icon};
use crate::widgets::{icon_button, lit};

pub const BAR_HEIGHT: f32 = 44.0;
const BUTTON: Vec2 = Vec2::new(46.0, BAR_HEIGHT);
const SIGN: f32 = 18.0;
const TUNE: Vec2 = Vec2::new(36.0, 32.0);
pub const RESIZE_EDGE: f32 = 8.0;
// Keep a diagonal target inside the corners clipped by the window manager.
pub const RESIZE_CORNER: f32 = 16.0;

/// A button of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    Close,
    Maximize,
    Minimize,
    Tune,
}

/// What a button of the bar shows, in lines one point wide as Windows draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// The presses near an edge of the window. They resize it and are not for egui to see.
#[derive(Debug, Default)]
pub struct Edges {
    /// The release that comes next ends a resize.
    is_resizing: bool,
}

impl Edges {
    /// To be given the input of a frame before egui reads it.
    pub fn resize(&mut self, context: &egui::Context, input: &mut RawInput) {
        let viewport = input.viewports.get(&input.viewport_id);
        let is_maximized = viewport.and_then(|viewport| viewport.maximized) == Some(true);
        // An input that brings no size means the size of the frame before.
        let window = input.screen_rect.unwrap_or_else(|| context.content_rect());
        let held = self.take(window, is_maximized, &mut input.events);
        if let Some(direction) = held {
            context.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }

    /// Takes a press near an edge and its release out of `events`. Where to resize, if it is held.
    fn take(
        &mut self,
        window: Rect,
        is_maximized: bool,
        events: &mut Vec<Event>,
    ) -> Option<ResizeDirection> {
        let mut held = None;
        events.retain(|event| {
            let Some((at, is_pressed)) = primary_button(event) else {
                return true;
            };
            let direction = edge_at(window, at).filter(|_| is_pressed && !is_maximized);
            // winit ends a resize with a button release of its own, a click in the eyes of egui.
            let is_taken = direction.is_some() || (self.is_resizing && !is_pressed);
            self.is_resizing = direction.is_some();
            held = direction;
            !is_taken
        });
        held
    }
}

/// The bar moves the window when dragged and maximizes it, or brings it back, on a double click.
/// Says whether the button of the settings was pressed, which takes a press while `can_tune`.
pub fn frame(ui: &mut Ui, title: &str, can_tune: bool) -> bool {
    let palette = Palette::of(ui.ctx().theme());
    border(ui.ctx(), palette.line, Rect::EVERYTHING);
    let size = Vec2::new(ui.available_width(), BAR_HEIGHT);
    let (bar, bar_itself) = ui.allocate_exact_size(size, Sense::CLICK | Sense::DRAG);
    let is_maximized = ui.input(|input| input.viewport().maximized == Some(true));
    let on_the_bar = UiBuilder::new()
        .max_rect(bar)
        .layout(Layout::left_to_right(Align::Center));
    let row = ui.scope_builder(on_the_bar, |ui| {
        // A label that can be selected would take the drag meant for the bar.
        ui.style_mut().interaction.selectable_labels = false;
        ui.add_space(14.0);
        let (sign_at, _) = ui.allocate_exact_size(Vec2::splat(SIGN), Sense::hover());
        sign(ui.painter(), sign_at, palette.accent);
        ui.add_space(2.0);
        ui.label(RichText::new(title).text_style(TextStyle::Button));
        let from_the_right = Layout::right_to_left(Align::Center);
        let buttons = ui.with_layout(from_the_right, |ui| buttons(ui, is_maximized, can_tune));
        buttons.inner
    });
    let pressed = row.inner;
    let asked = [
        (pressed == Some(Button::Close), ViewportCommand::Close),
        (
            pressed == Some(Button::Maximize) || bar_itself.double_clicked(),
            ViewportCommand::Maximized(!is_maximized),
        ),
        (
            pressed == Some(Button::Minimize),
            ViewportCommand::Minimized(true),
        ),
        (
            bar_itself.drag_started_by(PointerButton::Primary),
            ViewportCommand::StartDrag,
        ),
    ];
    for (_, command) in asked.into_iter().filter(|(is_asked, _)| *is_asked) {
        ui.ctx().send_viewport_cmd(command);
    }
    pressed == Some(Button::Tune)
}

/// Laid out from the right: close, maximize or restore, minimize, then the settings.
fn buttons(ui: &mut Ui, is_maximized: bool, can_tune: bool) -> Option<Button> {
    ui.spacing_mut().item_spacing.x = 0.0;
    let (glyph, name) = if is_maximized {
        (Glyph::Restore, "Restore down")
    } else {
        (Glyph::Maximize, "Maximize")
    };
    let close = window_button(ui, Glyph::Close, "Close").clicked();
    let maximize = window_button(ui, glyph, name).clicked();
    let minimize = window_button(ui, Glyph::Minimize, "Minimize").clicked();
    let pressed = [
        (close, Button::Close),
        (maximize, Button::Maximize),
        (minimize, Button::Minimize),
    ];
    ui.add_space(8.0);
    let add_tune = |ui: &mut Ui| icon_button(ui, icon::SETTINGS, "Settings", TUNE).clicked();
    let tune = ui.add_enabled_ui(can_tune, add_tune).inner;
    let pressed = pressed.into_iter().chain([(tune, Button::Tune)]);
    pressed
        .filter(|(is_pressed, _)| *is_pressed)
        .map(|(_, button)| button)
        .next()
}

/// Only the one that closes turns red under the pointer, as in Windows.
fn window_button(ui: &mut Ui, glyph: Glyph, name: &str) -> Response {
    let name = crate::locale::tr(name);
    let palette = Palette::of(ui.ctx().theme());
    let (rect, response) = ui.allocate_exact_size(BUTTON, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let clear = Color32::TRANSPARENT;
    let (fills, inks) = if glyph == Glyph::Close {
        (
            [clear, CLOSE_HOVERED, CLOSE_PRESSED],
            [palette.text, Color32::WHITE, Color32::WHITE],
        )
    } else {
        ([clear, palette.hovered, palette.pressed], [palette.text; 3])
    };
    let painter = ui.painter();
    let fill = lit(&response, fills);
    painter.rect_filled(rect, CornerRadius::ZERO, fill);
    draw(painter, rect.center(), glyph, lit(&response, inks));
    if shows_focus(&response) {
        focus_ring_inside(painter, rect, palette);
    }
    // As in Windows the button reaches the edges of the window, over the line around it.
    let edge = if shows_focus(&response) {
        palette.accent
    } else {
        fill
    };
    border(ui.ctx(), edge, rect);
    tip(response, name)
}

fn draw(painter: &Painter, center: Pos2, glyph: Glyph, ink: Color32) {
    let line = Stroke::new(1.0, ink);
    let square = Rect::from_center_size(center, Vec2::splat(10.0));
    match glyph {
        Glyph::Minimize => {
            painter.hline(square.x_range(), center.y + 0.5, line);
        }
        Glyph::Maximize => {
            painter.rect_stroke(square, CornerRadius::ZERO, line, StrokeKind::Inside);
        }
        Glyph::Restore => {
            let front =
                Rect::from_min_size(square.left_top() + Vec2::new(0.0, 2.0), Vec2::splat(8.0));
            painter.rect_stroke(front, CornerRadius::ZERO, line, StrokeKind::Inside);
            let behind = [(2.5, 2.0), (2.5, 0.5), (9.5, 0.5), (9.5, 7.5), (8.0, 7.5)];
            let behind = behind.map(|(x, y)| square.left_top() + Vec2::new(x, y));
            painter.add(Shape::line(behind.to_vec(), line));
        }
        Glyph::Close => {
            painter.line_segment([square.left_top(), square.right_bottom()], line);
            painter.line_segment([square.right_top(), square.left_bottom()], line);
        }
    }
}

/// Apply after the content so its hover cursor cannot override the frame.
pub fn resize_cursor(context: &egui::Context) {
    let (hovered, is_maximized) = context.input(|input| {
        let is_maximized = input.viewport().maximized == Some(true);
        (input.pointer.hover_pos(), is_maximized)
    });
    let window = context.content_rect();
    let near = hovered.filter(|_| !is_maximized && !context.egui_is_using_pointer());
    if let Some(direction) = near.and_then(|pointer| edge_at(window, pointer)) {
        context.set_cursor_icon(cursor_of(direction));
    }
}

/// Where the primary button was pressed, or let go, and which of the two it was.
fn primary_button(event: &Event) -> Option<(Pos2, bool)> {
    match event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            ..
        } => Some((*pos, *pressed)),
        _ => None,
    }
}

/// A line around the window, which has no frame of the system to set it off from what is behind.
fn border(context: &egui::Context, ink: Color32, within: Rect) {
    let layer = LayerId::new(Order::Foreground, Id::unique("window border"));
    // A pixel at any scale: a line of 1.25 pixels left a pale row under a button's ink drawn over it.
    let line = Stroke::new(1.0 / context.pixels_per_point(), ink);
    let painter = context.layer_painter(layer).with_clip_rect(within);
    painter.rect_stroke(
        context.content_rect(),
        CornerRadius::ZERO,
        line,
        StrokeKind::Inside,
    );
}

pub(crate) fn edge_at(window: Rect, pointer: Pos2) -> Option<ResizeDirection> {
    if !window.expand(RESIZE_EDGE).contains(pointer) {
        return None;
    }
    let west = pointer.x - window.left();
    let east = window.right() - pointer.x;
    let north = pointer.y - window.top();
    let south = window.bottom() - pointer.y;
    match (
        north <= RESIZE_CORNER,
        south <= RESIZE_CORNER,
        west <= RESIZE_CORNER,
        east <= RESIZE_CORNER,
    ) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (true, _, _, true) => Some(ResizeDirection::NorthEast),
        (_, true, true, _) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        _ if north <= RESIZE_EDGE => Some(ResizeDirection::North),
        _ if south <= RESIZE_EDGE => Some(ResizeDirection::South),
        _ if west <= RESIZE_EDGE => Some(ResizeDirection::West),
        _ if east <= RESIZE_EDGE => Some(ResizeDirection::East),
        _ => None,
    }
}

fn cursor_of(direction: ResizeDirection) -> CursorIcon {
    match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    }
}

#[cfg(test)]
mod tests {
    use std::mem;

    use eframe::egui::{Key, Modifiers, ViewportId};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use rstest::rstest;

    use super::*;
    use crate::testing::{asked, filled, outlined, outlined_whole, shown, themed};

    const NORTH: ResizeDirection = ResizeDirection::North;
    const EAST: ResizeDirection = ResizeDirection::East;
    /// On the east edge of a window of 800 by 600, and well inside it.
    const AT_THE_EDGE: Pos2 = Pos2::new(800.0, 300.0);
    const INSIDE: Pos2 = Pos2::new(400.0, 300.0);
    const AT_THE_TOP: Pos2 = Pos2::new(400.0, 0.0);
    /// In line with the east edge and far below the window.
    const BESIDE: Pos2 = Pos2::new(800.0, 900.0);

    fn window() -> Harness<'static, Edges> {
        window_at(1.0)
    }

    fn window_at(pixels_per_point: f32) -> Harness<'static, Edges> {
        let show = |ui: &mut Ui, _: &mut Edges| {
            // The stand leaves a margin around what it shows, and the bar has to reach the edges.
            let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
            ui.scope_builder(whole_window, |ui| frame(ui, "Cleaner", true));
            resize_cursor(ui.ctx());
        };
        // The stand steps a quarter of a second, and two clicks have to be nearer than a third.
        let quick = Harness::builder().with_step_dt(0.02);
        let scaled = quick.with_pixels_per_point(pixels_per_point);
        let mut harness = scaled.build_ui_state(themed(show), Edges::default());
        harness.run();
        harness
    }

    /// The input of the next frame says that the window is maximized.
    fn set_maximized(harness: &mut Harness<'_, Edges>) {
        let viewports = &mut harness.input_mut().viewports;
        viewports.entry(ViewportId::ROOT).or_default().maximized = Some(true);
    }

    fn resize(direction: ResizeDirection) -> ViewportCommand {
        ViewportCommand::BeginResize(direction)
    }

    fn button_of(button: PointerButton, at: Pos2, is_down: bool) -> Event {
        Event::PointerButton {
            pos: at,
            button,
            pressed: is_down,
            modifiers: Modifiers::NONE,
        }
    }

    fn press(at: Pos2) -> Event {
        button_of(PointerButton::Primary, at, true)
    }

    fn release(at: Pos2) -> Event {
        button_of(PointerButton::Primary, at, false)
    }

    fn moved(to: Pos2) -> Event {
        Event::PointerMoved(to)
    }

    /// One frame as eframe makes it: the edges read the events first and egui gets what is left.
    fn frame_with(harness: &mut Harness<'_, Edges>, events: &[Event]) -> Vec<ViewportCommand> {
        let mut input = mem::take(harness.input_mut());
        input.events.extend_from_slice(events);
        let context = harness.ctx.clone();
        harness.state_mut().resize(&context, &mut input);
        *harness.input_mut() = input;
        harness.step();
        asked(harness)
    }

    /// The lines around the window that show, in the order drawn: ink, where it shows, pixels wide.
    fn edges(harness: &Harness<'_, Edges>) -> Vec<(Color32, Rect, f32)> {
        let window = harness.ctx.content_rect();
        let pixels_per_point = harness.ctx.pixels_per_point();
        let shapes = harness.output().shapes.iter();
        let lines = shapes.filter_map(|clipped| match &clipped.shape {
            Shape::Rect(line)
                if line.rect == window && line.stroke.color != Color32::TRANSPARENT =>
            {
                let pixels = line.stroke.width * pixels_per_point;
                Some((line.stroke.color, clipped.clip_rect, pixels))
            }
            _ => None,
        });
        lines.collect()
    }

    /// A point on the button named `name` that is two points below the top of the window.
    fn top_edge_over(harness: &Harness<'_, Edges>, name: &str) -> Pos2 {
        let button = harness.get_by_label(name).rect();
        Pos2::new(button.center().x, harness.ctx.content_rect().top() + 2.0)
    }

    #[rstest]
    #[case::close("Close", ViewportCommand::Close)]
    #[case::maximize("Maximize", ViewportCommand::Maximized(true))]
    #[case::minimize("Minimize", ViewportCommand::Minimized(true))]
    fn button_of_the_bar_asks_the_window_for_what_it_names(
        #[case] name: &str,
        #[case] command: ViewportCommand,
    ) {
        let mut harness = window();
        let nothing_yet = asked(&harness);

        harness.get_by_label(name).click();
        harness.step();

        assert_eq!((nothing_yet, asked(&harness)), (Vec::new(), vec![command]));
        harness.get_by_label("Cleaner");
    }

    #[test]
    fn maximized_window_offers_to_be_restored_and_is_not_resized_by_its_edges() {
        let mut harness = window();
        set_maximized(&mut harness);
        harness.run();
        let over_close = top_edge_over(&harness, "Close");

        harness.get_by_label("Restore down").click();
        harness.step();
        let restored = asked(&harness);
        let at_the_edge = frame_with(&mut harness, &[moved(AT_THE_EDGE), press(AT_THE_EDGE)]);
        let cursor_at_the_edge = harness.output().platform_output.cursor_icon;
        frame_with(&mut harness, &[release(AT_THE_EDGE)]);
        frame_with(&mut harness, &[moved(over_close), press(over_close)]);
        let over_the_button = frame_with(&mut harness, &[release(over_close)]);

        assert_eq!(restored, [ViewportCommand::Maximized(false)]);
        assert_eq!(
            (at_the_edge, cursor_at_the_edge),
            (Vec::new(), CursorIcon::Default)
        );
        assert_eq!(over_the_button, [ViewportCommand::Close]);
        assert!(harness.query_by_label("Maximize").is_none());
    }

    #[rstest]
    #[case::close("Close")]
    #[case::maximize("Maximize")]
    #[case::minimize("Minimize")]
    fn press_at_the_top_edge_over_a_button_resizes_and_its_release_presses_nothing(
        #[case] name: &str,
    ) {
        let mut harness = window();
        let over_the_button = top_edge_over(&harness, name);

        let by_the_press = frame_with(
            &mut harness,
            &[moved(over_the_button), press(over_the_button)],
        );
        let by_the_release = frame_with(&mut harness, &[release(over_the_button)]);
        harness.get_by_label(name).click();
        harness.step();

        assert_eq!(
            (by_the_press, by_the_release),
            (vec![resize(NORTH)], Vec::new())
        );
        assert_eq!(asked(&harness).len(), 1);
    }

    #[test]
    fn press_that_resizes_does_not_move_the_window() {
        let mut harness = window();
        let on_the_bar = Pos2::new(300.0, 2.0);

        let by_the_press = frame_with(&mut harness, &[moved(on_the_bar), press(on_the_bar)]);
        let by_the_move = frame_with(&mut harness, &[moved(on_the_bar + Vec2::new(40.0, 10.0))]);

        assert_eq!(
            (by_the_press, by_the_move),
            (vec![resize(NORTH)], Vec::new())
        );
    }

    #[test]
    fn press_at_an_edge_resizes_also_when_the_pointer_leaves_the_edge_in_the_same_frame() {
        let mut harness = window();
        let (at_the_edge, away) = (Pos2::new(300.0, 4.0), Pos2::new(300.0, 30.0));

        let hand = [moved(at_the_edge), press(at_the_edge), moved(away)];
        let by_the_press = frame_with(&mut harness, &hand);
        let by_the_move = frame_with(&mut harness, &[moved(away + Vec2::new(40.0, 0.0))]);

        assert_eq!(
            (by_the_press, by_the_move),
            (vec![resize(NORTH)], Vec::new())
        );
    }

    #[test]
    fn click_within_one_frame_at_the_top_edge_over_a_button_does_nothing() {
        let mut harness = window();
        let over_close = top_edge_over(&harness, "Close");

        let click = [moved(over_close), press(over_close), release(over_close)];
        let by_the_click = frame_with(&mut harness, &click);
        harness.get_by_label("Close").click();
        harness.step();

        assert_eq!(by_the_click, []);
        assert_eq!(asked(&harness), [ViewportCommand::Close]);
    }

    #[test]
    fn press_in_the_frame_where_a_resize_ends_is_a_press_of_its_own() {
        let mut harness = window();
        let over_close = top_edge_over(&harness, "Close");
        let minimize = harness.get_by_label("Minimize").rect().center();

        frame_with(&mut harness, &[moved(over_close), press(over_close)]);
        let end_and_begin = [release(over_close), moved(minimize), press(minimize)];
        let where_the_resize_ended = frame_with(&mut harness, &end_and_begin);
        let by_the_release = frame_with(&mut harness, &[release(minimize)]);

        assert_eq!(where_the_resize_ended, []);
        assert_eq!(by_the_release, [ViewportCommand::Minimized(true)]);
    }

    #[test]
    fn click_in_the_frame_where_a_resize_ends_is_a_click_of_its_own() {
        let mut harness = window();
        let over_close = top_edge_over(&harness, "Close");
        let minimize = harness.get_by_label("Minimize").rect().center();

        frame_with(&mut harness, &[moved(over_close), press(over_close)]);
        let end_and_click = [
            release(over_close),
            moved(minimize),
            press(minimize),
            release(minimize),
        ];
        let by_the_click = frame_with(&mut harness, &end_and_click);

        assert_eq!(by_the_click, [ViewportCommand::Minimized(true)]);
    }

    #[test]
    fn button_of_the_bar_is_pressed_from_the_keyboard_also_after_a_resize() {
        let mut harness = window();
        let over_close = top_edge_over(&harness, "Close");

        frame_with(&mut harness, &[moved(over_close), press(over_close)]);
        let by_the_release = frame_with(&mut harness, &[release(over_close)]);
        harness.get_by_label("Close").focus();
        harness.step();
        harness.key_down(Key::Enter);
        harness.step();

        assert_eq!(by_the_release, []);
        assert_eq!(asked(&harness), [ViewportCommand::Close]);
    }

    #[test]
    fn bar_moves_the_window_when_dragged_and_maximizes_it_on_a_double_click() {
        let mut harness = window();
        let on_the_bar = harness.get_by_label("Cleaner").rect().center() + Vec2::new(120.0, 0.0);

        for _ in 0..2 {
            harness.event(press(on_the_bar));
            harness.event(release(on_the_bar));
        }
        harness.step();
        let after_a_double_click = asked(&harness);
        harness.drag_at(on_the_bar);
        harness.step();
        harness.hover_at(on_the_bar + Vec2::new(40.0, 10.0));
        harness.step();

        assert_eq!(after_a_double_click, [ViewportCommand::Maximized(true)]);
        assert_eq!(asked(&harness), [ViewportCommand::StartDrag]);
    }

    #[test]
    fn only_the_button_that_closes_turns_red_under_the_pointer_and_darker_when_pressed() {
        let mut harness = window();
        let palette = Palette::of(harness.ctx.theme());
        let close = harness.get_by_label("Close").rect();
        let minimize = harness.get_by_label("Minimize").rect();
        let reds_at_rest = [CLOSE_HOVERED, CLOSE_PRESSED].map(|red| filled(&harness, red));

        harness.hover_at(close.center());
        harness.run();
        let under_the_pointer = filled(&harness, CLOSE_HOVERED);
        harness.drag_at(close.center());
        harness.run();
        let pressed = filled(&harness, CLOSE_PRESSED);
        harness.drop_at(close.center());
        harness.hover_at(minimize.center());
        harness.run();
        let over_minimize = (
            filled(&harness, palette.hovered),
            filled(&harness, CLOSE_HOVERED),
        );
        harness.drag_at(minimize.center());
        harness.run();

        assert_eq!(reds_at_rest, [Vec::new(), Vec::new()]);
        assert_eq!((under_the_pointer, pressed), (vec![close], vec![close]));
        assert_eq!(over_minimize, (vec![minimize], Vec::new()));
        assert_eq!(filled(&harness, palette.pressed), [minimize]);
        assert_eq!(close.size(), Vec2::new(46.0, 44.0));
        let maximize = harness.get_by_label("Maximize").rect();
        harness.drop_at(minimize.center());
        harness.hover_at(maximize.center());
        harness.run();
        assert_eq!(filled(&harness, palette.hovered), [maximize]);
        assert_eq!(filled(&harness, CLOSE_HOVERED), []);
    }

    #[rstest]
    #[case::whole_points(1.0)]
    #[case::fractional(1.25)]
    fn line_around_the_window_is_a_pixel_and_takes_the_ink_of_a_button_of_the_bar_it_crosses(
        #[case] pixels_per_point: f32,
    ) {
        let mut harness = window_at(pixels_per_point);
        let palette = Palette::of(harness.ctx.theme());
        let whole = harness.ctx.content_rect();
        let close = harness.get_by_label("Close").rect();
        let minimize = harness.get_by_label("Minimize").rect();
        let at_rest = edges(&harness);

        harness.get_by_label("Minimize").focus();
        harness.hover_at(close.center());
        harness.run();

        let line = (palette.line, whole, 1.0);
        assert_eq!(at_rest, [line]);
        let hovered = (CLOSE_HOVERED, close, 1.0);
        assert_eq!(
            edges(&harness),
            [line, hovered, (palette.accent, minimize, 1.0)]
        );
    }

    #[test]
    fn button_in_the_middle_shows_one_square_and_a_smaller_one_before_another_when_maximized() {
        let mut harness = window();
        let palette = Palette::of(harness.ctx.theme());
        let squares = |harness: &Harness<'_, Edges>| {
            let drawn = outlined(harness, palette.text).into_iter();
            drawn.map(|square| square.size()).collect::<Vec<Vec2>>()
        };
        let maximize = harness.get_by_label("Maximize").rect();
        let alone = (
            squares(&harness),
            outlined(&harness, palette.text)[0].center(),
        );

        set_maximized(&mut harness);
        harness.run();

        assert_eq!(alone, (vec![Vec2::splat(10.0)], maximize.center()));
        assert_eq!(squares(&harness), [Vec2::splat(8.0)]);
    }

    #[test]
    fn button_the_keyboard_is_on_is_outlined_and_says_its_name_under_the_pointer() {
        let mut harness = window();
        let palette = Palette::of(harness.ctx.theme());
        let minimize = harness.get_by_label("Minimize").rect();
        let at_rest = outlined(&harness, palette.accent);

        harness.get_by_label("Minimize").focus();
        harness.run();
        let focused = outlined_whole(&harness, palette.accent);
        harness.hover_at(minimize.center());
        harness.run_steps(40);

        assert_eq!((at_rest, focused), (Vec::new(), vec![minimize]));
        assert_eq!(shown(&harness, "Minimize"), ["Minimize"]);
        assert_eq!(filled(&harness, palette.text).len(), 1);
        let sign_and_title = harness.get_by_label("Cleaner").rect();
        assert!(
            (sign_and_title.left() - 42.0).abs() < 0.5,
            "{sign_and_title:?}"
        );
    }

    #[test]
    fn press_near_an_edge_resizes_the_window_and_the_pointer_shows_which_way() {
        let mut harness = window();

        let by_hovering = frame_with(&mut harness, &[moved(AT_THE_EDGE)]);
        let cursor_at_the_edge = harness.output().platform_output.cursor_icon;
        let by_pressing = frame_with(&mut harness, &[press(AT_THE_EDGE)]);
        let inside = [release(AT_THE_EDGE), moved(INSIDE), press(INSIDE)];
        let by_pressing_inside = frame_with(&mut harness, &inside);
        let cursor_inside = harness.output().platform_output.cursor_icon;

        assert_eq!(
            (cursor_at_the_edge, cursor_inside),
            (CursorIcon::ResizeHorizontal, CursorIcon::Default)
        );
        assert_eq!(
            (by_hovering, by_pressing, by_pressing_inside),
            (Vec::new(), vec![resize(EAST)], Vec::new())
        );
    }

    #[test]
    fn window_maximized_in_the_frame_of_a_press_at_its_edge_is_not_resized() {
        let mut harness = window();

        set_maximized(&mut harness);
        let by_the_press = frame_with(&mut harness, &[moved(AT_THE_EDGE), press(AT_THE_EDGE)]);
        let by_the_release = frame_with(&mut harness, &[release(AT_THE_EDGE)]);

        assert_eq!((by_the_press, by_the_release), (Vec::new(), Vec::new()));
    }

    #[rstest]
    #[case::at_the_old_edge(AT_THE_EDGE, vec![])]
    #[case::at_the_new_edge(Pos2::new(600.0, 200.0), vec![resize(EAST)])]
    fn window_resized_in_the_frame_of_a_press_is_judged_by_its_new_edges(
        #[case] pressed_at: Pos2,
        #[case] asked_for: Vec<ViewportCommand>,
    ) {
        let mut harness = window();

        harness.set_size(Vec2::new(600.0, 400.0));
        let by_the_press = frame_with(&mut harness, &[moved(pressed_at), press(pressed_at)]);

        assert_eq!(by_the_press, asked_for);
        let new_size = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0));
        assert_eq!(harness.ctx.content_rect(), new_size);
    }

    #[test]
    fn input_without_a_size_is_judged_by_the_edges_of_the_frame_before() {
        let mut harness = window();
        let brings_no_size = harness.input().screen_rect.is_none();

        let by_the_press = frame_with(&mut harness, &[moved(AT_THE_EDGE), press(AT_THE_EDGE)]);

        assert!(brings_no_size);
        assert_eq!(by_the_press, [resize(EAST)]);
        let same_size = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        assert_eq!(harness.ctx.content_rect(), same_size);
    }

    #[rstest]
    #[case::press_at_an_edge(false, vec![press(AT_THE_EDGE)], vec![], Some(EAST), true)]
    #[case::click_at_an_edge(
        false,
        vec![press(AT_THE_EDGE), release(AT_THE_EDGE)],
        vec![],
        None,
        false
    )]
    #[case::click_at_an_edge_and_a_press_at_another(
        false,
        vec![press(AT_THE_EDGE), release(AT_THE_EDGE), press(AT_THE_TOP)],
        vec![],
        Some(NORTH),
        true
    )]
    #[case::click_at_an_edge_and_a_press_inside(
        false,
        vec![press(AT_THE_EDGE), release(AT_THE_EDGE), press(INSIDE)],
        vec![press(INSIDE)],
        None,
        false
    )]
    #[case::press_and_a_move_away(
        false,
        vec![moved(AT_THE_EDGE), press(AT_THE_EDGE), moved(INSIDE)],
        vec![moved(AT_THE_EDGE), moved(INSIDE)],
        Some(EAST),
        true
    )]
    #[case::press_beside_the_window(false, vec![press(BESIDE)], vec![press(BESIDE)], None, false)]
    #[case::end_of_a_resize(true, vec![release(INSIDE)], vec![], None, false)]
    #[case::end_and_a_press(
        true,
        vec![release(AT_THE_EDGE), moved(INSIDE), press(INSIDE)],
        vec![moved(INSIDE), press(INSIDE)],
        None,
        false
    )]
    #[case::end_and_a_click(
        true,
        vec![release(AT_THE_EDGE), press(INSIDE), release(INSIDE)],
        vec![press(INSIDE), release(INSIDE)],
        None,
        false
    )]
    #[case::end_and_a_drag(
        true,
        vec![release(AT_THE_EDGE), press(INSIDE), moved(AT_THE_EDGE), release(AT_THE_EDGE)],
        vec![press(INSIDE), moved(AT_THE_EDGE), release(AT_THE_EDGE)],
        None,
        false
    )]
    #[case::end_and_a_resize(
        true,
        vec![release(INSIDE), press(AT_THE_EDGE)],
        vec![],
        Some(EAST),
        true
    )]
    #[case::release_that_never_came(
        true,
        vec![press(INSIDE), release(INSIDE)],
        vec![press(INSIDE), release(INSIDE)],
        None,
        false
    )]
    #[case::click_inside(
        false,
        vec![press(INSIDE), release(INSIDE)],
        vec![press(INSIDE), release(INSIDE)],
        None,
        false
    )]
    #[case::release_at_an_edge(
        false,
        vec![release(AT_THE_EDGE)],
        vec![release(AT_THE_EDGE)],
        None,
        false
    )]
    #[case::another_button(
        false,
        vec![button_of(PointerButton::Secondary, AT_THE_EDGE, true)],
        vec![button_of(PointerButton::Secondary, AT_THE_EDGE, true)],
        None,
        false
    )]
    fn press_near_an_edge_and_the_release_after_it_are_taken_out_of_the_events(
        #[case] was_resizing: bool,
        #[case] mut events: Vec<Event>,
        #[case] left: Vec<Event>,
        #[case] held: Option<ResizeDirection>,
        #[case] is_resizing: bool,
    ) {
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut edges = Edges {
            is_resizing: was_resizing,
        };

        let still_held = edges.take(window, false, &mut events);

        assert_eq!(still_held, held);
        assert_eq!((events, edges.is_resizing), (left, is_resizing));
    }

    #[test]
    fn press_at_an_edge_of_a_maximized_window_is_left_for_egui() {
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut edges = Edges::default();
        let mut events = vec![press(AT_THE_EDGE), release(AT_THE_EDGE)];

        let begun = edges.take(window, true, &mut events);

        assert_eq!((begun, edges.is_resizing), (None, false));
        assert_eq!(events, [press(AT_THE_EDGE), release(AT_THE_EDGE)]);
    }

    #[rstest]
    #[case::north_west(0.0, 2.0, Some(ResizeDirection::NorthWest), CursorIcon::ResizeNwSe)]
    #[case::north(400.0, 0.0, Some(ResizeDirection::North), CursorIcon::ResizeVertical)]
    #[case::north_east(797.0, 5.0, Some(ResizeDirection::NorthEast), CursorIcon::ResizeNeSw)]
    #[case::east(
        800.0,
        300.0,
        Some(ResizeDirection::East),
        CursorIcon::ResizeHorizontal
    )]
    #[case::south_east(796.0, 596.0, Some(ResizeDirection::SouthEast), CursorIcon::ResizeNwSe)]
    #[case::south(400.0, 598.0, Some(ResizeDirection::South), CursorIcon::ResizeVertical)]
    #[case::south_west(3.0, 600.0, Some(ResizeDirection::SouthWest), CursorIcon::ResizeNeSw)]
    #[case::west(5.0, 300.0, Some(ResizeDirection::West), CursorIcon::ResizeHorizontal)]
    #[case::inside(9.0, 300.0, None, CursorIcon::Default)]
    #[case::beside_corner(17.0, 588.0, None, CursorIcon::Default)]
    #[case::inset_corner(788.0, 588.0, Some(ResizeDirection::SouthEast), CursorIcon::ResizeNwSe)]
    #[case::inset_right(
        793.0,
        300.0,
        Some(ResizeDirection::East),
        CursorIcon::ResizeHorizontal
    )]
    #[case::below_the_window(800.0, 900.0, None, CursorIcon::Default)]
    #[case::left_of_the_window(-20.0, 300.0, None, CursorIcon::Default)]
    fn pointer_near_the_frame_shows_its_resize_direction(
        #[case] x: f32,
        #[case] y: f32,
        #[case] direction: Option<ResizeDirection>,
        #[case] cursor: CursorIcon,
    ) {
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));

        let edge = edge_at(window, Pos2::new(x, y));

        assert_eq!(edge, direction);
        assert_eq!(edge.map_or(CursorIcon::Default, cursor_of), cursor);
    }

    #[test]
    fn settings_button_stands_left_of_the_window_buttons_and_takes_a_press_while_it_may() {
        let show = |ui: &mut Ui, (can_tune, presses): &mut (bool, u32)| {
            let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
            let pressed = ui.scope_builder(whole_window, |ui| frame(ui, "Cleaner", *can_tune));
            *presses += u32::from(pressed.inner);
        };
        let mut harness = Harness::new_ui_state(themed(show), (true, 0));
        harness.run();

        let settings = harness.get_by_label("Settings").rect();
        let minimize = harness.get_by_label("Minimize").rect();
        harness.get_by_label("Settings").click();
        harness.run();
        let while_it_may = harness.state().1;
        harness.state_mut().0 = false;
        harness.run();
        harness.get_by_label("Settings").click();
        harness.run();

        assert_eq!((while_it_may, harness.state().1), (1, 1));
        assert_eq!(settings.size(), Vec2::new(36.0, 32.0));
        assert!(
            (minimize.left() - settings.right() - 8.0).abs() < 0.5,
            "{settings:?}"
        );
        assert!(
            (settings.center().y - BAR_HEIGHT / 2.0).abs() < 0.6,
            "{settings:?}"
        );
    }
}
