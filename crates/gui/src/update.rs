//! A rule base to take: what asks where it is published, and the dialog that takes it.

use desilt_core::base::{Base, Trust};
use desilt_core::rule::Rule;
use desilt_update::{Candidate, Edition, Failure, Source};
use eframe::egui::{Align, Context, Key, Label, Layout, Modifiers, Rect, RichText};

use crate::dialog;
use crate::text::counted;
use crate::theme::{self, Palette};
use crate::widgets::{BUTTON_HEIGHT, Kind, button, strip};

const WIDTH: f32 = 460.0;
const UNREVIEWED: &str = "The authors call these rules dangerous and aggressive, so all start \
                          unchecked until you review what each one deletes";

/// What asks the place a rule base is published at. A test gives stand-ins.
#[derive(Debug)]
pub struct Remote {
    pub source: fn(Base) -> Option<Source>,
    pub published: fn(&Source) -> Result<Edition, Failure>,
    pub download: fn(&Source, Edition, &[Rule]) -> Result<Candidate, Failure>,
}

/// What the dialog shows of the taking of a rule base.
#[derive(Debug, Clone, Copy)]
pub enum Shown<'app> {
    /// With the edition that is to come, when the window was told of it.
    Fetching(Base, Option<Edition>),
    Review(&'app Candidate),
    Failed(&'app str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Use,
    Cancel,
}

/// `behind` is the part of the window under the bar.
pub fn show(ctx: &Context, behind: Rect, is_new: bool, shown: Shown<'_>) -> Option<Answer> {
    let (answer, first) = dialog::show(ctx, behind, WIDTH, is_new, |ui| {
        let palette = Palette::of(ui.ctx().theme());
        ui.spacing_mut().item_spacing.y = 4.0;
        let (title, lines, yes, no) = told(shown);
        ui.label(RichText::new(crate::locale::tr(&title)).font(theme::strong(18.0)));
        ui.add_space(4.0);
        for line in lines {
            ui.add(
                Label::new(RichText::new(crate::locale::tr(&line)).color(palette.text_muted))
                    .wrap(),
            );
        }
        if let Shown::Review(candidate) = shown {
            let changes = candidate.differences();
            let height = ui.text_style_height(&eframe::egui::TextStyle::Small);
            eframe::egui::ScrollArea::vertical()
                .id_salt("rule changes")
                .max_height((behind.height() - 280.0).clamp(44.0, 165.0))
                .show_rows(ui, height, changes.len(), |ui, rows| {
                    for entry in &changes[rows] {
                        ui.add(Label::new(RichText::new(entry).small()).truncate());
                    }
                });
        }
        ui.add_space(8.0);
        let from_the_right = Layout::right_to_left(Align::Center);
        strip(ui, BUTTON_HEIGHT, from_the_right, |ui| {
            let yes = yes.map(|yes| button(ui, Kind::Primary, yes));
            let no = button(ui, Kind::Secondary, no);
            let first = yes.as_ref().map_or(no.id, |yes| yes.id);
            if is_new {
                ui.ctx().memory_mut(|memory| memory.request_focus(first));
            }
            let is_taken = yes.is_some_and(|yes| yes.clicked());
            let answer = is_taken.then_some(Answer::Use);
            (answer.or(no.clicked().then_some(Answer::Cancel)), first)
        })
    });
    dialog::keep_focus(ctx, behind, first);
    let is_escaped = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    answer.or(is_escaped.then_some(Answer::Cancel))
}

/// The title, the lines under it, the button that takes the rule base when there is one, and
/// the button that does not.
fn told(shown: Shown<'_>) -> (String, Vec<String>, Option<&'static str>, &'static str) {
    match shown {
        Shown::Fetching(base, edition) => {
            let lines = vec!["Downloading the rule base".to_owned()];
            let title = edition.map_or_else(
                || base.name().to_owned(),
                |version| {
                    crate::locale::message(
                        "{} of {}",
                        &[&base.name(), &crate::text::edition_day(version)],
                    )
                },
            );
            (title, lines, None, "Cancel")
        }
        Shown::Review(candidate) => {
            let change = candidate.change();
            let rules = counted(candidate.rules(), "rule");
            let (added, changed, gone) = (change.added, change.changed, change.removed);
            let whole = crate::locale::message(
                "{}: {} new, {} changed, {} gone",
                &[&rules, &added, &changed, &gone],
            );
            let waiting = (change.waiting > 0).then(|| {
                let rules = counted(change.waiting, "junk rule");
                crate::locale::message(
                    "{} new or changed since Desilt was built · Select them manually",
                    &[&rules],
                )
            });
            let base = candidate.base();
            let is_dangerous = base.trust() == Trust::Dangerous;
            let warned = is_dangerous.then(|| UNREVIEWED.to_owned());
            let lines = [Some(whole), waiting, warned].into_iter().flatten();
            let title = crate::locale::message(
                "{} of {}",
                &[&base.name(), &crate::text::edition_day(candidate.edition())],
            );
            (title, lines.collect(), Some("Use these rules"), "Cancel")
        }
        Shown::Failed(why) => {
            let title = "The rule base was not taken".to_owned();
            (title, vec![why.to_owned()], None, "Close")
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::Ui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::testing::themed;

    type Asked = Option<Answer>;

    /// What a dialog of a test is told to show.
    enum Case {
        Review(Candidate),
        Failed(&'static str),
        Fetching(Base, Option<&'static str>),
    }

    /// Edition 261001 with a rule that is new and one that changed, junk or not by their names.
    fn candidate(base: Base, kind: &str) -> Candidate {
        let entry = |name: &str, folder: &str| {
            format!("[{name} {kind} *]\nDetectFile=C:\\\nFileKey1=C:\\{folder}|*\n\n")
        };
        let current = format!("{}{}", entry("Old", "Old"), entry("Gone", "Gone"));
        let newer = format!(
            "; Version: 261001\n\n{}{}",
            entry("Old", "Other"),
            entry("New", "New")
        );
        let current = base.parse(&current).rules;
        Candidate::judge(newer.into_bytes(), base, Edition::EARLIEST, &current).unwrap()
    }

    fn window(shown: fn() -> Case) -> Harness<'static, Asked> {
        let show = move |ui: &mut Ui, asked: &mut Asked| {
            let case = shown();
            let behind = ui.ctx().content_rect();
            let shown = match &case {
                Case::Review(candidate) => Shown::Review(candidate),
                Case::Failed(why) => Shown::Failed(why),
                Case::Fetching(base, edition) => {
                    Shown::Fetching(*base, edition.map(|edition| edition.parse().unwrap()))
                }
            };
            let answer = show(ui.ctx(), behind, false, shown);
            *asked = asked.or(answer);
        };
        let mut harness = Harness::builder().build_ui_state(themed(show), None);
        harness.run();
        harness
    }

    #[test]
    fn newer_rule_base_is_shown_with_what_it_changes_and_is_taken_or_left() {
        let mut taken = window(|| Case::Review(candidate(Base::Winapp2, "Caches")));
        let mut left = window(|| Case::Review(candidate(Base::Winapp2, "Tool")));

        taken.get_by_label("Winapp2 of 1 Oct 2026");
        taken.get_by_label("2 rules: 1 new, 1 changed, 1 gone");
        let waiting = "2 junk rules new or changed since Desilt was built · Select them manually";
        taken.get_by_label(waiting);
        assert!(
            left.query_by_label_contains("Select them manually")
                .is_none()
        );
        for harness in [&taken, &left] {
            assert!(harness.query_by_label_contains("dangerous").is_none());
        }
        taken.get_by_label("Use these rules").click();
        left.get_by_label("Cancel").click();
        taken.run();
        left.run();
        assert_eq!(
            (*taken.state(), *left.state()),
            (Some(Answer::Use), Some(Answer::Cancel))
        );
    }

    #[test]
    fn rule_base_nobody_looked_through_is_shown_with_what_its_authors_say_of_it() {
        let further = window(|| Case::Review(candidate(Base::Winapp3, "Caches")));

        further.get_by_label("Winapp3 of 1 Oct 2026");
        further.get_by_label("2 rules: 1 new, 1 changed, 1 gone");
        further.get_by_label(UNREVIEWED);
        assert!(
            further
                .query_by_label_contains("Select them manually")
                .is_none()
        );
        further.get_by_label("Use these rules");
    }

    #[test]
    fn download_that_runs_or_failed_can_only_be_left() {
        let mut fetching = window(|| Case::Fetching(Base::Winapp3, None));
        let told_of = window(|| Case::Fetching(Base::Winapp2, Some("261001")));
        let mut failed = window(|| Case::Failed("the server of the rule base answered 404"));

        fetching.get_by_label("Winapp3");
        fetching.get_by_label("Downloading the rule base");
        told_of.get_by_label("Winapp2 of 1 Oct 2026");
        failed.get_by_label("The rule base was not taken");
        failed.get_by_label("the server of the rule base answered 404");
        let cannot_take = [&fetching, &told_of, &failed]
            .map(|harness| harness.query_by_label("Use these rules").is_none());
        fetching.key_press(Key::Escape);
        failed.get_by_label("Close").click();
        fetching.run();
        failed.run();

        assert_eq!(cannot_take, [true, true, true]);
        assert_eq!(
            (*fetching.state(), *failed.state()),
            (Some(Answer::Cancel), Some(Answer::Cancel))
        );
    }
}
