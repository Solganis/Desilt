//! The dialog that asks before anything is deleted.

use crate::text::format_size;
use eframe::egui::{
    Align, Context, CornerRadius, Frame, Id, Key, Label, Layout, Margin, Modifiers, Rect, RichText,
    ScrollArea, Sense, Stroke, TextStyle, Ui, UiBuilder, Vec2,
};

use crate::dialog;
use crate::label::{Widths, fitted};
use crate::locale::{message, tr};
use crate::rules::{Plan, label_of};
use crate::screen::caution;
use crate::text::{END, counted};
use crate::theme::{self, Palette};
use crate::widgets::{BUTTON_HEIGHT, Kind, Ticked, button, button_width, strip, tick_box};

const WIDTH: f32 = 480.0;
const ROW_HEIGHT: f32 = 28.0;
/// How many selected rules the dialog names. The list shows them all under `Selected`.
const NAMED: usize = 5;
const NAME_HEIGHT: f32 = 22.0;
const DEVELOPER: &str = "I’ve closed the tools and stopped all builds";
const ALLOW_DEVELOPER: &str = "Also delete developer files";
const SIZE_WIDTH: f32 = 96.0;
/// What the card takes of the height of the window beside its scrolling middle.
const AROUND_THE_MIDDLE: f32 = 140.0;
const PERMANENT: &str = "Desilt deletes files permanently without using the Recycle Bin and \
                         keeps protected files such as saved passwords and keys";
const ONLY_LISTED: &str = "Desilt deletes only files from this scan and folders left empty where \
                           rules allow, skipping new, replaced or resized files";
const PERSONAL: &str = "Also delete personal data, such as logins on websites, history and what \
                        is in the Recycle Bin, from:";

const UNREVIEWED: &str = "I’ve checked what these rules delete and agree to use rules the \
                          authors consider dangerous:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Cancel,
    Delete,
}

#[derive(Debug)]
pub struct Confirm {
    plan: Plan,
    running: String,
    quarantine: bool,
    agreed: [bool; 4],
    /// Until it has been shown once, when `Cancel` takes the keyboard.
    is_new: bool,
    /// Why nothing was deleted when the answer was to delete.
    refusal: Option<String>,
}

impl Confirm {
    pub fn new(plan: Plan) -> Self {
        Self {
            plan,
            running: String::new(),
            quarantine: false,
            agreed: [false; 4],
            is_new: true,
            refusal: None,
        }
    }

    pub fn prepare(mut self, quarantine: bool) -> Self {
        self.quarantine = quarantine;
        let rules = self.plan.rules.iter().map(|(name, _)| name.as_str());
        self.running = desilt_core::platform::processes().map_or(
            crate::locale::tr("Could not check running applications").to_owned(),
            |names| crate::application::active(rules, &names),
        );
        self
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn refuse(&mut self, why: String) {
        self.refusal = Some(why);
    }

    /// `behind` is the part of the window under the bar.
    pub fn show(&mut self, ctx: &Context, behind: Rect) -> Option<Answer> {
        let middle = (behind.height() - AROUND_THE_MIDDLE).max(ROW_HEIGHT);
        let is_new = self.is_new;
        let fill = |ui: &mut Ui| self.fill(ui, middle);
        let (answer, cancel) = dialog::show(ctx, behind, WIDTH, is_new, fill);
        dialog::keep_focus(ctx, behind, cancel);
        let is_escaped = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        answer.or(is_escaped.then_some(Answer::Cancel))
    }

    /// The answer, and what `Cancel` is known by.
    fn fill(&mut self, ui: &mut Ui, middle: f32) -> (Option<Answer>, Id) {
        let palette = Palette::of(ui.ctx().theme());
        ui.spacing_mut().item_spacing.y = 12.0;
        let files = counted(self.plan.files, "file");
        let title = message(
            if self.quarantine {
                "Move {} to Desilt Trash?"
            } else {
                "Permanently delete {}?"
            },
            &[&files],
        );
        ui.label(RichText::new(title).font(theme::strong(18.0)));
        // A bar that is there whenever there is more than fits, not only under the pointer.
        let mut scrolled = ScrollArea::vertical()
            .id_salt("confirm cleanup")
            .max_height(middle);
        if self.is_new {
            scrolled = scrolled.vertical_scroll_offset(0.0);
        }
        let mut choices = self.agreed;
        let consent_groups = [
            (
                ("Also delete personal data", PERSONAL),
                ConsentList::Personal(&self.plan.personal),
            ),
            (
                ("Also delete with rules called dangerous", UNREVIEWED),
                ConsentList::Names(&self.plan.unreviewed, ", "),
            ),
            (
                (
                    "Review sensitive files",
                    "I reviewed the selected files, which may include site data, settings or recovery files",
                ),
                ConsentList::Names(&self.plan.restricted, "\n"),
            ),
            (
                (ALLOW_DEVELOPER, DEVELOPER),
                ConsentList::Names(&self.plan.developer, "\n"),
            ),
        ];
        scrolled.show(ui, |ui| {
            if let Some(refusal) = &self.refusal {
                let refusal = message("Nothing was deleted: {}", &[refusal]);
                caution(ui, &refusal, Align::Min, palette);
            }
            self.show_classes(ui, palette);
            for ((labels, rules), agreed) in consent_groups.into_iter().zip(&mut choices) {
                if !rules.is_empty() {
                    ui.add_space(8.0);
                    consent(ui, palette, labels, rules, agreed);
                    ui.add_space(8.0);
                }
            }
            self.show_rules(ui, palette);
            self.explain_action(ui, palette);
        });
        self.agreed = choices;
        // From the left, so that the keyboard goes from Cancel to Delete as they stand.
        strip(
            ui,
            BUTTON_HEIGHT,
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let is_allowed = consent_groups
                    .iter()
                    .zip(self.agreed)
                    .all(|((_, rules), agreed)| rules.is_empty() || agreed);
                let delete = message(
                    if self.quarantine {
                        "Move to Trash · {}"
                    } else {
                        "Delete {}"
                    },
                    &[&files],
                );
                let buttons = button_width(ui, "Cancel") + 8.0 + button_width(ui, &delete);
                ui.add_space(ui.available_width() - buttons);
                let cancel = button(ui, Kind::Secondary, "Cancel");
                let kind = if self.quarantine {
                    Kind::Primary
                } else {
                    Kind::Danger
                };
                let add_delete = |ui: &mut Ui| button(ui, kind, &delete);
                let delete = ui.add_enabled_ui(is_allowed, add_delete).inner;
                let by_enter = ui.input(|input| input.key_pressed(Key::Enter));
                if std::mem::take(&mut self.is_new) {
                    cancel.request_focus();
                }
                let answer = if cancel.clicked() {
                    Some(Answer::Cancel)
                } else {
                    (delete.clicked() && !by_enter).then_some(Answer::Delete)
                };
                (answer, cancel.id)
            },
        )
    }

    fn explain_action(&self, ui: &mut Ui, palette: Palette) {
        if !self.running.is_empty() {
            let warning = format!("{} · {}", tr("Close matching apps first"), self.running);
            caution(ui, &warning, Align::Min, palette);
        }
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
        let small = RichText::new(tr(details)).small();
        ui.add(Label::new(small.color(palette.text_muted)).wrap());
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

#[derive(Clone, Copy)]
enum ConsentList<'a> {
    Personal(&'a [(String, Option<String>)]),
    Names(&'a [String], &'static str),
}

impl ConsentList<'_> {
    fn is_empty(self) -> bool {
        match self {
            Self::Personal(entries) => entries.is_empty(),
            Self::Names(names, _) => names.is_empty(),
        }
    }

    fn show(self, ui: &mut Ui, palette: Palette) {
        let detail =
            |text: &str| Label::new(RichText::new(text).small().color(palette.text_muted)).wrap();
        match self {
            Self::Personal(entries) => {
                for (name, warning) in entries {
                    ui.add(Label::new(RichText::new(name).small().strong()).wrap());
                    if let Some(warning) = warning {
                        ui.add(detail(warning));
                    }
                }
            }
            Self::Names(names, separator) => {
                ui.add(detail(&names.join(separator)));
            }
        }
    }
}

fn consent(
    ui: &mut Ui,
    palette: Palette,
    (name, warning): (&str, &str),
    rules: ConsentList<'_>,
    is_agreed: &mut bool,
) {
    let block = Frame::new()
        .fill(palette.sunk)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10));
    block.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let ticked = if *is_agreed { Ticked::Yes } else { Ticked::No };
            if tick_box(ui, Vec2::splat(20.0), ticked, tr(name)).clicked() {
                *is_agreed = !*is_agreed;
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.add(Label::new(crate::locale::tr(warning)).wrap());
                rules.show(ui, palette);
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use desilt_core::class::Class;
    use desilt_core::scan::Totals;
    use eframe::egui::accesskit::{Role, Toggled};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;
    use crate::testing::{filled, painted_whole, themed};

    type Asked = (Option<Confirm>, Vec<Answer>);

    fn plan(personal: &[&str]) -> Plan {
        let junk = Totals {
            files: 1000,
            bytes: 2 * 1024 * 1024,
        };
        let cookies = Totals {
            files: 104,
            bytes: 5000,
        };
        let classes = [(Class::Junk, 5, junk), (Class::Personal, 2, cookies)];
        let classes = classes
            .into_iter()
            .take(1 + usize::from(!personal.is_empty()));
        let names = [
            "NVIDIA Shader Cache",
            "Windows Temp",
            "Chrome Cache",
            "npm Caches",
        ];
        let names = names.into_iter().chain(["Steam Logs", "Edge Cache"]);
        let rules = names.zip([4096, 3072, 1024, 512, 256, 0]);
        let rules = rules.map(|(name, kib)| (name.to_owned(), kib * 1024));
        Plan {
            places: vec![0, 1],
            listed: Vec::new(),
            files: 1104,
            classes: classes.collect(),
            rules: rules.collect(),
            personal: personal
                .iter()
                .map(|&rule| (rule.to_owned(), None))
                .collect(),
            unreviewed: Vec::new(),
            restricted: Vec::new(),
            developer: Vec::new(),
        }
    }

    /// A button behind the dialog, then the dialog over the whole of the stand.
    fn window(confirm: Option<Confirm>) -> Harness<'static, Asked> {
        let show = |ui: &mut Ui, (confirm, answers): &mut Asked| {
            ui.add_space(200.0);
            let is_pressed = button(ui, Kind::Secondary, "Behind").clicked();
            answers.extend(is_pressed.then_some(Answer::Delete));
            let behind = ui.ctx().content_rect();
            let answer = confirm
                .as_mut()
                .and_then(|confirm| confirm.show(ui.ctx(), behind));
            answers.extend(answer);
        };
        let sized = Harness::builder().with_size(Vec2::new(1280.0, 676.0));
        let mut harness = sized.build_ui_state(themed(show), (confirm, Vec::new()));
        harness.run();
        harness
    }

    #[test]
    fn extra_files_require_consent_before_cleaning() {
        let mut selection = plan(&[]);
        selection.restricted.push("Google Chrome Caches".into());
        let mut view = window(Some(Confirm::new(selection)));
        let delete = "Delete 1,104 files";
        view.get_by_label(delete).click();
        view.run();
        assert_eq!(view.state().1, []);
        view.get_by_label("Review sensitive files").click();
        view.run();
        view.get_by_label(delete).click();
        view.run();
        assert_eq!(view.state().1, [Answer::Delete]);
    }

    #[test]
    fn russian_confirmation_shows_running_programs_and_the_permanent_action() {
        crate::locale::set(crate::locale::Language::Russian);
        let mut confirm = Confirm::new(plan(&[]));
        confirm.running = "chrome.exe".into();
        let harness = window(Some(confirm));
        harness.get_by_label("Удалить навсегда 1 104 файла?");
        harness.get_by_label("Удалить · 1 104 файла");
        harness.get_by_label_contains("chrome.exe");
        crate::locale::set(crate::locale::Language::English);
    }

    fn focused(harness: &Harness<'_, Asked>) -> Vec<String> {
        let buttons = harness.query_all_by_role(Role::Button);
        let focused = buttons.filter(egui_kittest::Node::is_focused);
        focused
            .filter_map(|button| button.accesskit_node().label())
            .collect()
    }

    #[test]
    fn dialog_says_what_would_go_and_stands_in_the_middle_over_a_dimmed_window() {
        let harness = window(Some(Confirm::new(plan(&[]))));
        let palette = Palette::of(harness.ctx.theme());

        let title = harness
            .get_by_label("Permanently delete 1,104 files?")
            .rect();
        let cells = ["Junk", "5 rules", "1,000 files", "2.0 MiB"].map(|cell| {
            let cell = harness.get_by_label(cell).rect();
            (cell.left().round(), cell.center().y.round())
        });
        harness.get_by_label(PERMANENT);
        harness.get_by_label(ONLY_LISTED);
        let (cancel, delete) = (
            harness.get_by_label("Cancel").rect(),
            harness.get_by_label("Delete 1,104 files").rect(),
        );
        let card = filled(&harness, palette.background);
        let card = card.iter().find(|card| card.contains_rect(title)).unwrap();

        assert_eq!(
            filled(&harness, palette.scrim),
            [harness.ctx.content_rect()]
        );
        assert!((card.width() - 480.0).abs() < 0.6, "{card:?}");
        assert!((card.center().x - 640.0).abs() < 1.0 && (card.center().y - 338.0).abs() < 1.0);
        assert!((title.left() - card.left() - 20.0).abs() < 1.1, "{title:?}");
        let row = cells[0].1;
        assert_eq!(cells.map(|(_, y)| y), [row; 4]);
        let left = card.left().round() + 21.0;
        assert_eq!(
            cells.map(|(x, _)| x)[..3],
            [left, left + 118.0, left + 226.0]
        );
        assert!(
            (delete.right() - card.right() + 20.0).abs() < 1.1,
            "{delete:?}"
        );
        assert!(
            (delete.left() - cancel.right() - 8.0).abs() < 0.6,
            "{cancel:?}"
        );
        assert_eq!(focused(&harness), ["Cancel"]);
        assert!(
            harness
                .query_by_label_contains("Also delete personal data")
                .is_none()
        );
        assert_eq!(filled(&harness, palette.danger), [delete]);
        let named = [
            "NVIDIA Shader Cache",
            "Windows Temp",
            "Chrome Cache",
            "npm Caches",
        ];
        let named = named.map(|rule| harness.get_by_label(rule).rect());
        let steam = harness.get_by_label("Steam Logs").rect();
        let size = harness.get_by_label("4.0 MiB").rect();
        let more = harness.get_by_label("and 1 more rule").rect();
        assert!(harness.query_by_label("Edge Cache").is_none());
        assert!(named[0].top() > cells[0].1 && more.top() > steam.bottom());
        assert!((named[0].left() - title.left()).abs() < 1.1, "{named:?}");
        assert!((size.right() - delete.right()).abs() < 1.1, "{size:?}");
        let pitch = named.windows(2).map(|pair| pair[1].top() - pair[0].top());
        assert!(
            pitch
                .into_iter()
                .all(|pitch| (pitch - NAME_HEIGHT).abs() < 0.5)
        );
        let whole = painted_whole(&harness);
        assert!(
            whole.iter().any(|text| text == "NVIDIA Shader Cache"),
            "{whole:?}"
        );
    }

    #[test]
    fn answers_are_cancel_and_delete_and_what_is_behind_takes_no_press() {
        let mut harness = window(Some(Confirm::new(plan(&[]))));

        harness.get_by_label("Behind").click();
        harness.run();
        let behind = harness.state().1.clone();
        harness.get_by_label("Cancel").click();
        harness.run();
        harness.get_by_label("Delete 1,104 files").click();
        harness.run();

        assert_eq!(behind, []);
        assert_eq!(harness.state().1, [Answer::Cancel, Answer::Delete]);
    }

    #[test]
    fn personal_cleanerml_warning_stays_with_the_single_personal_consent() {
        use crate::rules::{Found, Scanned, testing::scan};

        let xml = r#"<cleaner id="Editor"><running type="exe">editor</running>
            <option id="History"><warning>Clears recent files, Editor Cookies</warning>
            <action command="delete" search="file" path="~/Editor/history"/></option>
            <option id="Cookies"><warning>Signs you out</warning>
            <action command="delete" search="file" path="~/Editor/cookies"/></option></cleaner>"#;
        let read = desilt_core::cleanerml::parse(xml);
        let rows = read.rules.iter().enumerate().map(|(index, rule)| {
            Scanned::of(index, rule, scan("Editor", &[(&rule.name, 32)], vec![]))
        });
        let mut results = Found::new(rows.collect(), &[]);
        assert_eq!(results.plan().files, 0);
        results.tick_all_shown();
        let plan = results.plan();
        let close = "Close editor before cleaning (running status not verified)";
        let history = format!("Clears recent files, Editor Cookies\n{close}");
        let cookies = format!("Signs you out\n{close}");
        assert_eq!(
            plan.personal,
            [
                ("Editor History".to_owned(), Some(history.clone())),
                ("Editor Cookies".to_owned(), Some(cookies.clone())),
            ]
        );
        assert_eq!(plan.restricted, Vec::<String>::new());
        let mut view = window(Some(Confirm::new(plan)));
        let visible = painted_whole(&view);
        for label in ["Editor History", &history, "Editor Cookies", &cookies] {
            assert!(visible.iter().any(|line| line == label), "{visible:?}");
        }
        assert!(view.query_by_label("Review sensitive files").is_none());
        view.get_by_label("Delete 2 files").click();
        view.run();
        assert_eq!(view.state().1, []);
        view.get_by_label("Also delete personal data").click();
        view.run();
        view.get_by_label("Delete 2 files").click();
        view.run();
        assert_eq!(view.state().1, [Answer::Delete]);
    }

    #[test]
    fn personal_data_is_deleted_only_after_its_box_is_ticked() {
        let rules = ["Edge Cookies", "Edge History"];
        let mut harness = window(Some(Confirm::new(plan(&rules))));
        let palette = Palette::of(harness.ctx.theme());

        harness.get_by_label(PERSONAL);
        harness.get_by_label("Edge Cookies");
        harness.get_by_label("Edge History");
        harness.get_by_label("Delete 1,104 files").click();
        harness.run();
        let before = (harness.state().1.clone(), filled(&harness, palette.danger));
        let consent = "Also delete personal data";
        harness
            .get_by_role_and_label(Role::CheckBox, consent)
            .click();
        harness.run();
        let ticked = harness.get_by_role_and_label(Role::CheckBox, consent);
        let is_ticked = ticked.accesskit_node().toggled() == Some(Toggled::True);
        harness.get_by_label("Delete 1,104 files").click();
        harness.run();
        harness
            .get_by_role_and_label(Role::CheckBox, consent)
            .click();
        harness.run();

        assert_eq!(before, (Vec::new(), Vec::new()));
        assert!(is_ticked);
        assert_eq!(harness.state().1, [Answer::Delete]);
        assert_eq!(filled(&harness, palette.danger), []);
        harness.get_by_label("Personal");
        harness.get_by_label("2 rules");
    }

    #[test]
    fn developer_consent_is_required_even_for_rules_below_the_first_five() {
        let mut plan = plan(&[]);
        plan.developer = vec!["Cargo Archive Caches".to_owned(), "npx Caches".to_owned()];
        let mut harness = window(Some(Confirm::new(plan)));
        harness.get_by_label(DEVELOPER);
        harness.get_by_label("Cargo Archive Caches\nnpx Caches");
        harness.get_by_label("Delete 1,104 files").click();
        harness.run();
        assert_eq!(harness.state().1, []);
        harness
            .get_by_role_and_label(Role::CheckBox, ALLOW_DEVELOPER)
            .click();
        harness.run();
        harness.get_by_label("Delete 1,104 files").click();
        harness.run();
        assert_eq!(harness.state().1, [Answer::Delete]);
    }

    #[test]
    fn rules_of_a_base_called_dangerous_delete_only_after_a_box_of_their_own_is_ticked() {
        let mut plan = plan(&["Edge Cookies"]);
        plan.unreviewed = vec!["Windows Event Logs".to_owned(), "Wallpapers".to_owned()];
        plan.rules.truncate(NAMED);
        let mut harness = window(Some(Confirm::new(plan)));
        harness.get_by_label("Steam Logs");
        assert!(harness.query_by_label_contains("more rule").is_none());
        let tick = |harness: &mut Harness<'static, Asked>, consent: &str| {
            harness
                .get_by_role_and_label(Role::CheckBox, consent)
                .click();
            harness.run();
            for name in [
                "Also delete with rules called dangerous",
                "Also delete personal data",
            ] {
                let node = harness.get_by_role_and_label(Role::CheckBox, name);
                eprintln!(
                    "PROBE {consent} -> {name}: {:?} {:?}",
                    node.accesskit_node().toggled(),
                    node.rect()
                );
            }
            harness.get_by_label("Delete 1,104 files").click();
            harness.run();
            harness.state().1.clone()
        };

        harness.get_by_label(UNREVIEWED);
        harness.get_by_label("Windows Event Logs, Wallpapers");
        let dangerous = "Also delete with rules called dangerous";
        let with_the_dangerous = tick(&mut harness, dangerous);
        let with_neither = tick(&mut harness, dangerous);
        let with_the_personal = tick(&mut harness, "Also delete personal data");
        let with_both = tick(&mut harness, dangerous);

        assert_eq!(
            (with_the_dangerous, with_neither, with_the_personal),
            (vec![], vec![], vec![])
        );
        assert_eq!(with_both, [Answer::Delete]);
    }

    #[test]
    fn enter_cancels_and_never_deletes_and_the_keyboard_stays_in_the_dialog() {
        let mut harness = window(Some(Confirm::new(plan(&[]))));
        let mut walked = Vec::new();

        for _ in 0..5 {
            harness.key_press(Key::Tab);
            harness.run();
            walked.extend(focused(&harness));
        }
        harness.key_press(Key::Enter);
        harness.run();
        let by_enter_on_delete = harness.state().1.clone();
        harness.key_press(Key::Space);
        harness.run();
        let by_space_on_delete = harness.state().1.clone();
        harness.state_mut().0 = Some(Confirm::new(plan(&[])));
        harness.run();
        harness.key_press(Key::Enter);
        harness.run();

        let (cancel, delete) = ("Cancel", "Delete 1,104 files");
        assert_eq!(walked, [delete, cancel, delete, cancel, delete]);
        assert_eq!(by_enter_on_delete, []);
        assert_eq!(by_space_on_delete, [Answer::Delete]);
        assert_eq!(harness.state().1, [Answer::Delete, Answer::Cancel]);
    }

    #[test]
    fn dialog_is_whole_in_the_frame_it_opens_in_and_says_why_nothing_was_deleted() {
        let mut harness = window(None);
        let mut confirm = Confirm::new(plan(&["Edge Cookies"]));
        confirm.refuse("cannot create the journal `C:\\logs\\clean.txt`: gone".to_owned());
        let is_closed = harness.query_by_label("Cancel").is_none();

        harness.state_mut().0 = Some(confirm);
        harness.step();
        let title = |harness: &Harness<'_, Asked>| {
            let title = harness.get_by_label("Permanently delete 1,104 files?");
            title.rect().top()
        };
        let at_first = title(&harness);

        let whole = painted_whole(&harness);
        let refusal = "Nothing was deleted: cannot create the journal `C:\\logs\\clean.txt`: gone";
        for text in [
            "Permanently delete 1,104 files?",
            "Cancel",
            "Delete 1,104 files",
            PERSONAL,
        ] {
            assert!(
                whole.iter().any(|painted| painted == text),
                "{text}: {whole:?}"
            );
        }
        assert!(is_closed);
        harness.get_by_label(refusal);
        assert_eq!(harness.state().0.as_ref().unwrap().plan().files, 1104);
        harness.run_steps(3);
        assert!((title(&harness) - at_first).abs() < 0.5, "{at_first}");
    }
}
