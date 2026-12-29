//! What stands around the table of rules: the summary, the tools over the list, the chosen rule.

use std::iter;
use std::path::Path;

use crate::text::format_size;
use desilt_core::base::Trust;
use desilt_core::class::Class;
use desilt_core::rule::Origin;
use eframe::egui::{
    Align, Frame, Id, Label, Layout, Margin, RichText, ScrollArea, Sense, TextStyle, Ui, Vec2,
};

use super::table::look_of;
use super::{Filter, Found, Scanned, Sign, label_of};
use crate::label::{Widths, fitted, glyph};
use crate::text::{END, MIDDLE, counted};
use crate::theme::{self, Palette, icon};
use crate::widgets::{EDGE, Kind, Segment, button, icon_button, search, small_button, strip};

const SUMMARY_HEIGHT: f32 = 46.0;
const TOOLS_HEIGHT: f32 = 48.0;
const NOTES_HEIGHT: f32 = 110.0;
const HELD_BACK: &str = " · not as in the rule base Desilt came with";

/// What a press in the summary asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Scan,
    Clean,
    AutoSelection,
    Protected,
}

impl Found {
    /// Says whether a new scan was asked for.
    pub fn show_summary(&self, ui: &mut Ui, is_narrow: bool) -> Option<Asked> {
        let palette = Palette::of(ui.ctx().theme());
        let margin = Margin::symmetric(16, if is_narrow { 10 } else { 14 });
        let summary = Frame::new().inner_margin(margin).show(ui, |ui| {
            strip(
                ui,
                SUMMARY_HEIGHT,
                Layout::right_to_left(Align::Center),
                |ui| {
                    let clean = self.clean_label();
                    let add_clean = |ui: &mut Ui| button(ui, Kind::Primary, &clean).clicked();
                    let has_files = self.has_files_to_clean();
                    let is_clean_asked = ui.add_enabled_ui(has_files, add_clean).inner;
                    let is_scan_asked = button(ui, Kind::Secondary, "Scan again").clicked();
                    ui.add_space(4.0);
                    let details = ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        crate::motion::status(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let asked = ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.label(
                                    RichText::new(self.ticked_label()).font(theme::strong(20.0)),
                                );
                                crate::widgets::info_button(ui, "How auto-selection works")
                                    .clicked()
                            });
                            let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
                            let (counts, ink) = (self.summary(), palette.text_muted);
                            fitted(ui, &counts, &small, ink, END, Sense::hover());
                            asked.inner
                        })
                    });
                    let scan = is_scan_asked.then_some(Asked::Scan);
                    is_clean_asked
                        .then_some(Asked::Clean)
                        .or(scan)
                        .or(details.inner.then_some(Asked::AutoSelection))
                },
            )
        });
        summary.inner
    }

    pub fn show_rules(&mut self, ui: &mut Ui, is_narrow: bool) {
        self.show_tools(ui);
        if self.visible.is_empty() && self.empty == 0 {
            self.show_no_match(ui);
        } else {
            self.show_table(ui, is_narrow);
        }
    }

    /// The search and the choice of what is shown. A press on the choice that is on arranges the
    /// rules again, so that the ticked ones are those ticked now.
    fn show_tools(&mut self, ui: &mut Ui) {
        let (mut pressed, mut is_typed) = (None, false);
        let classes = Class::ALL.into_iter().zip(self.counts);
        let classes = classes.map(|(class, count)| (Filter::Of(class), label_of(class), count));
        let all = iter::once((Filter::All, "All", self.scanned.len()));
        let ticked = iter::once((Filter::Ticked, "Selected", self.ticked_rules));
        let developer = self
            .developer_count
            .map(|count| (Filter::Developer, "Developer", count));
        let choices: Vec<_> = all
            .chain(classes)
            .chain(ticked)
            .chain(developer)
            .map(|(filter, text, count)| {
                (filter, Segment::new(ui, self.filter == filter, text, count))
            })
            .collect();
        let row = Layout::left_to_right(Align::Center);
        let room = ui.available_width() - 2.0 * EDGE;
        let beside_search = room - crate::widgets::SEARCH_WIDTH - 12.0;
        let needed = |width: fn(&Segment) -> f32| {
            choices
                .iter()
                .map(|(_, item)| width(item) + 2.0)
                .sum::<f32>()
                - 2.0
        };
        let separate = needed(Segment::stacked_width) > beside_search;
        let stacked = needed(Segment::width) > if separate { room } else { beside_search };
        let mut search_field = |ui: &mut Ui| {
            search(
                ui,
                Id::unique("find a rule"),
                &mut self.query,
                "Find a rule",
            )
            .changed()
        };
        if separate {
            strip(ui, 36.0, row, |ui| {
                ui.add_space(EDGE);
                is_typed = search_field(ui);
            });
        }
        strip(ui, TOOLS_HEIGHT, row, |ui| {
            ui.add_space(EDGE);
            if !separate {
                is_typed = search_field(ui);
                ui.add_space(4.0);
            }
            ui.spacing_mut().item_spacing.x = 2.0;
            for (choice, item) in choices {
                if item.show(ui, stacked).clicked() {
                    pressed = Some(choice);
                }
            }
        });
        if is_typed || pressed.is_some() {
            self.filter = pressed.unwrap_or(self.filter);
            self.arrange();
        }
    }

    fn show_no_match(&mut self, ui: &mut Ui) {
        let palette = Palette::of(ui.ctx().theme());
        let (text, action) = if self.query.is_empty() {
            let empty = match self.filter {
                Filter::Ticked => "No rules selected",
                Filter::Developer => "No Developer files found",
                _ => "No files found",
            };
            (crate::locale::tr(empty).to_owned(), "Show all rules")
        } else {
            (
                format!("{} “{}”", crate::locale::tr("No rules match"), self.query),
                "Clear search",
            )
        };
        let column = ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            ui.label(RichText::new(text).color(palette.text_muted));
            ui.add_space(6.0);
            small_button(ui, action).clicked()
        });
        if column.inner {
            if self.query.is_empty() {
                self.filter = Filter::All;
            } else {
                self.query.clear();
            }
            self.arrange();
        }
    }

    /// The chosen rule over its files. In a narrow window with the way back to the rules.
    pub fn show_files(
        &mut self,
        ui: &mut Ui,
        top_row: Option<usize>,
        is_narrow: bool,
    ) -> Option<Asked> {
        let palette = Palette::of(ui.ctx().theme());
        let Some(chosen) = &mut self.chosen else {
            let choose = RichText::new(crate::locale::tr("Choose a rule to see its files"));
            ui.centered_and_justified(|ui| ui.label(choose.color(palette.text_muted)));
            return None;
        };
        let rule = &self.scanned[chosen.rule()];
        let (is_back, details) = show_chosen(ui, rule, chosen.folder(), is_narrow, palette);
        ui.horizontal(|ui| {
            ui.add_space(EDGE);
            chosen.search(ui);
            if small_button(ui, "Exclude rule").clicked() {
                self.action = Some(crate::files::Action::IgnoreRule(rule.name.clone()));
            }
        });
        ui.add_space(4.0);
        let selected =
            |file: desilt_core::scan::FoundFile<'_>| Self::selected(&self.omitted, rule, file);
        if let Some(action) = chosen.show(ui, top_row, selected) {
            self.action = Some(action);
        }
        if is_back {
            self.is_showing_files = false;
        }
        details.then_some(Asked::Protected)
    }
}

fn meaning_of(class: Class) -> &'static str {
    match class {
        Class::Junk => "Junk: caches, temporary files, logs",
        Class::Personal => "Personal: history, cookies, sessions (not selected by default)",
        Class::Unsorted => "Unsorted: no category in the rule base (not selected by default)",
    }
}

/// Returns presses on Back and View details.
fn show_chosen(
    ui: &mut Ui,
    rule: &Scanned,
    folder: Option<&Path>,
    is_narrow: bool,
    palette: Palette,
) -> (bool, bool) {
    let header = Frame::new().inner_margin(Margin::symmetric(16, 12));
    let shown = header.show(ui, |ui| {
        let row = ui.horizontal_top(|ui| {
            let is_back = if is_narrow {
                let size = Vec2::splat(32.0);
                icon_button(ui, icon::ARROW_BACK, "Back to rules", size).clicked()
            } else {
                false
            };
            let details = ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let heading = Widths::of(ui, TextStyle::Heading.resolve(ui.style()));
                fitted(ui, &rule.name, &heading, palette.text, END, Sense::hover());
                let files = counted(rule.scan.len(), "file");
                let size = format_size(rule.bytes());
                let from_a_further_base;
                let own = match rule.origin {
                    Origin::Base(_) if rule.is_held_back => crate::locale::tr(HELD_BACK),
                    Origin::Base(base) if base.trust() == Trust::Reviewed => "",
                    Origin::Base(base) => {
                        from_a_further_base = format!(
                            "{} {}",
                            crate::locale::tr(" · from"),
                            crate::locale::tr(base.name())
                        );
                        &from_a_further_base
                    }
                    Origin::Own => crate::locale::tr(" · your own rule"),
                    Origin::OwnOverBase => {
                        crate::locale::tr(" · your own rule, in place of one of a rule base")
                    }
                    Origin::BuiltIn => crate::locale::tr(" · a rule of Desilt itself"),
                };
                let about = format!(
                    "{} · {files} · {size}{own}",
                    crate::locale::tr(meaning_of(rule.class))
                );
                ui.label(RichText::new(about).small().color(palette.text_muted));
                if let Some(folder) = folder {
                    let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
                    let folder = format!("{} {}", crate::locale::tr("In"), folder.display());
                    fitted(
                        ui,
                        &folder,
                        &small,
                        palette.text_muted,
                        MIDDLE,
                        Sense::hover(),
                    );
                }
                if !rule.has(Sign::Caution) {
                    ui.label(
                        RichText::new(crate::locale::tr(crate::application::effect(&rule.name)))
                            .small()
                            .color(palette.text_muted),
                    );
                }
                show_notes(ui, rule, palette)
            });
            (is_back, details.inner)
        });
        row.inner
    });
    shown.inner
}

fn show_notes(ui: &mut Ui, rule: &Scanned, palette: Palette) -> bool {
    if !rule.notes.is_empty() {
        let reserved = if rule.protected == 0 {
            0.0
        } else {
            crate::widgets::FIELD_HEIGHT + ui.spacing().item_spacing.y
        };
        let scrolled = ScrollArea::vertical().id_salt(("notes", rule.place));
        scrolled.max_height(NOTES_HEIGHT - reserved).show(ui, |ui| {
            for (sign, text) in &rule.notes {
                let (icon, ink) = look_of(*sign, palette);
                ui.horizontal_top(|ui| {
                    glyph(ui, icon, 14.0, ink);
                    ui.add(Label::new(RichText::new(text).small()).wrap());
                });
            }
        });
    }
    rule.protected != 0 && super::protected::summary(ui, rule.protected, palette)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::Duration;

    use eframe::egui;
    use eframe::egui::accesskit::{Role, Toggled};
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::testing::{cells_filled, found, is_in_order, window};
    use super::*;
    use crate::files::Chosen;
    use crate::testing::{filled, painted, run_until, shown};

    #[test]
    fn summary_says_what_is_ticked_and_what_was_found_and_asks_for_a_scan() {
        let mut harness = window(found(&[]), false);

        harness.get_by_label("3.0 KiB selected");
        harness.get_by_label("2 files in 2 rules · Found 9 files, 7.9 KiB in 4 rules");
        let ticked = harness.get_by_label("3.0 KiB selected").rect();
        let auto = harness
            .get_by_role_and_label(Role::Button, "How auto-selection works")
            .rect();
        let again = harness.get_by_label("Scan again").rect();
        assert!(ticked.right() < auto.left() && auto.right() < again.left());
        let icons = crate::testing::placed(&harness, icon::INFO);
        assert_eq!(
            icons
                .iter()
                .filter(|rect| auto.contains(rect.center()))
                .count(),
            1
        );
        let clean = harness.get_by_label("Clean 3.0 KiB").rect();
        harness.get_by_label("Scan again").click();
        harness.run();
        let after_scan = harness.state().0.query.clone();
        harness.state_mut().0.query.clear();
        harness.get_by_label("Clean 3.0 KiB").click();
        harness.run();

        assert_eq!(after_scan, "asked for Scan");
        assert_eq!(harness.state().0.query, "asked for Clean");
        assert!((ticked.left() - 16.0).abs() < 0.5 && (ticked.top() - 14.0).abs() < 0.5);
        assert!((clean.right() - 1264.0).abs() < 0.5, "{clean:?}");
        assert!(
            (clean.left() - again.right() - 8.0).abs() < 0.5,
            "{again:?}"
        );
        assert!((again.center().y - 37.0).abs() < 1.0, "{again:?}");
    }

    #[test]
    fn clean_takes_no_press_while_no_file_is_ticked() {
        let mut harness = window(found(&[]), false);
        harness.state_mut().0.tick(true, &[]);
        harness.state_mut().0.tick(true, &[]);
        harness.run();
        let palette = Palette::of(harness.ctx.theme());

        let clean = harness.get_by_label("Clean 0 B").rect();
        harness.get_by_label("Clean 0 B").click();
        harness.run();

        assert_eq!(harness.state().0.query, "");
        assert!(filled(&harness, palette.sunk).contains(&clean));
        assert_eq!(filled(&harness, palette.accent), []);
    }

    #[test]
    fn class_and_search_narrow_the_rules_and_a_search_that_finds_none_offers_to_be_cleared() {
        let mut harness = window(found(&[]), false);
        harness.get_by_label("All 4");
        harness.get_by_label("Unsorted 1");

        harness.get_by_label("Junk 2").click();
        harness.run();
        let junk = shown(&harness, "App ");
        let on = ["All 4", "Junk 2", "Personal 1"].map(|name| {
            let segment = harness.get_by_label(name);
            segment.accesskit_node().toggled() == Some(Toggled::True)
        });
        assert_eq!(on, [false, true, false]);
        harness.get_by_label("Personal 1").click();
        harness.get_by_role(Role::TextInput).click();
        harness.run();
        harness.get_by_role(Role::TextInput).type_text("steem");
        harness.run();
        let none = shown(&harness, "App ");
        harness.get_by_label("No rules match “steem”");
        harness.get_by_label("Clear search").click();
        harness.run();

        assert_eq!(junk, ["App Caches", "App Logs"]);
        assert_eq!(
            (none, shown(&harness, "App ")),
            (Vec::new(), vec!["App Cookies".to_owned()])
        );
        assert!(harness.query_by_label("Clear search").is_none());
        harness.get_by_label("All 4").click();
        harness.run();
        assert_eq!(shown(&harness, "App ").len(), 3);
    }

    #[test]
    fn ticked_counts_the_ticks_and_shows_the_ticked_rules_until_it_is_pressed_again() {
        let mut harness = window(found(&[]), false);

        harness.get_by_label("Selected 2").click();
        harness.run();
        let ticked = shown(&harness, "App ");
        harness
            .get_by_role_and_label(Role::CheckBox, "App Caches")
            .click();
        harness.run();
        let after_an_untick = shown(&harness, "App ");
        harness.get_by_label("Selected 1").click();
        harness.run();

        assert_eq!([ticked, after_an_untick], [["App Caches", "App Logs"]; 2]);
        assert_eq!(shown(&harness, "App "), ["App Logs"]);
        let on = harness
            .get_by_label("Selected 1")
            .accesskit_node()
            .toggled();
        assert_eq!(on, Some(Toggled::True));
    }

    #[test]
    fn choices_of_what_is_shown_fit_beside_the_search_also_with_large_counts() {
        let rule = desilt_core::rule::Rule::new("Rule");
        // Every rule of the three rule bases and Desilt applies and is ticked.
        let many = (0..4924).map(|place| {
            let files = super::super::testing::scan(r"C:\R", &[("r.tmp", 1)], Vec::new());
            Scanned::of(place, &rule, files)
        });
        let mut found = Found::new(many.collect(), &[]);
        (found.counts, found.ticked_rules) = ([1111, 1111, 2702], 4924);
        found.developer_count = Some(24);
        let mut harness = window(found, false);

        let choices = [
            "All 4,924",
            "Junk 1,111",
            "Personal 1,111",
            "Unsorted 2,702",
        ];
        let choices = choices
            .into_iter()
            .chain(["Selected 4,924", "Developer 24"]);
        let places: Vec<_> = choices
            .map(|name| harness.get_by_label(name).rect())
            .collect();

        let field = harness.get_by_role(Role::TextInput).rect();
        assert!(places[0].left() > field.right(), "{places:?}");
        assert!(
            places
                .windows(2)
                .all(|pair| pair[1].left() >= pair[0].right())
        );
        assert!(places[5].right() <= 620.0 - EDGE, "{places:?}");
        for language in crate::locale::Language::ALL {
            crate::theme::select_language(&harness.ctx, language, false);
            harness.run_steps(2);
            let last = harness
                .query_all_by_role(Role::RadioButton)
                .last()
                .unwrap()
                .rect();
            assert!(last.right() <= 620.0 - EDGE, "{language:?} {last:?}");
        }
        crate::locale::set(crate::locale::Language::English);
    }

    #[test]
    fn developer_filter_selects_only_matching_rules_and_survives_exclusion() {
        use super::super::testing::scan;
        use desilt_core::base::Base;
        let rules = Base::Developer
            .parse("[Build Caches *]\nDetectFile=C:\\Build\nFileKey1=C:\\Build|*\n")
            .rules;
        let mut scans = found(&[]).scanned;
        let files = scan(r"C:\Build", &[("tool.tmp", 512)], Vec::new());
        scans.push(Scanned::of(4, &rules[0], files));
        let mut harness = window(Found::new(scans, &[]), false);
        harness.get_by_label("Developer 1").click();
        harness.run();
        harness.get_by_label("Select shown").click();
        harness.run();
        assert_eq!(harness.state().0.plan().places, [0, 2, 4]);
        assert_eq!(harness.state().0.plan().developer, ["Build Caches"]);
        harness.get_by_label("Deselect shown").click();
        harness.run();
        assert_eq!(harness.state().0.plan().places, [0, 2]);
        harness.state_mut().0.exclude(None, Some("Build Caches"));
        harness.run();
        harness.get_by_label("Developer 0");
        harness.get_by_label("No Developer files found");
        harness.get_by_label("Show all rules").click();
        harness.run();
        harness.get_by_label("All 4");
    }

    #[test]
    fn developer_filter_appears_for_an_enabled_base_even_without_matches() {
        let mut harness = window(found(&[]), true);
        assert!(harness.query_by_label("Developer 0").is_none());
        let mut tool = desilt_core::rule::Rule::new("Build Caches");
        tool.origin = Origin::Base(desilt_core::base::Base::Developer);
        harness.state_mut().0.configure(false, &[tool]);
        harness.run();
        harness.get_by_label("Developer 0").click();
        harness.run();
        harness.get_by_label("No Developer files found");
        assert!(harness.query_by_label("Select shown").is_none());
    }

    #[test]
    fn empty_results_show_no_files_and_keep_selection_controls_hidden() {
        let harness = window(Found::new(Vec::new(), &[]), true);
        let visible = crate::testing::painted_whole(&harness);
        assert!(visible.iter().any(|text| text == "No files found"));
        assert!(harness.query_by_label("Select all").is_none());
        assert!(harness.query_by_label("Select shown").is_none());
        assert!(!harness.state().0.has_files_to_clean());
    }

    #[test]
    fn empty_filter_offers_a_way_back_instead_of_an_inactive_select_all() {
        let mut results = found(&[]);
        results.tick_all_shown();
        results.tick_all_shown();
        let mut harness = window(results, false);

        harness.get_by_label("Selected 0").click();
        harness.run();
        harness.get_by_label("No rules selected");
        assert!(harness.query_by_label("Select shown").is_none());
        harness.get_by_label("Show all rules").click();
        harness.run();
        assert_eq!(harness.state().0.filter, Filter::All);
        harness.get_by_label("Select all");
    }

    #[test]
    fn click_on_a_rule_shows_what_it_is_its_notes_and_its_files() {
        let mut harness = window(found(&[PathBuf::from(r"D:\Base")]), false);
        let palette = Palette::of(harness.ctx.theme());
        let selected_before = cells_filled(&harness, palette.selected);

        harness
            .get_by_role_and_label(Role::Label, "App Cookies")
            .click();
        run_until(&mut harness, is_in_order);

        assert_eq!(
            (selected_before, cells_filled(&harness, palette.selected)),
            (0, 4)
        );
        assert_eq!(shown(&harness, "App Cookies").len(), 2);
        let about =
            "Personal: history, cookies, sessions (not selected by default) · 1 file · 4.8 KiB";
        harness.get_by_label(about);
        harness.get_by_label("From Winapp2: Signs you out.");
        harness.get_by_label(r"1 folder could not be read: C:\Cookies\Locked");
        harness.get_by_label("1 protected item");
        harness.get_by_role_and_label(Role::Button, "View details");
        assert!(
            !painted(&harness)
                .iter()
                .any(|line| line.contains("Login Data"))
        );
        let top = |text: &str| harness.get_by_label(text).rect().top();
        let (said, folder, noted) = (
            top(about),
            top(r"In C:\Cookies"),
            top("From Winapp2: Signs you out."),
        );
        assert!(said < folder && folder < noted, "{said} {folder} {noted}");
        harness.get_by_label("cookies.db");
        assert!(harness.query_by_label("Back to rules").is_none());
        assert!(
            harness
                .query_by_label("Choose a rule to see its files")
                .is_none()
        );
        harness.get_by_role_and_label(Role::Label, "Tool").click();
        run_until(&mut harness, is_in_order);
        let about =
            "Unsorted: no category in the rule base (not selected by default) · 6 files · 21 B";
        harness.get_by_label(about);
        assert!(harness.query_by_label_contains("From Winapp2").is_none());
        assert!(harness.query_by_label("View details").is_none());
        assert!(harness.query_by_label_contains("protected item").is_none());
        harness
            .get_by_role_and_label(Role::Label, "App Caches")
            .click();
        run_until(&mut harness, is_in_order);
        harness.get_by_label("Junk: caches, temporary files, logs · 2 files · 3.0 KiB");
    }

    #[test]
    fn narrow_window_shows_the_files_in_place_of_the_rules_and_the_way_back() {
        let mut harness = window(found(&[]), true);
        let palette = Palette::of(harness.ctx.theme());
        let ticked = harness.get_by_label("3.0 KiB selected").rect();
        assert!((ticked.top() - 10.0).abs() < 0.5, "{ticked:?}");
        assert!(
            harness
                .query_by_label("Choose a rule to see its files")
                .is_none()
        );

        harness
            .get_by_role_and_label(Role::Label, "App Caches")
            .click();
        run_until(&mut harness, is_in_order);
        let wanted = [r"In C:\Cache", "data.bin", "app.log"];
        let files = painted(&harness).into_iter();
        let files: Vec<String> = files
            .filter(|text| wanted.contains(&text.as_str()))
            .collect();
        let rules_behind = harness.query_by_label("Tool").is_some();
        harness.get_by_label("Back to rules").click();
        harness.run();

        assert_eq!(files, wanted);
        assert!(!rules_behind);
        harness.get_by_role_and_label(Role::Label, "Tool");
        assert!(!harness.state().0.is_showing_files());
        assert_eq!(cells_filled(&harness, palette.selected), 0);
        assert_eq!(harness.state().0.chosen().map(Chosen::rule), Some(0));
    }

    #[test]
    fn rule_chosen_while_another_is_being_ordered_is_the_one_shown() {
        let mut harness = window(found(&[]), false);
        let (ended, has_ended) = mpsc::channel();
        let context = egui::Context::default();
        context.set_request_repaint_callback(move |_| {
            ended.send(()).ok();
        });
        let release = harness.state_mut().0.choose_and_hold(0, context);
        harness.run_steps(2);
        let was_sorting = harness.query_by_label("Sorting by size").is_some();

        harness
            .get_by_role_and_label(Role::Label, "App Cookies")
            .click();
        run_until(&mut harness, |(found, _)| {
            found.chosen().is_some_and(Chosen::is_largest_first)
        });
        drop(release);
        has_ended.recv_timeout(Duration::from_secs(10)).unwrap();
        harness.run_steps(3);

        assert!(was_sorting);
        assert!(harness.query_by_label("Sorting by size").is_none());
        assert_eq!(harness.state().0.chosen().map(Chosen::rule), Some(1));
        assert!(harness.query_by_label_contains("data.bin").is_none());
    }

    #[test]
    fn rule_of_the_user_says_so_under_its_name_and_with_its_warning() {
        use super::super::testing::{is_ticked, scan};
        let source = "[Mine Caches *]\nDetectFile=C:\\\nWarning=Mind this.\nFileKey1=C:\\Mine|*\n\n\
                      [Theirs Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Theirs|*\n\n\
                      [Base Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Base|*\n";
        let mut rules = desilt_core::winapp2::parse(source).rules;
        (rules[0].origin, rules[1].origin) = (Origin::Own, Origin::OwnOverBase);
        let of_the_program = "[Built Caches]\nDetectFile=C:\\\nWarning=Gone for good.\n\
                              FileKey1=C:\\Built|*\n";
        rules.extend(desilt_core::winapp2::parse(of_the_program).rules);
        rules[3].origin = Origin::BuiltIn;
        let scans = [
            scan(r"C:\Mine", &[("a.dat", 1)], Vec::new()),
            scan(r"C:\Theirs", &[("b.dat", 2)], Vec::new()),
            scan(r"C:\Base", &[("c.dat", 3)], Vec::new()),
            scan(r"C:\Built", &[("d.dat", 4)], Vec::new()),
        ];
        let scanned = rules.iter().zip(scans).enumerate();
        let scanned = scanned.map(|(place, (rule, scan))| Scanned::of(place, rule, scan));
        let mut harness = window(Found::new(scanned.collect(), &[]), false);

        let ticked = ["Mine Caches", "Theirs Caches", "Base Caches"];
        let ticked = ticked.map(|rule| is_ticked(&harness, rule));
        harness
            .get_by_role_and_label(Role::Label, "Mine Caches")
            .click();
        run_until(&mut harness, is_in_order);
        let own = harness.query_by_label_contains(" · 1 file · 1 B · your own rule");
        let (own, warning) = (
            own.is_some(),
            harness.query_by_label("From your own rules: Mind this."),
        );
        let warning = warning.is_some();
        harness
            .get_by_role_and_label(Role::Label, "Theirs Caches")
            .click();
        run_until(&mut harness, is_in_order);

        assert_eq!(ticked, [false, false, true]);
        assert!(own && warning);
        let in_place = " · 1 file · 2 B · your own rule, in place of one of a rule base";
        assert!(harness.query_by_label_contains(in_place).is_some());
        let built = harness.get_by_role_and_label(Role::Label, "Built Caches");
        let has_no_tick = !is_ticked(&harness, "Built Caches");
        built.click();
        run_until(&mut harness, is_in_order);
        assert!(has_no_tick);
        let of_itself = " · 1 file · 4 B · a rule of Desilt itself";
        assert!(harness.query_by_label_contains(of_itself).is_some());
        harness.get_by_label("From Desilt: Gone for good.");
    }

    #[test]
    fn rule_of_a_base_nobody_looked_through_has_no_tick_and_says_where_it_is_from() {
        use super::super::testing::{is_ticked, scan};
        let source = "[Further Caches *]\nDetectFile=C:\\\nWarning=Mind this.\n\
                      FileKey1=C:\\Further|*\n";
        let rules = desilt_core::base::Base::Winapp3.parse(source).rules;
        let found = scan(r"C:\Further", &[("a.dat", 1)], Vec::new());
        let scanned = Scanned::of(0, &rules[0], found).looked_through(false);
        let mut harness = window(Found::new(vec![scanned], &[]), false);

        let ticked = is_ticked(&harness, "Further Caches");
        harness
            .get_by_role_and_label(Role::Label, "Further Caches")
            .click();
        run_until(&mut harness, is_in_order);

        assert!(!ticked);
        let from = " · 1 file · 1 B · from Winapp3";
        assert!(harness.query_by_label_contains(from).is_some());
        harness.get_by_label_contains("The authors of Winapp3 call these rules dangerous");
        harness.get_by_label("From Winapp3: Mind this.");
        assert!(harness.query_by_label_contains(HELD_BACK).is_none());
    }

    #[test]
    fn junk_rule_that_is_not_as_it_was_looked_through_has_no_tick_and_says_why() {
        use super::super::testing::{is_ticked, scan};
        let source = "[Old Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Old|*\n\n\
                      [New Caches *]\nDetectFile=C:\\\nFileKey1=C:\\New|*\n\n\
                      [New Cookies *]\nDetectFile=C:\\\nFileKey1=C:\\Cookies|*\n";
        let rules = desilt_core::winapp2::parse(source).rules;
        let scans = [
            scan(r"C:\Old", &[("a.dat", 1)], Vec::new()),
            scan(r"C:\New", &[("b.dat", 2)], Vec::new()),
            scan(r"C:\Cookies", &[("c.dat", 3)], Vec::new()),
        ];
        let scanned = rules.iter().zip(scans).enumerate();
        let scanned = scanned
            .map(|(place, (rule, scan))| Scanned::of(place, rule, scan).looked_through(place == 0));
        let mut harness = window(Found::new(scanned.collect(), &[]), false);
        let mut says_why = |rule: &str| {
            harness.get_by_role_and_label(Role::Label, rule).click();
            run_until(&mut harness, is_in_order);
            let why = harness.query_by_label_contains(HELD_BACK);
            (why.is_some(), is_ticked(&harness, rule))
        };

        let (old, new, cookies) = (
            says_why("Old Caches"),
            says_why("New Caches"),
            says_why("New Cookies"),
        );

        assert_eq!(old, (false, true));
        assert_eq!(new, (true, false));
        assert_eq!(cookies, (false, false));
    }
}
