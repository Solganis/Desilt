//! The window: a scan that can be stopped, what it found, and a clean run of what is ticked.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::mem;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

use desilt_core::base::Base;
use desilt_core::environment::Environment;
use desilt_core::registry::SystemRegistry;
use desilt_core::reviewed;
use desilt_core::rule::Rule;
use desilt_core::scan::{Progress as Scanning, Scanner};
use eframe::egui::{self, Ui};
use rfd::FileDialog;

use crate::chrome::Edges;
use crate::clean::{Progress, Report, Trouble};
use crate::confirm::Confirm;
use crate::job::{Job, Poll};
#[cfg(windows)]
use crate::placement::Window;
use crate::program::Program;
use crate::rules::{Found, Scanned};
use crate::settings::{self, OffsetAt, Settings};
use crate::smoke::Smoke;
use crate::source::{Catalog, Held, Own, Standing};
use crate::update::Remote;
use tray::Presence;
use updates::{News, Taking};

mod auto_selection;
mod cleaning;
#[cfg(unix)]
mod geometry;
mod keys;
mod layout;
pub(crate) mod library;
mod options;
#[cfg(test)]
mod program_checks;
mod tray;
mod updates;
#[cfg(windows)]
mod window;

pub const TITLE: &str = "Desilt";

#[derive(Debug)]
struct Outcome {
    scanned: Vec<Scanned>,
    unexamined: Vec<PathBuf>,
}

#[derive(Debug)]
enum State {
    /// With the reason there are no rules to scan with.
    NoRules(crate::source::MissingRules),
    Idle,
    Scanning {
        job: Job<Option<Found>>,
        stop: Arc<AtomicBool>,
        /// How far the scan says it has come.
        seen: Arc<Scanning>,
    },
    Stopped,
    Done(Found),
    /// The worker ended without a result.
    Failed,
    Cleaning {
        job: Job<Report>,
        progress: Arc<Progress>,
        stop: Arc<AtomicBool>,
        journal: PathBuf,
        /// How many rules the run cleans.
        rules: usize,
    },
    Cleaned(Report),
}

impl State {
    fn results(&self) -> Option<&Found> {
        match self {
            Self::Done(found) => Some(found),
            _ => None,
        }
    }
}

/// The dialog that is open over the window.
#[derive(Debug)]
enum Dialog {
    Confirm(Confirm),
    AutoSelection { is_new: bool },
    Protected(crate::rules::Protected),
    Library(Box<crate::library::Library>),
    Settings { is_new: bool, details: Option<Base> },
    About { is_new: bool },
    Update { is_new: bool, taking: Taking },
}

/// What asks the user for a file and for a folder. Each gets the dialog to show.
#[derive(Debug, Clone, Copy)]
pub struct Picks {
    pub file: fn(FileDialog) -> Option<PathBuf>,
    pub folder: fn(FileDialog) -> Option<PathBuf>,
}

#[derive(Debug)]
pub struct App {
    rules: Arc<Catalog>,
    /// Every rule base the program knows, with the file of it at hand and what came of
    /// reading it.
    bases: Vec<Held>,
    /// The file of the user's own rules that was laid over the rules, when one is set.
    own: Option<Own>,
    environment: Environment,
    state: State,
    dialog: Option<Dialog>,
    /// The window was asked to close while a clean run went and closes when the run is over.
    closes_when_cleaned: bool,
    /// Where the journals of clean runs go, or why there is no such place.
    journals: Result<PathBuf, String>,
    /// The program a journal or a page is opened with.
    opener: Option<&'static str>,
    /// Why the folder of the logs could not be made when it was to be opened.
    unopened: Option<String>,
    picks: Option<Picks>,
    settings: Settings,
    /// The file the settings are kept in.
    kept: Option<PathBuf>,
    save_error: Option<String>,
    open_error: Option<String>,
    /// How far the clock of the user was from UTC at a moment.
    offset_at: OffsetAt,
    smoke: Option<Smoke>,
    edges: Edges,
    /// Tells a junk rule that is as it was looked through when the program was built.
    reviewed: fn(&Rule) -> bool,
    /// What asks where the rule bases are published, when the window may ask.
    remote: Option<Arc<Remote>>,
    program: Option<Program>,
    /// The folder a rule base that was downloaded is kept in.
    shelf: Option<PathBuf>,
    /// What is known of each rule base as it is published, once it was asked about.
    news: BTreeMap<Base, News>,
    /// No frame was drawn yet.
    is_starting: bool,
    #[cfg(windows)]
    memory: crate::memory::Rest,
    /// The rules that are part of the program, laid among those of the bases at every read.
    built_in: Vec<Rule>,
    /// Whether the window is in the tray, hidden there or about to close for good.
    presence: Presence,
    /// The window of the system the program draws in, when it has one.
    #[cfg(windows)]
    window: Option<Window>,
}

impl App {
    /// With `smoke`, the moment `main` started and a number of frames, the window measures itself.
    pub fn new(
        rules: impl Into<Catalog>,
        environment: Environment,
        smoke: Option<(Instant, NonZeroU16)>,
    ) -> Self {
        let absent = |base| Held {
            base,
            file: None,
            edition: None,
            standing: Standing::Absent,
        };
        Self {
            rules: Arc::new(rules.into()),
            bases: Base::DESKTOP.map(absent).into(),
            own: None,
            environment,
            state: State::Idle,
            dialog: None,
            closes_when_cleaned: false,
            journals: Err("no folder was named for the log".to_owned()),
            opener: None,
            unopened: None,
            picks: None,
            settings: Settings::default(),
            kept: None,
            save_error: None,
            open_error: None,
            offset_at: settings::utc,
            smoke: smoke.map(|(main_started, frames)| Smoke::new(main_started, frames)),
            edges: Edges::default(),
            reviewed: reviewed::holds,
            remote: None,
            program: None,
            shelf: None,
            news: BTreeMap::new(),
            is_starting: true,
            #[cfg(windows)]
            memory: crate::memory::Rest::default(),
            built_in: Vec::new(),
            presence: Presence::default(),
            #[cfg(windows)]
            window: None,
        }
    }

    /// Takes every rule for one that was looked through, as the made-up rules of tests are not.
    #[cfg(test)]
    fn trusting_every_rule(mut self) -> Self {
        self.reviewed = |_| true;
        self
    }

    /// Without this nothing can be cleaned: a clean run that cannot be logged does not start.
    pub fn with_journals(
        mut self,
        journals: Result<PathBuf, String>,
        opener: &'static str,
    ) -> Self {
        self.journals = journals;
        self.opener = Some(opener);
        self
    }

    /// What the smoke run measured, once, when it is over.
    pub fn take_report(&mut self) -> Option<String> {
        if matches!(self.state, State::Failed) {
            return self.smoke.take().map(|_| "the scan failed".to_owned());
        }
        let found = self.state.results()?;
        let smoke = self.smoke.take_if(|smoke| smoke.is_over())?;
        let of_the_tray = tray::told(&self.settings, &self.presence);
        let lines = [Some(smoke.report(found)), of_the_tray];
        Some(lines.into_iter().flatten().collect::<Vec<_>>().join("\n"))
    }

    /// Tells a scan or a clean run to stop at its next look at the flag.
    pub fn stop(&self) {
        if let State::Scanning { stop, .. } | State::Cleaning { stop, .. } = &self.state {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// What goes on whether a frame is drawn or not: a minimized window draws none.
    pub fn tick(&mut self, context: &egui::Context) {
        let before = mem::discriminant(&self.state);
        self.poll();
        if before != mem::discriminant(&self.state) {
            if !matches!(self.state, State::Done(_)) {
                self.release_rules();
            }
            crate::motion::begin(context);
        }
        if let Some(program) = &mut self.program {
            program.poll(context, self.settings.auto_update);
        }
        self.hear_the_tray(context);
        self.answer_close(context);
        self.rest_in_tray();
    }

    /// What a stopped scan had found by then is dropped.
    fn poll(&mut self) {
        self.poll_news();
        if let State::Scanning { job, stop, .. } = &self.state {
            let was_stopped = stop.load(Ordering::Relaxed);
            match job.poll() {
                Poll::Running => {}
                Poll::Done(Some(found)) if !was_stopped => self.state = State::Done(found),
                Poll::Done(_) => self.state = State::Stopped,
                Poll::Died => self.state = State::Failed,
            }
        }
        if let State::Cleaning {
            job,
            progress,
            journal,
            ..
        } = &self.state
        {
            match job.poll() {
                Poll::Running => {}
                Poll::Done(report) => {
                    self.note_clean(&report, SystemTime::now());
                    self.state = State::Cleaned(report);
                }
                Poll::Died => {
                    let (done, journal) = (progress.step(), journal.clone());
                    let trouble = Some(Trouble::Died);
                    let report = Report {
                        done,
                        journal,
                        was_stopped: false,
                        trouble,
                    };
                    self.note_clean(&report, SystemTime::now());
                    self.state = State::Cleaned(report);
                }
            }
        }
        if let State::Done(found) = &mut self.state {
            found.poll();
        }
    }

    fn release_rules(&mut self) {
        if let Some(catalog) = Arc::get_mut(&mut self.rules) {
            catalog.release();
        }
    }

    fn start_scan(&mut self, context: egui::Context) {
        self.open_error = None;
        let (rules, environment) = (Arc::clone(&self.rules), self.environment.clone());
        let stop = Arc::new(AtomicBool::new(false));
        let (asked, reviewed) = (Arc::clone(&stop), self.reviewed);
        let preferences = self.settings.preferences.clone();
        let scan = move |seen: &Scanning| {
            scan_with(
                rules.expanded(),
                environment,
                &asked,
                seen,
                reviewed,
                &preferences,
            )
        };
        self.start_watched(context, stop, scan);
    }

    /// A scan that tells nothing of how far it has come.
    #[cfg(test)]
    fn start(
        &mut self,
        context: egui::Context,
        stop: Arc<AtomicBool>,
        work: impl FnOnce() -> Outcome + Send + 'static,
    ) {
        self.start_watched(context, stop, move |_| work());
    }

    /// What the window showed before is freed by the worker too, off the thread that draws.
    fn start_watched(
        &mut self,
        context: egui::Context,
        stop: Arc<AtomicBool>,
        work: impl FnOnce(&Scanning) -> Outcome + Send + 'static,
    ) {
        let shown_before = mem::replace(&mut self.state, State::Idle);
        crate::motion::begin(&context);
        let seen = Arc::new(Scanning::default());
        let told = Arc::clone(&seen);
        let rules = Arc::clone(&self.rules);
        let grouped = self.settings.preferences.grouped;
        let cancelled = Arc::clone(&stop);
        let job = Job::start(context, move || {
            drop(shown_before);
            let outcome = work(&told);
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            let mut found = Found::new(outcome.scanned, &outcome.unexamined);
            found.configure(grouped, rules.expanded());
            (!cancelled.load(Ordering::Relaxed)).then_some(found)
        });
        self.state = State::Scanning { job, stop, seen };
    }

    fn drive_smoke(&mut self, ui: &Ui, frame_seconds: Option<f32>) {
        let Some(smoke) = &mut self.smoke else {
            return;
        };
        ui.ctx().request_repaint();
        smoke.frame_begins();
        if matches!(self.state, State::Idle) {
            smoke.scan_begins();
            self.start_scan(ui.ctx().clone());
        }
        if let (State::Done(found), Some(smoke)) = (&mut self.state, &mut self.smoke) {
            smoke.step(found, ui.ctx(), frame_seconds);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(not(target_os = "linux"))]
        let _ = frame;
        #[cfg(unix)]
        self.capture_geometry(context);
        self.tick(context);
        #[cfg(target_os = "linux")]
        self.activate_wayland(frame, context);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.show(ui, frame.info().cpu_usage);
        #[cfg(windows)]
        if self.smoke.is_none()
            && !self.presence.is_hidden
            && self.memory.due(ui.ctx(), !self.can_open_settings())
        {
            self.release_rules();
            crate::memory::release();
            // Redraw with the visible frame resident before the next interaction.
            ui.ctx().request_repaint();
        }
        if let Some(report) = self.take_report() {
            println!("{report}");
            self.quit(ui.ctx());
        }
    }

    fn raw_input_hook(&mut self, context: &egui::Context, raw_input: &mut egui::RawInput) {
        // The glyph atlas starts at the full width advertised by the graphics driver.
        if let Some(side) = &mut raw_input.max_texture_side {
            *side = (*side).min(2048);
        }
        self.edges.resize(context, raw_input);
    }

    fn on_exit(&mut self, #[cfg(not(target_os = "macos"))] _: Option<&eframe::glow::Context>) {
        self.keep_place();
        self.end();
        if self.settings.auto_update
            && let Some(program) = &mut self.program
        {
            program.install(false);
        }
    }
}

/// It may read every fixed drive, so it is made off the thread of the window.
fn scanner(environment: Environment, rules: &[Rule]) -> Scanner<SystemRegistry> {
    Scanner::new(environment.with_removed_accounts(rules), SystemRegistry)
}

/// A rule that found no file is shown only when it has a problem to tell. Largest first.
#[cfg(test)]
fn scan(
    rules: &[Rule],
    environment: Environment,
    stop: &AtomicBool,
    seen: &Scanning,
    reviewed: fn(&Rule) -> bool,
) -> Outcome {
    scan_with(
        rules,
        environment,
        stop,
        seen,
        reviewed,
        &settings::Preferences::default(),
    )
}

fn configured(
    environment: Environment,
    rules: &[Rule],
    preferences: &settings::Preferences,
) -> Scanner<SystemRegistry> {
    let scanner = scanner(environment, rules).excluding(&preferences.paths);
    if rules
        .iter()
        .any(|rule| rule.developer_filter == Some(desilt_core::rule::DeveloperFilter::Project))
    {
        scanner.projects(&preferences.projects)
    } else {
        scanner
    }
}

fn scan_with(
    rules: &[Rule],
    environment: Environment,
    stop: &AtomicBool,
    seen: &Scanning,
    reviewed: fn(&Rule) -> bool,
    preferences: &settings::Preferences,
) -> Outcome {
    let scanner = configured(environment, rules, preferences).identifying();
    let scans = scanner.scan_all_watched(rules, stop, seen).into_iter();
    let worth_showing = scans.filter(|(_, scan)| !scan.is_empty() || !scan.problems.is_empty());
    let placed = worth_showing.filter_map(|(rule, scan)| {
        let place = rules.element_offset(rule)?;
        if preferences
            .rules
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&rule.name))
        {
            return None;
        }
        Some(
            Scanned::of(place, rule, scan)
                .looked_through(reviewed(rule))
                .with_profile(preferences.profile),
        )
    });
    let mut found: Vec<Scanned> = placed.collect();
    found.sort_by_key(|rule| Reverse(rule.bytes()));
    Outcome {
        scanned: found,
        unexamined: scanner.unexamined().to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;

    use desilt_core::scan::{FoundDirectory, RuleScan, Seen};
    use desilt_core::winapp2;
    use eframe::egui::accesskit::Role;
    use eframe::egui::{ResizeDirection, ViewportCommand};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use tempfile::TempDir;

    use super::*;
    use crate::source::{self, Loaded, Wanted};
    use crate::testing::{
        asked, filled, filled_in, painted, painted_whole, painted_whole_in, run_until, shown,
        themed,
    };
    use crate::theme::{self, Palette, icon};

    /// `Program Cookies` with one small file, `Program Caches` with `files`, `Empty` with none
    /// and `Refused` with none and a problem.
    pub(super) fn fixture(files: &[(&str, usize)]) -> (TempDir, Vec<Rule>) {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        fs::create_dir_all(root.join("Cache")).unwrap();
        fs::create_dir_all(root.join("Cookies")).unwrap();
        for (name, size) in files {
            fs::write(root.join("Cache").join(name), vec![b'x'; *size]).unwrap();
        }
        fs::write(root.join("Cookies").join("c.db"), vec![b'x'; 30]).unwrap();
        let rules = winapp2::parse(&source_of(root)).rules;
        (directory, rules)
    }

    /// The rule base of `fixture` as a file would say it.
    fn source_of(root: &Path) -> String {
        format!(
            "[Program Cookies *]\nDetectFile={0}\nFileKey1={0}\\Cookies|*\n\n\
             [Program Caches *]\nDetectFile={0}\nFileKey1={0}\\Cache|*.tmp\n\n\
             [Empty *]\nDetectFile={0}\nFileKey1={0}\\Nothing|*\n\n\
             [Refused *]\nDetectFile={0}\nFileKey1=%NoSuchVariable%\\Cache|*\n",
            root.display()
        )
    }

    /// The files of `two_files` under a Winapp2 of edition 260915 that is read from a file
    /// beside them, and nothing of Winapp3.
    pub(super) fn two_files_of_a_base() -> (TempDir, Loaded) {
        let (directory, _) = two_files();
        let file = directory.path().join("Winapp2.ini");
        let source = source_of(directory.path());
        fs::write(&file, format!("; Version: 260915\n\n{source}")).unwrap();
        let wanted = [(Base::Winapp2, Some(file)), (Base::Winapp3, None)];
        let wanted = wanted.map(|(base, file)| Wanted {
            base,
            file,
            is_on: base == Base::Winapp2,
        });
        (directory, source::load(wanted, None))
    }

    pub(super) fn two_files() -> (TempDir, Vec<Rule>) {
        fixture(&[("a-small.tmp", 10), ("b-large.tmp", 2048)])
    }

    pub(super) fn window(app: App) -> Harness<'static, App> {
        sized(app, egui::vec2(1280.0, 720.0))
    }

    pub(super) fn exit_window(app: &mut App) {
        #[cfg(target_os = "macos")]
        eframe::App::on_exit(app);
        #[cfg(not(target_os = "macos"))]
        eframe::App::on_exit(app, None);
    }

    pub(super) fn sized(app: App, size: egui::Vec2) -> Harness<'static, App> {
        stand(app.trusting_every_rule(), size)
    }

    fn stand(app: App, size: egui::Vec2) -> Harness<'static, App> {
        let show = |ui: &mut Ui, app: &mut App| {
            // The stand keeps a margin around what it shows, and the window has none.
            let whole_window = egui::UiBuilder::new().max_rect(ui.ctx().content_rect());
            app.tick(ui.ctx());
            ui.scope_builder(whole_window, |ui| app.show(ui, Some(0.002)));
        };
        let sized = Harness::builder().with_size(size);
        sized.build_ui_state(themed(show), app)
    }

    fn smoke(frames: u16) -> (Instant, NonZeroU16) {
        (Instant::now(), NonZeroU16::new(frames).unwrap())
    }

    pub(super) fn is_done(app: &App) -> bool {
        app.state.results().is_some()
    }

    fn is_in_order(app: &App) -> bool {
        app.state
            .results()
            .and_then(Found::chosen)
            .is_some_and(|chosen| !chosen.is_sorting())
    }

    fn chosen_folder(app: &App) -> Option<&Path> {
        app.state.results()?.chosen()?.folder()
    }

    fn scan_job(app: &App) -> Option<&Job<Option<Found>>> {
        match &app.state {
            State::Scanning { job, .. } => Some(job),
            _ => None,
        }
    }

    /// `Held Caches` with one file, found with these base directories left unexamined.
    fn held(unexamined: Vec<PathBuf>) -> Outcome {
        let held = FoundDirectory::new(Path::new(r"C:\Held"), [("a.tmp", 5)]).unwrap();
        let scan = RuleScan::new(vec![held], Vec::new());
        Outcome {
            scanned: vec![Scanned::of(0, &Rule::new("Held Caches"), scan)],
            unexamined,
        }
    }

    /// A scan that waits to be released, as a slow one would, and then gives `Held Caches`.
    fn held_scan(app: &mut App) -> mpsc::Sender<()> {
        let (release, released) = mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));
        app.start(egui::Context::default(), stop, move || {
            released.recv().unwrap();
            held(Vec::new())
        });
        release
    }

    #[test]
    fn header_selection_and_rule_sort_fit_the_split_view_in_every_language() {
        use crate::locale::{self, Language, tr};

        let (_dir, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        harness.key_press(egui::Key::F5);
        run_until(&mut harness, is_done);
        harness.get_by_label("Personal 1").click();
        harness.run();
        harness.get_by_role_and_label(Role::Button, "Rule").click();
        harness.run();
        for language in Language::ALL {
            harness.state_mut().settings.preferences.language = language;
            harness.run_steps(3);
            for action in ["Select shown", "Deselect shown"] {
                let labels = painted_whole(&harness);
                for title in [action, "Rule", "Class"] {
                    assert!(
                        labels.iter().any(|text| text == tr(title)),
                        "{language:?} {title}"
                    );
                }
                let toggle = harness.get_by_role_and_label(Role::CheckBox, tr(action));
                let sort = harness
                    .get_by_role_and_label(Role::Button, tr("Rule"))
                    .rect();
                assert!(toggle.rect().right() < sort.left());
                assert!(sort.right() < crate::testing::placed(&harness, tr("Class"))[0].left());
                toggle.click();
                harness.run();
            }
        }
        locale::set(Language::English);
    }

    #[test]
    fn scan_button_fills_the_rules_and_a_click_on_a_rule_shows_its_files() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        harness.run();
        harness.get_by_label("Scan for junk files");
        assert!(
            harness
                .query_by_label_contains("Desilt looks for")
                .is_none()
        );
        harness.get_by_label("Nothing is deleted until you choose");
        harness.get_by_label("4 rules");
        harness.get_by_label("Desilt");
        assert!(harness.query_by_label("Program Caches").is_none());

        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);

        let ticked = harness.get_by_label("2.0 KiB selected").rect();
        let field = harness.get_by_role(Role::TextInput).rect();
        assert_eq!(field.top() - ticked.top(), 71.0);
        harness.get_by_label("2 files in 1 rule · Found 3 files, 2.0 KiB in 3 rules");
        assert_eq!(
            shown(&harness, "Program "),
            ["Program Caches", "Program Cookies"]
        );
        assert!(harness.query_by_label("Refused").is_none());
        assert!(harness.query_by_label("Empty").is_none());
        assert!(harness.query_by_label_contains("b-large.tmp").is_none());
        harness.get_by_label("Choose a rule to see its files");
        harness.get_by_label("Unsorted 1");
        let caches = harness.get_by_role_and_label(Role::Label, "Program Caches");
        let rule = caches.rect();
        let size = harness.get_by_label("Size").rect();
        let scrollbar = harness.ctx.global_style().spacing.scroll.allocated_width();
        let expected_width = 563.0 - scrollbar;
        assert!(
            (size.right() - rule.left() - expected_width).abs() < 0.5,
            "{rule:?} {size:?}"
        );
        caches.click();
        run_until(&mut harness, is_in_order);
        harness.get_by_label("Junk: caches, temporary files, logs · 2 files · 2.0 KiB");
        assert!(
            harness
                .query_by_label("Choose a rule to see its files")
                .is_none()
        );
        let names = ["b-large.tmp", "a-small.tmp"];
        let files = painted(&harness).into_iter();
        let files: Vec<String> = files
            .filter(|text| names.contains(&text.as_str()))
            .collect();
        assert_eq!(files, names);
        assert!(harness.query_by_label_contains("c.db").is_none());
        harness
            .get_by_role_and_label(Role::Link, "Show 1 rule that found nothing")
            .click();
        harness.run_steps(2);
        let refused = harness.get_by_role_and_label(Role::Label, "Refused");
        refused.click();
        run_until(&mut harness, is_in_order);
        harness.get_by_label_contains("`%NoSuchVariable%\\Cache`: ");
        assert!(
            harness
                .query_by_label_contains("Incomplete results")
                .is_none()
        );
    }

    #[test]
    fn window_without_rules_says_why_and_does_not_scan() {
        let problem = r"cannot read `C:\rules\Winapp2.ini`: gone";
        let path = PathBuf::from(r"C:\rules\Winapp2.ini");
        let unread = Held {
            base: Base::Winapp2,
            file: Some(path.clone()),
            edition: None,
            standing: Standing::Unread(source::LoadError::Read {
                path,
                detail: "gone".to_owned(),
            }),
        };
        let app = App::new(Vec::new(), Environment::default(), None);
        let mut harness = window(app.with_bases(vec![unread]));
        harness.run();

        harness.get_by_label("No rules loaded");
        let why = "Check the rule bases in Settings";
        let top = |name: &str| harness.get_by_label(name).rect().top();
        let (why, open, problem) = (top(why), top("Open settings"), top(problem));
        assert!(why < open && open < problem, "{why} {open} {problem}");
        assert!(harness.query_by_label("Scan").is_none());
        assert!(matches!(harness.state().state, State::NoRules(_)));

        harness.state_mut().settings.preferences.language = crate::locale::Language::Spanish;
        harness.run();
        harness.get_by_label(r"No se pudo leer `C:\rules\Winapp2.ini`: gone");
        harness.state_mut().settings.preferences.language = crate::locale::Language::English;
        harness.run();
    }

    #[cfg(windows)]
    #[test]
    fn shipped_browser_rules_clean_only_the_selected_cache_in_a_temporary_profile() {
        let root = TempDir::new().unwrap();
        let local = root.path().join("Local");
        let roaming = root.path().join("Roaming");
        let chrome = local.join(r"Google\Chrome\User Data\Default");
        let profile = r"Mozilla\Firefox\Profiles\sample.default";
        let cache = [
            chrome.join(r"Cache\Cache_Data\f_01"),
            local.join(profile).join(r"cache2\entries\entry"),
        ];
        let sensitive = [
            chrome.join(r"Network\Cookies-journal"),
            chrome.join(r"Login Data-journal"),
            chrome.join(r"Service Worker\Database\000003.log"),
            roaming.join(profile).join("cert9.db"),
            roaming.join(profile).join("parent.lock"),
            roaming
                .join(profile)
                .join(r"storage\default\https+++example.org\idb\site.sqlite"),
        ];
        for path in cache.iter().chain(&sensitive) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"sample").unwrap();
        }
        let env = Environment::default()
            .with("LocalAppData", [local.display().to_string()])
            .with("AppData", [roaming.display().to_string()]);
        let mut rules = winapp2::parse(include_str!("../../../rules/Winapp2.ini")).rules;
        rules.retain(|rule| {
            matches!(
                rule.name.as_str(),
                "Google Chrome Caches" | "Mozilla Firefox Caches" | "Mozilla Firefox Web Storage"
            )
        });
        assert_eq!(rules.len(), 3);
        let stop = AtomicBool::new(false);
        let outcome = scan(
            &rules,
            env.clone(),
            &stop,
            &Scanning::default(),
            reviewed::holds,
        );
        let mut found = Found::new(outcome.scanned, &outcome.unexamined);
        let plan = found.plan();
        assert_eq!(plan.files, 2);
        assert_eq!(plan.restricted, Vec::<String>::new());
        found.tick_all_shown();
        let all = found.plan();
        assert!(
            all.restricted
                .iter()
                .any(|rule| rule == "Google Chrome Caches")
        );
        assert!(
            all.restricted
                .iter()
                .any(|rule| rule == "Mozilla Firefox Caches")
        );
        assert_eq!(
            all.personal,
            [("Mozilla Firefox Web Storage".to_owned(), None)]
        );
        let mut journal =
            desilt_core::journal::Journal::create_in(root.path(), SystemTime::now()).unwrap();
        let chosen = plan
            .places
            .iter()
            .zip(&plan.listed)
            .map(|(&place, listing)| (&rules[place], Some(listing.as_ref())));
        scanner(env, &rules)
            .clean_all(chosen, &mut journal, &stop, |_, _| {})
            .written
            .unwrap();
        assert!(cache.iter().all(|path| !path.exists()));
        for path in sensitive {
            assert_eq!(fs::read(path).unwrap(), b"sample");
        }
    }

    #[test]
    fn long_file_list_keeps_selection_details_and_buttons_below_the_title_bar() {
        let caches = Rule::new("Example Caches");
        let logs = Rule::new("Example Logs");
        let mut view = sized(
            App::new(
                vec![caches.clone(), logs.clone()],
                Environment::default(),
                None,
            ),
            egui::vec2(760.0, 420.0),
        );
        let scanned = [caches, logs]
            .iter()
            .enumerate()
            .map(|(place, rule)| {
                let files = (1..=212).map(|index| (format!("file-{index}.tmp"), 12));
                let dir = FoundDirectory::new(Path::new(&rule.name), files).unwrap();
                Scanned::of(place, rule, RuleScan::new(vec![dir], vec![]))
            })
            .collect();
        let mut results = Found::new(scanned, &[]);
        results.choose(0, &view.ctx);
        let mut plan = results.plan();
        plan.restricted.push("Example Caches".to_owned());
        view.state_mut().state = State::Done(results);
        view.state_mut().dialog = Some(Dialog::Confirm(Confirm::new(plan)));
        view.run_steps(4);
        let dialog = view
            .ctx
            .memory(|mem| mem.area_rect(egui::Id::unique("dialog")))
            .unwrap();
        assert!(
            dialog.top() >= crate::chrome::BAR_HEIGHT && dialog.bottom() <= 420.0,
            "{dialog:?}"
        );
        let summary = view.get_by_label_contains("View selection").rect();
        assert!(dialog.contains_rect(summary));
        assert!(painted_whole(&view).contains(&"Delete permanently".to_owned()));
    }

    #[test]
    fn junk_rule_the_program_was_not_built_with_is_found_without_its_tick() {
        let (_directory, rules) = two_files();
        let size = egui::vec2(1280.0, 720.0);
        let mut wary = stand(App::new(rules.clone(), Environment::default(), None), size);
        let mut trusting = window(App::new(rules, Environment::default(), None));

        for harness in [&mut wary, &mut trusting] {
            harness.run();
            harness.get_by_label("Scan").click();
            run_until(harness, is_done);
        }

        wary.get_by_label("0 B selected");
        trusting.get_by_label("2.0 KiB selected");
    }

    #[test]
    fn window_keeps_drawing_while_the_scan_runs_and_shows_what_it_gave() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));

        let release = held_scan(harness.state_mut());
        harness.run_steps(5);
        let is_scanning = harness.query_by_label("Scanning").is_some();
        let has_a_stop_button = harness.query_by_label("Stop").is_some();
        release.send(()).unwrap();
        run_until(&mut harness, is_done);

        assert!(is_scanning && has_a_stop_button);
        harness.get_by_label("1 file in 1 rule · Found 1 file, 5 B in 1 rule");
        harness.get_by_role_and_label(Role::Label, "Held Caches");
        harness.get_by_label("Scan again").click();
        run_until(&mut harness, |app| !is_done(app));
        run_until(&mut harness, is_done);
        harness.get_by_label_contains("Found 3 files, 2.0 KiB in 3 rules");
        assert!(harness.query_by_label("Held Caches").is_none());
    }

    #[test]
    fn scan_that_found_nothing_still_says_what_it_could_not_examine() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let stop = Arc::new(AtomicBool::new(false));
        let nothing = || Outcome {
            scanned: Vec::new(),
            unexamined: vec![PathBuf::from(r"D:\Base")],
        };

        let context = egui::Context::default();
        harness.state_mut().start(context, stop, nothing);
        run_until(&mut harness, is_done);

        harness.get_by_label("No junk found");
        harness.get_by_label("4 rules checked · Nothing to clean");
        let note = "Incomplete results · D:\\Base could not be examined, so every recursive \
                    target was skipped";
        let strip = harness.get_by_label(note).rect();
        let title = harness.get_by_label("No junk found").rect();
        assert!(
            strip.top() > 44.0 && strip.bottom() < title.top(),
            "{strip:?}"
        );
        harness.get_by_label("Scan again").click();
        run_until(&mut harness, |app| !is_done(app));
        run_until(&mut harness, is_done);
        assert!(
            harness
                .query_by_label_contains("Incomplete results")
                .is_none()
        );
    }

    #[test]
    fn note_too_long_for_three_lines_scrolls_and_leaves_the_summary_in_the_window() {
        let (_directory, rules) = two_files();
        let app = App::new(rules, Environment::default(), None);
        let mut harness = sized(app, egui::vec2(760.0, 420.0));
        let stop = Arc::new(AtomicBool::new(false));
        let palette = Palette::of(harness.ctx.theme());

        let bases = (0..80).map(|base| format!(r"D:\A base that was left unexamined {base}"));
        let bases: Vec<PathBuf> = bases.map(PathBuf::from).collect();
        let context = egui::Context::default();
        harness.state_mut().start(context, stop, || held(bases));
        step_until_done(&mut harness);

        let whole = painted_whole(&harness);
        for text in ["5 B selected", "Scan again", "Held Caches"] {
            assert!(whole.iter().any(|painted| painted == text), "{text}");
        }
        let grounds = filled(&harness, palette.caution_background);
        assert_eq!(grounds[0].height(), 82.0);
    }

    #[test]
    fn note_on_what_was_not_examined_stands_between_the_bar_and_the_summary() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let stop = Arc::new(AtomicBool::new(false));
        let palette = Palette::of(harness.ctx.theme());

        let with_a_base_left = || held(vec![PathBuf::from(r"D:\Base")]);
        let context = egui::Context::default();
        harness.state_mut().start(context, stop, with_a_base_left);
        run_until(&mut harness, is_done);

        let strip = harness.get_by_label_contains("Incomplete results · D:");
        let (strip, bar) = (strip.rect(), harness.get_by_label("Desilt").rect());
        let summary = harness.get_by_label("5 B selected").rect();
        assert!(
            strip.top() > bar.bottom() && strip.bottom() < summary.top(),
            "{strip:?}"
        );
        let grounds = filled(&harness, palette.caution_background);
        assert_eq!(grounds.len(), 1);
        assert!(grounds[0].contains_rect(strip));
        assert_eq!(
            (grounds[0].left(), grounds[0].width(), grounds[0].top()),
            (0.0, 1280.0, 44.0)
        );
        assert_eq!(summary.top() - grounds[0].bottom(), 14.0);
    }

    #[test]
    fn bar_is_whole_in_the_first_frame_the_window_ever_draws() {
        let (_directory, rules) = two_files();
        let mut app = App::new(rules, Environment::default(), None);
        let context = egui::Context::default();
        theme::install(&context, theme::system_fonts().as_deref());
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let input = egui::RawInput {
            screen_rect: Some(window),
            ..Default::default()
        };

        let mut first = context.run_ui(input, |ui| app.show(ui, None));
        first.textures_delta.clear();

        let palette = Palette::of(context.theme());
        let bar = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 44.0));
        assert_eq!(filled_in(&first.shapes, palette.sunk), [bar]);
        let below = egui::Rect::from_min_max(bar.left_bottom(), window.max);
        assert_eq!(filled_in(&first.shapes, palette.background)[0], below);
        let whole = painted_whole_in(&first.shapes);
        for text in ["Desilt", "Scan for junk files", "Scan", "Manage"] {
            assert!(whole.contains(&text.to_owned()), "{text}: {whole:?}");
        }
    }

    /// Draws frames until the scan has ended and not one frame more.
    fn step_until_done(harness: &mut Harness<'_, App>) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        harness.step();
        while !is_done(harness.state()) && Instant::now() < deadline {
            std::thread::yield_now();
            harness.step();
        }
        assert!(
            is_done(harness.state()),
            "the scan did not end in ten seconds"
        );
    }

    #[test]
    fn frame_in_which_a_screen_appears_shows_all_that_the_frames_after_it_show() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let stop = Arc::new(AtomicBool::new(false));

        let seen = |harness: &Harness<'_, App>| {
            let parts = painted(harness);
            (parts, painted_whole(harness), filled_anywhere(harness))
        };
        harness.step();
        let idle = seen(&harness);
        harness.run_steps(3);
        let idle_later = seen(&harness);
        harness.get_by_label("Scan").click();
        step_until_done(&mut harness);
        let found = seen(&harness);
        harness.run_steps(3);
        let found_later = seen(&harness);
        let with_a_base_left = || held(vec![PathBuf::from(r"D:\Base")]);
        let context = egui::Context::default();
        harness.state_mut().start(context, stop, with_a_base_left);
        step_until_done(&mut harness);
        let noted = seen(&harness);
        harness.run_steps(3);

        assert_eq!(idle, idle_later);
        let of_the_results = [
            "Desilt",
            "2.0 KiB selected",
            "2 files in 1 rule · Found 3 files, 2.0 KiB in 3 rules",
            "Scan again",
            "Rule",
            "Program Caches",
            "Choose a rule to see its files",
        ];
        for text in of_the_results {
            assert!(found.1.contains(&text.to_owned()), "{text}: {:?}", found.1);
        }
        assert_eq!(found, found_later);
        let note = "Incomplete results · D:\\Base could not be examined, so every recursive \
                    target was skipped";
        for text in [note, "5 B selected", "Scan again", "Held Caches"] {
            assert!(noted.1.contains(&text.to_owned()), "{text}: {:?}", noted.1);
        }
        assert_eq!(noted, seen(&harness));
    }

    /// What the last frame shows of the rectangles filled with the colors of the grounds.
    fn filled_anywhere(harness: &Harness<'_, App>) -> Vec<Vec<egui::Rect>> {
        let palette = Palette::of(harness.ctx.theme());
        let colors = [
            palette.sunk,
            palette.accent,
            palette.selected,
            palette.caution_background,
            palette.background,
        ];
        colors.map(|color| filled(harness, color)).to_vec()
    }

    #[test]
    fn narrow_window_shows_the_rules_or_the_files_of_one_and_a_wide_one_both() {
        let (_directory, rules) = two_files();
        let app = App::new(rules, Environment::default(), None);
        let mut harness = sized(app, egui::vec2(999.0, 420.0));
        harness.run();
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);
        let hint_in_a_narrow_window = harness
            .query_by_label("Choose a rule to see its files")
            .is_some();

        harness
            .get_by_role_and_label(Role::Label, "Program Caches")
            .click();
        run_until(&mut harness, is_in_order);
        let rules_beside_the_files = shown(&harness, "Program Cookies").len();
        harness.get_by_label("Back to rules");
        harness.set_size(egui::vec2(1000.0, 420.0));
        harness.run();

        assert_eq!(
            (hint_in_a_narrow_window, rules_beside_the_files),
            (false, 0)
        );
        assert_eq!(shown(&harness, "Program Cookies").len(), 1);
        assert!(harness.query_by_label("Back to rules").is_none());
        let rows = ["b-large.tmp", "a-small.tmp"].map(|name| shown(&harness, name).len());
        assert_eq!(rows, [1, 1]);
        harness
            .get_by_role_and_label(Role::Label, "Program Cookies")
            .click();
        run_until(&mut harness, is_in_order);
        harness.set_size(egui::vec2(999.0, 420.0));
        harness.run();
        assert!(harness.query_by_label("Back to rules").is_none());
        assert_eq!(shown(&harness, "Program Caches").len(), 1);
    }

    /// One frame as eframe makes it: the hook of the app reads the input first, then egui.
    fn frame_with(harness: &mut Harness<'_, App>, events: &[egui::Event]) -> Vec<ViewportCommand> {
        let mut input = mem::take(harness.input_mut());
        input.events.extend_from_slice(events);
        let context = harness.ctx.clone();
        eframe::App::raw_input_hook(harness.state_mut(), &context, &mut input);
        *harness.input_mut() = input;
        harness.step();
        asked(harness)
    }

    #[test]
    fn glyph_atlas_respects_the_driver_limit_and_uses_a_compact_default() {
        let mut app = App::new(Vec::new(), Environment::default(), None);
        let context = egui::Context::default();
        let limits = [None, Some(1024), Some(16384)].map(|max_texture_side| {
            let mut input = egui::RawInput {
                max_texture_side,
                ..Default::default()
            };
            eframe::App::raw_input_hook(&mut app, &context, &mut input);
            input.max_texture_side
        });
        assert_eq!(limits, [None, Some(1024), Some(2048)]);
    }

    #[test]
    fn protected_details_copy_the_full_path_without_changing_the_selection() {
        let kept = "Login Data, profile.tmp";
        let (folder, rules) = fixture(&[
            (kept, 7),
            ("Login Data-journal.tmp", 8),
            ("discard.tmp", 10),
        ]);
        let app = App::new(rules, Environment::default(), None);
        let mut view = sized(app, egui::vec2(760.0, 420.0));
        view.run();
        assert_eq!(chosen_folder(view.state()), None);
        view.get_by_label("Scan").click();
        run_until(&mut view, is_done);
        assert_eq!(chosen_folder(view.state()), None);
        view.get_by_role_and_label(Role::Label, "Program Caches")
            .click();
        run_until(&mut view, is_in_order);
        let summary = painted_whole(&view);
        for label in [
            "2 protected items",
            "View details",
            "discard.tmp",
            "10 B selected",
        ] {
            assert!(
                summary.iter().any(|text| text == label),
                "{label}: {summary:?}"
            );
        }
        assert!(
            !painted(&view)
                .iter()
                .any(|text| text.contains("Login Data"))
        );
        view.get_by_label("View details").click();
        view.run();
        let parent = chosen_folder(view.state()).unwrap().to_owned();
        assert!(parent.is_absolute());
        assert_eq!(
            parent.canonicalize().unwrap(),
            folder.path().join("Cache").canonicalize().unwrap()
        );
        let group = parent.to_string_lossy();
        let opened = painted_whole(&view);
        assert!(opened.iter().any(|text| text == &group), "{opened:?}");
        let header = view.get_by_label(group.as_ref()).rect();
        assert_eq!(view.get_all_by_label("Copy path").count(), 2);
        for name in [kept, "Login Data-journal.tmp"] {
            assert!(opened.iter().any(|text| text == name), "{opened:?}");
            let row = view.get_by_label(name).rect();
            assert!(header.bottom() < row.top());
            view.get_all_by_label("Copy path")
                .find(|button| button.rect().y_range().contains(row.center().y))
                .unwrap()
                .click();
            let mut commands = Vec::new();
            for _ in 0..5 {
                view.step();
                commands.extend_from_slice(&view.output().platform_output.commands);
            }
            let path = parent.join(name).display().to_string();
            assert_eq!(commands, [egui::OutputCommand::CopyText(path)]);
            assert!(
                view.get_by_label("Copied")
                    .rect()
                    .y_range()
                    .contains(row.center().y)
            );
        }
        for key in [egui::Key::Delete, egui::Key::F5] {
            view.key_press(key);
            view.run();
            assert!(matches!(view.state().dialog, Some(Dialog::Protected(_))));
        }
        view.key_press(egui::Key::Escape);
        view.run();
        assert!(view.state().dialog.is_none() && is_in_order(view.state()));
        view.get_by_label("10 B selected");
        view.get_by_label("discard.tmp");
        assert!(view.query_by_label("Copy path").is_none());
    }

    #[test]
    fn protected_dialog_scrolls_by_keyboard_and_reopens_at_the_first_folder() {
        let (folder, rules) = fixture(&[("discard.tmp", 10)]);
        let cache = folder.path().join("Cache");
        for index in 0..20 {
            fs::write(cache.join(format!("Login Data {index:02}.tmp")), b"").unwrap();
        }
        let app = App::new(rules, Environment::default(), None);
        let mut view = sized(app, egui::vec2(760.0, 420.0));
        view.run();
        view.get_by_label("Scan").click();
        run_until(&mut view, is_done);
        view.get_by_role_and_label(Role::Label, "Program Caches")
            .click();
        run_until(&mut view, is_in_order);
        view.get_by_label("View details").click();
        view.run();
        let heading = chosen_folder(view.state()).unwrap().display().to_string();
        let top = painted_whole(&view);
        assert!(top.contains(&heading));
        assert!(top.iter().any(|line| line == "Login Data 00.tmp"));
        assert!(view.query_by_label("Login Data 19.tmp").is_none());
        for _ in 0..3 {
            view.key_press(egui::Key::PageDown);
            view.run_steps(15);
        }
        let bottom = painted_whole(&view);
        assert!(
            bottom.iter().any(|line| line == "Login Data 19.tmp"),
            "{bottom:?}"
        );
        assert!(!bottom.contains(&heading));
        view.get_all_by_label("Close").last().unwrap().click();
        view.run();
        assert!(view.state().dialog.is_none());
        view.get_by_label("View details").click();
        view.run();
        let reopened = painted_whole(&view);
        assert!(
            reopened.contains(&heading) && reopened.iter().any(|line| line == "Login Data 00.tmp")
        );
    }

    #[test]
    fn file_scrollbar_stays_outside_the_resize_corner() {
        let rule = Rule::new("Example Caches");
        let files = (0..48).map(|number| (format!("file-{number}.tmp"), 12));
        let dir = FoundDirectory::new(Path::new("Cache"), files).unwrap();
        let scan = Scanned::of(0, &rule, RuleScan::new(vec![dir], vec![]));
        let mut results = Found::new(vec![scan], &[]);
        let mut view = window(App::new(vec![rule], Environment::default(), None));
        results.choose(0, &view.ctx);
        view.state_mut().state = State::Done(results);
        run_until(&mut view, is_in_order);
        view.run();
        let bar = view.get_by_role(Role::ScrollBar).rect();
        let bounds = view.ctx.content_rect();
        assert!(
            bounds.right() - bar.right() >= crate::chrome::RESIZE_CORNER,
            "{bar:?}"
        );
        assert_eq!(crate::chrome::edge_at(bounds, bar.center_bottom()), None);
        let tick = view.get_by_label("Select file 1").rect();
        let path = view.get_by_label("Path").rect();
        let first_cell = egui::pos2(path.center().x, tick.center().y);
        let stripe = filled(&view, view.ctx.global_style().visuals.table_stripe_fill())
            .into_iter()
            .find(|rect| rect.contains(first_cell))
            .unwrap();
        assert!(
            (bar.left() - stripe.right() - 6.0).abs() <= 0.5,
            "{stripe:?} {bar:?}"
        );
        view.input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .maximized = Some(true);
        view.run_steps(3);
        let maximized = view.get_by_role(Role::ScrollBar).rect();
        assert!(maximized.right() > bar.right(), "{maximized:?} {bar:?}");
        assert!(maximized.bottom() > bar.bottom(), "{maximized:?} {bar:?}");
    }

    #[test]
    fn empty_file_pane_keeps_the_bottom_corner_available_for_resize() {
        let (_directory, rules) = two_files();
        let mut view = window(App::new(rules, Environment::default(), None));
        view.run();
        view.get_by_label("Scan").click();
        run_until(&mut view, is_done);
        view.get_by_label("Choose a rule to see its files");
        let pos = view.ctx.content_rect().right_bottom() - egui::vec2(12.0, 12.0);
        frame_with(&mut view, &[egui::Event::PointerMoved(pos)]);
        assert_eq!(
            view.output().platform_output.cursor_icon,
            egui::CursorIcon::ResizeNwSe
        );
        let click = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(
            frame_with(&mut view, &[click]),
            [ViewportCommand::BeginResize(ResizeDirection::SouthEast)]
        );
    }

    #[test]
    fn window_is_resized_by_a_press_at_its_edge_and_other_input_goes_on_to_egui() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        harness.run();
        let edge = harness.ctx.content_rect().right_center();
        let close = harness.get_by_label("Close").rect().center();
        let button = |at, pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };

        let moved_to_the_edge = egui::Event::PointerMoved(edge);
        let at_the_edge = frame_with(&mut harness, &[moved_to_the_edge, button(edge, true)]);
        let by_its_release = frame_with(&mut harness, &[button(edge, false)]);
        let moved_to_close = egui::Event::PointerMoved(close);
        frame_with(&mut harness, &[moved_to_close, button(close, true)]);
        let by_a_click = frame_with(&mut harness, &[button(close, false)]);

        let resize = ViewportCommand::BeginResize(ResizeDirection::East);
        assert_eq!((at_the_edge, by_its_release), (vec![resize], Vec::new()));
        assert_eq!(by_a_click, [ViewportCommand::Close]);
    }

    #[test]
    fn stop_button_ends_the_scan_and_what_it_had_found_is_not_shown() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let release = held_scan(harness.state_mut());
        harness.run_steps(2);

        harness.get_by_label("Stop").click();
        harness.run_steps(2);
        let is_stopping = harness.query_by_label("Stopping").is_some();
        let stop_is_off = harness.get_by_label("Stop").accesskit_node().is_disabled();
        release.send(()).unwrap();
        run_until(&mut harness, |app| matches!(app.state, State::Stopped));

        assert!(is_stopping && stop_is_off);
        harness.get_by_label("The scan was stopped");
        harness.get_by_label("Nothing found before the stop was kept");
        assert!(harness.query_by_label("Held Caches").is_none());
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);
        harness.get_by_label_contains("Found 3 files, 2.0 KiB in 3 rules");
        assert!(harness.query_by_label("Held Caches").is_none());
    }

    fn with_deferred_rules() -> (TempDir, App) {
        let (directory, _) = two_files();
        let root = directory.path();
        let file = root.join("Winapp2.ini");
        fs::write(&file, source_of(root) + "\n;" + &"x".repeat(128 * 1024)).unwrap();
        let wanted = Wanted {
            base: Base::Winapp2,
            file: Some(file),
            is_on: true,
        };
        let loaded = source::load([wanted], None);
        let app = App::new(loaded.rules, Environment::default(), None);
        assert_eq!(app.rules.expanded().len(), 4);
        (directory, app)
    }

    #[cfg(windows)]
    #[test]
    fn idle_frame_releases_the_catalog_and_requests_a_resident_redraw() {
        use crate::memory::Rest;
        use std::time::Duration;

        let (_directory, mut app) = with_deferred_rules();
        let context = egui::Context::default();
        theme::install(&context, None);
        let mut frame = eframe::Frame::_new_kittest();
        app.memory = Rest::Waiting(Instant::now().checked_sub(Duration::from_secs(2)).unwrap());
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            eframe::App::ui(&mut app, ui, &mut frame);
        });
        output.textures_delta.clear();
        assert!(matches!(app.memory, Rest::Done));
        assert!(!app.rules.is_expanded());
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .repaint_delay
                .is_zero()
        );
    }

    #[test]
    fn a_failed_smoke_scan_closes_the_window_after_reporting_once() {
        let mut app = App::new(
            Vec::new(),
            Environment::default(),
            Some((Instant::now(), NonZeroU16::MIN)),
        );
        app.state = State::Failed;
        let context = egui::Context::default();
        theme::install(&context, None);
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            eframe::App::ui(&mut app, ui, &mut frame);
        });
        output.textures_delta.clear();
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert_eq!(
            commands
                .iter()
                .filter(|cmd| matches!(cmd, ViewportCommand::Close))
                .count(),
            1
        );
        assert!(app.take_report().is_none());
    }

    #[test]
    fn a_running_scan_keeps_the_expanded_catalog_until_it_returns() {
        let (_directory, mut app) = with_deferred_rules();
        let release = held_scan(&mut app);
        app.release_rules();
        assert!(app.rules.is_expanded());
        release.send(()).unwrap();
        scan_job(&app).unwrap().wait();
        app.poll();
        app.release_rules();
        assert!(!app.rules.is_expanded());
        assert!(is_done(&app));
    }

    #[test]
    fn stop_after_worker_delivery_still_discards_the_results() {
        let (_directory, rules) = two_files();
        let mut app = App::new(rules, Environment::default(), None);
        let release = held_scan(&mut app);
        release.send(()).unwrap();
        scan_job(&app).unwrap().wait();
        app.stop();
        app.poll();
        assert!(matches!(app.state, State::Stopped));
        assert!(scan_job(&app).is_none());
    }

    #[test]
    fn window_that_closes_tells_its_scan_to_stop() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let release = held_scan(harness.state_mut());

        exit_window(harness.state_mut());
        harness.run_steps(2);

        harness.get_by_label("Stopping");
        harness.get_by_label("Finishing the current rule");
        release.send(()).unwrap();
    }

    #[test]
    fn stop_reaches_the_scanner_so_that_it_begins_no_rule() {
        let (_directory, rules) = two_files();
        let stop = AtomicBool::new(true);

        let seen = Scanning::default();
        let stopped = scan(&rules, Environment::default(), &stop, &seen, |_| true);
        stop.store(false, Ordering::Relaxed);
        let whole = scan(&rules, Environment::default(), &stop, &seen, |_| true);

        assert_eq!((stopped.scanned.len(), whole.scanned.len()), (0, 3));
        assert_eq!((seen.seen().rules, seen.seen().files), (4, 3));
        assert_eq!(whole.unexamined, Vec::<PathBuf>::new());
    }

    #[test]
    fn worker_that_dies_ends_the_scan_as_failed_and_a_scan_can_be_started_again() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let stop = Arc::new(AtomicBool::new(false));

        let dying = || panic!("the worker of this test dies on purpose");
        let context = egui::Context::default();
        harness.state_mut().start(context, stop, dying);
        run_until(&mut harness, |app| matches!(app.state, State::Failed));

        harness.get_by_label("The scan failed");
        harness.get_by_label("The scan failed without deleting any files");
        let marks =
            [icon::CHECK, icon::WARNING].map(|mark| painted(&harness).contains(&mark.to_owned()));
        assert_eq!(marks, [false, true]);
        harness.get_by_label("Scan again").click();
        run_until(&mut harness, is_done);
        harness.get_by_label_contains("Found 3 files, 2.0 KiB in 3 rules");
    }

    #[test]
    fn smoke_run_jumps_through_the_largest_rule_to_its_end_and_reports_once() {
        let names: Vec<String> = (1..=200).map(|size| format!("f{size:03}.tmp")).collect();
        let files: Vec<(&str, usize)> = names.iter().map(String::as_str).zip(1..=200).collect();
        let (_directory, rules) = fixture(&files);
        let app = App::new(rules, Environment::default(), Some(smoke(100)));
        let mut harness = window(app);

        run_until(&mut harness, is_in_order);
        let large_at_the_start = harness.query_by_label_contains("f185.tmp").is_some();
        let small_at_the_start = harness.query_by_label_contains("f001.tmp").is_some();
        run_until(&mut harness, |app| {
            app.smoke.as_ref().is_some_and(Smoke::is_over)
        });

        assert_eq!((large_at_the_start, small_at_the_start), (true, false));
        assert!(harness.query_by_label_contains("f185.tmp").is_none());
        harness.get_by_label_contains("f001.tmp");
        let report = harness.state_mut().take_report().unwrap();
        let lines: Vec<&str> = report.lines().collect();
        assert!(lines[0].starts_with("the window first drew "));
        assert!(lines[1].ends_with(" ms, 3 rules, 201 files"));
        assert!(lines[2].starts_with("the window had the files of the largest rule in order "));
        assert_eq!(
            lines[3],
            "jumped through 200 rows from top to bottom in 100 frames, 100 of them timed: \
             processor time mean 2.00 ms, slowest 2.00 ms"
        );
        assert!(harness.state_mut().take_report().is_none());
    }

    #[test]
    fn smoke_run_that_finds_nothing_reports_no_rows() {
        let (directory, _) = two_files();
        let root = directory.path().display();
        let source = format!("[Empty *]\nDetectFile={root}\nFileKey1={root}\\Nothing|*\n");
        let rules = winapp2::parse(&source).rules;
        let app = App::new(rules, Environment::default(), Some(smoke(3)));
        let in_tray = Settings {
            tray: true,
            ..Settings::default()
        };
        let app = app.with_settings(in_tray, None, settings::utc);
        let (put, rest) = (crate::tray::testing::put, crate::tray::testing::rest);
        let app = app.with_tray(Some(put), rest, &egui::Context::default());
        let mut harness = window(app);

        run_until(&mut harness, |app| {
            app.smoke.as_ref().is_some_and(Smoke::is_over)
        });

        let report = harness.state_mut().take_report().unwrap();
        assert!(report.contains(" ms, 0 rules, 0 files\n"));
        assert!(
            report.ends_with(" ms\nin the tray, holding Ctrl+Alt+D"),
            "{report}"
        );
        assert!(report.contains("jumped through 0 rows from top to bottom in 3 frames"));
        harness.get_by_label("No junk found");
        harness.get_by_label("1 rule checked · Nothing to clean");
        let marks =
            [icon::CHECK, icon::WARNING].map(|mark| painted(&harness).contains(&mark.to_owned()));
        assert_eq!(marks, [true, false]);
    }

    #[test]
    fn report_exists_only_for_a_smoke_run_that_is_over_or_has_failed() {
        let (_directory, rules) = two_files();
        let mut idle = App::new(rules.clone(), Environment::default(), Some(smoke(3)));
        let mut failed = App::new(rules.clone(), Environment::default(), Some(smoke(3)));
        failed.state = State::Failed;
        let mut harness = window(App::new(rules, Environment::default(), None));
        harness.run();
        harness.get_by_label("Scan").click();
        run_until(&mut harness, is_done);

        assert!(idle.take_report().is_none());
        assert!(!is_in_order(&idle) && !is_in_order(harness.state()));
        assert!(harness.state_mut().take_report().is_none());
        assert_eq!(failed.take_report().as_deref(), Some("the scan failed"));
        assert!(failed.take_report().is_none());
    }

    #[test]
    fn screen_of_a_scan_counts_what_it_has_seen_and_names_the_rule_it_is_at() {
        let (_directory, rules) = two_files();
        let mut harness = window(App::new(rules, Environment::default(), None));
        let (release, released) = mpsc::channel::<()>();
        let stop = Arc::new(AtomicBool::new(false));
        let told = Seen {
            rules: 3,
            files: 1104,
            bytes: 2 * 1024 * 1024,
            latest: "Program Caches".to_owned(),
        };

        let context = egui::Context::default();
        harness
            .state_mut()
            .start_watched(context, stop, move |seen| {
                released.recv().ok();
                seen.tell(&told);
                released.recv().ok();
                held(Vec::new())
            });
        harness.run_steps(3);
        let at_first = ["0", "files found", "0 B", "so far", "0 of 4 rules checked"];
        let at_first = at_first.map(|text| harness.query_by_label(text).is_some());
        let done_at_first = progress(&harness);
        release.send(()).unwrap();
        let is_told = |app: &App| matches!(&app.state, State::Scanning { seen, .. } if seen.seen().rules == 3);
        run_until(&mut harness, is_told);

        assert_eq!(at_first, [true; 5]);
        assert_eq!((done_at_first, progress(&harness)), (Some(0.0), Some(75.0)));
        let later = ["1,104", "files found", "2.0 MiB", "so far"];
        for text in later {
            harness.get_by_label(text);
        }
        harness.get_by_label("3 of 4 rules checked · Program Caches");
        harness.get_by_label("Stop");
        release.send(()).unwrap();
        run_until(&mut harness, is_done);
    }

    /// How much of the work the bar of the screen says is done, in hundredths.
    pub(super) fn progress(harness: &Harness<'_, App>) -> Option<f64> {
        let bar = harness.query_by_role(Role::ProgressIndicator)?;
        bar.accesskit_node().numeric_value()
    }
}
