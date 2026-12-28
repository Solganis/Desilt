//! The dialog of what the program is: its version, the editions of the rule bases in use and the
//! keys it takes.

use eframe::egui::{
    Align, Context, CornerRadius, Galley, Key, Layout, Modifiers, Pos2, Rect, Response, RichText,
    Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo,
};

use crate::dialog;
use crate::draw::sign;
use crate::icon::MARK_INSET;
use crate::prefs::{NAME_WIDTH, first_section, section};
use crate::theme::{self, Palette};
use crate::widgets::{close_button, strip};

pub(crate) const DESCRIPTION: &str = if cfg!(target_os = "macos") {
    "Fast junk file cleaner for macOS"
} else if cfg!(target_os = "linux") {
    "Fast junk file cleaner for Linux"
} else {
    "Fast junk file cleaner for Windows"
};

const WIDTH: f32 = 560.0;
const SIGN: f32 = 64.0;
const HEAD: f32 = 72.0;
const LINE: f32 = 32.0;
/// What the card takes of the height of the window beside its lines.
const AROUND_THE_LINES: f32 = 148.0;
const CAP_HEIGHT: f32 = 24.0;
const CAP_PADDING: f32 = 8.0;
const CAP_GAP: f32 = 4.0;
const KEYS: [(&str, &str); 6] = [
    ("F5", "Scans or stops a scan"),
    ("Esc", "Stops what runs or empties the search"),
    ("Ctrl+F", "Goes to the search"),
    ("Ctrl+A", "Selects all visible rules"),
    ("Delete", "Asks before cleaning"),
    ("Ctrl+Q", "Closes the window"),
];

/// Says whether the cross was pressed or Escape. `bases` names the rule bases in use, each with
/// the day of its edition. The lines scroll where the window is too low for them all.
pub fn show(ctx: &Context, behind: Rect, is_new: bool, bases: &[(&str, String)]) -> bool {
    let (is_closed, close) = dialog::show(ctx, behind, WIDTH, is_new, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let close = head(ui);
        ui.add_space(8.0);
        let room = (behind.height() - AROUND_THE_LINES).max(LINE);
        let lines = ScrollArea::vertical()
            .max_height(room)
            .auto_shrink([false, true]);
        lines.show(ui, |ui| show_lines(ui, bases));
        (close.clicked(), close.id)
    });
    dialog::keep_focus(ctx, behind, close);
    let is_escaped = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    is_closed || is_escaped
}

/// The sign, the name, what the program is and its version, with the cross at the right.
fn head(ui: &mut Ui) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    strip(ui, HEAD, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        let (ground, _) = ui.allocate_exact_size(Vec2::splat(SIGN), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(ground, CornerRadius::same(14), palette.accent);
        sign(painter, ground.shrink(SIGN * MARK_INSET), palette.on_accent);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new("Desilt").font(theme::strong(20.0)));
            ui.label(crate::locale::tr(DESCRIPTION));
            let version = format!(
                "{} {}",
                crate::locale::tr("Version"),
                env!("CARGO_PKG_VERSION")
            );
            ui.label(RichText::new(version).color(palette.text_muted));
        });
        ui.with_layout(Layout::right_to_left(Align::Min), close_button)
            .inner
    })
}

/// The editions of the rule bases, when any is in use, then the keys.
fn show_lines(ui: &mut Ui, bases: &[(&str, String)]) {
    let palette = Palette::of(ui.ctx().theme());
    if bases.is_empty() {
        first_section(ui, "Keyboard");
    } else {
        first_section(ui, "Rule bases");
        for (base, day) in bases {
            let name = RichText::new(*base).color(palette.text_muted);
            line(ui, day, |cell| drop(cell.label(name)));
        }
        section(ui, "Keyboard");
    }
    for (keys, what) in KEYS {
        line(ui, what, |cell| keycaps(cell, keys));
    }
}

/// What the line is about in a column of its own, then `said`.
fn line(ui: &mut Ui, said: &str, name: impl FnOnce(&mut Ui)) {
    let in_a_row = Layout::left_to_right(Align::Center);
    strip(ui, LINE, in_a_row, |ui| {
        let size = Vec2::new(NAME_WIDTH, LINE);
        let (place, _) = ui.allocate_exact_size(size, Sense::hover());
        name(&mut ui.new_child(UiBuilder::new().max_rect(place).layout(in_a_row)));
        ui.label(crate::locale::tr(said));
    });
}

/// Each key of `keys` in a cap of its own, as on a keyboard. The caps are read out as `keys`.
fn keycaps(ui: &mut Ui, keys: &str) {
    let palette = Palette::of(ui.ctx().theme());
    let caps: Vec<_> = keys
        .split('+')
        .map(|key| {
            let font = theme::strong(14.0);
            ui.painter()
                .layout_no_wrap(key.to_owned(), font, palette.text)
        })
        .collect();
    let width_of = |cap: &Galley| (cap.size().x + 2.0 * CAP_PADDING).max(CAP_HEIGHT);
    let width = caps.iter().map(|cap| width_of(cap) + CAP_GAP).sum::<f32>() - CAP_GAP;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, CAP_HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, keys));
    let painter = ui.painter();
    let mut left = rect.left();
    for cap in caps {
        let size = Vec2::new(width_of(&cap), CAP_HEIGHT);
        let ground = Rect::from_min_size(Pos2::new(left, rect.top()), size);
        let radius = CornerRadius::same(5);
        painter.rect_filled(ground.translate(Vec2::new(0.0, 1.0)), radius, palette.line);
        let edge = Stroke::new(1.0, palette.line);
        painter.rect(ground, radius, palette.sunk, edge, StrokeKind::Inside);
        let at = ground.center() - cap.size() / 2.0;
        painter.galley(at, cap, palette.text);
        left = ground.right() + CAP_GAP;
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::testing::themed;

    /// The rule bases the dialog is told of, whether it was just opened, and how often it closed.
    struct Stand {
        bases: Vec<(&'static str, String)>,
        is_new: bool,
        closed: u32,
    }

    fn window_of(bases: Vec<(&'static str, String)>, size: Vec2) -> Harness<'static, Stand> {
        let show = |ui: &mut Ui, stand: &mut Stand| {
            let (ctx, behind) = (ui.ctx().clone(), ui.ctx().content_rect());
            let is_new = std::mem::take(&mut stand.is_new);
            stand.closed += u32::from(show(&ctx, behind, is_new, &stand.bases));
        };
        let stand = Stand {
            bases,
            is_new: true,
            closed: 0,
        };
        let sized = Harness::builder().with_size(size);
        let mut harness = sized.build_ui_state(themed(show), stand);
        harness.run();
        harness
    }

    fn two_bases() -> Vec<(&'static str, String)> {
        vec![
            ("Winapp2", "15 Sep 2026".to_owned()),
            ("Winapp3", "7 Oct 2025".to_owned()),
        ]
    }

    #[test]
    fn about_says_what_the_program_is_and_closes_on_its_cross_and_on_escape() {
        let mut harness = window_of(two_bases(), Vec2::new(1280.0, 676.0));

        harness.get_by_label("Desilt");
        harness.get_by_label(DESCRIPTION);
        harness.get_by_label(&format!("Version {}", env!("CARGO_PKG_VERSION")));
        let lines = two_bases()
            .into_iter()
            .map(|(name, said)| (name.to_owned(), said));
        let keys = KEYS.map(|(keys, what)| (keys.to_owned(), what.to_owned()));
        let rows: Vec<(Rect, Rect)> = lines
            .chain(keys)
            .map(|(name, said)| {
                let place = |text: &str| harness.get_by_label(text).rect();
                (place(&name), place(&said))
            })
            .collect();
        let sections = ["RULE BASES", "KEYBOARD"].map(|name| harness.get_by_label(name).rect());
        let licences = ["CC BY-SA", "Apache"].map(|said| harness.query_by_label_contains(said));
        let (names, saids) = (rows[0].0.left(), rows[0].1.left());
        for (name, said) in &rows {
            let in_columns = (name.left() - names).abs() < 0.5 && (said.left() - saids).abs() < 0.5;
            assert!(in_columns && (name.center().y - said.center().y).abs() < 0.5);
        }
        let tops: Vec<f32> = rows.iter().map(|(name, _)| name.center().y).collect();
        let apart: Vec<f32> = tops.windows(2).map(|pair| pair[1] - pair[0]).collect();
        // Lines 36 apart in a section, and a section's name takes 36 more.
        let section = if cfg!(windows) { 72.0 } else { 70.0 };
        assert_eq!(apart, [36.0, section, 36.0, 36.0, 36.0, 36.0, 36.0]);
        assert!(
            (saids - names - NAME_WIDTH - 8.0).abs() < 0.5,
            "{names} {saids}"
        );
        assert_eq!(sections[0].left(), names);
        assert!(licences.iter().all(Option::is_none));
        let close = harness.get_by_label("Close");
        let (cross, title) = (close.rect(), harness.get_by_label("Desilt").rect());
        assert!(close.is_focused());
        assert!(cross.right() - names <= WIDTH - 40.0, "{cross:?}");
        assert!(cross.top() <= title.top(), "{cross:?} {title:?}");
        close.click();
        harness.run();
        let by_the_cross = harness.state().closed;
        harness.key_press(Key::Escape);
        harness.run();

        assert_eq!((by_the_cross, harness.state().closed), (1, 2));
    }

    #[test]
    fn about_without_a_rule_base_in_use_tells_only_the_keys() {
        let harness = window_of(Vec::new(), Vec2::new(1280.0, 676.0));

        let first = harness.get_by_label("KEYBOARD").rect();
        let version = harness.get_by_label_contains("Version").rect();

        assert!(harness.query_by_label("RULE BASES").is_none());
        assert!(first.top() > version.bottom());
        harness.get_by_label("Ctrl+Q");
    }

    #[test]
    fn about_fits_under_the_bar_of_the_least_window_and_scrolls_to_its_last_key() {
        let least = Vec2::new(760.0, 420.0 - crate::chrome::BAR_HEIGHT);
        let three = [two_bases(), vec![("Developer", "13 Oct 2026".to_owned())]].concat();
        let mut harness = window_of(three, least);
        let title = harness.get_by_label("Desilt").rect();

        let hidden = harness.get_by_label("Closes the window").rect();
        harness.get_by_label("Closes the window").scroll_to_me();
        harness.run();
        let shown = harness.get_by_label("Closes the window").rect();

        // The card keeps 10 from the edges of the window, its margin being 20.
        assert!(title.top() >= 30.0, "{title:?}");
        assert!(
            hidden.bottom() > least.y - 20.0,
            "{hidden:?} is in sight without a scroll"
        );
        assert!(shown.bottom() <= least.y - 30.0, "{shown:?}");
        assert_eq!(harness.get_by_label("Desilt").rect(), title);
    }
}
