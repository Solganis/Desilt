//! Where the parts of the window stand: the bar, a note, then a screen or what the scan found.

use std::mem;
use std::sync::atomic::Ordering;

use eframe::egui;
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    CentralPanel, Frame, Label, Margin, Panel, ScrollArea, Sense, Stroke, TextFormat, TextStyle,
    Ui, Vec2,
};

use crate::text::format_size;

use super::{App, Dialog, State, TITLE, tray, updates};
use crate::about;
use crate::chrome;
use crate::clean::{Report, Step, Trouble};
use crate::confirm::Answer;
use crate::label::glyph;
use crate::locale::{message, tr};
use crate::prefs::{self, Listed, Shown};
use crate::rules::{Asked, Found};
use crate::screen::{Mark, Screen, Tone};
use crate::smoke::Smoke;
use crate::source::{MissingRules, Own, Standing};
use crate::text::{counted, grouped};
use crate::theme::{self, Palette, icon};
use crate::update;
use crate::widgets::Kind;

const RULES_WIDTH: f32 = 620.0;
/// Three lines of the note and the top of a fourth. Under 64 a scroll area does not shrink.
const NOTE_HEIGHT: f32 = 64.0;
/// A window narrower than this shows the rules or the files of one, not both.
const TWO_PANELS_FROM: f32 = 1000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Scan,
    Stop,
    Clean,
    OpenLog,
    AutoSelection,
    Settings,
    Protected,
}

/// What a dialog was answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answered {
    Confirm(Answer),
    Settings(prefs::Asked),
    Update(update::Answer),
    Closed,
}

impl From<super::auto_selection::Action> for Answered {
    fn from(action: super::auto_selection::Action) -> Self {
        match action {
            super::auto_selection::Action::Close => Self::Closed,
            super::auto_selection::Action::Change => {
                Self::Settings(prefs::Asked::Manage(crate::library::Page::Preferences))
            }
        }
    }
}

impl App {
    /// `frame_seconds` is how long the frame before this one kept the processor busy.
    pub fn show(&mut self, ui: &mut Ui, frame_seconds: Option<f32>) {
        let language = self.settings.preferences.language;
        let menu =
            matches!(self.dialog, Some(Dialog::Library(_))) && egui::Popup::is_any_open(ui.ctx());
        theme::select_language(ui.ctx(), language, menu);
        self.read_keys(ui.ctx());
        self.ask_at_start(ui.ctx());
        self.drive_smoke(ui, frame_seconds);
        let palette = Palette::of(ui.ctx().theme());
        let bar = Frame::new().fill(palette.sunk);
        let title = Panel::top("title").frame(bar).show_separator_line(false);
        // A panel that takes its height from what it holds is cut off in the frame it appears in.
        let title = title.exact_size(chrome::BAR_HEIGHT);
        let can_tune = self.can_open_settings();
        let tune = title.show(ui, |ui| chrome::frame(ui, TITLE, can_tune));
        let top_row = self.smoke.as_ref().map(Smoke::row);
        let below = CentralPanel::default().frame(Frame::new().fill(palette.background));
        // What is behind a dialog hears no key and no request of assistive technology.
        let take_events = |input: &mut egui::InputState| mem::take(&mut input.events);
        let unheard = self.dialog.as_ref().map(|_| ui.input_mut(take_events));
        let below = below.show(ui, |ui| {
            self.show_notes(ui, palette);
            match &mut self.state {
                State::Done(found) if found.rules() > 0 => {
                    let asked = show_found(ui, found, top_row, palette);
                    asked.map(|asked| match asked {
                        Asked::Scan => Press::Scan,
                        Asked::Clean => Press::Clean,
                        Asked::AutoSelection => Press::AutoSelection,
                        Asked::Protected => Press::Protected,
                    })
                }
                _ => self.show_screen(ui),
            }
        });
        if let Some(events) = unheard {
            ui.input_mut(|input| input.events = events);
        }
        match below.inner {
            Some(Press::Scan) => self.start_scan(ui.ctx().clone()),
            Some(Press::Stop) => self.stop(),
            Some(Press::Clean) => self.ask(),
            Some(Press::OpenLog) => self.open_log(),
            Some(Press::AutoSelection) => {
                self.dialog = Some(Dialog::AutoSelection { is_new: true });
            }
            Some(Press::Protected) => {
                self.dialog = self
                    .state
                    .results()
                    .and_then(Found::protected_items)
                    .map(Dialog::Protected);
            }
            Some(Press::Settings) | None => {}
        }
        let is_asked_for = tune.inner || below.inner == Some(Press::Settings);
        if is_asked_for && self.can_open_settings() {
            self.open_settings();
        }
        if let State::Done(found) = &mut self.state
            && let Some(action) = found.action.take()
            && found.apply(action, &mut self.settings.preferences, &mut |folder| {
                self.open_error = crate::clean::open_error(self.opener, folder);
            })
        {
            self.keep();
        }
        let visible = below.response.rect.intersect(ui.ctx().content_rect());
        self.show_dialog(visible, ui.ctx().clone());
        chrome::resize_cursor(ui.ctx());
    }

    fn show_dialog(&mut self, behind: egui::Rect, context: egui::Context) {
        let answered = match &mut self.dialog {
            None => None,
            Some(Dialog::AutoSelection { is_new }) => {
                let profile = self.settings.preferences.profile;
                super::auto_selection::show(&context, behind, mem::take(is_new), profile)
                    .map(Answered::from)
            }
            Some(Dialog::Protected(items)) => {
                items.show(&context, behind).then_some(Answered::Closed)
            }
            Some(Dialog::Confirm(confirm)) => {
                let answer = confirm.show(&context, behind);
                answer.map(Answered::Confirm)
            }
            Some(Dialog::Settings { is_new, details }) => {
                let (news, can_ask) = (&self.news, self.remote.is_some());
                let listed = self.bases.iter().map(|held| Listed {
                    held,
                    told: (can_ask && desilt_update::Source::can_update(held.base))
                        .then(|| updates::told(news, held.base)),
                });
                let listed: Vec<Listed<'_>> = listed.collect();
                let shown = Shown {
                    look: self.settings.look,
                    bases: &listed,
                    own: self.own.as_ref(),
                    logs: self.journals.as_deref().map_err(String::as_str),
                    unopened: self.unopened.as_deref(),
                    save_error: self.save_error.as_deref().or(self.open_error.as_deref()),
                    can_open: self.opener.is_some(),
                    can_choose: self.picks.is_some(),
                    updates: self.settings.updates,
                    program: self
                        .program
                        .as_ref()
                        .map(|program| (program.phase(), self.settings.auto_update)),
                    tray: tray::shown(&self.settings, &self.presence),
                };
                let asked = prefs::show(&context, behind, mem::take(is_new), &shown, *details);
                asked.map(Answered::Settings)
            }
            Some(Dialog::Library(library)) => {
                let closed = library.show(&context, behind, self.picks);
                let language = library.preferences.language;
                let language_changed = self.settings.preferences.language != language;
                self.settings.preferences.language = language;
                let options_changed = closed && self.settings.preferences != library.preferences;
                if options_changed {
                    self.settings.preferences.grouped = library.preferences.grouped;
                    let needs_scan = self.settings.preferences != library.preferences;
                    self.settings.preferences = mem::take(&mut library.preferences);
                    if let State::Done(found) = &mut self.state {
                        if needs_scan {
                            self.state = State::Idle;
                            self.release_rules();
                        } else {
                            found.group(self.settings.preferences.grouped);
                        }
                    }
                }
                if language_changed {
                    crate::locale::set(language);
                    self.refresh_tray_language();
                    if let State::Done(found) = &mut self.state {
                        found.translate_notes();
                    }
                    context.request_repaint();
                }
                if options_changed || language_changed {
                    self.keep();
                }
                if closed {
                    self.open_settings();
                }
                None
            }
            Some(Dialog::About { is_new }) => {
                let in_use = self.bases.iter().filter_map(|held| {
                    let is_on = matches!(held.standing, Standing::On { .. });
                    let edition = held.edition.filter(|_| is_on)?;
                    Some((tr(held.base.name()), crate::text::edition_day(edition)))
                });
                let in_use: Vec<(&str, String)> = in_use.collect();
                let is_closed = about::show(&context, behind, mem::take(is_new), &in_use);
                is_closed.then_some(Answered::Closed)
            }
            Some(Dialog::Update { is_new, taking }) => {
                let answer = update::show(&context, behind, mem::take(is_new), taking.shown());
                answer.map(Answered::Update)
            }
        };
        self.answer_dialog(answered, context);
    }

    fn answer_dialog(&mut self, answered: Option<Answered>, context: egui::Context) {
        match answered {
            Some(Answered::Closed) => self.dialog = None,
            Some(Answered::Confirm(answer)) => {
                let dialog = self.dialog.take();
                if let (Answer::Delete, Some(Dialog::Confirm(confirm))) = (answer, dialog) {
                    self.start_clean(confirm, context);
                }
            }
            Some(Answered::Settings(asked)) => self.answer_settings(asked, &context),
            Some(Answered::Update(answer)) => self.answer_update(answer),
            None => {}
        }
    }

    fn show_notes(&self, ui: &mut Ui, palette: Palette) {
        if self.dialog.is_none()
            && let Some(error) = self.save_error.as_ref().or(self.open_error.as_ref())
        {
            show_note(ui, "", error, palette);
        }
        if let State::Done(found) = &self.state
            && let Some(note) = found.note()
        {
            show_note(
                ui,
                &format!("{} · ", tr("Incomplete results")),
                &note,
                palette,
            );
        }
    }

    /// What the middle of the window says while there is nothing found to show.
    fn screen(&self) -> Screen<'_> {
        let (primary, muted) = (Kind::Primary, Tone::Muted);
        match &self.state {
            State::NoRules(problem) => {
                let screen = Screen::new(Mark::Warning, "No rules loaded");
                let screen = match problem {
                    MissingRules::Disabled => screen.line(Tone::Plain, problem.to_string()),
                    _ => screen
                        .line(Tone::Plain, "Check the rule bases in Settings")
                        .footnote(problem.to_string()),
                };
                screen.button(primary, "Open settings")
            }
            State::Idle => {
                let own = self.own.as_ref().and_then(Own::trouble);
                let screen = Screen::new(Mark::Sign, "Scan for junk files")
                    .line(muted, "Nothing is deleted until you choose")
                    .button(primary, "Scan")
                    .below(Tone::Aside, self.news_line())
                    .below(Tone::Caution, own);
                if self.dialog.is_some() {
                    return screen;
                }
                let last = self.last_clean().map(|(day, bytes)| {
                    format!("{} · {day} · {}", tr("Last cleanup"), format_size(bytes))
                });
                screen.footer(last, counted(self.rules.len(), "rule"), "Manage")
            }
            State::Scanning { stop, .. } if stop.load(Ordering::Relaxed) => {
                Screen::new(Mark::Spinner, "Stopping")
                    .line(Tone::Aside, "Finishing the current rule")
                    .button(Kind::Secondary, "Stop")
                    .switched_off()
            }
            State::Scanning { seen, .. } => {
                let seen = seen.seen();
                let (checked, all) = (grouped(seen.rules), grouped(self.rules.len()));
                let at = Some(seen.latest).filter(|rule| !rule.is_empty());
                let at = at.map_or_default(|rule| format!(" · {rule}"));
                Screen::new(Mark::None, "Scanning")
                    .counter(grouped(seen.files), "files found")
                    .counter(format_size(seen.bytes), "so far")
                    .progress(seen.rules, self.rules.len())
                    .line(
                        Tone::Aside,
                        message("{} of {} rules checked", &[&checked, &all]) + &at,
                    )
                    .button(Kind::Secondary, "Stop")
            }
            State::Stopped => Screen::new(Mark::None, "The scan was stopped")
                .line(muted, "Nothing found before the stop was kept")
                .button(primary, "Scan"),
            State::Failed => Screen::new(Mark::Warning, "The scan failed")
                .line(muted, "The scan failed without deleting any files")
                .button(primary, "Scan again"),
            State::Done(_) => {
                let checked = counted(self.rules.len(), "rule");
                Screen::new(Mark::Check, "No junk found")
                    .line(muted, message("{} checked · Nothing to clean", &[&checked]))
                    .button(primary, "Scan again")
            }
            State::Cleaning {
                progress,
                stop,
                rules,
                ..
            } => {
                let stopping = if self.closes_when_cleaned {
                    "Saving the cleaning log before closing"
                } else {
                    "Saving the cleaning log"
                };
                let stopping = stop.load(Ordering::Relaxed).then_some(stopping);
                screen_of_a_clean_run(&progress.step(), *rules, stopping)
            }
            State::Cleaned(report) => screen_after_a_clean_run(report, report.done.quarantine),
        }
    }

    /// Says which button was pressed.
    fn show_screen(&self, ui: &mut Ui) -> Option<Press> {
        let pressed = self.screen().show(ui)?;
        Some(match (&self.state, pressed) {
            (State::Scanning { .. } | State::Cleaning { .. }, _) => Press::Stop,
            (State::NoRules(_), _) | (State::Idle, 1) => Press::Settings,
            (State::Cleaned(_), 0) => Press::OpenLog,
            _ => Press::Scan,
        })
    }
}

/// `stopping` is what the screen says once a stop was asked for.
fn screen_of_a_clean_run(
    step: &Step,
    rules: usize,
    stopping: Option<&'static str>,
) -> Screen<'static> {
    let quarantine = step.quarantine;
    let (mark, title) = match stopping {
        Some(_) => (Mark::Spinner, "Stopping"),
        None if step.processed == 0 || step.processed == step.expected => {
            (Mark::Spinner, "Deleting files")
        }
        None => (Mark::None, "Deleting files"),
    };
    let title = if quarantine && stopping.is_none() {
        "Moving files to Desilt Trash"
    } else {
        title
    };
    let screen = Screen::new(mark, title)
        .counter(
            grouped(step.files),
            if quarantine {
                "files moved"
            } else {
                "files deleted"
            },
        )
        .counter(
            format_size(step.bytes),
            if quarantine {
                "size in Desilt Trash"
            } else {
                "size of deleted files"
            },
        );
    // Before the first rule is begun there is no rule to name.
    let at = (step.rule > 0).then(|| {
        format!(
            "{} · {}",
            message("Rule {} of {}", &[&step.rule, &rules]),
            step.name
        )
    });
    let screen = screen.lines(Tone::Aside, at);
    let screen = screen.lines(Tone::Aside, stopping.map(str::to_owned));
    let screen = screen.button(Kind::Secondary, "Stop");
    let screen = match stopping {
        Some(_) => screen.switched_off(),
        None => screen.progress(step.processed, step.expected),
    };
    if quarantine {
        return screen.footnote(
            "Files still take up space until you delete them from Desilt Trash in History",
        );
    }
    screen.footnote(
        "Only the files the scan listed are deleted, so the totals can be lower than it showed",
    )
}

fn screen_after_a_clean_run(report: &Report, quarantine: bool) -> Screen<'static> {
    let (files, size) = (
        counted(report.done.files, "file"),
        format_size(report.done.bytes),
    );
    let verb = tr(if quarantine {
        "Moved to Desilt Trash ·"
    } else {
        "Deleted"
    });
    let deleted = format!("{verb} {files}, {size}");
    let mut screen = if report.was_stopped {
        Screen::new(Mark::None, message("Stopped · {}", &[&deleted]))
            .line(Tone::Aside, "Unprocessed files were left in place")
    } else if report.trouble.is_some()
        || report.done.kept > 0
        || report.done.unreadable > 0
        || report.done.unpruned > 0
        || report.done.unresolved > 0
    {
        Screen::new(Mark::Warning, deleted)
    } else {
        Screen::new(Mark::Check, deleted)
    };
    if report.done.kept > 0 {
        let kept = counted(report.done.kept, "file");
        let warning = match (quarantine, report.done.kept) {
            (true, _) => "{} could not be moved",
            (false, 1) => "{} could not be deleted and was kept",
            _ => "{} could not be deleted and were kept",
        };
        screen = screen.line(Tone::Caution, message(warning, &[&kept]));
    }
    if report.done.unlisted > 0 {
        let unlisted = "Scan again to check for new or changed files and those no longer \
                        eligible for cleaning";
        screen = screen.line(Tone::Aside, unlisted);
    }
    let problems = [
        (report.done.unreadable, "folder read error"),
        (report.done.unpruned, "folder removal error"),
        (report.done.unresolved, "unresolved path"),
    ];
    let warnings: Vec<_> = problems
        .into_iter()
        .filter(|(number, _)| *number > 0)
        .map(|(number, what)| counted(number, what))
        .collect();
    if !warnings.is_empty() {
        let counts = warnings.join(", ");
        screen = screen.line(
            Tone::Caution,
            message("Cleaning incomplete · {} · See log", &[&counts]),
        );
    }
    let trouble = report.trouble.map(|trouble| match trouble {
        Trouble::Log => {
            "A log write error stopped cleaning and may have left the last entries incomplete"
        }
        Trouble::Died => {
            "Cleaning stopped unexpectedly, so the totals and log may omit the last rule"
        }
    });
    if let Some(trouble) = trouble {
        screen = screen.line(Tone::Caution, trouble);
    }
    if quarantine {
        screen = screen.line(
            Tone::Plain,
            "No space freed · Restore files in Settings › History",
        );
    }
    let log = format!("{} {}", tr("Log:"), report.journal.display());
    screen
        .button_with_hint(Kind::Secondary, "Open log", log)
        .button(Kind::Primary, "Scan again")
}

/// A strip under the bar for what makes the results less than whole. It wraps and cannot be closed.
/// It is no panel, and neither is the summary: see the bar.
fn show_note(ui: &mut Ui, heading: &str, note: &str, palette: Palette) {
    let strip = Frame::new()
        .fill(palette.caution_background)
        .inner_margin(Margin::symmetric(16, 9));
    strip.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            glyph(ui, icon::WARNING, 16.0, palette.caution);
            let body = TextStyle::Body.resolve(ui.style());
            let mut text = LayoutJob::default();
            let strong = TextFormat::simple(theme::strong(14.0), palette.text);
            text.append(heading, 0.0, strong);
            text.append(note, 0.0, TextFormat::simple(body, palette.text));
            let lines = ScrollArea::vertical().id_salt(("note", heading));
            let lines = lines.max_height(NOTE_HEIGHT);
            lines.show(ui, |ui| ui.add(Label::new(text).wrap()));
        });
    });
    close_up(ui);
}

/// What is added next stands right under what was added last.
fn close_up(ui: &mut Ui) {
    ui.add_space(-ui.spacing().item_spacing.y);
}

/// Says what a press in the summary asked for.
fn show_found(
    ui: &mut Ui,
    found: &mut Found,
    top_row: Option<usize>,
    palette: Palette,
) -> Option<Asked> {
    let is_narrow = ui.ctx().content_rect().width() < TWO_PANELS_FROM;
    let resizable = ui.input(|input| input.viewport().maximized != Some(true));
    let mut area = ui.available_rect_before_wrap();
    if resizable {
        area.max.y -= chrome::RESIZE_EDGE + 1.0;
    }
    let mut results = ui.new_child(egui::UiBuilder::new().max_rect(area));
    let ui = &mut results;
    let is_asked = found.show_summary(ui, is_narrow);
    close_up(ui);
    let across = Vec2::new(ui.available_width(), 1.0);
    let (line, _) = ui.allocate_exact_size(across, Sense::hover());
    let ink = Stroke::new(1.0, palette.line);
    ui.painter().hline(line.x_range(), line.center().y, ink);
    close_up(ui);
    if !is_narrow {
        let rules = Panel::left("rules").frame(Frame::new()).resizable(false);
        let rules = rules.exact_size(RULES_WIDTH);
        rules.show(ui, |ui| found.show_rules(ui, false));
    }
    // Keep the outer scrollbar clear of the frame, including its bottom corner.
    if resizable {
        let scroll = &mut ui.spacing_mut().scroll;
        scroll.bar_outer_margin = chrome::RESIZE_CORNER + 1.0;
        scroll.floating_allocated_width += scroll.bar_outer_margin;
    }
    let details = if is_narrow && found.is_showing_files() {
        found.show_files(ui, top_row, true)
    } else if is_narrow {
        found.show_rules(ui, true);
        None
    } else {
        let files = CentralPanel::default().frame(Frame::new());
        let shown = files.show(ui, |ui| found.show_files(ui, top_row, false));
        found.show_files_beside_rules();
        shown.inner
    };
    is_asked.or(details)
}

#[cfg(test)]
mod locale_checks {
    use super::*;
    use crate::testing::{painted_whole, themed};
    use egui_kittest::Harness;

    #[test]
    fn russian_reports_use_the_action_that_ran() {
        crate::locale::set(crate::locale::Language::Russian);
        let mut report = Report {
            done: Step {
                rule: 1,
                name: "Test".into(),
                files: 1,
                kept: 1,
                quarantine: true,
                ..Step::default()
            },
            journal: "log.txt".into(),
            was_stopped: false,
            trouble: None,
        };
        let mut harness = Harness::new_ui_state(
            themed(|ui: &mut Ui, report: &mut Report| {
                screen_of_a_clean_run(&report.done, 1, None).show(ui);
            }),
            report.clone(),
        );
        harness.run_steps(3);
        assert!(
            painted_whole(&harness)
                .iter()
                .any(|text| text.starts_with("Правило 1"))
        );
        for quarantine in [true, false] {
            report.done.kept = if quarantine { 1 } else { 2 };
            report.done.quarantine = quarantine;
            let mut view = Harness::new_ui_state(
                themed(|ui: &mut Ui, report: &mut Report| {
                    screen_after_a_clean_run(report, report.done.quarantine).show(ui);
                }),
                report.clone(),
            );
            view.run_steps(3);
            let warning = if quarantine {
                "Не удалось переместить · 1 файл"
            } else {
                "Не удалось удалить · 2 файла"
            };
            assert!(
                painted_whole(&view)
                    .iter()
                    .any(|text| text.ends_with(warning)),
                "{:?}",
                painted_whole(&view)
            );
            let expected = if quarantine {
                "В корзине Desilt"
            } else {
                "Удалено"
            };
            assert!(
                painted_whole(&view)
                    .iter()
                    .any(|text| text.starts_with(expected))
            );
        }
        crate::locale::set(crate::locale::Language::English);
    }
}
