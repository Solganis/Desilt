//! What is drawn by hand and not taken from a font: the sign, the spinner, marks and outlines.

use std::f32::consts::TAU;

use desilt_core::class::Class;
use eframe::egui::accesskit::Action;
use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    Color32, CornerRadius, Event, Id, Key, Painter, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::icon;
use crate::theme::Palette;

/// Seconds for one turn of the spinner.
const TURN: f64 = 0.8;
const ARC_STEPS: u8 = 8;
const MARK_RADIUS: f32 = 4.0;

/// The mark of the icon in `ink` in a square `rect`, drawn as the icon is at the pixels it takes.
pub fn sign(painter: &Painter, rect: Rect, ink: Color32) {
    let context = painter.ctx();
    let pixels_per_point = context.pixels_per_point();
    let pixels = (rect.width() * pixels_per_point).round();
    // Rounding both corners to pixels could make the square one pixel wider than high.
    let at = rect.min.round_to_pixels(pixels_per_point);
    let rect = Rect::from_min_size(at, Vec2::splat(pixels / pixels_per_point));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a sign is a few dozen pixels a side"
    )]
    let side = pixels as u32;
    let id = Id::unique(("sign", side));
    let kept = context.data(|data| data.get_temp::<TextureHandle>(id));
    let texture = kept.unwrap_or_else(|| {
        let texture = context.load_texture("sign", icon::mark(side), TextureOptions::LINEAR);
        context.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.image(texture.id(), rect, whole, ink);
}

/// A ring with a quarter of it in the accent color, which turns for as long as it is drawn.
pub fn spinner(ui: &mut Ui, size: f32) {
    let palette = Palette::of(ui.ctx().theme());
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let width = if size > 16.0 { 2.5 } else { 1.5 };
    let radius = (size - width) / 2.0;
    let turns = ui.input(|input| input.time) / TURN;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a part of one turn fits any float"
    )]
    let start = turns.fract() as f32 * TAU;
    let arc = (0..=ARC_STEPS).map(|step| {
        let angle = start + TAU / 4.0 * f32::from(step) / f32::from(ARC_STEPS);
        rect.center() + radius * Vec2::angled(angle)
    });
    let painter = ui.painter();
    painter.circle_stroke(rect.center(), radius, Stroke::new(width, palette.line));
    painter.add(Shape::line(
        arc.collect(),
        Stroke::new(width, palette.accent),
    ));
    ui.ctx().request_repaint();
}

/// A dot for junk, a ring for personal, a ring of dashes for unsorted.
pub fn class_mark(painter: &Painter, center: Pos2, class: Class, ink: Color32) {
    let line = Stroke::new(1.5, ink);
    let ring = MARK_RADIUS - line.width / 2.0;
    match class {
        Class::Junk => drop(painter.circle_filled(center, MARK_RADIUS, ink)),
        Class::Personal => drop(painter.circle_stroke(center, ring, line)),
        Class::Unsorted => {
            for dash in 0..4_u8 {
                let middle = TAU / 4.0 * f32::from(dash);
                let ends = [-0.3, 0.3].map(|turn| center + ring * Vec2::angled(middle + turn));
                painter.line_segment(ends, line);
            }
        }
    }
}

/// Whether the control has the focus and its outline shows. As in Windows the outline hides after
/// a press of the pointer until a key or assistive technology moves the focus.
pub fn shows_focus(response: &Response) -> bool {
    let context = &response.ctx;
    let id = Id::unique("focus shows");
    let told = context.input(|input| input.events.iter().rev().find_map(focus_shown_by));
    if let Some(shows) = told {
        context.data_mut(|data| data.insert_temp(id, shows));
    }
    let shows = told.or_else(|| context.data(|data| data.get_temp(id)));
    response.has_focus() && shows.unwrap_or(true)
}

fn focus_shown_by(event: &Event) -> Option<bool> {
    match event {
        Event::PointerButton { pressed: true, .. } => Some(false),
        Event::Key {
            key: Key::Tab | Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight,
            pressed: true,
            ..
        } => Some(true),
        Event::AccessKitActionRequest(request) if request.action == Action::Focus => Some(true),
        _ => None,
    }
}

/// The outline of the control the keyboard is on, two points off it.
pub fn focus_ring(painter: &Painter, rect: Rect, radius: u8, palette: Palette) {
    let corners = CornerRadius::same(radius + 2);
    let line = Stroke::new(2.0, palette.accent);
    painter.rect_stroke(rect.expand(2.0), corners, line, StrokeKind::Outside);
}

/// The outline of a row or of a button at the edge of the window, which has no room around it.
pub fn focus_ring_inside(painter: &Painter, rect: Rect, palette: Palette) {
    let line = Stroke::new(2.0, palette.accent);
    painter.rect_stroke(rect, CornerRadius::ZERO, line, StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use eframe::egui::layers::PaintList;
    use eframe::egui::{self, Id, LayerId, Order};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::testing::themed;

    /// The shapes `draw` adds to a layer of its own, as the kinds of shape they are.
    fn drawn(draw: impl Fn(&Painter) + 'static) -> Vec<String> {
        drawn_at(1.0, draw)
    }

    /// As `drawn`, on a screen of `pixels_per_point`.
    fn drawn_at(pixels_per_point: f32, draw: impl Fn(&Painter) + 'static) -> Vec<String> {
        let layer = LayerId::new(Order::Foreground, Id::unique("drawn"));
        let show = move |ui: &mut Ui, shapes: &mut Vec<String>| {
            draw(&ui.ctx().layer_painter(layer));
            let painted: Vec<Shape> = ui.ctx().graphics(|graphics| {
                let layer = graphics.get(layer).into_iter();
                let shapes = layer.flat_map(PaintList::all_entries);
                shapes.map(|clipped| clipped.shape.clone()).collect()
            });
            let kinds = painted
                .iter()
                .map(|shape| kind_of(shape, ui.ctx()))
                .collect();
            *shapes = kinds;
        };
        let scaled = Harness::builder().with_pixels_per_point(pixels_per_point);
        let mut harness = scaled.build_ui_state(themed(show), Vec::new());
        harness.run();
        harness.state().clone()
    }

    /// An image, a ring, a dot, an outline, or else a dash, the one shape left that is drawn here.
    fn kind_of(shape: &Shape, context: &egui::Context) -> String {
        if let Shape::Mesh(mesh) = shape {
            let textures = context.tex_manager();
            let size = textures
                .read()
                .meta(mesh.texture_id)
                .map(|meta| meta.resolution);
            let ink = mesh.vertices[0].color;
            let (bounds, texture) = (mesh.calc_bounds(), mesh.texture_id);
            return format!("image of {size:?} on {bounds:?} in {ink:?} from {texture:?}");
        }
        if let Shape::Circle(circle) = shape {
            let is_a_ring = circle.fill == Color32::TRANSPARENT;
            return (if is_a_ring { "ring" } else { "dot" }).to_owned();
        }
        if let Shape::Rect(rect) = shape {
            let (inside, outside) = (rect.rect.size(), shape.visual_bounding_rect().size());
            return format!("outline of {} by {} within {outside:?}", inside.x, inside.y);
        }
        "dash".to_owned()
    }

    #[test]
    fn sign_is_the_mark_of_the_icon_drawn_at_the_pixels_it_takes_in_the_ink_asked() {
        let title_bar = Rect::from_min_size(Pos2::new(14.2, 7.0), Vec2::splat(18.0));
        let about = Rect::from_min_size(Pos2::new(6.25, 6.25), Vec2::splat(27.5));
        let ink = Color32::from_rgb(0x25, 0x58, 0xB0);

        let signs = drawn(move |painter| {
            sign(painter, title_bar, ink);
            sign(painter, about, Color32::WHITE);
            sign(painter, title_bar, ink);
        });

        let small = format!("image of Some([18, 18]) on [[14.0 7.0] - [32.0 25.0]] in {ink:?}");
        let white = Color32::WHITE;
        let large = format!("image of Some([28, 28]) on [[6.0 6.0] - [34.0 34.0]] in {white:?}");
        let parts = |signs: &[String]| -> (Vec<String>, Vec<String>) {
            let split = signs.iter().map(|sign| sign.split_once(" from ").unwrap());
            split
                .map(|(seen, from)| (seen.to_owned(), from.to_owned()))
                .unzip()
        };
        let (seen, textures) = parts(&signs);
        assert_eq!(seen, [small.clone(), large, small]);
        assert!(textures[0] == textures[2] && textures[0] != textures[1]);
        let doubled = "image of Some([36, 36]) on [[14.0 7.0] - [32.0 25.0]]";
        let odd = "image of Some([32, 32]) on [[14.3 6.9] - [32.6 25.1]]";
        let scaled = [2.0, 1.75].map(|scale| {
            let drawn = drawn_at(scale, move |painter| sign(painter, title_bar, ink));
            parts(&drawn).0.concat()
        });
        assert_eq!(
            scaled,
            [format!("{doubled} in {ink:?}"), format!("{odd} in {ink:?}")]
        );
    }

    #[test]
    fn focus_shows_until_a_press_of_the_pointer_and_again_after_a_key_or_assistive_technology() {
        let show = |ui: &mut Ui, shown: &mut bool| {
            let (first, second) = (ui.button("First"), ui.button("Second"));
            if !first.has_focus() && !second.has_focus() {
                first.request_focus();
            }
            *shown = shows_focus(&first) || shows_focus(&second);
        };
        let mut harness = Harness::new_ui_state(themed(show), false);
        let nowhere = Pos2::new(300.0, 300.0);
        let mut after = |events: &[Event]| {
            for event in events {
                harness.event(event.clone());
            }
            harness.run_steps(2);
            *harness.state()
        };
        let press = |pressed| Event::PointerButton {
            pos: nowhere,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };

        let at_first = after(&[]);
        let clicked = after(&[press(true), press(false)]);
        let still = after(&[key(Key::Enter)]);
        let tabbed = after(&[key(Key::Tab)]);
        let clicked_again = after(&[press(true), press(false)]);
        let arrowed = after(&[key(Key::ArrowDown)]);

        assert_eq!(
            [at_first, clicked, still, tabbed],
            [true, false, false, true]
        );
        assert_eq!([clicked_again, arrowed], [false, true]);
        after(&[press(true), press(false)]);
        harness.get_by_label("Second").focus();
        harness.run_steps(2);
        assert!(*harness.state());
    }

    #[test]
    fn each_class_has_a_mark_of_its_own_shape() {
        let marks = Class::ALL.map(|class| {
            drawn(move |painter| class_mark(painter, Pos2::new(8.0, 8.0), class, Color32::BLACK))
        });

        assert_eq!(marks[0], ["dot"]);
        assert_eq!(marks[1], ["ring"]);
        assert_eq!(marks[2], ["dash"; 4]);
    }

    #[test]
    fn focus_is_outlined_around_a_control_and_inside_a_row() {
        let control = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(60.0, 32.0));
        let around = drawn(move |painter| focus_ring(painter, control, 4, Palette::LIGHT));
        let inside = drawn(move |painter| focus_ring_inside(painter, control, Palette::LIGHT));

        assert_eq!(around, ["outline of 64 by 36 within [68.0 40.0]"]);
        assert_eq!(inside, ["outline of 60 by 32 within [60.0 32.0]"]);
    }

    #[test]
    fn spinner_takes_its_size_and_keeps_asking_to_be_drawn() {
        let show = |ui: &mut Ui, sizes: &mut Vec<f32>| {
            for size in [28.0, 12.0] {
                let before = ui.cursor().top();
                spinner(ui, size);
                sizes.push(ui.cursor().top() - before - ui.spacing().item_spacing.y);
            }
        };
        let mut harness = Harness::new_ui_state(themed(show), Vec::new());

        harness.run_steps(2);

        assert_eq!(harness.state()[..2], [28.0, 12.0]);
        assert!(harness.ctx.has_requested_repaint());
    }
}
