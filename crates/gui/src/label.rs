//! What is shown and not pressed: a text cut to its room, a tip under the pointer, an icon.

use std::array;
use std::borrow::Cow;

use eframe::egui::{
    Align2, Color32, FontId, Frame, Label, Response, RichText, Role, Sense, Stroke, Tooltip, Ui,
    Vec2, WidgetInfo,
};

use crate::text::elide;
use crate::theme::{self, Palette};

/// What `response` says in a small box when the pointer rests on it.
pub fn tip(response: Response, text: &str) -> Response {
    let tooltip = Tooltip::for_enabled(&response);
    show_tip(&response, text, tooltip);
    response
}

fn hover_or_focus(response: &Response) -> Tooltip<'_> {
    if response.has_focus() && crate::draw::shows_focus(response) {
        Tooltip::for_widget(response)
    } else {
        Tooltip::for_enabled(response)
    }
}

pub fn info_tip(response: &Response, text: &str) {
    let mut tooltip = hover_or_focus(response);
    tooltip.popup = tooltip.popup.align(eframe::egui::RectAlign::RIGHT).gap(6.0);
    show_tip(response, text, tooltip);
}

pub fn described_tip(response: &Response, text: &str) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_description(text));
    let mut tooltip = hover_or_focus(response);
    let mut anchor = response.interact_rect;
    anchor.min.x = anchor.max.x;
    tooltip.popup = tooltip.popup.anchor(anchor);
    show_tip(response, text, tooltip);
}

pub fn path_tip(
    label: &Response,
    buttons: [&Response; 2],
    path: &std::path::Path,
    has_error: bool,
) {
    if !label.interact_rect.is_positive() {
        return;
    }
    let focused = buttons
        .iter()
        .any(|button| crate::draw::shows_focus(button));
    let hovered = std::iter::once(label)
        .chain(buttons)
        .any(|response| Tooltip::should_show_tooltip(response, false));
    if focused || hovered {
        let room = buttons[0].rect.left() - label.rect.right() - 40.0;
        let mut tooltip = Tooltip::for_widget(label).width(room.max(120.0));
        let placement = if has_error {
            eframe::egui::RectAlign::TOP_START
        } else {
            eframe::egui::RectAlign::RIGHT
        };
        tooltip.popup = tooltip.popup.align(placement).gap(12.0);
        show_tip(label, &path.to_string_lossy(), tooltip);
    }
}

fn show_tip(response: &Response, text: &str, mut tooltip: Tooltip<'_>) {
    let palette = Palette::of(response.ctx.theme());
    if tooltip.popup.is_open() {
        let frame = Frame::popup(&response.ctx.global_style())
            .fill(palette.text)
            .stroke(Stroke::NONE);
        tooltip.popup = tooltip.popup.frame(frame);
        tooltip.show(|ui| {
            ui.label(RichText::new(text).small().color(palette.background));
        });
    }
}

/// The widths of the letters of a font, asked of egui once and not for every letter of a text.
#[derive(Debug)]
pub struct Widths {
    font: FontId,
    ascii: [f32; 128],
}

impl Widths {
    pub fn of(ui: &Ui, font: FontId) -> Self {
        let ascii = ui.ctx().fonts_mut(|fonts| {
            array::from_fn(|code| {
                let letter = char::from(u8::try_from(code).unwrap_or_default());
                fonts.glyph_width(&font, letter)
            })
        });
        Self { font, ascii }
    }

    fn of_letter(&self, ui: &Ui, letter: char) -> f32 {
        let from_the_font = || {
            let fonts = ui.ctx();
            fonts.fonts_mut(|fonts| fonts.glyph_width(&self.font, letter))
        };
        let known = usize::try_from(u32::from(letter)).ok();
        let known = known.and_then(|code| self.ascii.get(code));
        known.copied().unwrap_or_else(from_the_font)
    }
}

/// A text on one line. Where it does not fit it loses a part for an ellipsis, by `start_share` as
/// `text::elide` reads it, and says itself whole under the pointer and to a screen reader.
pub fn fitted(
    ui: &mut Ui,
    text: &str,
    widths: &Widths,
    ink: Color32,
    start_share: f32,
    sense: Sense,
) -> Response {
    let room = ui.available_width();
    let fits = elide(text, room, start_share, |letter| {
        widths.of_letter(ui, letter)
    });
    show_fitted(ui, text, fits, widths, ink, sense)
}

pub fn fitted_path(ui: &mut Ui, path: &str, widths: &Widths, ink: Color32) -> Response {
    let shown = crate::text::short_path(path, ui.available_width(), |letter| {
        widths.of_letter(ui, letter)
    });
    show_fitted(ui, path, shown, widths, ink, Sense::hover())
}

fn show_fitted(
    ui: &mut Ui,
    text: &str,
    fits: Cow<'_, str>,
    widths: &Widths,
    ink: Color32,
    sense: Sense,
) -> Response {
    let shortened = matches!(fits, Cow::Owned(_));
    let shown = RichText::new(fits.into_owned()).font(widths.font.clone());
    let shown = shown.color(ink);
    let response = ui.add(Label::new(shown).extend().sense(sense));
    if !shortened {
        return response;
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    tip(response, text)
}

/// An icon drawn and not named, so a screen reader does not read out its code point.
pub fn glyph(ui: &mut Ui, glyph: &str, size: f32, ink: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let font = theme::icon_font(size);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, glyph, font, ink);
    response
}

#[cfg(test)]
mod tests {
    use eframe::egui::TextStyle;
    use eframe::egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::testing::{filled, inked, painted, shown, themed};
    use crate::text::END;
    use crate::theme::icon;

    const LONG: &str = "A text that is much too long for the room it is given";

    /// A text that does not fit its 120 points, one that does, and under them an icon with a tip.
    fn texts() -> Harness<'static, ()> {
        let show = |ui: &mut Ui, (): &mut ()| {
            let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
            ui.allocate_ui(Vec2::new(120.0, 16.0), |ui| {
                fitted(ui, LONG, &small, Color32::GRAY, END, Sense::hover());
                fitted(ui, "Fits", &small, Color32::GRAY, END, Sense::hover());
            });
            tip(
                glyph(ui, icon::WARNING, 14.0, Color32::RED),
                "Has a warning",
            );
        };
        let mut harness = Harness::new_ui_state(themed(show), ());
        harness.run();
        harness
    }

    #[test]
    fn text_of_letters_outside_the_table_is_cut_by_their_own_widths() {
        let wide = "Щ".repeat(40);
        let show = move |ui: &mut Ui, (): &mut ()| {
            let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
            ui.allocate_ui(Vec2::new(120.0, 16.0), |ui| {
                fitted(ui, &wide, &small, Color32::GRAY, END, Sense::hover());
            });
        };
        let mut harness = Harness::new_ui_state(themed(show), ());

        harness.run();

        let cut = painted(&harness)
            .into_iter()
            .filter(|text| text.ends_with('…'));
        let label = harness.get_by_role(Role::Label).rect();
        assert_eq!(cut.count(), 1);
        assert!(label.width() <= 120.5 && label.width() > 100.0, "{label:?}");
    }

    #[test]
    fn text_cut_short_is_named_whole_and_says_itself_in_a_box_of_the_text_color() {
        let mut harness = texts();
        let palette = Palette::of(harness.ctx.theme());
        let cut = painted(&harness)
            .into_iter()
            .filter(|text| text.ends_with('…'));
        let cut: Vec<String> = cut.collect();
        let whole = harness.get_by_label(LONG).rect();
        let boxes_at_rest = filled(&harness, palette.text).len();

        harness.hover_at(whole.center());
        harness.run_steps(40);

        assert_eq!(cut.len(), 1);
        assert!(
            LONG.starts_with(cut[0].trim_end_matches('…')) && cut[0].len() > 8,
            "{cut:?}"
        );
        assert!(whole.width() <= 120.0, "{whole:?}");
        assert_eq!(
            (boxes_at_rest, filled(&harness, palette.text).len()),
            (0, 1)
        );
        assert_eq!(shown(&harness, LONG).len(), 2);
        assert_eq!(inked(&harness, LONG), [(palette.background, 12.0)]);
        let drawn_whole = painted(&harness).into_iter().filter(|text| text == LONG);
        assert_eq!(drawn_whole.count(), 1);
    }

    #[test]
    fn text_that_fits_says_nothing_and_an_icon_says_its_tip_and_has_no_name() {
        let mut harness = texts();
        let palette = Palette::of(harness.ctx.theme());
        let fits = harness.get_by_label("Fits").rect();

        harness.hover_at(fits.center());
        harness.run_steps(40);
        let over_the_text = (
            shown(&harness, "Fits"),
            filled(&harness, palette.text).len(),
        );
        harness.hover_at(fits.left_bottom() + Vec2::new(7.0, 11.0));
        harness.run_steps(40);

        assert_eq!(over_the_text, (vec!["Fits".to_owned()], 0));
        harness.get_by_label("Has a warning");
        assert!(harness.query_by_label(icon::WARNING).is_none());
        let icons = painted(&harness)
            .into_iter()
            .filter(|text| text == icon::WARNING);
        assert_eq!(icons.count(), 1);
    }
}
