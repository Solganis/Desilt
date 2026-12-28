//! The table of rules: a tick, a name with its signs, a class, the files and the size of each.

use std::cmp::Ordering;

use crate::text::format_size;
use desilt_core::class::Class;
use eframe::egui::{
    self, Align, Color32, Layout, Rect, Response, RichText, Sense, TextStyle, Ui, Vec2,
};
use egui_extras::{Column, TableBuilder, TableRow};

use super::{Filter, Found, Scanned, Sign, Sort, label_of};
use crate::draw::{class_mark, focus_ring_inside, shows_focus};
use crate::files::Chosen;
use crate::label::{Widths, fitted, glyph, tip};
use crate::text::{END, counted, grouped};
use crate::theme::{Palette, icon};
use crate::widgets::{
    EDGE, TABLE_TICK_WIDTH, Ticked, Title, column_title, labeled_tick_box, link, table_tick_box,
    to_the_right,
};

const ROW_HEIGHT: f32 = 32.0;

/// What was pressed in the table of rules in one frame.
#[derive(Debug, Default)]
struct Pressed {
    row: Option<usize>,
    ticks: Vec<usize>,
    tick_of_all: bool,
    sort: Option<Sort>,
    link_to_empty: bool,
    hovered: Option<usize>,
}

impl Found {
    pub(super) fn show_table(&mut self, ui: &mut Ui, is_narrow: bool) {
        let chosen = self.chosen.as_ref().map(Chosen::rule);
        let chosen = chosen.filter(|_| !is_narrow);
        let (sort, ticked_shown, hovered) = (self.sort, self.ticked_of_shown(), self.hovered);
        let mut pressed = Pressed::default();
        let names = Widths::of(ui, TextStyle::Body.resolve(ui.style()));
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        // A label that can be selected takes the click meant for its row.
        ui.style_mut().interaction.selectable_labels = false;
        let table = TableBuilder::new(ui)
            .id_salt("rules")
            .sense(Sense::CLICK)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().clip(true))
            .column(Column::exact(104.0))
            .column(Column::exact(72.0))
            .column(Column::exact(88.0 + EDGE));
        let table = table.header(ROW_HEIGHT, |header| {
            let filtered = self.filter != Filter::All || !self.query.is_empty();
            show_titles(header, sort, ticked_shown, filtered, &mut pressed);
        });
        let (scanned, visible) = (&self.scanned, &self.visible);
        let (empty, is_showing_empty) = (self.empty, self.is_showing_empty);
        let with_files = visible.len() - if is_showing_empty { empty } else { 0 };
        table.body(|body| {
            let rows = visible.len() + usize::from(empty > 0);
            body.rows(ROW_HEIGHT, rows, |mut row| {
                let index = row.index();
                let place = match index.cmp(&with_files) {
                    Ordering::Less => visible[index],
                    Ordering::Equal => {
                        return show_link_to_empty(row, empty, is_showing_empty, &mut pressed);
                    }
                    Ordering::Greater => visible[index - 1],
                };
                row.set_selected(chosen == Some(place));
                row.set_hovered(hovered == Some(place));
                show_row(
                    row,
                    &scanned[place],
                    place,
                    &names,
                    &mut pressed,
                    self.grouped,
                );
            });
        });
        self.act_on(&pressed, ui.ctx());
    }

    fn act_on(&mut self, pressed: &Pressed, context: &egui::Context) {
        self.hovered = pressed.hovered;
        if let Some(by) = pressed.sort {
            self.sort = by;
            self.arrange();
        }
        if pressed.tick_of_all || !pressed.ticks.is_empty() {
            self.tick(pressed.tick_of_all, &pressed.ticks);
        }
        // After the ticks, which answer the rules this frame showed.
        if pressed.link_to_empty {
            self.show_or_hide_empty();
        }
        if let Some(rule) = pressed.row {
            self.choose(rule, context);
        }
    }
}

/// The box that ticks all the rules shown, and the titles, three of which sort.
fn show_titles(
    mut header: TableRow<'_, '_>,
    sort: Sort,
    ticked: Ticked,
    filtered: bool,
    pressed: &mut Pressed,
) {
    let mut sorts = |ui: &mut Ui, name: &str, by: Sort| {
        let title = if by == sort {
            Title::Sorted
        } else {
            Title::Sortable
        };
        if column_title(ui, name, title).clicked() {
            pressed.sort = Some(by);
        }
    };
    header.col(|ui| {
        let actions = if filtered {
            ["Select shown", "Deselect shown"]
        } else {
            ["Select all", "Deselect all"]
        };
        pressed.tick_of_all = labeled_tick_box(ui, ROW_HEIGHT, ticked, actions).clicked();
        ui.add_space(12.0);
        sorts(ui, "Rule", Sort::Name);
    });
    header.col(|ui| drop(column_title(ui, "Class", Title::Plain)));
    header.col(|ui| to_the_right(ui, 0.0, |ui| sorts(ui, "Files", Sort::Files)));
    header.col(|ui| to_the_right(ui, EDGE, |ui| sorts(ui, "Size", Sort::Size)));
}

/// `place` is where the rule stands among the scanned ones.
fn show_row(
    mut row: TableRow<'_, '_>,
    rule: &Scanned,
    place: usize,
    names: &Widths,
    pressed: &mut Pressed,
    is_grouped: bool,
) {
    let (mut left, mut has_focus) = (0.0, false);
    row.col(|ui| {
        left = ui.max_rect().left();
        let ticked = rule.tick_state();
        let tick = table_tick_box(ui, ROW_HEIGHT, ticked, &rule.name);
        let reason = crate::locale::tr(rule.selection_hint(ticked));
        crate::label::described_tip(&tick, reason);
        if tick.clicked() {
            pressed.ticks.push(place);
        }
        if is_grouped {
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            let palette = Palette::of(ui.ctx().theme());
            ui.painter().rect_filled(rect, 4.0, palette.sunk);
            let letter = rule.application.chars().next().unwrap_or_default();
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                letter,
                crate::theme::strong(12.0),
                palette.accent,
            );
            response.on_hover_text(&rule.application);
            ui.add_space(6.0);
        }
        let name = show_name(ui, rule, names);
        has_focus = shows_focus(&name);
        if name.clicked() {
            pressed.row = Some(place);
        }
    });
    row.col(|ui| show_class(ui, rule.class));
    row.col(|ui| {
        let palette = Palette::of(ui.ctx().theme());
        let files = RichText::new(grouped(rule.scan.len()));
        to_the_right(ui, 0.0, |ui| ui.label(files.color(palette.text_muted)));
    });
    row.col(|ui| {
        let palette = Palette::of(ui.ctx().theme());
        let size = RichText::new(format_size(rule.bytes()));
        to_the_right(ui, EDGE, |ui| ui.label(size.color(palette.text)));
        if has_focus {
            let cell = ui.max_rect();
            let whole = Rect::from_x_y_ranges(left..=cell.right(), cell.y_range());
            // The cell would cut the outline off at its own edges.
            let seen = Rect::from_x_y_ranges(whole.x_range(), ui.clip_rect().y_range());
            let whole_layer = ui.ctx().layer_painter(ui.layer_id());
            focus_ring_inside(&whole_layer.with_clip_rect(seen), whole, palette);
        }
    });
    let whole = row
        .response()
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if whole.clicked() {
        pressed.row = Some(place);
    }
    if whole.contains_pointer() {
        pressed.hovered = Some(place);
    }
}

/// The row before the rules that found nothing, with the link that shows or hides them.
fn show_link_to_empty(
    mut row: TableRow<'_, '_>,
    empty: usize,
    is_showing: bool,
    pressed: &mut Pressed,
) {
    row.col(|ui| {
        ui.add_space(TABLE_TICK_WIDTH);
        let verb = if is_showing { "Hide" } else { "Show" };
        let text = format!(
            "{} {}{}",
            crate::locale::tr(verb),
            counted(empty, "rule"),
            crate::locale::tr(" that found nothing")
        );
        pressed.link_to_empty = link(ui, &text).clicked();
    });
}

/// The icon and the color of the sign of a note.
pub(super) fn look_of(sign: Sign, palette: Palette) -> (&'static str, Color32) {
    match sign {
        Sign::Caution => (icon::WARNING, palette.caution),
        Sign::Info => (icon::INFO, palette.text_muted),
        Sign::Shield => (icon::SHIELD, palette.text_muted),
    }
}

/// The name of a rule, cut short where it is too long, and the signs of its notes after it.
fn show_name(ui: &mut Ui, rule: &Scanned, names: &Widths) -> Response {
    let palette = Palette::of(ui.ctx().theme());
    let signs = [
        (Sign::Caution, "Has a warning"),
        (Sign::Info, "Has a note"),
        (Sign::Shield, "Protected files are kept"),
    ];
    let shown = signs.iter().filter(|(sign, _)| rule.has(*sign));
    let reserved = 22.0 * f32::from(u8::try_from(shown.count()).unwrap_or(u8::MAX));
    let room = Vec2::new(ui.available_width() - reserved, ui.available_height());
    let centered = Layout::left_to_right(Align::Center);
    let name = ui.allocate_ui_with_layout(room, centered, |ui| {
        fitted(ui, &rule.name, names, palette.text, END, Sense::click())
    });
    for (sign, meaning) in signs {
        if rule.has(sign) {
            let (icon, ink) = look_of(sign, palette);
            ui.add_space(8.0);
            tip(glyph(ui, icon, 14.0, ink), crate::locale::tr(meaning));
        }
    }
    name.inner
}

fn show_class(ui: &mut Ui, class: Class) {
    let palette = Palette::of(ui.ctx().theme());
    let (mark, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    class_mark(ui.painter(), mark.center(), class, palette.text_muted);
    ui.add_space(8.0);
    let word = RichText::new(label_of(class)).small();
    ui.label(word.color(palette.text_muted));
}

#[cfg(test)]
mod tests {
    use desilt_core::rule::Rule;
    use eframe::egui::Key;
    use eframe::egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::testing::{
        Window, cells_filled, found, is_in_order, is_ticked, scan, window, with_nothing_found,
    };
    use super::*;
    use crate::testing::{inked, outlined, painted, placed, run_until, shown};

    #[test]
    fn table_shows_each_rule_with_its_class_its_files_and_its_size() {
        let harness = window(found(&[]), false);

        let rules = ["App Cookies", "App Caches", "App Logs", "Tool"];
        assert_eq!(shown(&harness, "App "), rules[..3]);
        for title in ["Rule", "Class", "Files"] {
            harness.get_by_label(title);
        }
        assert_eq!(shown(&harness, "Junk").len(), 2);
        assert_eq!(shown(&harness, "Personal"), ["Personal"]);
        assert_eq!(
            shown(&harness, "KiB")[2..],
            ["4.8 KiB", "3.0 KiB", "1.0 KiB"]
        );
        let (name, size) = (
            harness.get_by_role_and_label(Role::Label, "Tool").rect(),
            harness.get_by_label("21 B").rect(),
        );
        assert!((name.left() - 40.0).abs() < 0.5, "{name:?}");
        let scrollbar = harness.ctx.global_style().spacing.scroll.allocated_width();
        let right_edge = 620.0 - scrollbar - EDGE;
        assert!((size.right() - right_edge).abs() < 0.5, "{size:?}");
        assert!(is_ticked(&harness, "App Caches") && !is_ticked(&harness, "App Cookies"));
        harness.get_by_label("Choose a rule to see its files");
        assert!(harness.query_by_label_contains("found nothing").is_none());
    }

    #[test]
    fn tick_of_a_rule_and_the_box_over_the_ticks_change_what_is_ticked() {
        let mut harness = window(found(&[]), false);
        let title = harness.get_by_role_and_label(Role::Button, "Rule").rect();

        harness
            .get_by_role_and_label(Role::CheckBox, "App Cookies")
            .click();
        harness.run();
        let after_one = harness.state().0.ticked_label();
        let caption = placed(&harness, "Select all")[0].center();
        harness.hover_at(caption);
        harness.drag_at(caption);
        harness.drop_at(caption);
        harness.run();
        let after_all = (
            harness.state().0.ticked_rules,
            is_ticked(&harness, "Deselect all"),
        );
        assert_eq!(
            title,
            harness.get_by_role_and_label(Role::Button, "Rule").rect()
        );
        let area = harness
            .get_by_role_and_label(Role::CheckBox, "Deselect all")
            .rect();
        assert!(area.contains(placed(&harness, "Deselect all")[0].center()));
        assert!(area.right() < title.left());
        let mark = egui::pos2(area.left() + 24.0, area.center().y);
        harness.hover_at(mark);
        harness.drag_at(mark);
        harness.drop_at(mark);
        harness.run();
        assert_eq!(harness.state().0.sort, Sort::Size);
        assert!(!is_ticked(&harness, "Select all"));

        assert_eq!(after_one, "7.8 KiB selected");
        assert_eq!(after_all, (4, true));
        assert_eq!(harness.state().0.ticked_rules, 0);
        harness.get_by_label("0 B selected");
        assert!(harness.state().0.chosen().is_none());
    }

    #[test]
    fn header_action_aligns_with_rows_and_highlights_the_box_and_text_together() {
        let mut harness = window(found(&[]), false);
        let palette = Palette::of(harness.ctx.theme());
        let action = placed(&harness, "Select all")[0];
        let row = placed(&harness, "Tool")[0];
        let title = placed(&harness, "Rule")[0];
        assert!((action.left() - row.left()).abs() < 0.5);
        assert!((action.center().y - title.center().y).abs() < 0.5);
        assert_eq!(inked(&harness, "Select all"), [(palette.accent, 12.0)]);
        harness.hover_at(action.center());
        harness.run();
        let fill = crate::testing::filled(&harness, palette.hovered);
        let mark = egui::pos2(24.0, action.center().y);
        assert!(fill.iter().any(|area| area.contains(mark)
            && area.contains_rect(action)
            && !area.intersects(title)));
        assert_eq!(
            harness.output().platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
    }

    #[test]
    fn header_selection_only_affects_shown_rules_in_search_and_class_filters() {
        let mut harness = window(found(&[]), false);
        harness.get_by_label("Personal 1").click();
        harness.run();
        harness
            .get_by_role_and_label(Role::CheckBox, "Select shown")
            .click();
        harness.run();
        assert!(is_ticked(&harness, "App Cookies"));
        assert_eq!(harness.state().0.ticked_rules, 3);
        harness
            .get_by_role_and_label(Role::CheckBox, "Deselect shown")
            .click();
        harness.run();
        assert!(!is_ticked(&harness, "App Cookies"));
        harness.get_by_label("All 4").click();
        harness.run();
        assert!(is_ticked(&harness, "App Caches") && is_ticked(&harness, "App Logs"));
        harness.get_by_role(Role::TextInput).click();
        harness.run();
        harness.get_by_role(Role::TextInput).type_text("tool");
        harness.run();
        harness
            .get_by_role_and_label(Role::CheckBox, "Select shown")
            .click();
        harness.run();
        assert!(is_ticked(&harness, "Tool"));
        assert!(is_ticked(&harness, "Deselect shown"));
        assert_eq!(harness.state().0.ticked_rules, 3);
    }

    #[test]
    fn press_on_the_title_of_a_column_orders_the_rules_by_it() {
        let mut harness = window(found(&[]), false);
        let widths = |harness: &Harness<'_, Window>| {
            ["Rule", "Size"].map(|title| harness.get_by_label(title).rect().width())
        };
        let by_size = widths(&harness);

        harness.get_by_role_and_label(Role::Button, "Rule").click();
        harness.run();
        let by_name = shown(&harness, "App ");
        assert_eq!(harness.state().0.ticked_rules, 2);
        let arrow_moved = [
            widths(&harness)[0] - by_size[0],
            by_size[1] - widths(&harness)[1],
        ];
        assert_eq!(arrow_moved, [14.0, 14.0]);
        harness.get_by_role_and_label(Role::Button, "Files").click();
        harness.run();
        let by_files = harness.state().0.sort;
        harness.get_by_role_and_label(Role::Button, "Size").click();
        harness.run();

        assert_eq!(by_name, ["App Caches", "App Cookies", "App Logs"]);
        assert_eq!(
            (by_files, harness.state().0.sort),
            (Sort::Files, Sort::Size)
        );
        assert_eq!(shown(&harness, "App ")[0], "App Cookies");
    }

    #[test]
    fn name_too_long_for_its_room_loses_its_end_in_the_list_and_over_the_files() {
        let name = format!("{}Cache", "A Program With A Very Long Name ".repeat(5));
        let mut rule = Rule::new(name.as_str());
        rule.warning = Some("Mind this.".to_owned());
        let files = scan(r"C:\Cache", &[("a.tmp", 5)], Vec::new());
        let one = Found::new(vec![Scanned::of(0, &rule, files)], &[]);
        let mut harness = window(one, false);
        let cut_short = |harness: &Harness<'_, Window>| {
            let drawn = painted(harness).into_iter();
            drawn
                .filter(|text| text.ends_with('…'))
                .collect::<Vec<String>>()
        };
        let in_the_list = cut_short(&harness);
        let cut_name = harness.get_by_role_and_label(Role::Label, name.as_str());
        let class = harness.get_by_role_and_label(Role::Label, "Junk").rect();
        let room_for_the_sign = class.left() - 16.0 - cut_name.rect().right();
        assert!(room_for_the_sign >= 21.5, "{room_for_the_sign}");

        harness
            .get_by_role_and_label(Role::Label, name.as_str())
            .click();
        run_until(&mut harness, is_in_order);

        assert_eq!(in_the_list.len(), 1);
        let shown_in_the_list = in_the_list[0].trim_end_matches('…');
        assert!(name.starts_with(shown_in_the_list) && shown_in_the_list.len() > 20);
        let both = cut_short(&harness);
        assert_eq!(both.len(), 2);
        assert!(both[1].len() > both[0].len() && name.starts_with(both[1].trim_end_matches('…')));
        assert_eq!(shown(&harness, name.as_str()).len(), 2);
    }

    /// Space on the tick box named `focused` and a click at `at`, both in one frame.
    fn space_and_click_in_one_frame(
        harness: &mut Harness<'_, Window>,
        focused: &str,
        at: egui::Pos2,
    ) {
        harness
            .get_by_role_and_label(Role::CheckBox, focused)
            .focus();
        harness.run();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let space = egui::Event::Key {
            key: Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let one_frame = [
            space,
            egui::Event::PointerMoved(at),
            button(true),
            button(false),
        ];
        harness.input_mut().events.extend(one_frame);
        harness.step();
        harness.run();
    }

    #[test]
    fn two_ticks_pressed_in_one_frame_are_both_answered() {
        let mut harness = window(found(&[]), false);

        let logs = harness.get_by_role_and_label(Role::CheckBox, "App Logs");
        let logs = logs.rect().center();
        space_and_click_in_one_frame(&mut harness, "App Cookies", logs);

        assert!(is_ticked(&harness, "App Cookies") && !is_ticked(&harness, "App Logs"));
        assert!(is_ticked(&harness, "App Caches"));
        assert_eq!(harness.state().0.ticked_rules, 2);
    }

    #[test]
    fn click_anywhere_in_the_row_of_a_rule_chooses_it_and_a_tick_does_not() {
        let mut harness = window(found(&[]), false);

        let cell = harness.get_by_role_and_label(Role::CheckBox, "App Logs");
        let corner = cell.rect().left_top() + Vec2::splat(2.0);
        harness.hover_at(corner);
        harness.drag_at(corner);
        harness.drop_at(corner);
        harness.run();
        let after_a_tick = harness.state().0.chosen().map(Chosen::rule);
        harness.get_by_label("Personal").click();
        run_until(&mut harness, is_in_order);

        assert_eq!(after_a_tick, None);
        assert_eq!(harness.state().0.chosen().map(Chosen::rule), Some(1));
        assert!(!is_ticked(&harness, "App Logs"));
    }

    #[test]
    fn rule_is_chosen_from_the_keyboard_and_its_row_is_outlined() {
        let mut harness = window(found(&[]), false);
        let palette = Palette::of(harness.ctx.theme());
        let none = outlined(&harness, palette.accent);

        harness
            .get_by_role_and_label(Role::Label, "App Logs")
            .focus();
        harness.run();
        let row = outlined(&harness, palette.accent);
        harness.key_press(Key::Enter);
        run_until(&mut harness, is_in_order);

        assert_eq!(none, []);
        assert_eq!(row.len(), 1);
        let scrollbar = harness.ctx.global_style().spacing.scroll.allocated_width();
        assert_eq!(
            (row[0].left(), row[0].width(), row[0].height()),
            (0.0, 620.0 - scrollbar, ROW_HEIGHT)
        );
        assert_eq!(harness.state().0.chosen().map(Chosen::rule), Some(2));
    }

    #[test]
    fn row_under_the_pointer_is_lit_also_while_the_pointer_is_on_its_name() {
        let mut harness = window(found(&[]), false);
        let palette = Palette::of(harness.ctx.theme());
        let name = harness.get_by_role_and_label(Role::Label, "Tool").rect();

        harness.hover_at(name.center());
        harness.run_steps(2);
        let on_the_name = (
            harness.state().0.hovered,
            cells_filled(&harness, palette.hovered),
        );
        harness.hover_at(name.center() + Vec2::new(300.0, 0.0));
        harness.run_steps(2);
        let beside_the_name = harness.state().0.hovered;
        harness.hover_at(name.center() + Vec2::new(0.0, 200.0));
        harness.run_steps(2);

        assert_eq!(on_the_name, (Some(3), 4));
        assert_eq!(
            (beside_the_name, harness.state().0.hovered),
            (Some(3), None)
        );
        assert_eq!(cells_filled(&harness, palette.hovered), 0);
    }

    #[test]
    fn rules_that_found_nothing_stand_behind_a_link_after_the_others_and_keep_their_notes() {
        let mut harness = window(with_nothing_found(), false);
        let (show, hide) = (
            "Show 2 rules that found nothing",
            "Hide 2 rules that found nothing",
        );
        let link = harness.get_by_role_and_label(Role::Link, show).rect();
        let tool = harness.get_by_role_and_label(Role::Label, "Tool").rect();
        let at_first = harness.query_by_label("Aaa Caches").is_none();

        harness.get_by_role_and_label(Role::Link, show).click();
        harness.run();
        let aaa = harness
            .get_by_role_and_label(Role::Label, "Aaa Caches")
            .rect();
        harness.get_by_role_and_label(Role::Label, "Old Cookies");
        harness
            .get_by_role_and_label(Role::Label, "Aaa Caches")
            .click();
        run_until(&mut harness, is_in_order);
        let kept = "1 protected item";
        harness.get_by_role_and_label(Role::Button, "View details");
        harness.get_by_label(kept);
        harness.get_by_role_and_label(Role::Link, hide).click();
        harness.run_steps(2);

        assert!(at_first && harness.query_by_label("Old Cookies").is_none());
        assert_eq!(shown(&harness, "Aaa Caches"), ["Aaa Caches"]);
        harness.get_by_label(kept);
        let below = |upper: Rect, lower: Rect| lower.center().y - upper.center().y;
        assert!(
            (below(tool, link) - ROW_HEIGHT).abs() < 0.5,
            "{link:?} {tool:?}"
        );
        assert!((below(link, aaa) - ROW_HEIGHT).abs() < 0.5, "{aaa:?}");
        assert!((link.left() - 40.0).abs() < 0.5, "{link:?}");
        assert_eq!(harness.state().0.chosen().map(Chosen::rule), Some(4));
        harness.state_mut().0.query = "old".to_owned();
        harness.state_mut().0.arrange();
        harness.run();
        harness.get_by_role_and_label(Role::Link, "Show 1 rule that found nothing");
        assert!(harness.query_by_label_contains("No rules match").is_none());
    }

    #[test]
    fn box_over_the_ticks_and_the_link_pressed_in_one_frame_tick_what_that_frame_showed() {
        let mut harness = window(with_nothing_found(), false);
        let all = "Select all";
        let link = |harness: &Harness<'_, Window>, verb: &str| {
            let name = format!("{verb} 2 rules that found nothing");
            harness
                .get_by_role_and_label(Role::Link, &name)
                .rect()
                .center()
        };

        let show = link(&harness, "Show");
        space_and_click_in_one_frame(&mut harness, all, show);
        let shown = ["Tool", "Old Cookies"].map(|rule| is_ticked(&harness, rule));
        let hide = link(&harness, "Hide");
        space_and_click_in_one_frame(&mut harness, all, hide);

        assert_eq!(shown, [true, false]);
        let ticked = harness.state().0.scanned.iter().all(|rule| rule.is_ticked);
        assert!(ticked && harness.query_by_label("Old Cookies").is_none());
    }

    #[test]
    fn sign_of_a_note_stands_after_the_name_and_says_what_it_means_under_the_pointer() {
        let mut harness = window(found(&[]), false);
        let name = harness
            .get_by_role_and_label(Role::Label, "App Cookies")
            .rect();

        let meanings = [15.0, 37.0, 59.0].map(|right| {
            harness.hover_at(name.right_center() + Vec2::new(right, 0.0));
            harness.run_steps(40);
            let meanings = ["Has a warning", "Has a note", "Protected files are kept"];
            let shown = meanings
                .into_iter()
                .filter(|meaning| harness.query_by_label(meaning).is_some());
            shown.collect::<Vec<_>>()
        });

        assert_eq!(
            meanings,
            [
                ["Has a warning"],
                ["Has a note"],
                ["Protected files are kept"]
            ]
        );
        assert!(harness.query_by_label(icon::WARNING).is_none());
        let signs = [icon::WARNING, icon::INFO, icon::SHIELD].map(|sign| {
            crate::testing::placed(&harness, sign)
                .into_iter()
                .filter(|rect| {
                    rect.left() > name.right() && name.y_range().contains(rect.center().y)
                })
                .count()
        });
        assert_eq!(signs, [1, 1, 1]);
        let palette = Palette::of(harness.ctx.theme());
        let info = crate::testing::placed(&harness, icon::INFO);
        let colors = inked(&harness, icon::INFO);
        assert_eq!(info.len(), colors.len());
        let index = info
            .iter()
            .position(|rect| name.y_range().contains(rect.center().y))
            .unwrap();
        assert_eq!(colors[index], (palette.text_muted, 14.0));
    }
}
