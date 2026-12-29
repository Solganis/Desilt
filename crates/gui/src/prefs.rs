//! The dialog of the settings.

mod issues;

use std::path::Path;

use desilt_core::base::Base;
use desilt_update::Edition;
use eframe::egui::{
    Align, Context, Key, Label, Layout, Modifiers, Rect, RichText, ScrollArea, Sense, TextStyle,
    Ui, UiBuilder, Vec2,
};

use crate::dialog;
use crate::label::{self, Widths, fitted};
use crate::locale::diagnostics::CheckFailure;
use crate::program::{Action, Phase};
use crate::screen::caution_within;
use crate::settings::{Look, Updates};
use crate::source::{Held, Own, Standing};
use crate::text::{END, MIDDLE, counted};
use crate::theme::{self, Palette, icon};
use crate::widgets::{
    BUTTON_HEIGHT, FIELD_HEIGHT, choice, close_button, icon_button, link, page_button,
    small_button, strip, switch,
};

const WIDTH: f32 = 640.0;
const ROW_HEIGHT: f32 = 44.0;
const NAV_HEIGHT: f32 = 36.0;
/// What the card takes of the height of the window beside its rows and what is wrong.
const AROUND_THE_ROWS: f32 = 184.0 + NAV_HEIGHT;
const TROUBLE_LINE: f32 = 20.0;
pub const NAME_WIDTH: f32 = 128.0;
/// Between the last row of a section and the name of the next.
const SECTION_GAP: f32 = 12.0;
const PAGE: &str = "Opens its page on GitHub";
/// Under a bar the window leaves 376 at least: there two lines tell what is wrong, and four
/// from `ROOMY` on.
const ROOMY: f32 = 420.0;

/// What the dialog of the settings shows of the window.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'app> {
    pub look: Look,
    pub bases: &'app [Listed<'app>],
    /// The file of the user's own rules, when one is set.
    pub own: Option<&'app Own>,
    /// The folder for logs, or why there is none.
    pub logs: Result<&'app Path, &'app str>,
    /// Why the folder for logs was not opened when it was asked to be.
    pub unopened: Option<&'app str>,
    pub save_error: Option<&'app str>,
    /// Whether there is a program that opens a folder.
    pub can_open: bool,
    /// Whether the user can be asked for a file and a folder.
    pub can_choose: bool,
    pub updates: Updates,
    pub program: Option<(&'app Phase, bool)>,
    /// What there is to say of the tray, when the window can go there.
    pub tray: Option<InTheTray<'app>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InTheTray<'app> {
    pub is_on: bool,
    pub wayland: bool,
    /// The keys that show and hide the window from anywhere, or nothing.
    pub keys: &'app str,
    /// Why the program is not in the tray though it is asked to be.
    pub refused: Option<&'app str>,
    /// The Wayland portal status or a shortcut registration error on other desktops.
    pub no_keys: Option<&'app str>,
}

/// A rule base and what is known of it as it is published, when the window can ask.
#[derive(Debug, Clone, Copy)]
pub struct Listed<'app> {
    pub held: &'app Held,
    pub told: Option<Told<'app>>,
}

/// What the settings say of a rule base as it is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told<'app> {
    Nothing,
    Asking,
    Current,
    Newer(Edition),
    Unknown(&'app CheckFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Manage(crate::library::Page),
    Look(Look),
    /// For the page of the rule base at its authors'.
    Page(Base),
    /// To use the rule base, or to do without it.
    Turn(Base, bool),
    Details(Option<Base>),
    Updates(Updates),
    Program(Action),
    AutoUpdate(bool),
    /// To ask now whether newer editions of the rule bases at hand are out.
    CheckAll,
    /// For the newer edition of the rule base, or for the base when none of it is at hand.
    Update(Base),
    /// For a file of own rules.
    OwnRules,
    /// To do without the own rules.
    NoOwnRules,
    /// For another folder for the logs.
    Logs,
    /// To see the folder of the logs.
    OpenLogs,
    /// To sit in the tray, or to leave it.
    Tray(bool),
    About,
    Close,
}

/// `behind` is the part of the window under the bar. The rows scroll where it is too low for
/// them all, and the title, what is wrong and the buttons stay in sight.
pub fn show(
    ctx: &Context,
    behind: Rect,
    is_new: bool,
    shown: &Shown<'_>,
    details: Option<Base>,
) -> Option<Asked> {
    let details = details.and_then(|base| {
        let listed = shown.bases.iter().find(|listed| listed.held.base == base)?;
        Some((base, listed.held.issues()?))
    });
    // The second footer row uses 16 points from the gaps around navigation and the separator.
    let installed = shown.program.is_some() && details.is_none();
    let (asked, close) = dialog::show(ctx, behind, WIDTH, is_new, |ui| {
        let palette = Palette::of(ui.ctx().theme());
        ui.spacing_mut().item_spacing.y = 4.0;
        let in_a_row = Layout::left_to_right(Align::Center);
        let (back, close) = strip(ui, BUTTON_HEIGHT, in_a_row, |ui| {
            let back = details.map(|_| {
                icon_button(
                    ui,
                    icon::ARROW_BACK,
                    "Back to settings",
                    Vec2::splat(BUTTON_HEIGHT),
                )
            });
            let title = match details {
                Some((base, issues)) => issues::title(base, issues),
                None => "Settings".to_owned(),
            };
            ui.label(RichText::new(crate::locale::tr(&title)).font(theme::strong(18.0)));
            let from_the_right = Layout::right_to_left(Align::Center);
            (back, ui.with_layout(from_the_right, close_button).inner)
        });
        let first = back.as_ref().unwrap_or(&close);
        if is_new {
            first.request_focus();
        }
        ui.add_space(if installed { 4.0 } else { 8.0 });
        if let Some((base, issues)) = details {
            issues::show(ui, behind, base, issues);
            let asked = back
                .as_ref()
                .filter(|button| button.clicked())
                .map(|_| Asked::Details(None));
            return (asked.or(close.clicked().then_some(Asked::Close)), first.id);
        }
        let page = navigation(ui);
        ui.add_space(if installed { 8.0 } else { 12.0 });
        let of_bases = shown
            .bases
            .iter()
            .filter_map(|listed| listed.held.trouble());
        let troubles: Vec<String> = shown
            .save_error
            .map(str::to_owned)
            .into_iter()
            .chain(of_bases)
            .chain(shown.own.and_then(Own::trouble))
            .collect();
        let lines: u8 = if behind.height() < ROOMY { 2 } else { 4 };
        let of_trouble = if troubles.is_empty() {
            0.0
        } else {
            f32::from(lines) * TROUBLE_LINE
        };
        let room = (behind.height() - AROUND_THE_ROWS - of_trouble).max(ROW_HEIGHT);
        let rows = ScrollArea::vertical()
            .id_salt("settings rows")
            .max_height(room)
            .auto_shrink([false, true]);
        let of_a_row = rows.show(ui, |ui| show_rows(ui, shown)).inner;
        if !troubles.is_empty() {
            let troubles = troubles.join(" · ");
            caution_within(ui, &troubles, Align::Min, palette, usize::from(lines));
        }
        if !installed {
            ui.add_space(8.0);
        }
        ui.separator();
        let footer = application(ui, shown.program);
        let asked = page.or(of_a_row).or(footer);
        (asked.or(close.clicked().then_some(Asked::Close)), close.id)
    });
    dialog::keep_focus(ctx, behind, close);
    let is_escaped = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    let escape = if details.is_some() {
        Asked::Details(None)
    } else {
        Asked::Close
    };
    asked.or(is_escaped.then_some(escape))
}

fn application(ui: &mut Ui, program: Option<(&Phase, bool)>) -> Option<Asked> {
    let version = concat!("Desilt ", env!("CARGO_PKG_VERSION"));
    let layout = Layout::left_to_right(Align::Center);
    let height = if program.is_some() {
        FIELD_HEIGHT
    } else {
        ROW_HEIGHT
    };
    let action = strip(ui, height, layout, |ui| {
        let link = link(ui, "About Desilt");
        ui.add_space(NAME_WIDTH - link.rect.width());
        let about = link.clicked().then_some(Asked::About);
        if let Some((phase, _)) = program {
            let pressed = update_action(ui, phase, version);
            return about.or(pressed);
        }
        #[cfg(windows)]
        let hint = "Use the installer or portable ZIP for app updates";
        #[cfg(unix)]
        let hint = "Extract the new archive to update Desilt";
        two_lines(ui, version, hint);
        about
    });
    let Some((_, automatic)) = program else {
        return action;
    };
    let turned = strip(ui, FIELD_HEIGHT, layout, |ui| {
        let palette = Palette::of(ui.ctx().theme());
        let text = crate::locale::tr("Auto-update");
        let label = ui.label(RichText::new(text).color(palette.text_muted));
        ui.add_space((NAME_WIDTH - label.rect.width()).max(0.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let turned = switch(ui, automatic, "Auto-update Desilt").clicked();
            let hint = if automatic {
                "Check at start and install on exit"
            } else {
                "Update manually from GitHub"
            };
            two_lines(ui, hint, "");
            turned.then_some(Asked::AutoUpdate(!automatic))
        })
        .inner
    });
    action.or(turned)
}

fn update_action(ui: &mut Ui, phase: &Phase, version: &str) -> Option<Asked> {
    let (status, action) = match phase {
        Phase::Idle => (version.to_owned(), Some(("Check app", Action::Check))),
        Phase::Checking(_) => ("Checking GitHub".to_owned(), None),
        Phase::Current => (
            crate::locale::message("{} is up to date", &[&version]),
            Some(("Check app", Action::Check)),
        ),
        Phase::Available(info) => {
            let asset = &info.TargetFullRelease;
            let size = crate::text::format_size(asset.Size);
            (
                crate::locale::message("Desilt {} available · {}", &[&asset.Version, &size]),
                Some(("Download", Action::Download)),
            )
        }
        Phase::Downloading { percent, .. } => {
            let percent = u16::try_from(*percent).unwrap_or_default().min(100);
            let text = crate::locale::message("Downloading Desilt · {}%", &[&percent]);
            ui.label(text);
            crate::widgets::progress_bar(ui, ui.available_width(), percent * 10);
            return None;
        }
        Phase::Ready(asset) => (
            crate::locale::message("Desilt {} ready", &[&asset.Version]),
            Some(("Restart & install", Action::Restart)),
        ),
        Phase::Scheduled => ("Installing on exit".to_owned(), None),
        Phase::Failed(reason) => (reason.message().to_owned(), Some(("Retry", Action::Check))),
    };
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let pressed = action.and_then(|(name, what)| {
            small_button(ui, name)
                .clicked()
                .then_some(Asked::Program(what))
        });
        ui.add_space(4.0);
        two_lines(ui, &status, "");
        pressed
    })
    .inner
}

/// The rows of the settings in their sections, and what a press in one of them asks for.
fn show_rows(ui: &mut Ui, shown: &Shown<'_>) -> Option<Asked> {
    ui.spacing_mut().item_spacing.y = 2.0;
    first_section(ui, "Rule bases");
    ui.add_space(4.0);
    let mut of_a_base = None;
    for listed in shown.bases {
        let of_this = listed.held.base;
        let row = row(ui, of_this.name());
        let asked = if desilt_update::page(of_this).is_some() {
            let (is_pressed, asked) =
                row.show_linked(crate::locale::tr(PAGE), |ui| base(ui, *listed));
            is_pressed.then_some(Asked::Page(of_this)).or(asked)
        } else {
            row.show(|ui| base(ui, *listed))
        };
        of_a_base = of_a_base.or(asked);
    }
    let own = row(ui, "Own rules").show(|ui| {
        let none = || {
            let about = "Add your own rules or override existing ones";
            ("None".to_owned(), about.to_owned())
        };
        let told = |own: &Own| (own.path.display().to_string(), own.about());
        let (path, about) = shown.own.map_or_else(none, told);
        let ask = shown.own.map_or("Add", |_| "Change");
        let remove = shown.own.map(|_| "Remove");
        changeable(ui, shown.can_choose, &path, &about, ask, remove)
    });
    let can_ask = shown.bases.iter().any(|listed| listed.told.is_some());
    let updates = can_ask.then(|| row(ui, "Rule updates").show(|ui| asking(ui, shown)));
    section(ui, "Cleaning");
    let logs = log_folder(ui, shown);
    section(ui, "Window");
    let look = row(ui, "Theme").show(|ui| {
        let names = Look::ALL.map(Look::name);
        let chosen = Look::ALL.iter().position(|look| *look == shown.look);
        let pressed = choice(ui, &names, chosen.unwrap_or_default());
        pressed.and_then(|place| Look::ALL.get(place).copied())
    });
    let tray = shown
        .tray
        .map(|shown| row(ui, "Tray").show(|ui| in_the_tray(ui, shown)));
    let asked = look.map(Asked::Look);
    let asked = asked.or(of_a_base);
    let asked = asked.or(own.map(|change| match change {
        Change::Another => Asked::OwnRules,
        Change::Remove => Asked::NoOwnRules,
    }));
    let asked = asked.or(updates.flatten()).or(logs);
    asked.or(tray.flatten())
}

fn navigation(ui: &mut Ui) -> Option<Asked> {
    use crate::library::Page;

    let destinations = [
        ("Preferences", Page::Preferences),
        ("Browse rules", Page::Rules),
        ("History", Page::History),
    ];
    strip(ui, NAV_HEIGHT, Layout::left_to_right(Align::Center), |ui| {
        let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
        let mut pressed = None;
        for (label, page) in destinations {
            if page_button(ui, label, Vec2::new(width, NAV_HEIGHT)).clicked() {
                pressed = Some(Asked::Manage(page));
            }
        }
        pressed
    })
}

/// The name of a section over its rows, apart from the section before it.
pub fn section(ui: &mut Ui, name: &str) {
    ui.add_space(SECTION_GAP);
    first_section(ui, name);
    ui.add_space(4.0);
}

pub fn first_section(ui: &mut Ui, name: &str) {
    let palette = Palette::of(ui.ctx().theme());
    let name = RichText::new(crate::locale::tr(name).to_uppercase()).font(theme::strong(12.0));
    ui.label(name.color(palette.text_muted));
}

/// A row of the settings: what it is about in a column of its own, then what `show` is given.
struct Row<'ui> {
    ui: &'ui mut Ui,
    name: &'ui str,
}

fn row<'ui>(ui: &'ui mut Ui, name: &'ui str) -> Row<'ui> {
    Row { ui, name }
}

impl Row<'_> {
    fn show<R>(self, add: impl FnOnce(&mut Ui) -> R) -> R {
        self.show_named(add).1
    }

    fn show_named<R>(self, add: impl FnOnce(&mut Ui) -> R) -> (eframe::egui::Response, R) {
        let palette = Palette::of(self.ui.ctx().theme());
        let name = RichText::new(crate::locale::tr(self.name)).color(palette.text_muted);
        self.with(|cell| cell.add(Label::new(name).wrap()), add)
    }

    /// The name is a link that says `tip` under the pointer. The first of the pair tells
    /// whether it was pressed.
    fn show_linked<R>(self, tip: &str, add: impl FnOnce(&mut Ui) -> R) -> (bool, R) {
        let name = self.name;
        let linked = |cell: &mut Ui| label::tip(link(cell, name), tip).clicked();
        self.with(linked, add)
    }

    fn with<N, R>(self, name: impl FnOnce(&mut Ui) -> N, add: impl FnOnce(&mut Ui) -> R) -> (N, R) {
        let in_a_row = Layout::left_to_right(Align::Center);
        strip(self.ui, ROW_HEIGHT, in_a_row, |ui| {
            let size = Vec2::new(NAME_WIDTH, ROW_HEIGHT);
            let (place, _) = ui.allocate_exact_size(size, Sense::hover());
            let mut cell = ui.new_child(UiBuilder::new().max_rect(place).layout(in_a_row));
            let named = name(&mut cell);
            (named, add(ui))
        })
    }
}

/// What a press at the right of a row asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Another,
    Remove,
}

/// What is at hand of a rule base and what is known of a newer edition. At the right a switch
/// that turns the base on and off, when a file of it is at hand, and a button that takes a newer
/// edition, or the base when none of it is at hand, when the window can ask.
fn base(ui: &mut Ui, listed: Listed<'_>) -> Option<Asked> {
    let Listed { held, told } = listed;
    let base = held.base;
    let edition = held
        .edition
        .map(|edition| format!(" · {}", crate::text::edition_day(edition)));
    let edition = edition.unwrap_or_default();
    let (at_hand, is_on) = match &held.standing {
        Standing::Absent if desilt_update::page(base).is_none() => ("Not here".to_owned(), None),
        Standing::Absent => ("Not downloaded".to_owned(), None),
        Standing::Off => (
            format!("{}{edition}", crate::locale::tr("Off")),
            Some(false),
        ),
        Standing::On { rules, .. } => (format!("{}{edition}", counted(*rules, "rule")), Some(true)),
        Standing::Unread(_) => ("Not loaded".to_owned(), Some(true)),
    };
    let what_it_is = match base {
        #[cfg(unix)]
        Base::System => "Local cache rules for this system",
        #[cfg(unix)]
        Base::Applications => "Select application caches manually",
        Base::Winapp2 => "Default rules for Windows",
        Base::Winapp3 => "Aggressive cleaning with manual rule selection",
        Base::Developer => "Select developer tool caches manually",
    };
    // Of a base that is not at hand there is no newer edition to tell of.
    let known = match told.filter(|_| is_on.is_some()) {
        Some(Told::Asking) => "Asking GitHub".to_owned(),
        Some(Told::Current) => "Rules are up to date".to_owned(),
        Some(Told::Newer(edition)) => crate::locale::message(
            "Edition of {} is out",
            &[&crate::text::edition_day(edition)],
        ),
        Some(Told::Unknown(why)) => crate::locale::message("No answer: {}", &[&why]),
        Some(Told::Nothing) | None => what_it_is.to_owned(),
    };
    let button = told.and_then(|told| match (is_on, told) {
        (None, _) => Some(("Download", Asked::Update(base))),
        (Some(_), Told::Newer(_)) => Some(("Update", Asked::Update(base))),
        (Some(_), _) => None,
    });
    let can_ask = told != Some(Told::Asking);
    let from_the_right = Layout::right_to_left(Align::Center);
    let asked = ui.with_layout(from_the_right, |ui| {
        let turned = is_on.and_then(|is_on| {
            let name = crate::locale::message("Use {}", &[&crate::locale::tr(base.name())]);
            let turned = switch(ui, is_on, &name).clicked();
            turned.then_some(Asked::Turn(base, !is_on))
        });
        let pressed = button.and_then(|(name, asked)| {
            let pressed = ui.add_enabled_ui(can_ask, |ui| small_button(ui, name).clicked());
            pressed.inner.then_some(asked)
        });
        let details = held.issues().and_then(|issues| {
            ui.add_space(8.0);
            let response = link(ui, &issues::summary(issues));
            label::tip(response, crate::locale::tr("View rule details"))
                .clicked()
                .then_some(Asked::Details(Some(base)))
        });
        ui.add_space(4.0);
        two_lines(ui, &at_hand, &known);
        turned.or(pressed).or(details)
    });
    asked.inner
}

/// When the window asks GitHub, with a switch for the asking at its start and a button that asks
/// about every rule base at hand now, while none is being asked about.
fn asking(ui: &mut Ui, shown: &Shown<'_>) -> Option<Asked> {
    let (when, other) = match shown.updates {
        Updates::AtStart => ("Check GitHub at startup", Updates::Never),
        Updates::Never => ("Check GitHub manually", Updates::AtStart),
    };
    let listed = shown.bases.iter();
    let is_asking = listed
        .clone()
        .any(|listed| listed.told == Some(Told::Asking));
    let at_hand = |listed: &&Listed<'_>| !matches!(listed.held.standing, Standing::Absent);
    let can_check = !is_asking && listed.filter(at_hand).any(|listed| listed.told.is_some());
    let from_the_right = Layout::right_to_left(Align::Center);
    let asked = ui.with_layout(from_the_right, |ui| {
        let is_on = shown.updates == Updates::AtStart;
        let turned = switch(ui, is_on, "Ask at start").clicked();
        ui.add_space(8.0);
        let check = |ui: &mut Ui| small_button(ui, "Check now").clicked();
        let checked = ui.add_enabled_ui(can_check, check).inner;
        ui.add_space(4.0);
        two_lines(ui, when, "");
        let turned = turned.then_some(Asked::Updates(other));
        turned.or(checked.then_some(Asked::CheckAll))
    });
    asked.inner
}

fn log_folder(ui: &mut Ui, shown: &Shown<'_>) -> Option<Asked> {
    let controls = |ui: &mut Ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let change = ui
                .add_enabled_ui(shown.can_choose, |ui| small_button(ui, "Change"))
                .inner;
            let can_open = shown.can_open && shown.logs.is_ok();
            let open = ui
                .add_enabled_ui(can_open, |ui| small_button(ui, "Open"))
                .inner;
            if shown.logs.is_err() || shown.unopened.is_some() {
                ui.add_space(4.0);
                let unopened = shown
                    .unopened
                    .map_or_default(|why| crate::locale::message("Not opened: {}", &[&why]));
                match shown.logs {
                    Err(why) if unopened.is_empty() => {
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(crate::locale::tr(why)).wrap());
                        });
                    }
                    Err(why) => two_lines(ui, why, &unopened),
                    Ok(_) => two_lines(ui, &unopened, ""),
                }
            }
            (open, change)
        })
        .inner
    };
    let (name, (open, change)) = row(ui, "Log folder").show_named(controls);
    if let Ok(folder) = shown.logs {
        label::path_tip(&name, [&open, &change], folder, shown.unopened.is_some());
    }
    change
        .clicked()
        .then_some(Asked::Logs)
        .or(open.clicked().then_some(Asked::OpenLogs))
}

/// What closing the window does, with a switch for the tray, and under it the keys that
/// show and hide the window or what is wrong.
fn in_the_tray(ui: &mut Ui, shown: InTheTray<'_>) -> Option<Asked> {
    let InTheTray { is_on, keys, .. } = shown;
    let hides = "Closing the window hides it in the tray";
    let exits = "Closing the window ends Desilt";
    let show = "Show Desilt in the system tray";
    let (what, about) = match (is_on, shown.refused, shown.no_keys) {
        (false, ..) if shown.wayland => (show.to_owned(), exits.to_owned()),
        (false, ..) => (exits.to_owned(), String::new()),
        (true, Some(why), status) => (
            crate::locale::message("Not in the tray: {}", &[&why]),
            if shown.wayland {
                status.unwrap_or_default().to_owned()
            } else {
                String::new()
            },
        ),
        (true, None, status) if shown.wayland => {
            (exits.to_owned(), status.unwrap_or_default().to_owned())
        }
        (true, None, Some(why)) => (hides.to_owned(), why.to_owned()),
        (true, None, None) if keys.is_empty() => (hides.to_owned(), String::new()),
        (true, None, None) => (
            hides.to_owned(),
            crate::locale::message("{} shows and hides it", &[&keys]),
        ),
    };
    let from_the_right = Layout::right_to_left(Align::Center);
    let asked = ui.with_layout(from_the_right, |ui| {
        let caption = if shown.wayland {
            show
        } else {
            "Keep in the tray"
        };
        let turned = switch(ui, is_on, caption).clicked();
        ui.add_space(4.0);
        two_lines(ui, &what, &about);
        turned.then_some(Asked::Tray(!is_on))
    });
    asked.inner
}

/// A path with a line about it underneath. At the right a button named `ask` that asks for
/// another and, when `remove` names one, a button that takes the path away.
fn changeable(
    ui: &mut Ui,
    can_choose: bool,
    path: &str,
    about: &str,
    ask: &str,
    remove: Option<&str>,
) -> Option<Change> {
    let from_the_right = Layout::right_to_left(Align::Center);
    let changed = ui.with_layout(from_the_right, |ui| {
        let add_buttons = |ui: &mut Ui| {
            let another = small_button(ui, ask).clicked().then_some(Change::Another);
            let is_removed = remove.is_some_and(|remove| small_button(ui, remove).clicked());
            another.or(is_removed.then_some(Change::Remove))
        };
        let is_asked = ui.add_enabled_ui(can_choose, add_buttons).inner;
        ui.add_space(4.0);
        two_lines(ui, path, about);
        is_asked
    });
    changed.inner
}

/// A line that is cut in its middle when it does not fit, and under it a small one about it,
/// when there is something to say. They take what is left of the row.
fn two_lines(ui: &mut Ui, path: &str, about: &str) {
    let palette = Palette::of(ui.ctx().theme());
    ui.with_layout(Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let lines = if about.is_empty() { 20.0 } else { 36.0 };
        ui.add_space((ui.available_height() - lines) / 2.0);
        let widths = Widths::of(ui, TextStyle::Body.resolve(ui.style()));
        if Path::new(path).is_absolute() {
            label::fitted_path(ui, path, &widths, palette.text);
        } else {
            fitted(
                ui,
                crate::locale::tr(path),
                &widths,
                palette.text,
                MIDDLE,
                Sense::hover(),
            );
        }
        if !about.is_empty() {
            let small = Widths::of(ui, TextStyle::Small.resolve(ui.style()));
            fitted(
                ui,
                crate::locale::tr(about),
                &small,
                palette.text_muted,
                END,
                Sense::hover(),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use desilt_core::winapp2::{Diagnostic, Problem};
    use desilt_update::{Failure, FetchError};
    use eframe::egui::accesskit::Role;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use rstest::rstest;

    use super::*;
    use crate::source::testing::on;
    use crate::source::{LoadError, OwnProblems};
    use crate::testing::{painted_whole, themed};

    static CHECK_FAILED: CheckFailure =
        CheckFailure::Remote(Failure::Fetch(FetchError::Refused(503)));

    /// What a dialog is told to show, and what it was answered with.
    #[derive(Debug)]
    struct Stand {
        is_open: bool,
        look: Look,
        bases: Vec<Held>,
        /// What is known of every base as it is published, when the window can ask.
        told: Option<Told<'static>>,
        logs: Result<PathBuf, String>,
        unopened: Option<&'static str>,
        opener: Option<&'static str>,
        can_choose: bool,
        own: Option<Own>,
        updates: Updates,
        tray: Option<InTheTray<'static>>,
        asked: Vec<Asked>,
    }

    fn held(base: Base, standing: Standing) -> Held {
        Held {
            base,
            file: None,
            edition: Some("251007".parse().unwrap()),
            standing,
        }
    }

    /// Winapp2 as it came with the program and nothing of Winapp3, in a window that cannot ask.
    fn stand() -> Stand {
        let absent = Held {
            edition: None,
            ..held(Base::Winapp3, Standing::Absent)
        };
        Stand {
            is_open: true,
            look: Look::System,
            bases: vec![on(Base::Winapp2, 4068, Some("260915")), absent],
            told: None,
            logs: Ok(PathBuf::from(r"C:\Users\Anna\AppData\Local\desilt\journal")),
            unopened: None,
            opener: Some("explorer"),
            can_choose: true,
            own: None,
            updates: Updates::AtStart,
            tray: None,
            asked: Vec::new(),
        }
    }

    fn asking(told: Told<'static>) -> Stand {
        let mut stand = stand();
        stand.told = Some(told);
        stand
    }

    fn window(stand: Stand) -> Harness<'static, Stand> {
        window_of(stand, Vec2::new(1280.0, 676.0))
    }

    fn window_of(stand: Stand, size: Vec2) -> Harness<'static, Stand> {
        let show = |ui: &mut Ui, stand: &mut Stand| {
            let (ctx, behind) = (ui.ctx().clone(), ui.ctx().content_rect());
            let is_new = std::mem::take(&mut stand.is_open);
            let listed = stand.bases.iter().map(|held| Listed {
                held,
                told: stand
                    .told
                    .filter(|_| desilt_update::page(held.base).is_some()),
            });
            let listed: Vec<Listed<'_>> = listed.collect();
            let shown = Shown {
                look: stand.look,
                bases: &listed,
                own: stand.own.as_ref(),
                logs: stand.logs.as_deref().map_err(String::as_str),
                unopened: stand.unopened,
                save_error: None,
                can_open: stand.opener.is_some(),
                can_choose: stand.can_choose,
                updates: stand.updates,
                program: None,
                tray: stand.tray,
            };
            stand.asked.extend(show(&ctx, behind, is_new, &shown, None));
        };
        let sized = Harness::builder().with_size(size);
        let mut harness = sized.build_ui_state(themed(show), stand);
        harness.run();
        harness
    }

    fn is_on(harness: &Harness<'_, Stand>, name: &str) -> bool {
        let switch = harness.get_by_role_and_label(Role::CheckBox, name);
        switch.accesskit_node().toggled() == Some(eframe::egui::accesskit::Toggled::True)
    }

    #[test]
    fn settings_show_the_look_the_rule_bases_and_the_folder_for_logs() {
        let harness = window(stand());

        let title = harness.get_by_label("Settings").rect();
        let names = ["Winapp2", "Winapp3", "Own rules", "Log folder", "Theme"].map(|name| {
            let name = harness.get_by_label(name).rect();
            (name.left().round(), name.center().y.round())
        });
        harness.get_by_label("4,068 rules · 15 Sep 2026");
        harness.get_by_label("Default rules for Windows");
        harness.get_by_label("Not downloaded");
        harness.get_by_label("Aggressive cleaning with manual rule selection");
        assert!(harness.query_by_label_contains("Anna").is_none());
        let close = harness.get_by_label("Close");
        let changes = harness.query_all_by_label("Change").count();
        let system = harness
            .get_by_role_and_label(Role::RadioButton, "System")
            .rect();

        assert!(close.is_focused());
        assert_eq!(changes, 1);
        assert_eq!(names.map(|(left, _)| left), [title.left().round(); 5]);
        let rows = names.map(|(_, row)| row - names[0].1);
        assert_eq!(&rows[..3], &[0.0, 46.0, 92.0]);
        // Section headings depend on the platform font.
        for pair in rows[2..].windows(2) {
            assert!((77.0..=83.0).contains(&(pair[1] - pair[0])), "{rows:?}");
        }
        harness.get_by_label("None");
        harness.get_by_label("Add your own rules or override existing ones");
        assert!(
            (system.left() - title.left() - 128.0 - 8.0 - 2.0).abs() < 1.0,
            "{system:?}"
        );
        let theme = harness.get_by_label("Theme").rect();
        assert!(
            (system.center().y - theme.center().y).abs() < 0.6,
            "{system:?} {theme:?}"
        );
        assert!(is_on(&harness, "Use Winapp2"));
        let switches = harness.query_all_by_role(Role::CheckBox).count();
        let cannot_ask = ["Rule updates", "Check now", "Download"]
            .map(|label| harness.query_by_label(label).is_none());
        assert_eq!((switches, cannot_ask), (1, [true; 3]));
        assert!(harness.query_by_label_contains("was not loaded").is_none());
        let sections = ["RULE BASES", "CLEANING", "WINDOW", "APPEARANCE"];
        let sections = sections.map(|name| harness.query_by_label(name).is_some());
        assert_eq!(sections, [true, true, true, false]);
        assert!(harness.query_by_label("Open").is_some());
    }

    #[test]
    fn each_press_in_the_settings_is_told_and_escape_closes_them() {
        let mut harness = window(asking(Told::Nothing));

        harness
            .get_by_role_and_label(Role::RadioButton, "Dark")
            .click();
        harness.run();
        for base in ["Winapp3", "Winapp2"] {
            harness.get_by_role_and_label(Role::Link, base).click();
            harness.run();
        }
        for press in [
            "Check now",
            "Download",
            "Change",
            "Open",
            "Add",
            "About Desilt",
        ] {
            harness.get_by_label(press).click();
            harness.run();
        }
        for switch in ["Use Winapp2", "Ask at start"] {
            harness
                .get_by_role_and_label(Role::CheckBox, switch)
                .click();
            harness.run();
        }
        harness.get_by_label("Close").click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();

        let expected = [
            Asked::Look(Look::Dark),
            Asked::Page(Base::Winapp3),
            Asked::Page(Base::Winapp2),
            Asked::CheckAll,
            Asked::Update(Base::Winapp3),
            Asked::Logs,
            Asked::OpenLogs,
            Asked::OwnRules,
            Asked::About,
            Asked::Turn(Base::Winapp2, false),
            Asked::Updates(Updates::Never),
            Asked::Close,
            Asked::Close,
        ];
        assert_eq!(harness.state().asked, expected);
    }

    #[rstest]
    #[case::not_asked(Told::Nothing, "Default rules for Windows", "Check now")]
    #[case::none_newer(Told::Current, "Rules are up to date", "Check now")]
    #[case::a_newer_one(
        Told::Newer(Edition::EARLIEST),
        "Edition of 1 Jan 2000 is out",
        "Update"
    )]
    #[case::no_answer(
        Told::Unknown(&CHECK_FAILED),
        "No answer: the server of the rule base answered 503",
        "Check now"
    )]
    fn rule_base_says_what_is_known_of_a_newer_edition_and_offers_to_ask_or_to_take_it(
        #[case] told: Told<'static>,
        #[case] said: &str,
        #[case] offered: &str,
    ) {
        let mut harness = window(asking(told));

        harness.get_by_label(said);
        harness.get_by_label(offered).click();
        harness.run();
        harness.get_by_label("Check GitHub at startup");

        let pressed = match told {
            Told::Newer(_) => Asked::Update(Base::Winapp2),
            _ => Asked::CheckAll,
        };
        assert_eq!(harness.state().asked, [pressed]);
        harness.get_by_label("Download");
    }

    #[test]
    fn skipped_count_fits_beside_an_update_and_the_switch_in_a_small_window() {
        let mut stand = asking(Told::Newer(Edition::EARLIEST));
        let parsed = desilt_core::winapp2::parse("[Example]\nBogus=1");
        stand.bases[0].standing = Standing::On {
            rules: 4058,
            left_out: 0,
            rejected: Some(crate::source::Issues {
                skipped: 10,
                diagnostics: parsed.diagnostics,
            }),
        };
        let least = Vec2::new(760.0, 420.0 - crate::chrome::BAR_HEIGHT);
        let harness = window_of(stand, least);
        let whole = painted_whole(&harness);
        for text in ["4,058 rules · 15 Sep 2026", "10 skipped", "Update"] {
            assert!(whole.iter().any(|shown| shown == text), "{whole:?}");
        }
        let link = harness.get_by_label("10 skipped").rect();
        let update = harness.get_by_label("Update").rect();
        let switch = harness.get_by_label("Use Winapp2").rect();
        assert!(link.right() < update.left() && update.right() < switch.left());
    }

    #[test]
    fn rule_base_that_comes_with_the_program_alone_has_its_switch_and_no_link_and_no_asking() {
        let own = |standing: Standing| Held {
            edition: Some("261013".parse().unwrap()),
            ..held(Base::Developer, standing)
        };
        let mut with_it = asking(Told::Current);
        let on = Standing::On {
            rules: 11,
            left_out: 0,
            rejected: None,
        };
        with_it.bases.push(own(on));
        let mut without_it = asking(Told::Current);
        without_it.bases.push(own(Standing::Absent));
        let (mut harness, missing) = (window(with_it), window(without_it));

        harness.get_by_label("11 rules · 13 Oct 2026");
        harness.get_by_label("Select developer tool caches manually");
        missing.get_by_label("Not here");
        for harness in [&harness, &missing] {
            harness.get_by_role_and_label(Role::Label, "Developer");
            assert!(
                harness
                    .query_by_role_and_label(Role::Link, "Developer")
                    .is_none()
            );
            for action in ["Browse rules", "Preferences", "History"] {
                harness.get_by_role_and_label(Role::Button, action);
            }
            assert_eq!(harness.query_all_by_label("Check now").count(), 1);
            assert_eq!(harness.query_all_by_label("Download").count(), 1);
        }
        let switches = missing.query_all_by_role(Role::CheckBox).count();
        harness
            .get_by_role_and_label(Role::CheckBox, "Use Developer")
            .click();
        harness.run();

        assert_eq!(switches, 2);
        assert_eq!(harness.state().asked, [Asked::Turn(Base::Developer, false)]);
    }

    #[test]
    fn rule_base_that_is_asked_about_takes_no_second_asking_and_can_still_be_turned_off() {
        let mut harness = window(asking(Told::Asking));

        let check = harness.get_by_label("Check now");
        let is_waiting = check.accesskit_node().is_disabled();
        check.click();
        harness.run();
        harness.get_by_label("Asking GitHub");
        harness
            .get_by_role_and_label(Role::CheckBox, "Use Winapp2")
            .click();
        harness.run();

        assert!(is_waiting);
        assert_eq!(harness.state().asked, [Asked::Turn(Base::Winapp2, false)]);
    }

    #[test]
    fn rule_base_that_is_off_or_was_not_read_says_so_and_its_switch_turns_it() {
        let mut stand = asking(Told::Nothing);
        stand.bases = vec![
            held(
                Base::Winapp2,
                Standing::Unread(LoadError::Read {
                    path: PathBuf::from("Winapp2.ini"),
                    detail: "read error".to_owned(),
                }),
            ),
            held(Base::Winapp3, Standing::Off),
        ];
        stand.updates = Updates::Never;
        let mut harness = window(stand);

        harness.get_by_label("Not loaded");
        harness.get_by_label("Off · 7 Oct 2025");
        harness.get_by_label("Winapp2 was not loaded: cannot read `Winapp2.ini`: read error");
        harness.get_by_label("Check GitHub manually");
        let were_on =
            ["Use Winapp2", "Use Winapp3", "Ask at start"].map(|name| is_on(&harness, name));
        for switch in ["Use Winapp3", "Use Winapp2", "Ask at start"] {
            harness
                .get_by_role_and_label(Role::CheckBox, switch)
                .click();
            harness.run();
        }

        assert_eq!(were_on, [true, false, false]);
        let expected = [
            Asked::Turn(Base::Winapp3, true),
            Asked::Turn(Base::Winapp2, false),
            Asked::Updates(Updates::AtStart),
        ];
        assert_eq!(harness.state().asked, expected);
        assert_eq!(harness.query_all_by_label("Check now").count(), 1);
    }

    #[test]
    fn settings_without_a_way_to_ask_for_a_file_take_no_press_on_change() {
        let mut stand = stand();
        stand.can_choose = false;
        stand.logs = Err("%LocalAppData% is not set".to_owned());
        let mut harness = window(stand);

        for press in ["Change", "Add", "Open"] {
            harness.get_by_label(press).click();
            harness.run();
        }

        assert_eq!(harness.state().asked, []);
        harness.get_by_label("%LocalAppData% is not set");
        crate::locale::set(crate::locale::Language::Russian);
        harness.run_steps(3);
        let translated = painted_whole(&harness);
        crate::locale::set(crate::locale::Language::English);
        assert!(
            translated
                .iter()
                .any(|line| line == "Переменная %LocalAppData% не задана"),
            "{translated:?}"
        );
        harness.state_mut().unopened = Some("access is denied");
        harness.run_steps(3);
        harness.get_by_label("%LocalAppData% is not set");
        harness.get_by_label("Not opened: access is denied");
    }

    #[test]
    fn log_folder_path_appears_on_hover_and_keyboard_focus_only() {
        let mut view = window(stand());
        let path = view.state().logs.as_ref().unwrap().display().to_string();
        assert!(!painted_whole(&view).contains(&path));
        let open = view.get_by_label("Open").rect();
        let change = view.get_by_label("Change").rect();
        let label = view.get_by_label("Log folder").rect();
        assert!(label.right() < open.left() && open.right() < change.left());
        assert!((open.center().y - label.center().y).abs() < 1.0);
        view.hover_at(label.center());
        view.run_steps(40);
        assert!(painted_whole(&view).contains(&path));
        let tip = view.get_by_label(&path).rect();
        assert!(label.right() < tip.left() && tip.right() < open.left());
        view.hover_at(eframe::egui::pos2(3.0, 3.0));
        view.run_steps(4);
        assert!(!painted_whole(&view).contains(&path));
        for _ in 0..24 {
            view.key_press(Key::Tab);
            view.run();
            if view.get_by_label("Change").is_focused() {
                break;
            }
        }
        for button in ["Change", "Open"] {
            assert!(view.get_by_label(button).is_focused(), "{button}");
            assert!(painted_whole(&view).contains(&path));
            view.key_press(Key::Tab);
            view.run();
        }
        assert!(!painted_whole(&view).contains(&path));
    }

    #[test]
    fn long_log_path_wraps_between_the_label_and_actions_without_hiding_them() {
        let mut settings = stand();
        let path = format!(
            r"C:\Users\Alex\{}\journal",
            "a-long-working-folder-".repeat(5)
        );
        settings.logs = Ok(PathBuf::from(&path));
        let mut view = window(settings);
        view.get_by_label("Change").focus();
        view.run();
        let tip = view.get_by_label(&path).rect();
        let label = view.get_by_label("Log folder").rect();
        let open = view.get_by_label("Open").rect();
        assert!(
            label.right() < tip.left() && tip.right() < open.left(),
            "{label:?} {tip:?} {open:?}"
        );
        assert!(painted_whole(&view).contains(&path));
        assert!(view.output().shapes.iter().any(|item| {
            matches!(&item.shape, eframe::egui::Shape::Text(text)
                if text.galley.text() == path && text.galley.rows.len() > 1)
        }));
    }

    #[test]
    fn log_folder_error_stays_readable_with_the_path_on_a_small_screen() {
        let mut settings = stand();
        let path = format!(
            r"C:\Users\Alex\{}\journal",
            "a-long-working-folder-".repeat(5)
        );
        settings.logs = Ok(PathBuf::from(&path));
        let least = Vec2::new(760.0, 420.0 - crate::chrome::BAR_HEIGHT);
        let mut view = window_of(settings, least);
        view.get_by_label("Open").scroll_to_me();
        view.run();
        view.get_by_label("Open").focus();
        view.run();
        view.key_press(Key::Enter);
        view.run();
        assert_eq!(view.state().asked, [Asked::OpenLogs]);
        view.state_mut().unopened = Some("access is denied");
        view.run_steps(4);
        let error = "Not opened: access is denied";
        let whole = painted_whole(&view);
        assert!(
            whole.contains(&path) && whole.iter().any(|line| line == error),
            "{whole:?}"
        );
        let tip = view.get_by_label(&path).rect();
        let message = view.get_by_label(error).rect();
        assert!(!tip.expand(8.0).intersects(message), "{tip:?} {message:?}");
    }

    #[test]
    fn log_folder_takes_no_press_on_open_without_an_opener_and_says_why_it_did_not_open() {
        let mut stand = stand();
        stand.opener = None;
        stand.unopened = Some("access is denied");
        let mut harness = window(stand);

        harness.get_by_label("Open").click();
        harness.run();

        assert_eq!(harness.state().asked, []);
        harness.get_by_label("Not opened: access is denied");
    }

    #[test]
    fn settings_are_whole_in_the_frame_they_open_in() {
        let mut closed = stand();
        closed.is_open = false;
        let mut harness = window(closed);
        harness.state_mut().asked.clear();

        harness.state_mut().is_open = true;
        harness.step();
        let close = |harness: &Harness<'_, Stand>| harness.get_by_label("Close").rect();
        let at_first = close(&harness);

        let whole = painted_whole(&harness);
        for text in ["Settings", "RULE BASES", "Theme", "About Desilt", "Change"] {
            assert!(
                whole.iter().any(|painted| painted == text),
                "{text}: {whole:?}"
            );
        }
        harness.run_steps(3);
        assert_eq!(close(&harness), at_first);
    }

    #[test]
    fn wayland_keeps_the_shortcut_status_visible_without_a_tray_host() {
        let mut stand = stand();
        let status = "Global shortcut: Ctrl+Alt+D";
        stand.tray = Some(InTheTray {
            is_on: true,
            wayland: true,
            keys: "Ctrl+Alt+D",
            refused: Some("no tray"),
            no_keys: Some(status),
        });
        let mut view = window(stand);
        let painted = painted_whole(&view);
        for text in ["Not in the tray: no tray", status] {
            assert!(painted.iter().any(|label| label == text), "{painted:?}");
        }
        view.state_mut().tray.as_mut().unwrap().refused = None;
        view.run_steps(2);
        let painted = painted_whole(&view);
        assert!(
            painted
                .iter()
                .any(|label| label == "Closing the window ends Desilt")
        );
        assert!(painted.iter().any(|label| label == status));
        assert!(
            !painted
                .iter()
                .any(|label| label == "Not in the tray: no tray")
        );
        let name = "Show Desilt in the system tray";
        view.get_by_role_and_label(Role::CheckBox, name).click();
        view.run();
        assert_eq!(view.state().asked, [Asked::Tray(false)]);
        view.state_mut().tray.as_mut().unwrap().is_on = false;
        view.run_steps(2);
        let painted = painted_whole(&view);
        assert!(painted.iter().any(|label| label == name));
        assert!(!painted.iter().any(|label| label == status));
    }

    #[test]
    fn row_of_the_tray_says_what_closing_does_and_its_switch_asks_for_the_other() {
        let off = InTheTray {
            is_on: false,
            wayland: false,
            keys: "Ctrl+Alt+D",
            refused: None,
            no_keys: None,
        };
        let on = InTheTray { is_on: true, ..off };
        let taken = "Ctrl+Alt+D is not free, another program may hold it";
        let shown = [
            (off, "Closing the window ends Desilt", None),
            (
                on,
                "Closing the window hides it in the tray",
                Some("Ctrl+Alt+D shows and hides it"),
            ),
            (
                InTheTray { keys: "", ..on },
                "Closing the window hides it in the tray",
                None,
            ),
            (
                InTheTray {
                    no_keys: Some(taken),
                    ..on
                },
                "Closing the window hides it in the tray",
                Some(taken),
            ),
            (
                InTheTray {
                    refused: Some("no tray"),
                    no_keys: Some(taken),
                    ..on
                },
                "Not in the tray: no tray",
                None,
            ),
        ];

        for (tray, what, about) in shown {
            let mut stand = stand();
            stand.tray = Some(tray);
            let mut harness = window(stand);
            harness.get_by_label("Tray");
            harness.get_by_label(what);
            let small = ["shows and hides it", "is not free"];
            let said: Vec<String> = small
                .iter()
                .flat_map(|part| crate::testing::shown(&harness, part))
                .collect();
            assert_eq!(said, about.into_iter().collect::<Vec<_>>(), "{tray:?}");
            assert_eq!(is_on(&harness, "Keep in the tray"), tray.is_on);
            harness
                .get_by_role_and_label(Role::CheckBox, "Keep in the tray")
                .click();
            harness.run();
            assert_eq!(harness.state().asked, [Asked::Tray(!tray.is_on)]);
        }
        let without = window(stand());
        assert!(without.query_by_label("Tray").is_none());
    }

    #[test]
    fn own_rules_are_shown_with_what_they_came_to_and_can_be_added_changed_and_removed() {
        let mut with_own = stand();
        with_own.own = Some(Own {
            path: PathBuf::from(r"C:\Tools\Mine.ini"),
            laid: Ok(desilt_core::layer::Laid {
                own: 3,
                replacing: 1,
            }),
            problems: OwnProblems::Winapp2(vec![
                Diagnostic {
                    line: 4,
                    entry: Some("Mine".to_owned()),
                    problem: Problem::UnknownKey("Bogus".to_owned()),
                },
                Diagnostic {
                    line: 9,
                    entry: None,
                    problem: Problem::NoTargets,
                },
            ]),
        });
        let mut harness = window(with_own);
        let mut without = window(stand());

        harness.get_by_label(r"C:\Tools\Mine.ini");
        harness.get_by_label("3 rules, 1 in place of others");
        harness.get_by_label(
            "2 problems in your own rules, the first: line 4 [Mine]: key `Bogus` is not known",
        );
        let has_add = harness.query_by_label("Add").is_some();
        let changes: Vec<_> = harness.query_all_by_label("Change").collect();
        changes[0].click();
        harness.run();
        harness.get_by_label("Remove").click();
        harness.run();
        let has_remove = without.query_by_label("Remove").is_some();
        without.get_by_label("Add").click();
        without.run();

        assert!(!has_add && !has_remove);
        assert_eq!(harness.state().asked, [Asked::OwnRules, Asked::NoOwnRules]);
        assert_eq!(without.state().asked, [Asked::OwnRules]);
    }

    #[test]
    fn settings_with_every_trouble_at_once_fit_under_the_bar_of_the_least_window() {
        let error = LoadError::Read {
            path: PathBuf::from(r"C:\Users\Anna\Documents\Tools\Desilt\rules\Winapp2.ini"),
            detail: "The system cannot find the file specified. (os error 2)".to_owned(),
        };
        let long = error.to_string();
        let mut troubled = asking(Told::Unknown(&CHECK_FAILED));
        let left_out = Standing::On {
            rules: 852,
            left_out: 3,
            rejected: None,
        };
        troubled.bases = vec![
            held(Base::Winapp2, Standing::Unread(error.clone())),
            held(Base::Winapp3, left_out),
            held(Base::Developer, Standing::Off),
        ];
        troubled.own = Some(Own {
            path: PathBuf::from(r"C:\Users\Anna\Documents\Tools\Desilt\rules\Mine.ini"),
            laid: Err(error),
            problems: OwnProblems::Winapp2(Vec::new()),
        });
        let least = Vec2::new(760.0, 420.0 - crate::chrome::BAR_HEIGHT);

        let harness = window_of(troubled, least);

        let title = harness.get_by_label("Settings").rect();
        let about = harness.get_by_label("About Desilt").rect();
        let all = format!(
            "Winapp2 was not loaded: {long} · 3 rules of Winapp3 left out: a rule base before it \
             has rules of those names · Your own rules were not loaded: {long}"
        );
        harness.get_by_label(&all);
        harness.get_by_label("852 rules · 7 Oct 2025");
        assert_eq!(harness.query_all_by_label("Rule updates").count(), 1);
        assert!(title.top() >= 20.0, "{title:?}");
        assert!(about.bottom() <= least.y - 20.0, "{about:?}");
    }

    #[test]
    fn checking_for_app_updates_hides_the_check_action_until_completion() {
        let phase = Phase::Checking(crate::job::Job::start(
            eframe::egui::Context::default(),
            || Ok(None),
        ));
        let draw = |ui: &mut Ui, phase: &mut Phase| {
            application(ui, Some((phase, false)));
        };
        let mut view = Harness::builder()
            .with_size(Vec2::new(WIDTH - 42.0, 100.0))
            .build_ui_state(themed(draw), phase);
        view.run();
        assert!(
            painted_whole(&view)
                .iter()
                .any(|text| text == "Checking GitHub")
        );
        assert!(view.query_by_label("Check app").is_none());
        *view.state_mut() = Phase::Current;
        view.run();
        view.get_by_label("Check app");
        assert!(view.query_by_label("Checking GitHub").is_none());
    }

    #[test]
    fn downloading_displays_the_reported_percentage_and_track_in_every_language() {
        use crate::locale::{self, Language};

        let phase = Phase::Downloading {
            job: crate::job::Job::start(eframe::egui::Context::default(), || Ok(Box::default())),
            progress: std::sync::mpsc::channel().1,
            percent: 57,
        };
        let draw = |ui: &mut Ui, phase: &mut Phase| {
            application(ui, Some((phase, false)));
        };
        let mut view = Harness::builder()
            .with_size(Vec2::new(WIDTH - 42.0, 100.0))
            .build_ui_state(themed(draw), phase);
        view.run();
        for language in Language::ALL {
            crate::theme::select_language(&view.ctx, language, false);
            view.run_steps(2);
            let label = locale::message("Downloading Desilt · {}%", &[&57]);
            assert!(painted_whole(&view).contains(&label));
            let track = view.get_by_role(Role::ProgressIndicator);
            assert_eq!(track.accesskit_node().numeric_value(), Some(57.0));
            assert!(
                track.rect().width() >= 140.0 && (track.rect().height() - 12.0).abs() < 0.1,
                "{language:?}"
            );
            assert!(view.get_by_label(&label).rect().right() < track.rect().left());
        }
        locale::set(Language::English);
    }

    #[test]
    fn installed_footer_keeps_the_version_and_install_action_legible_in_every_language() {
        use crate::locale::{self, Language, tr};

        let phase = Phase::Ready(Box::new(velopack::VelopackAsset {
            Version: "0.2.0".to_owned(),
            ..Default::default()
        }));
        let draw = |ui: &mut Ui, phase: &mut Phase| {
            application(ui, Some((phase, true)));
        };
        let mut view = Harness::builder()
            .with_size(Vec2::new(WIDTH - 42.0, 100.0))
            .build_ui_state(themed(draw), phase);
        for language in Language::ALL {
            crate::theme::select_language(&view.ctx, language, false);
            view.run_steps(2);
            let painted = painted_whole(&view);
            let version = locale::message("Desilt {} ready", &[&"0.2.0"]);
            for label in [
                version.as_str(),
                tr("Restart & install"),
                tr("Auto-update"),
                tr("Check at start and install on exit"),
            ] {
                assert!(
                    painted.iter().any(|shown| shown == label),
                    "{language:?} {label}: {painted:?}"
                );
            }
        }
        locale::set(Language::English);
    }

    #[test]
    fn navigation_buttons_fit_above_the_scroll_and_open_in_keyboard_order() {
        use crate::library::Page;

        let mut stand = asking(Told::Nothing);
        stand.bases.push(held(Base::Developer, Standing::Off));
        let size = Vec2::new(760.0, 420.0 - crate::chrome::BAR_HEIGHT);
        let mut view = window_of(stand, size);
        let frame = view
            .ctx
            .memory(|memory| memory.area_rect(eframe::egui::Id::unique("dialog")))
            .unwrap();
        assert!(frame.top() > 0.0 && frame.bottom() < size.y, "{frame:?}");
        let mut right = frame.left();
        for label in ["Preferences", "Browse rules", "History"] {
            view.key_press(Key::Tab);
            view.run_steps(2);
            let button = view.get_by_role_and_label(Role::Button, label);
            assert!(button.is_focused(), "{label}");
            let rect = button.rect();
            assert!(rect.width() >= 180.0 && rect.height() >= 32.0);
            assert!(rect.left() > right && rect.right() < frame.right());
            right = rect.right();
        }
        view.key_press(Key::Enter);
        view.run();
        assert_eq!(view.state().asked, [Asked::Manage(Page::History)]);
    }

    #[test]
    fn row_below_the_fold_of_a_low_window_is_scrolled_to_and_takes_its_press() {
        let mut all = asking(Told::Current);
        all.bases.push(held(Base::Developer, Standing::Off));
        let least = Vec2::new(760.0, 420.0 - crate::chrome::BAR_HEIGHT);
        let mut harness = window_of(all, least);
        let about = harness.get_by_label("About Desilt").rect();

        let hidden = harness.get_by_label("Change").rect();
        harness.get_by_label("Change").scroll_to_me();
        harness.run();
        let shown = harness.get_by_label("Change").rect();
        harness.get_by_label("Change").click();
        harness.run();

        assert!(
            hidden.bottom() > about.top(),
            "{hidden:?} is in sight without a scroll"
        );
        assert!(shown.bottom() < about.top(), "{shown:?}");
        assert_eq!(harness.state().asked, [Asked::Logs]);
        assert_eq!(harness.get_by_label("About Desilt").rect(), about);
    }
}
