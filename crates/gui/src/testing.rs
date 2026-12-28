//! What the tests of the window share.

use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::accesskit::Role;
use eframe::egui::epaint::{ClippedShape, TextShape};
use eframe::egui::text::LayoutSection;
use eframe::egui::{Color32, Rect, Shape, StrokeKind, Ui, ViewportCommand, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use crate::theme;

/// Draws frames until `is_reached`, for ten seconds at most, and one frame more.
pub fn run_until<S>(harness: &mut Harness<'_, S>, is_reached: impl Fn(&S) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut is_there = false;
    while !is_there && Instant::now() < deadline {
        harness.step();
        thread::yield_now();
        is_there = is_reached(harness.state());
    }
    assert!(is_there, "the window did not get there in ten seconds");
    harness.step();
}

/// `show` with the look of the window, installed by a first pass that draws nothing.
pub fn themed<S>(mut show: impl FnMut(&mut Ui, &mut S)) -> impl FnMut(&mut Ui, &mut S) {
    let mut is_installed = false;
    move |ui, state| {
        if is_installed {
            show(ui, state);
        } else {
            theme::install(ui.ctx(), theme::system_fonts().as_deref());
            ui.ctx()
                .request_discard("the look of the window was installed");
            is_installed = true;
        }
    }
}

/// What the last frame asked of the window.
pub fn asked<S>(harness: &Harness<'_, S>) -> Vec<ViewportCommand> {
    let output = harness.output().viewport_output.get(&ViewportId::ROOT);
    output.map_or_default(|output| output.commands.clone())
}

/// A shape of the last frame and the rectangle outside of which nothing of it shows.
type Clipped<'frame> = (Rect, &'frame Shape);

/// The shapes a frame painted in their order, those inside a group of shapes too.
fn shapes(frame: &[ClippedShape]) -> Vec<Clipped<'_>> {
    fn ungroup<'shape>(clip: Rect, shape: &'shape Shape, single: &mut Vec<Clipped<'shape>>) {
        if let Shape::Vec(group) = shape {
            for inner in group {
                ungroup(clip, inner, single);
            }
        } else {
            single.push((clip, shape));
        }
    }
    let mut single = Vec::new();
    for clipped in frame {
        ungroup(clipped.clip_rect, &clipped.shape, &mut single);
    }
    single
}

/// The part of `rect` that shows through `clip`, when any does.
fn seen(clip: Rect, rect: Rect) -> Option<Rect> {
    Some(clip.intersect(rect)).filter(Rect::is_positive)
}

/// What shows of the rectangles the last frame filled with `color`. It may lie under another shape.
pub fn filled<S>(harness: &Harness<'_, S>, color: Color32) -> Vec<Rect> {
    filled_in(&harness.output().shapes, color)
}

/// As `filled`, of a frame that was drawn without the stand.
pub fn filled_in(frame: &[ClippedShape], color: Color32) -> Vec<Rect> {
    let rects = shapes(frame).into_iter();
    let rects = rects.filter_map(|(clip, shape)| match shape {
        Shape::Rect(rect) if rect.fill == color => seen(clip, rect.rect),
        _ => None,
    });
    rects.collect()
}

/// What shows of the rectangles the last frame outlined in `color`, each with whether none of its
/// line is cut off. A rectangle counts when some of its line shows: the line has a width, and the
/// clip reaches the band the line lies in, which is inside the rectangle, outside it or half and
/// half. Rounded corners are taken as square.
fn lines<S>(harness: &Harness<'_, S>, color: Color32) -> Vec<(Rect, bool)> {
    let rects = shapes(&harness.output().shapes).into_iter();
    let rects = rects.filter_map(|(clip, shape)| match shape {
        Shape::Rect(rect) if rect.stroke.color == color && rect.stroke.width > 0.0 => {
            let width = rect.stroke.width;
            let (outwards, inwards) = match rect.stroke_kind {
                StrokeKind::Inside => (0.0, width),
                StrokeKind::Middle => (width / 2.0, width / 2.0),
                StrokeKind::Outside => (width, 0.0),
            };
            let outer = rect.rect.expand(outwards);
            let is_past_the_line = rect.rect.shrink(inwards).contains_rect(clip);
            let line = seen(clip, outer).filter(|_| !is_past_the_line);
            line.map(|_| (clip.intersect(rect.rect), clip.contains_rect(outer)))
        }
        _ => None,
    });
    rects.collect()
}

/// What shows of the rectangles the last frame outlined in `color`, some of the line is enough.
pub fn outlined<S>(harness: &Harness<'_, S>, color: Color32) -> Vec<Rect> {
    let lines = lines(harness, color).into_iter();
    lines.map(|(rect, _)| rect).collect()
}

/// The rectangles the last frame outlined in `color` with none of the line cut off.
pub fn outlined_whole<S>(harness: &Harness<'_, S>, color: Color32) -> Vec<Rect> {
    let whole = lines(harness, color).into_iter();
    let whole = whole.filter(|(_, is_whole)| *is_whole);
    whole.map(|(rect, _)| rect).collect()
}

/// A text of a frame as it was painted, and whether none of it is cut off.
type Painted<'frame> = (&'frame TextShape, bool);

/// The ink a run of a text ends up in.
fn ink_of(text: &TextShape, run: &LayoutSection) -> Color32 {
    let own = Some(run.format.color).filter(|&ink| ink != Color32::PLACEHOLDER);
    text.override_text_color
        .or(own)
        .unwrap_or(text.fallback_color)
}

/// The color and the size the first run of a text was painted in.
fn look_of(text: &TextShape) -> Option<(Color32, f32)> {
    let run = text.galley.job.sections.first()?;
    Some((ink_of(text, run), run.format.font_id.size))
}

/// The texts of a frame of which some part shows, every run of them in an ink that can be seen.
fn texts(frame: &[ClippedShape]) -> Vec<Painted<'_>> {
    let texts = shapes(frame).into_iter();
    let texts = texts.filter_map(|(clip, shape)| match shape {
        Shape::Text(text) => {
            let place = text.galley.rect.translate(text.pos.to_vec2());
            let mut runs = text.galley.job.sections.iter();
            let has_ink = text.opacity_factor > 0.0 && runs.all(|run| ink_of(text, run).a() > 0);
            let part = seen(clip, place).filter(|_| has_ink);
            part.map(|_| (text, clip.contains_rect(place)))
        }
        _ => None,
    });
    texts.collect()
}

/// The texts the last frame painted at least a part of, icons among them, named or not.
pub fn painted<S>(harness: &Harness<'_, S>) -> Vec<String> {
    let texts = texts(&harness.output().shapes).into_iter();
    texts
        .map(|(text, _)| text.galley.text().to_owned())
        .collect()
}

/// The texts the last frame painted with none of them cut off.
pub fn painted_whole<S>(harness: &Harness<'_, S>) -> Vec<String> {
    painted_whole_in(&harness.output().shapes)
}

/// As `painted_whole`, of a frame that was drawn without the stand.
pub fn painted_whole_in(frame: &[ClippedShape]) -> Vec<String> {
    let whole = texts(frame).into_iter().filter(|(_, is_whole)| *is_whole);
    whole
        .map(|(text, _)| text.galley.text().to_owned())
        .collect()
}

/// The color and the size each `wanted` text of the last frame was painted in.
pub fn inked<S>(harness: &Harness<'_, S>, wanted: &str) -> Vec<(Color32, f32)> {
    let texts = texts(&harness.output().shapes).into_iter();
    let wanted = texts.filter(|(text, _)| text.galley.text() == wanted);
    wanted.filter_map(|(text, _)| look_of(text)).collect()
}

/// Where each `wanted` text of the last frame was painted.
pub fn placed<S>(harness: &Harness<'_, S>, wanted: &str) -> Vec<Rect> {
    let texts = texts(&harness.output().shapes).into_iter();
    let wanted = texts.filter(|(text, _)| text.galley.text() == wanted);
    let places = wanted.map(|(text, _)| text.galley.rect.translate(text.pos.to_vec2()));
    places.collect()
}

/// The texts with `part` in them, in the order they were drawn. A control so named is no text.
pub fn shown<S>(harness: &Harness<'_, S>, part: &str) -> Vec<String> {
    let named = harness.query_all_by_label_contains(part);
    let nodes = named.filter(|node| node.accesskit_node().role() == Role::Label);
    let texts = nodes.filter_map(|node| {
        let node = node.accesskit_node();
        node.label().or_else(|| node.value())
    });
    texts.collect()
}

#[cfg(test)]
mod tests {
    use eframe::egui::text::LayoutJob;
    use eframe::egui::{Align2, CornerRadius, FontId, Pos2, Stroke, TextFormat, Vec2};

    use super::*;

    #[test]
    fn what_is_clipped_away_or_outlined_with_no_width_was_not_painted() {
        let window = Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::splat(100.0));
        let square = |x: f32, y: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::splat(10.0));
        let around = window.expand(30.0);
        let show = move |ui: &mut Ui, (): &mut ()| {
            let painter = ui.painter().with_clip_rect(window);
            for place in [
                square(20.0, 20.0),
                square(300.0, 300.0),
                square(105.0, 40.0),
            ] {
                painter.rect_filled(place, CornerRadius::ZERO, Color32::RED);
            }
            let inside = StrokeKind::Inside;
            let line = Stroke::new(2.0, Color32::BLUE);
            painter.rect_stroke(square(40.0, 20.0), CornerRadius::ZERO, line, inside);
            painter.rect_stroke(square(300.0, 20.0), CornerRadius::ZERO, line, inside);
            painter.rect_stroke(around, CornerRadius::ZERO, line, inside);
            // Its line lies outside it, a point beyond the clip, and its inside is in the clip.
            let beyond = window.expand(1.0);
            painter.rect_stroke(beyond, CornerRadius::ZERO, line, StrokeKind::Outside);
            let half_out = StrokeKind::Middle;
            painter.rect_stroke(window.expand(1.5), CornerRadius::ZERO, line, half_out);
            painter.rect_stroke(square(80.0, 20.0), CornerRadius::ZERO, line, half_out);
            painter.rect_stroke(square(105.0, 80.0), CornerRadius::ZERO, line, inside);
            let no_line = Stroke::new(0.0, Color32::BLUE);
            painter.rect_stroke(square(60.0, 20.0), CornerRadius::ZERO, no_line, inside);
            for (x, word) in [(20.0, "seen"), (300.0, "unseen"), (92.0, "cut off")] {
                let (at, font) = (Pos2::new(x, 60.0), FontId::proportional(12.0));
                painter.text(at, Align2::LEFT_TOP, word, font, Color32::GREEN);
            }
            let font = FontId::proportional(12.0);
            let clear = Color32::TRANSPARENT;
            painter.text(
                Pos2::new(20.0, 80.0),
                Align2::LEFT_TOP,
                "clear",
                font.clone(),
                clear,
            );
            let mut at = Pos2::new(20.0, 32.0);
            for inks in [[Color32::GREEN, clear], [clear, Color32::GREEN]] {
                let mut runs = LayoutJob::default();
                for ink in inks {
                    runs.append("run ", 0.0, TextFormat::simple(font.clone(), ink));
                }
                painter.galley(at, painter.layout_job(runs), Color32::GREEN);
                at.y += 14.0;
            }
            let unset = Color32::PLACEHOLDER;
            let no_ink = painter.layout_no_wrap("no ink".to_owned(), font.clone(), unset);
            painter.galley(Pos2::new(60.0, 80.0), no_ink, clear);
            let lent = painter.layout_no_wrap("lent".to_owned(), font.clone(), unset);
            painter.galley(Pos2::new(75.0, 32.0), lent, Color32::GREEN);
            let faded = painter.layout_no_wrap("faded".to_owned(), font.clone(), Color32::GREEN);
            let faded = TextShape::new(Pos2::new(20.0, 95.0), faded, Color32::GREEN);
            painter.add(faded.with_opacity_factor(0.0));
            let almost = painter.layout_no_wrap("almost".to_owned(), font, Color32::GREEN);
            let sticks_out = Pos2::new(window.right() - almost.size().x + 0.3, 95.0);
            painter.galley(sticks_out, almost, Color32::GREEN);
        };
        let mut harness = Harness::new_ui_state(themed(show), ());

        harness.run();

        let half = Rect::from_min_size(Pos2::new(105.0, 40.0), Vec2::new(5.0, 10.0));
        assert_eq!(filled(&harness, Color32::RED), [square(20.0, 20.0), half]);
        let whole = [square(40.0, 20.0), square(80.0, 20.0)];
        let cut = Rect::from_min_size(Pos2::new(105.0, 80.0), Vec2::new(5.0, 10.0));
        assert_eq!(outlined(&harness, Color32::BLUE), [whole[0], whole[1], cut]);
        assert_eq!(outlined_whole(&harness, Color32::BLUE), whole);
        assert_eq!(painted(&harness), ["seen", "cut off", "lent", "almost"]);
        assert_eq!(painted_whole(&harness), ["seen", "lent"]);
        assert_eq!(inked(&harness, "seen"), [(Color32::GREEN, 12.0)]);
        assert_eq!(inked(&harness, "lent"), [(Color32::GREEN, 12.0)]);
        assert_eq!(inked(&harness, "unseen"), []);
    }
}
