//! What the user sets and the window keeps: its look, the rule bases in use, the own rules, the
//! folder for logs.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use desilt_core::base::Base;
use desilt_core::rule::Rule;
use eframe::egui;
use rfd::FileDialog;

use super::{App, Dialog, Picks, State};
use crate::clean::{self, Report};
use crate::prefs::Asked;
use crate::program::Action;
use crate::settings::{LastClean, Look, OffsetAt, Settings};
use crate::source::{self, Held, Loaded, Own, Standing, Wanted};

impl App {
    /// The settings of an earlier run, the file they are kept in, and what tells how far the
    /// clock of the user was from UTC. A folder for logs that was chosen then is the one used.
    pub fn with_settings(
        mut self,
        settings: Settings,
        kept: Option<PathBuf>,
        offset_at: OffsetAt,
    ) -> Self {
        if let Some(logs) = &settings.logs {
            self.journals = Ok(logs.clone());
        }
        (self.settings, self.kept, self.offset_at) = (settings, kept, offset_at);
        self
    }

    pub fn with_picks(mut self, picks: Picks) -> Self {
        self.picks = Some(picks);
        self
    }

    /// The rules of the program that are among the rules of this window already.
    pub fn with_built_in(mut self, built_in: Vec<Rule>) -> Self {
        self.built_in = built_in;
        self
    }

    /// The rule bases the rules of this window were read from. A window that was given no rule
    /// says why.
    pub fn with_bases(mut self, bases: Vec<Held>) -> Self {
        if self.rules.is_empty() {
            self.state = State::NoRules(source::missing_rules(&bases));
        }
        self.bases = bases;
        self
    }

    /// The file of the user's own rules that was laid over the rules of this window.
    pub fn with_own(mut self, own: Option<Own>) -> Self {
        self.own = own;
        self
    }

    pub fn look(&self) -> Look {
        self.settings.look
    }

    /// The day of the last clean run and the size of the files it deleted.
    pub(super) fn last_clean(&self) -> Option<(String, u64)> {
        let last = self.settings.last_clean?;
        Some((last.day(self.offset_at)?, last.bytes))
    }

    /// A scan and a clean run are not to be changed under, and one dialog is open at a time.
    pub(super) fn can_open_settings(&self) -> bool {
        let is_busy = matches!(self.state, State::Scanning { .. } | State::Cleaning { .. });
        !is_busy && self.dialog.is_none()
    }

    pub(super) fn open_settings(&mut self) {
        self.dialog = Some(Dialog::Settings {
            is_new: true,
            details: None,
        });
    }

    pub(super) fn answer_settings(&mut self, asked: Asked, context: &egui::Context) {
        match asked {
            Asked::Manage(page) => {
                let library = crate::library::Library::new(page, self, context);
                self.dialog = Some(Dialog::Library(Box::new(library)));
            }
            Asked::Look(look) => {
                self.settings.look = look;
                context.set_theme(look.preference());
                self.keep();
            }
            Asked::Turn(base, is_on) => {
                self.settings.bases.set(base, is_on);
                self.reload();
            }
            Asked::OwnRules => self.choose_own_rules(),
            Asked::NoOwnRules => self.lay_own_rules(None),
            Asked::Logs => self.choose_logs(),
            Asked::About => self.dialog = Some(Dialog::About { is_new: true }),
            Asked::Details(details) => {
                self.dialog = Some(Dialog::Settings {
                    is_new: true,
                    details,
                });
            }
            Asked::Updates(updates) => {
                self.settings.updates = updates;
                self.keep();
            }
            Asked::AutoUpdate(enabled) => {
                self.settings.auto_update = enabled;
                self.keep();
                if enabled && let Some(program) = &mut self.program {
                    program.start_auto(context);
                }
            }
            Asked::Program(action) => {
                if let Some(program) = &mut self.program {
                    match action {
                        Action::Check => program.check(context),
                        Action::Download => program.download(context),
                        Action::Restart => {
                            if !matches!(
                                self.state,
                                State::Scanning { .. } | State::Cleaning { .. }
                            ) && program.install(true)
                            {
                                self.quit(context);
                            }
                        }
                    }
                }
            }
            Asked::Tray(is_on) => {
                self.settings.tray = is_on;
                self.settle_in_tray();
                self.keep();
            }
            Asked::Page(base) => self.open_page(base),
            Asked::CheckAll => {
                let at_hand = |held: &Held| !matches!(held.standing, Standing::Absent);
                self.ask_about(at_hand, context);
            }
            Asked::Update(base) => self.start_update(base, context),
            Asked::OpenLogs => self.open_logs(),
            Asked::Close => self.dialog = None,
        }
    }

    /// Shows the page of the rule base at its authors' with the program that opens things.
    fn open_page(&mut self, base: Base) {
        if let (Some(opener), Some(page)) = (self.opener, desilt_update::page(base)) {
            self.open_error = clean::open_error(Some(opener), page);
        }
    }

    /// Shows the folder of the logs, made first when no clean run has written one yet. What
    /// cannot be made is not opened, as it may be a file, and the settings say why.
    fn open_logs(&mut self) {
        if let (Ok(folder), Some(opener)) = (&self.journals, self.opener) {
            let made = fs::create_dir_all(folder).and_then(|()| clean::open_with(opener, folder));
            self.unopened = made.err().map(|why| why.to_string());
        }
    }

    /// The rule base as the window has it.
    pub(super) fn held(&self, base: Base) -> Option<&Held> {
        self.bases.iter().find(|held| held.base == base)
    }

    /// From now on the base is read from `file`, and it is on.
    pub(super) fn take(&mut self, base: Base, file: &Path) {
        for held in self.bases.iter_mut().filter(|held| held.base == base) {
            held.file = Some(file.to_owned());
        }
        self.settings.bases.set(base, true);
        self.reload();
    }

    /// Reads the rule bases anew as the settings have them, under the own rules in effect, which
    /// the command line may have named and the settings not.
    fn reload(&mut self) {
        let own = self.own.as_ref().map(|own| own.path.clone());
        self.read(own.as_deref());
    }

    fn read(&mut self, own: Option<&Path>) {
        let is_on = self.settings.bases;
        let wanted = self.bases.iter().map(|held| Wanted {
            base: held.base,
            file: held.file.clone(),
            is_on: is_on.has(held.base),
        });
        let loaded = source::load_with_built_in(wanted, own, &self.built_in);
        self.install(loaded);
    }

    /// Asks for a file of own rules and lays it over the rule bases.
    fn choose_own_rules(&mut self) {
        let dialog = FileDialog::new().set_title(crate::locale::tr("Own rules"));
        let dialog = dialog.add_filter("INI / CleanerML", &["ini", "xml"]);
        if let Some(file) = self.picks.and_then(|picks| (picks.file)(dialog)) {
            self.lay_own_rules(Some(file));
        }
    }

    /// Reads the rule bases again with `own` laid over them, or with nothing.
    fn lay_own_rules(&mut self, own: Option<PathBuf>) {
        self.settings.own_rules = own;
        let own = self.settings.own_rules.clone();
        self.read(own.as_deref());
    }

    /// What a scan with the rules of before found is freed off the thread that draws. A window
    /// that is left with no rule says why.
    fn install(&mut self, loaded: Loaded) {
        let Loaded { rules, bases, own } = loaded;
        let state = if rules.is_empty() {
            State::NoRules(source::missing_rules(&bases))
        } else {
            State::Idle
        };
        self.rules = rules.into();
        (self.bases, self.own) = (bases, own);
        let shown_before = std::mem::replace(&mut self.state, state);
        thread::spawn(move || drop(shown_before));
        self.keep();
    }

    fn choose_logs(&mut self) {
        let dialog = FileDialog::new().set_title("Choose a folder for the logs");
        if let Some(folder) = self.picks.and_then(|picks| (picks.folder)(dialog)) {
            self.settings.logs = Some(folder.clone());
            self.journals = Ok(folder);
            self.unopened = None;
            self.keep();
        }
    }

    /// A clean run that deleted something is the last one the idle screen tells of.
    pub(super) fn note_clean(&mut self, report: &Report, now: SystemTime) {
        if report.done.quarantine {
            return;
        }
        if report.done.files > 0 {
            let since_1970 = now.duration_since(UNIX_EPOCH).unwrap_or_default();
            self.settings.last_clean = Some(LastClean {
                ended: since_1970.as_secs(),
                bytes: report.done.bytes,
            });
            self.keep();
        }
    }

    /// Settings that cannot be written are still the settings of this run.
    pub(super) fn keep(&mut self) {
        if let Some(file) = &self.kept {
            self.save_error = self.settings.save(file).err().map(|error| {
                crate::locale::message(
                    "Could not save settings to {} · {}",
                    &[&file.display(), &error],
                )
            });
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;
    use std::fmt::Write as _;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use desilt_core::environment::Environment;
    use desilt_core::rule::Origin;
    use eframe::egui::accesskit::Role;
    use eframe::egui::{Key, Rect, Theme};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use rstest::rstest;
    use tempfile::TempDir;

    use super::super::tests::{is_done, two_files, two_files_of_a_base, window};
    use super::*;
    use crate::clean::Step;
    use crate::settings;
    use crate::source::Standing;
    use crate::testing::{outlined, painted_whole, run_until};
    use crate::theme::Palette;

    thread_local! {
        /// What the stand-ins of the system dialogs answer with.
        static PICKED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    fn picked(_: FileDialog) -> Option<PathBuf> {
        PICKED.with_borrow(Clone::clone)
    }

    fn pick(path: Option<&Path>) {
        PICKED.set(path.map(Path::to_owned));
    }

    const STAND_INS: Picks = Picks {
        file: picked,
        folder: picked,
    };

    /// A window over two junk files and a cookie, whose rule base is read from a file and which
    /// keeps its settings in `folder`.
    fn kept_in(folder: &Path) -> (TempDir, Harness<'static, App>) {
        let (directory, loaded) = two_files_of_a_base();
        let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
        let kept = Some(folder.join("settings.txt"));
        let app = app.with_settings(Settings::default(), kept, settings::utc);
        let mut harness = window(app.with_picks(STAND_INS));
        harness.run();
        (directory, harness)
    }

    /// Presses `Close` of the dialog, which is drawn after the one of the bar.
    fn close(harness: &mut Harness<'static, App>) {
        let buttons: Vec<_> = harness.query_all_by_label("Close").collect();
        buttons[1].click();
    }

    fn kept(folder: &Path) -> String {
        fs::read_to_string(folder.join("settings.txt")).unwrap_or_default()
    }

    fn turn(harness: &mut Harness<'static, App>, switch: &str) {
        harness
            .get_by_role_and_label(Role::CheckBox, switch)
            .click();
        harness.run();
    }

    fn told(app: &App) -> Vec<(String, Origin)> {
        let rules = app.rules.expanded().iter();
        rules.map(|rule| (rule.name.clone(), rule.origin)).collect()
    }

    fn rule(name: &str, origin: Origin) -> (String, Origin) {
        (name.to_owned(), origin)
    }

    const OF_THE_BASE: Origin = Origin::Base(Base::Winapp2);

    /// The rules of the base of `kept_in`, with `second` where `Program Caches` stands.
    fn base_with(second: (String, Origin)) -> Vec<(String, Origin)> {
        let rest = ["Empty", "Refused"].map(|name| rule(name, OF_THE_BASE));
        let first = rule("Program Cookies", OF_THE_BASE);
        [vec![first, second], rest.to_vec()].concat()
    }

    #[test]
    fn idle_footer_fits_each_language_and_manage_is_reachable_from_scan() {
        use crate::locale::{self, Language, tr};
        let (_directory, rules) = two_files();
        let mut app = App::new(rules, Environment::default(), None);
        app.settings.last_clean = Some(LastClean {
            ended: 1_791_244_801,
            bytes: 108_984_795_136,
        });
        let mut view = super::super::tests::sized(app, egui::vec2(760.0, 420.0));
        for language in Language::ALL {
            view.state_mut().settings.preferences.language = language;
            view.run_steps(3);
            let painted = painted_whole(&view);
            let (day, size) = view.state().last_clean().unwrap();
            let cleanup = format!(
                "{} · {day} · {}",
                tr("Last cleanup"),
                crate::text::format_size(size)
            );
            let count = crate::text::counted(view.state().rules.len(), "rule");
            for text in [&*cleanup, &*count, tr("Manage"), tr("Scan")] {
                assert!(
                    painted.iter().any(|label| label == text),
                    "{language:?} {text}: {painted:?}"
                );
            }
        }
        view.state_mut().settings.preferences.language = Language::English;
        view.run();
        assert_eq!(locale::current(), Language::English);
        view.get_by_label("Scan").focus();
        view.run();
        view.key_press(Key::Tab);
        view.run();
        assert!(
            view.get_by_role_and_label(Role::Link, "Manage")
                .is_focused()
        );
        view.key_press(Key::Enter);
        view.run();
        view.get_by_label("Own rules");
    }

    #[test]
    fn idle_screen_shows_the_rule_count_and_manage_opens_settings() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        harness.state_mut().settings.last_clean = Some(LastClean {
            ended: 1_791_244_801,
            bytes: 2 * 1024 * 1024,
        });
        harness.run();
        let footer = ["Last cleanup · 6 Oct 2026 · 2.0 MiB", "4 rules", "Manage"];
        let before = painted_whole(&harness);
        assert!(
            footer
                .iter()
                .all(|text| before.iter().any(|label| label == text))
        );
        harness.get_by_role_and_label(Role::Link, "Manage").click();
        run_until(&mut harness, |app| app.dialog.is_some());
        let opened = crate::testing::painted(&harness);
        assert!(
            !opened.iter().any(|label| footer.contains(&label.as_str())),
            "{opened:?}"
        );
        harness.run();
        harness.get_by_label("Own rules");
        assert!(harness.query_by_label("Manage").is_none());
        close(&mut harness);
        harness.run();
        harness.get_by_label("4 rules");
        harness.get_by_role_and_label(Role::Link, "Manage");
    }

    #[rstest]
    #[case::none(&[], "0 rules")]
    #[case::the_program_and_own(
        &[Origin::BuiltIn, Origin::OwnOverBase, Origin::BuiltIn],
        "3 rules"
    )]
    #[case::every_source(
        &[Origin::Own, Origin::Base(Base::Developer), Origin::BuiltIn, Origin::Base(Base::Winapp2)],
        "4 rules"
    )]
    fn idle_screen_counts_rules_without_listing_sources(
        #[case] origins: &[Origin],
        #[case] said: &str,
    ) {
        let (_directory, rules) = two_files();
        let rules = rules.into_iter().cycle().zip(origins);
        let rules = rules.map(|(rule, &origin)| Rule { origin, ..rule });
        let harness = window(App::new(
            rules.collect::<Vec<_>>(),
            Environment::default(),
            None,
        ));

        harness.get_by_label(said);
        assert!(harness.query_by_label_contains(" from ").is_none());
        assert!(harness.query_by_label_contains("Last cleanup").is_none());
    }

    #[test]
    fn settings_opened_by_the_pointer_outline_their_focus_only_once_tab_moves_it() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        let accent = Palette::of(harness.ctx.theme()).accent;

        harness.get_by_label("Settings").click();
        harness.run();
        let focused = harness
            .query_all_by_label("Close")
            .any(|close| close.is_focused());
        let at_open = outlined(&harness, accent);
        harness.key_press(Key::Tab);
        harness.run();
        let controls = [Role::Button, Role::RadioButton, Role::CheckBox, Role::Link];
        let controls = controls
            .into_iter()
            .flat_map(|role| harness.get_all_by_role(role));
        let tabbed_to: Vec<_> = controls.filter(egui_kittest::Node::is_focused).collect();
        let tabbed_to: Vec<_> = tabbed_to.iter().map(egui_kittest::Node::rect).collect();

        assert!(focused && at_open.is_empty(), "{at_open:?}");
        let rings = outlined(&harness, accent);
        let is_ringed =
            |control: &Rect| rings.contains(control) || rings.contains(&control.expand(2.0));
        assert!(
            tabbed_to.len() == 1 && is_ringed(&tabbed_to[0]),
            "{tabbed_to:?} {rings:?}"
        );
    }

    #[test]
    fn look_chosen_in_the_settings_is_put_on_and_kept() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());

        harness.get_by_label("Settings").click();
        harness.run();
        let is_open = harness.query_by_label("Own rules").is_some();
        let asks = ["Rule updates", "Check now", "Download"];
        let cannot_ask = asks.map(|label| harness.query_by_label(label).is_none());
        harness
            .get_by_role_and_label(Role::RadioButton, "Dark")
            .click();
        harness.run();
        let dark = (harness.ctx.theme(), kept(folder.path()));
        harness
            .get_by_role_and_label(Role::RadioButton, "Light")
            .click();
        harness.run();

        assert!(is_open);
        assert_eq!(cannot_ask, [true; 3]);
        assert_eq!(dark, (Theme::Dark, "look=Dark\n".to_owned()));
        assert_eq!(harness.ctx.theme(), Theme::Light);
        assert_eq!(harness.state().look(), Look::Light);
        assert_eq!(kept(folder.path()), "look=Light\n");
    }

    #[test]
    fn skipped_rules_have_one_link_and_show_every_reason_only_on_request() {
        let folder = TempDir::new().unwrap();
        let (files, mut harness) = kept_in(folder.path());
        let file = files.path().join("Winapp2.ini");
        let valid = fs::read_to_string(&file).unwrap();
        let invalid = r"[Music *]
FileKey1=%LocalAppData%\LongPath\*Cache*|RECURSE
FileKey2=%LocalAppData\Cache|*.log
[Other *]
FileKey1=C:\Folder
DetectFile=C:\Path|bad
FileKey2=C:\Logs|*.txt|MISSPELLED
";
        fs::write(file, format!("{invalid}{valid}")).unwrap();
        harness.state_mut().reload();
        harness.get_by_label("Settings").click();
        harness.run();
        let skipped = "2 skipped";
        let link = harness.get_by_role_and_label(Role::Link, skipped);
        assert!(painted_whole(&harness).iter().any(|text| text == skipped));
        assert!(harness.query_by_label_contains("LongPath").is_none());
        assert!(harness.query_by_label("Music").is_none());
        link.click();
        harness.run();

        harness.get_by_label("Winapp2 · 2 rules skipped");
        assert_eq!(harness.query_all_by_label("Music").count(), 1);
        for line in [
            "Line 2 · FileKey1 · Missing file mask before RECURSE",
            "Line 3 · FileKey2 · Unmatched % sign in the path",
            "Line 5 · FileKey1 · Expected a folder followed by a file mask",
            "Line 6 · DetectFile · Invalid character in the path",
            "Line 7 · FileKey2 · the flag is neither `RECURSE` nor `REMOVESELF`",
        ] {
            assert!(
                painted_whole(&harness).iter().any(|text| text == line),
                "{line}"
            );
        }
        let back = harness.get_by_label("Back to settings");
        assert!(back.is_focused());
        back.click();
        harness.run();
        harness.get_by_label(skipped).click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        harness.get_by_label(skipped);
        assert!(harness.query_by_label("Music").is_none());
        turn(&mut harness, "Use Winapp2");
        assert!(harness.query_by_label(skipped).is_none());
    }

    #[test]
    fn skipped_rules_scroll_by_keyboard_in_a_small_window() {
        let folder = TempDir::new().unwrap();
        let (files, mut harness) = kept_in(folder.path());
        let file = files.path().join("Winapp2.ini");
        let mut source = fs::read_to_string(&file).unwrap();
        for number in 1..=6 {
            writeln!(source, "\n[Example {number}]\nBogus=1").unwrap();
        }
        fs::write(file, source).unwrap();
        harness.state_mut().reload();
        harness.set_size(egui::vec2(760.0, 420.0));
        harness.run();
        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("6 skipped").click();
        harness.run();

        let visible = |harness: &Harness<'_, App>, name: &str| {
            painted_whole(harness).iter().any(|text| text == name)
        };
        assert!(visible(&harness, "Example 1") && !visible(&harness, "Example 6"));
        harness.key_press(Key::PageDown);
        harness.run();
        assert!(visible(&harness, "Example 6") && !visible(&harness, "Example 1"));
        harness.key_press(Key::PageUp);
        harness.run();
        assert!(visible(&harness, "Example 1"));
        assert!(harness.get_by_label("Back to settings").is_focused());
    }

    #[test]
    fn a_line_outside_a_rule_is_an_issue_without_an_invented_skipped_rule() {
        let folder = TempDir::new().unwrap();
        let (files, mut harness) = kept_in(folder.path());
        let file = files.path().join("Winapp2.ini");
        let valid = fs::read_to_string(&file).unwrap();
        fs::write(file, format!("Bogus=1\n{valid}")).unwrap();
        harness.state_mut().reload();
        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("1 issue").click();
        harness.run();
        harness.get_by_label("Winapp2 · 1 issue");
        harness.get_by_label("Outside a rule");
        harness.get_by_label_contains("before the first entry header");
        close(&mut harness);
        harness.run();
        assert!(harness.state().dialog.is_none());
    }

    #[test]
    fn rule_base_turned_on_or_off_in_the_settings_changes_the_rules_and_is_kept() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        let further = folder.path().join("Winapp3-251007.ini");
        let entry = "[Further Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Further|*\n";
        fs::write(&further, format!("; Version: 251007\n\n{entry}")).unwrap();
        harness.state_mut().bases[1].file = Some(further);
        harness.state_mut().reload();
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);

        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("4 rules · 15 Sep 2026");
        harness.get_by_label("Off · 7 Oct 2025");
        turn(&mut harness, "Use Winapp3");
        let with_both = (told(harness.state()), kept(folder.path()));
        let is_idle = matches!(harness.state().state, State::Idle);
        harness.get_by_label("1 rule · 7 Oct 2025");
        turn(&mut harness, "Use Winapp2");
        let with_the_further = (told(harness.state()), kept(folder.path()));
        harness.get_by_label("Off · 15 Sep 2026");
        turn(&mut harness, "Use Winapp3");
        let with_none = harness.state().rules.len();
        close(&mut harness);
        harness.run();
        harness.get_by_label("No rules loaded");
        let hint = harness.get_by_label("Enable a rule base to start scanning");
        assert!(hint.rect().bottom() < harness.get_by_label("Open settings").rect().top());
        assert!(
            harness
                .query_by_label("Check the rule bases in Settings")
                .is_none()
        );
        harness.get_by_label("Open settings").click();
        harness.run();
        turn(&mut harness, "Use Winapp2");

        let further = rule("Further Caches", Origin::Base(Base::Winapp3));
        let both = [
            base_with(rule("Program Caches", OF_THE_BASE)),
            vec![further.clone()],
        ]
        .concat();
        let [first, second, _] = Base::DESKTOP.map(|base| base.name().to_ascii_lowercase());
        assert_eq!(with_both, (both, format!("look=System\n{second}=On\n")));
        assert!(is_idle);
        let kept_then = format!("look=System\n{first}=Off\n{second}=On\n");
        assert_eq!(with_the_further, (vec![further], kept_then));
        assert_eq!(with_none, 0);
        assert_eq!(harness.state().rules.len(), 4);
        assert!(matches!(harness.state().state, State::Idle));
        assert_eq!(kept(folder.path()), "look=System\n");
    }

    #[test]
    fn folder_chosen_for_the_logs_is_where_the_next_clean_run_writes_and_is_kept() {
        let folder = TempDir::new().unwrap();
        let logs = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        let change = |harness: &mut Harness<'static, App>| {
            harness
                .get_by_role_and_label(Role::Button, "Change")
                .click();
            harness.run();
        };

        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("no folder was named for the log");
        pick(None);
        change(&mut harness);
        let after_nothing = harness.state().journals.clone();
        pick(Some(logs.path()));
        change(&mut harness);

        assert!(after_nothing.is_err());
        assert_eq!(harness.state().journals.as_deref(), Ok(logs.path()));
        assert!(
            harness
                .query_by_label(logs.path().to_str().unwrap())
                .is_none()
        );
        let expected = format!("look=System\nlogs={}\n", logs.path().display());
        assert_eq!(kept(folder.path()), expected);
        let dialog_close = harness.query_all_by_label("Close").nth(1).unwrap();
        let is_close_focused = dialog_close.is_focused();
        close(&mut harness);
        harness.run();
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);
        harness.get_by_label("Clean 2.0 KiB").click();
        harness.run();
        let is_cancel_focused = harness.get_by_label("Cancel").is_focused();
        harness.get_by_label("Delete permanently").click();
        run_until(&mut harness, |app| matches!(app.state, State::Cleaned(_)));

        assert!(is_close_focused && is_cancel_focused);
        let written: Vec<_> = fs::read_dir(logs.path()).unwrap().collect();
        assert_eq!(written.len(), 1);
        assert!(kept(folder.path()).contains("\nlast_clean="));
    }

    #[test]
    fn rule_of_the_program_stays_when_the_bases_are_read_again_and_never_stands_alone() {
        let folder = TempDir::new().unwrap();
        let (_directory, harness) = kept_in(folder.path());
        let mut of_the_program = Rule::new("Program Cookies");
        of_the_program.origin = Origin::BuiltIn;
        let mut app = harness.into_state().with_built_in(vec![of_the_program]);
        let origins = |app: &App| -> Vec<Origin> {
            app.rules
                .expanded()
                .iter()
                .map(|rule| rule.origin)
                .collect()
        };
        let context = egui::Context::default();

        app.reload();
        let read_again = origins(&app);
        app.answer_settings(Asked::Turn(Base::Winapp2, false), &context);

        let of_a_base = Origin::Base(Base::Winapp2);
        assert_eq!(
            read_again
                .iter()
                .filter(|origin| **origin == Origin::BuiltIn)
                .count(),
            1
        );
        assert_eq!(
            read_again
                .iter()
                .filter(|origin| **origin == of_a_base)
                .count(),
            read_again.len() - 1
        );
        assert_eq!(origins(&app), []);
        assert!(matches!(app.state, State::NoRules(_)));
    }

    #[test]
    fn about_is_reached_from_the_settings_and_closing_it_closes_the_dialog() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());

        let off = Held {
            base: Base::Winapp3,
            file: None,
            edition: Some("251007".parse().unwrap()),
            standing: Standing::Off,
        };
        harness.state_mut().bases[1] = off;
        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("About Desilt").click();
        harness.run();
        let about = harness.query_by_label(crate::about::DESCRIPTION).is_some();
        let edition = harness.get_by_label("15 Sep 2026").rect();
        let base = harness.get_by_label("Winapp2").rect();
        assert!((edition.center().y - base.center().y).abs() < 0.5);
        assert!(harness.query_by_label("Winapp3").is_none());
        let settings_behind = harness.query_by_label("Own rules").is_some();
        close(&mut harness);
        harness.run();

        assert!(about && !settings_behind);
        assert!(harness.query_by_label(crate::about::DESCRIPTION).is_none());
        assert!(harness.state().dialog.is_none());
        harness.get_by_label("Scan");
    }

    #[test]
    fn settings_cannot_be_opened_during_a_scan_or_over_another_dialog() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());

        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("About Desilt").click();
        harness.run();
        harness.get_by_label("Settings").click();
        harness.run();
        let over_about = harness.query_by_label(crate::about::DESCRIPTION).is_some();
        close(&mut harness);
        harness.run();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        harness
            .state_mut()
            .start(egui::Context::default(), stop, move || {
                released.recv().ok();
                super::super::Outcome {
                    scanned: Vec::new(),
                    unexamined: Vec::new(),
                }
            });
        harness.run_steps(3);
        harness.get_by_label("Settings").click();
        harness.run_steps(3);

        assert!(over_about);
        assert!(harness.query_by_label("Own rules").is_none());
        assert!(!harness.state().can_open_settings());
        release.send(()).unwrap();
        run_until(&mut harness, is_done);
    }

    #[test]
    fn window_without_rules_opens_its_settings_and_scans_with_the_own_rules_it_is_given_there() {
        let folder = TempDir::new().unwrap();
        let root = folder.path().to_str().unwrap();
        let app = App::new(
            Vec::new(),
            Environment::default().with("Root", [root]),
            None,
        );
        let absent = [Base::Winapp2, Base::Winapp3]
            .map(|base| Held {
                base,
                file: None,
                edition: None,
                standing: Standing::Absent,
            })
            .into();
        let mut harness = window(app.with_bases(absent).with_picks(STAND_INS));
        harness.run();
        // A rule that names a variable finds its file only with the environment the window was given.
        let source = "[Rooted *]\nDetectFile=%Root%\nFileKey1=%Root%\\Cache|*.tmp\n";
        let rooted = folder.path().join("rooted.ini");
        fs::write(&rooted, source).unwrap();
        fs::create_dir(folder.path().join("Cache")).unwrap();
        fs::write(folder.path().join("Cache").join("a.tmp"), "junk").unwrap();

        let file = Path::new("rules").join("Winapp2.ini");
        harness.get_by_label(&format!(
            "Could not find `{}` (download Winapp2 in Settings or use --rules)",
            file.display()
        ));
        harness.get_by_label("Open settings").click();
        harness.run();
        let not_downloaded = harness.query_all_by_label("Not downloaded").count();
        pick(None);
        harness.get_by_label("Add").click();
        harness.run();
        let after_nothing = matches!(harness.state().state, State::NoRules(_));
        pick(Some(&rooted));
        harness.get_by_label("Add").click();
        harness.run();
        close(&mut harness);
        harness.run();
        let is_idle = harness.query_by_label("1 rule").is_some();
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);

        assert_eq!(not_downloaded, 2);
        assert!(after_nothing && is_idle);
        harness.get_by_label_contains("Found 1 file, 4 B in 1 rule");
        assert_eq!(told(harness.state()), [rule("Rooted", Origin::Own)]);
        assert_eq!(
            harness.state().settings.own_rules.as_deref(),
            Some(rooted.as_path())
        );
    }

    #[test]
    fn clean_run_that_deleted_something_is_told_on_the_idle_screen_of_the_next_run() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        let journal = PathBuf::from(r"C:\logs\clean.txt");
        let report = |files: usize| Report {
            done: Step {
                files,
                bytes: 2 * 1024 * 1024,
                ..Step::default()
            },
            journal: journal.clone(),
            was_stopped: false,
            trouble: None,
        };
        let moment = UNIX_EPOCH + Duration::from_secs(1_791_244_801);

        let before = harness.query_by_label_contains("Last cleanup").is_some();
        harness.state_mut().note_clean(&report(0), moment);
        let after_nothing = kept(folder.path());
        harness.state_mut().note_clean(&report(3), moment);
        harness.run();
        let again = Settings::load(&folder.path().join("settings.txt"));
        let west: OffsetAt = |_| Ok(time::UtcOffset::from_hms(-8, 0, 0).unwrap());
        let (_directory, rules) = two_files();
        let next = App::new(rules, Environment::default(), None);
        let next = window(next.with_settings(again, None, west));

        assert!(!before);
        assert_eq!(after_nothing, "");
        assert_eq!(
            kept(folder.path()),
            "look=System\nlast_clean=1791244801 2097152\n"
        );
        harness.get_by_label("Last cleanup · 6 Oct 2026 · 2.0 MiB");
        next.get_by_label("Last cleanup · 5 Oct 2026 · 2.0 MiB");
    }

    #[test]
    fn settings_show_a_write_error_until_a_change_is_saved() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("settings.txt");
        fs::create_dir(&path).unwrap();
        let (_files, mut harness) = kept_in(folder.path());
        harness.get_by_label("Settings").click();
        harness.run();
        let choose = |harness: &mut Harness<'_, App>, name: &str| {
            harness
                .get_by_role_and_label(Role::RadioButton, name)
                .click();
            harness.run();
        };
        choose(&mut harness, "Dark");
        let message = "Could not save settings";
        harness.get_by_label_contains(message);
        close(&mut harness);
        harness.run();
        harness.get_by_label_contains(message);
        fs::remove_dir(path).unwrap();
        harness.get_by_label("Settings").click();
        harness.run();
        choose(&mut harness, "Light");
        assert!(harness.query_by_label_contains(message).is_none());
        assert!(kept(folder.path()).contains("look=Light"));
    }

    #[test]
    fn folder_for_logs_of_an_earlier_run_is_used_and_a_window_that_keeps_nothing_still_works() {
        let (directory, loaded) = two_files_of_a_base();
        let logs = directory.path().join("Logs");
        let earlier = Settings {
            logs: Some(logs.clone()),
            look: Look::Dark,
            ..Settings::default()
        };
        let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
        let app = app.with_journals(Err("unset".to_owned()), "attrib");
        let mut harness = window(app.with_settings(earlier, None, settings::utc));
        harness.run();

        harness.get_by_label("Settings").click();
        harness.run();
        harness
            .get_by_role_and_label(Role::RadioButton, "Light")
            .click();
        harness.run();

        assert_eq!(harness.state().journals.as_deref(), Ok(logs.as_path()));
        assert_eq!(harness.state().look(), Look::Light);
        assert!(harness.query_by_label(logs.to_str().unwrap()).is_none());
        assert_eq!(harness.query_all_by_label("Not downloaded").count(), 1);
    }

    #[test]
    fn own_rules_chosen_in_the_settings_are_laid_over_the_rule_bases_kept_and_removed_again() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        let mine = folder.path().join("mine.ini");
        let entry = |name: &str| format!("[{name} *]\nDetectFile=C:\\\nFileKey1=C:\\{name}|*\n");
        fs::write(&mine, [entry("program caches"), entry("Mine")].join("\n")).unwrap();
        let press = |harness: &mut Harness<'static, App>, label: &str| {
            harness.get_by_label(label).click();
            harness.run();
        };

        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("Own rules");
        harness.get_by_label("None");
        pick(Some(&mine));
        press(&mut harness, "Add");
        let laid = told(harness.state());
        harness.get_by_label(&mine.display().to_string());
        harness.get_by_label("2 rules, 1 in place of others");
        let kept_then = kept(folder.path());
        turn(&mut harness, "Use Winapp2");
        let over_nothing = told(harness.state());
        harness.get_by_label("2 rules");
        turn(&mut harness, "Use Winapp2");
        press(&mut harness, "Remove");

        let over_the_base = base_with(rule("program caches", Origin::OwnOverBase));
        let expected = [over_the_base, vec![rule("Mine", Origin::Own)]].concat();
        assert_eq!(laid, expected);
        assert!(
            kept_then.contains(&format!("own_rules={}\n", mine.display())),
            "{kept_then}"
        );
        let alone = ["program caches", "Mine"].map(|name| rule(name, Origin::Own));
        assert_eq!(over_nothing, alone);
        let base = base_with(rule("Program Caches", OF_THE_BASE));
        assert_eq!(told(harness.state()), base);
        assert_eq!(kept(folder.path()), "look=System\n");
        harness.get_by_label("None");
        harness.get_by_label("Add");
    }

    #[test]
    fn own_rules_that_cannot_be_read_or_are_wrong_say_so_in_the_settings_and_on_the_idle_screen() {
        let folder = TempDir::new().unwrap();
        let (_directory, mut harness) = kept_in(folder.path());
        let wrong = folder.path().join("wrong.ini");
        fs::write(&wrong, "[Mine *]\nDetectFile=C:\\\nBogus=1\n").unwrap();
        let gone = folder.path().join("gone.ini");
        let press = |harness: &mut Harness<'static, App>, label: &str, place: usize| {
            let buttons: Vec<_> = harness
                .query_all_by_role_and_label(Role::Button, label)
                .collect();
            buttons[place].click();
            harness.run();
        };

        harness.get_by_label("Settings").click();
        harness.run();
        pick(Some(&wrong));
        press(&mut harness, "Add", 0);
        let wrong_told = "1 problem in your own rules, the first: line 3 [Mine]: key `Bogus` is \
                          not known";
        let wrong_shown = harness.query_all_by_label(wrong_told).count();
        harness.get_by_label("0 rules");
        pick(Some(&gone));
        press(&mut harness, "Change", 0);
        harness.get_by_label("Not loaded");
        let gone_told = "Your own rules were not loaded: cannot read";
        let gone_shown = harness.query_all_by_label_contains(gone_told).count();
        close(&mut harness);
        harness.run();

        assert_eq!(
            (wrong_shown, gone_shown),
            (2, 2),
            "in the dialog and behind it"
        );
        assert_eq!(harness.query_all_by_label_contains(gone_told).count(), 1);
        assert_eq!(harness.state().rules.len(), 4);
        assert_eq!(harness.state().settings.own_rules, Some(gone));
    }

    #[test]
    fn rule_base_whose_file_is_gone_says_so_and_the_others_still_give_their_rules() {
        let folder = TempDir::new().unwrap();
        let (directory, mut harness) = kept_in(folder.path());
        let file = directory.path().join("Winapp2.ini");
        let mine = folder.path().join("mine.ini");
        fs::write(&mine, "[Mine *]\nDetectFile=C:\\\nFileKey1=C:\\Mine|*\n").unwrap();

        harness.get_by_label("Settings").click();
        harness.run();
        fs::remove_file(&file).unwrap();
        pick(Some(&mine));
        harness.get_by_label("Add").click();
        harness.run();

        let why = source::LoadError::unread(file.clone(), &fs::read_to_string(&file).unwrap_err());
        harness.get_by_label(&format!("Winapp2 was not loaded: {why}"));
        assert_eq!(harness.state().bases[0].standing, Standing::Unread(why));
        assert_eq!(told(harness.state()), [rule("Mine", Origin::Own)]);
    }

    pub(in crate::app) fn recording_opener(folder: &Path) -> &'static str {
        #[cfg(windows)]
        let note = {
            let note = folder.join("note.cmd");
            let noting = ">>\"%~dp0opened.txt\" echo";
            let script = format!("@if exist \"%~1\\\" ({noting} folder %~1) else {noting} %~1\r\n");
            fs::write(&note, script).unwrap();
            note
        };
        #[cfg(unix)]
        let note = {
            let note = folder.join("note.sh");
            let script = r#"#!/bin/sh
prefix=
if [ -d "$1" ]; then prefix='folder '; fi
printf '%s%s\n' "$prefix" "$1" >> "$(dirname "$0")/opened.txt"
"#;
            fs::write(&note, script).unwrap();
            fs::set_permissions(&note, fs::Permissions::from_mode(0o700)).unwrap();
            note
        };
        note.to_str().unwrap().to_owned().leak()
    }

    #[rstest]
    #[case("Winapp3", "https://github.com/MoscaDotTo/Winapp2/tree/master/Winapp3")]
    #[case(
        "Developer",
        "https://github.com/Solganis/Desilt/blob/main/rules/README.md#developer-tools"
    )]
    fn name_of_a_rule_base_opens_its_page_with_the_program_that_opens_things(
        #[case] name: &str,
        #[case] page: &str,
    ) {
        let folder = TempDir::new().unwrap();
        let opener = recording_opener(folder.path());
        let (_directory, loaded) = two_files_of_a_base();
        let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
        let mut with_an_opener = window(app.with_journals(Err("unset".to_owned()), opener));
        let (_other, mut without) = kept_in(folder.path());

        for harness in [&mut with_an_opener, &mut without] {
            harness.state_mut().bases.push(Held {
                base: Base::Developer,
                file: None,
                edition: None,
                standing: Standing::Off,
            });
            harness.get_by_label("Settings").click();
            harness.run();
            harness.get_by_role_and_label(Role::Link, name).click();
            harness.run();
        }

        let noted = folder.path().join("opened.txt");
        let said = || fs::read_to_string(&noted).unwrap_or_default();
        let has_said = (0..400).any(|_| {
            std::thread::sleep(Duration::from_millis(25));
            !said().trim().is_empty()
        });
        assert!(has_said, "the program that opens things was not started");
        assert_eq!(said().trim(), page);
        for harness in [&with_an_opener, &without] {
            assert!(harness.query_by_label("Own rules").is_some());
        }
    }

    #[test]
    fn open_of_the_log_folder_makes_the_folder_and_opens_it_and_opens_nothing_it_cannot_make() {
        let folder = TempDir::new().unwrap();
        let opener = recording_opener(folder.path());
        let a_file = folder.path().join("journal");
        fs::write(&a_file, "").unwrap();
        let logs = folder.path().join("not yet").join("journal");
        let (_directory, loaded) = two_files_of_a_base();
        let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
        let app = app.with_journals(Ok(a_file.clone()), opener);
        let mut harness = window(app.with_picks(STAND_INS));
        let press = |harness: &mut Harness<'static, App>, name: &str| {
            harness.get_by_role_and_label(Role::Button, name).click();
            harness.run();
        };

        press(&mut harness, "Settings");
        press(&mut harness, "Open");
        let why = fs::create_dir_all(&a_file).unwrap_err();
        harness.get_by_label(&format!("Not opened: {why}"));
        pick(Some(&logs));
        press(&mut harness, "Change");
        let is_told_after_a_change = harness.query_by_label_contains("Not opened").is_some();
        press(&mut harness, "Open");

        let noted = folder.path().join("opened.txt");
        let said = || fs::read_to_string(&noted).unwrap_or_default();
        let has_said = (0..400).any(|_| {
            std::thread::sleep(Duration::from_millis(25));
            said().contains("folder")
        });
        assert!(has_said, "the program that opens things was not started");
        assert_eq!(said().trim(), format!("folder {}", logs.display()));
        assert!(!is_told_after_a_change);
    }

    #[test]
    fn open_of_the_log_folder_asked_of_a_window_without_a_program_that_opens_it_makes_nothing() {
        let folder = TempDir::new().unwrap();
        let logs = folder.path().join("journal");
        let mut app = App::new(Vec::new(), Environment::default(), None);
        app.journals = Ok(logs.clone());

        app.answer_settings(Asked::OpenLogs, &egui::Context::default());

        assert!(!logs.exists());
        assert_eq!(app.unopened, None);
    }

    #[test]
    fn own_rules_named_on_the_command_line_stay_in_effect_when_the_rule_bases_change() {
        let folder = TempDir::new().unwrap();
        let mine = folder.path().join("mine.ini");
        fs::write(&mine, "[Mine *]\nDetectFile=C:\\\nFileKey1=C:\\Mine|*\n").unwrap();
        let (_directory, loaded) = two_files_of_a_base();
        let wanted = loaded.bases.iter().map(|held| Wanted {
            base: held.base,
            file: held.file.clone(),
            is_on: true,
        });
        let loaded = source::load(wanted.collect::<Vec<_>>(), Some(&mine));
        let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
        let kept_in = Some(folder.path().join("settings.txt"));
        let app = app.with_settings(Settings::default(), kept_in, settings::utc);
        let mut harness = window(app.with_own(loaded.own).with_picks(STAND_INS));
        harness.run();

        harness.get_by_label("Settings").click();
        harness.run();
        turn(&mut harness, "Use Winapp2");

        let app = harness.state();
        assert_eq!(told(app), [rule("Mine", Origin::Own)]);
        assert_eq!(
            app.own.as_ref().map(|own| own.path.as_path()),
            Some(mine.as_path())
        );
        assert_eq!(app.settings.own_rules, None);
        let key = Base::DESKTOP[0].name().to_ascii_lowercase();
        assert_eq!(kept(folder.path()), format!("look=System\n{key}=Off\n"));
    }
}
