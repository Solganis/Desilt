//! The asking for a newer edition of a rule base and the taking of one, with stand-ins for the
//! network.

use std::num::NonZeroU16;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use desilt_core::environment::Environment;
use desilt_core::rule::{Origin, Rule};
use desilt_update::{Failure, FetchError, Refusal, Source};
use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use rstest::rstest;
use tempfile::TempDir;

use super::super::tests::window;
use super::super::{Picks, State};
use super::*;
use crate::settings::{self, Settings};
use crate::source::testing::on;
use crate::source::{self, Wanted};
use crate::testing::run_until;

const BASE: &str = "; Version: 260915\n\n\
                    [Program Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Cache|*.tmp\n";
const NEWER: &str = "; Version: 261001\n\n\
                     [Newer Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Newer|*\n\n\
                     [Program Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Changed|*\n";
const FURTHER: &str = "; Version: 251007\n\n\
                       [Further Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Further|*\n";

type Published = fn(&Source) -> Result<Edition, Failure>;
type Download = fn(&Source, Edition, &[Rule]) -> Result<Candidate, Failure>;

static CHECK: LazyLock<Release> = LazyLock::new(Release::default);
static DOWNLOAD: LazyLock<Release> = LazyLock::new(Release::default);

#[derive(Default)]
struct Release {
    released: Mutex<bool>,
    changed: Condvar,
}

impl Release {
    fn wait(&self) {
        let lock = self.released.lock().unwrap();
        let (released, _) = self
            .changed
            .wait_timeout_while(lock, Duration::from_secs(10), |released| !*released)
            .unwrap();
        assert!(*released, "the window never released the request");
    }

    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.changed.notify_all();
    }
}

fn edition(text: &str) -> Edition {
    text.parse().unwrap()
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for what asks the network, which can fail"
)]
fn newer(_: &Source) -> Result<Edition, Failure> {
    Ok(edition("261001"))
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for what asks the network, which can fail"
)]
fn same_after_a_wait(_: &Source) -> Result<Edition, Failure> {
    CHECK.wait();
    Ok(edition("260915"))
}

/// How often `counted` was asked. Every test is a process of its own.
static ASKED: AtomicUsize = AtomicUsize::new(0);

#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for what asks the network, which can fail"
)]
fn counted(_: &Source) -> Result<Edition, Failure> {
    ASKED.fetch_add(1, Ordering::Relaxed);
    Ok(edition("260915"))
}

fn unanswered(_: &Source) -> Result<Edition, Failure> {
    Err(FetchError::Refused(503).into())
}

fn dying(_: &Source) -> Result<Edition, Failure> {
    panic!("the asking of this test dies on purpose");
}

/// What the place of each base would give: a newer Winapp2, and the Winapp3 there is.
fn judged(source: &Source, held: Edition, current: &[Rule]) -> Result<Candidate, Failure> {
    let text = if source.base() == Base::Winapp2 {
        NEWER
    } else {
        assert_eq!(source.base(), Base::Winapp3);
        FURTHER
    };
    Ok(Candidate::judge(text.into(), source.base(), held, current)?)
}

fn judged_after_a_wait(
    source: &Source,
    held: Edition,
    current: &[Rule],
) -> Result<Candidate, Failure> {
    DOWNLOAD.wait();
    judged(source, held, current)
}

fn unnamed(_: &Source, _: Edition, _: &[Rule]) -> Result<Candidate, Failure> {
    Err(Refusal::NoEdition.into())
}

fn breaking(_: &Source, _: Edition, _: &[Rule]) -> Result<Candidate, Failure> {
    panic!("the download of this test dies on purpose");
}

fn remote(published: Published, download: Download) -> Remote {
    Remote {
        source: Source::official,
        published,
        download,
    }
}

/// A window whose Winapp2 of edition 260915 lies in `folder` and which has nothing of Winapp3,
/// with stand-ins for what asks. Its settings are kept in `folder` and what it downloads in
/// `folder\home`.
fn asking(folder: &Path, updates: Updates, remote: Remote) -> Harness<'static, App> {
    asking_with(folder, updates, remote, None)
}

/// `further` says whether Winapp3 of edition 251007 lies in `folder` too, and if it is on.
fn asking_with(
    folder: &Path,
    updates: Updates,
    remote: Remote,
    further: Option<bool>,
) -> Harness<'static, App> {
    let base = folder.join("Winapp2.ini");
    fs::write(&base, BASE).unwrap();
    let further = further.map(|is_on| {
        let file = folder.join("Winapp3.ini");
        fs::write(&file, FURTHER).unwrap();
        (file, is_on)
    });
    let is_on = further.as_ref().is_some_and(|(_, is_on)| *is_on);
    let further = further.map(|(file, _)| file);
    let wanted = [
        (Base::Winapp2, Some(base), true),
        (Base::Winapp3, further, is_on),
    ];
    let wanted = wanted.map(|(base, file, is_on)| Wanted { base, file, is_on });
    let loaded = source::load(wanted, None);
    let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
    let settings = Settings {
        updates,
        ..Settings::default()
    };
    let kept = Some(folder.join("settings.txt"));
    let app = app.with_settings(settings, kept, settings::utc);
    let app = app.with_updates(remote, Some(folder.join("home")));
    let nobody_picks = Picks {
        file: |_| None,
        folder: |_| None,
    };
    window(app.with_picks(nobody_picks))
}

/// Whether every base that was asked about has its answer.
fn is_told(app: &App) -> bool {
    let is_through = |news: &News| !matches!(news, News::Asking(_));
    !app.news.is_empty() && app.news.values().all(is_through)
}

fn is_fetched(app: &App) -> bool {
    let is_through = |taking: &Taking| !matches!(taking, Taking::Fetching(..));
    matches!(&app.dialog, Some(Dialog::Update { taking, .. }) if is_through(taking))
}

fn kept(folder: &Path) -> String {
    fs::read_to_string(folder.join("settings.txt")).unwrap_or_default()
}

fn at_hand(app: &App, base: Base) -> Option<Edition> {
    app.held(base).and_then(|held| held.edition)
}

/// Opens the settings of a window once it was told and asks there for the newer rule base.
fn ask_for_the_update(harness: &mut Harness<'static, App>) {
    run_until(harness, is_told);
    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Update").click();
    harness.run();
}

fn close(harness: &mut Harness<'static, App>) {
    let buttons: Vec<_> = harness.query_all_by_label("Close").collect();
    buttons[1].click();
    harness.run();
}

#[test]
fn window_asks_at_its_start_and_tells_of_a_newer_rule_base_where_it_idles_and_in_the_settings() {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::AtStart, remote(newer, judged));

    run_until(&mut harness, is_told);

    harness.get_by_label("Winapp2 of 1 Oct 2026 is available in Settings");
    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Edition of 1 Oct 2026 is out");
    harness.get_by_label("Update");
    harness.get_by_label("Download");
    assert_eq!(harness.query_all_by_label("Check now").count(), 1);
    let asked_about: Vec<Base> = harness.state().news.keys().copied().collect();
    assert_eq!(asked_about, [Base::Winapp2]);
}

#[test]
fn every_rule_base_in_use_is_asked_about_at_the_start_and_one_that_is_off_is_not() {
    let (folder, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let asking = |folder: &TempDir, is_on: bool| {
        let remote = remote(newer, judged);
        asking_with(folder.path(), Updates::AtStart, remote, Some(is_on))
    };
    let (mut both, mut one) = (asking(&folder, true), asking(&other, false));
    for harness in [&mut both, &mut one] {
        run_until(harness, is_told);
    }

    both.get_by_label("Winapp2 of 1 Oct 2026 and Winapp3 of 1 Oct 2026 are available in Settings");
    one.get_by_label("Winapp2 of 1 Oct 2026 is available in Settings");
    assert_eq!((both.state().news.len(), one.state().news.len()), (2, 1));
}

#[test]
fn check_now_includes_disabled_remote_bases_but_skips_bundled_developer_rules() {
    let folder = TempDir::new().unwrap();
    let remote = remote(newer, judged);
    let mut harness = asking_with(folder.path(), Updates::Never, remote, Some(false));
    harness
        .state_mut()
        .bases
        .push(on(Base::Developer, 24, Some("261227")));

    harness.run_steps(3);
    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Check now").click();
    run_until(&mut harness, is_told);

    let asked_about: Vec<Base> = harness.state().news.keys().copied().collect();
    assert_eq!(asked_about, [Base::Winapp2, Base::Winapp3]);
}

#[rstest]
#[case(true)]
#[case(false)]
fn developer_documentation_alone_does_not_enable_remote_rule_controls(#[case] present: bool) {
    let mut developer = on(Base::Developer, 24, Some("261227"));
    if !present {
        developer.standing = Standing::Absent;
        developer.edition = None;
    }
    let app = App::new(
        Base::Winapp2.parse(BASE).rules,
        Environment::default(),
        None,
    )
    .with_bases(vec![developer])
    .with_updates(remote(newer, judged), None);
    let mut harness = window(app);

    harness.get_by_label("Settings").click();
    harness.run();

    harness.get_by_role_and_label(Role::Link, "Developer");
    assert_eq!(
        harness
            .query_by_role_and_label(Role::CheckBox, "Use Developer")
            .is_some(),
        present
    );
    if !present {
        harness.get_by_label("Not here");
    }
    for action in ["Check now", "Download", "Update", "Ask at start"] {
        assert!(harness.query_by_label(action).is_none(), "{action}");
    }
}

#[test]
fn window_of_a_first_run_asks_nobody_until_the_user_says_so() {
    let folder = TempDir::new().unwrap();
    let at_first = Settings::default().updates;
    let mut harness = asking(folder.path(), at_first, remote(counted, judged));

    harness.run_steps(3);
    harness.get_by_label("Settings").click();
    harness.run();
    let asked_by_itself = (ASKED.load(Ordering::Relaxed), harness.state().news.len());
    harness.get_by_label("Check GitHub manually");
    harness.get_by_label("Check now").click();
    run_until(&mut harness, is_told);
    harness.run();

    assert_eq!(asked_by_itself, (0, 0));
    assert_eq!(ASKED.load(Ordering::Relaxed), 1);
    harness.get_by_label("Rules are up to date");
}

#[test]
fn user_who_wants_no_asking_is_asked_for_nothing_until_they_press_check_now() {
    let folder = TempDir::new().unwrap();
    let remote = remote(same_after_a_wait, judged);
    let mut harness = asking(folder.path(), Updates::Never, remote);
    let turn = |harness: &mut Harness<'static, App>| {
        let switch = harness.get_by_role_and_label(Role::CheckBox, "Ask at start");
        switch.click();
        harness.run();
    };

    harness.run_steps(3);
    let is_unasked = harness.state().news.is_empty();
    harness.get_by_label("Settings").click();
    harness.run();
    let says_nothing = harness.query_by_label("Default rules for Windows");
    let says_nothing = says_nothing.is_some();
    harness.get_by_label("Check GitHub manually");
    harness.get_by_label("Check now").click();
    harness.run_steps(3);
    let check_now = harness.get_by_label("Check now").accesskit_node();
    let is_asking = harness.query_by_label("Asking GitHub").is_some() && check_now.is_disabled();
    CHECK.release();
    run_until(&mut harness, is_told);
    harness.run();
    harness.get_by_label("Rules are up to date");
    turn(&mut harness);
    let switched = (harness.state().settings.updates, kept(folder.path()));
    harness.get_by_label("Check GitHub at startup");
    turn(&mut harness);

    assert!(is_unasked && says_nothing && is_asking);
    let at_start = "look=System\nupdates=At start\n".to_owned();
    assert_eq!(switched, (Updates::AtStart, at_start));
    assert_eq!(kept(folder.path()), "look=System\n");
    assert_eq!(harness.state().newer(Base::Winapp2), None);
    assert_eq!(harness.state().news_line(), None);
}

#[rstest]
#[case::that_is_refused(unanswered, "No answer: the server of the rule base answered 503")]
#[case::that_dies(dying, "No answer: the asking ended with no answer")]
fn asking_that_gets_no_answer_says_why_in_the_settings_and_nothing_where_the_window_idles(
    #[case] published: Published,
    #[case] told: &str,
) {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::AtStart, remote(published, judged));

    run_until(&mut harness, is_told);
    let says_nothing = harness.query_by_label_contains("is out").is_none();
    harness.get_by_label("Settings").click();
    harness.run();

    assert!(says_nothing);
    harness.get_by_label(told);
    harness.get_by_label("Check now");
}

#[test]
fn newer_rule_base_is_shown_taken_and_kept_and_is_what_the_next_start_reads() {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::AtStart, remote(newer, judged));

    ask_for_the_update(&mut harness);
    run_until(&mut harness, is_fetched);
    harness.run();
    harness.get_by_label("Winapp2 of 1 Oct 2026");
    harness.get_by_label("2 rules: 1 new, 1 changed, 0 gone");
    harness.get_by_label_contains("2 junk rules new or changed since Desilt was built");
    harness.get_by_label("Use these rules").click();
    harness.run();

    let home = folder.path().join("home");
    let kept_at = home.join("rules").join("Winapp2-261001.ini");
    assert_eq!(fs::read_to_string(&kept_at).unwrap(), NEWER);
    let app = harness.state();
    assert_eq!(app.bases[0].file.as_ref(), Some(&kept_at));
    assert_eq!(
        (app.rules.len(), at_hand(app, Base::Winapp2)),
        (2, Some(edition("261001")))
    );
    assert!(matches!(app.state, State::Idle) && app.newer(Base::Winapp2).is_none());
    harness.get_by_label("2 rules · 1 Oct 2026");
    harness.get_by_label("Rules are up to date");
    assert_eq!(kept(folder.path()), "look=System\nupdates=At start\n");
    let newest = desilt_update::newest(&home, Base::Winapp2);
    assert_eq!(newest, Some((edition("261001"), kept_at)));
}

#[test]
fn rule_base_that_is_not_at_hand_is_downloaded_held_against_nothing_and_turned_on() {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::Never, remote(newer, judged));

    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Not downloaded");
    harness.get_by_label("Download").click();
    run_until(&mut harness, is_fetched);
    harness.run();
    harness.get_by_label("Winapp3 of 7 Oct 2025");
    harness.get_by_label("1 rule: 1 new, 0 changed, 0 gone");
    harness.get_by_label_contains("The authors call these rules dangerous and aggressive");
    let waits = harness
        .query_by_label_contains("Select them manually")
        .is_some();
    harness.get_by_label("Use these rules").click();
    harness.run();

    let kept_at = folder
        .path()
        .join("home")
        .join("rules")
        .join("Winapp3-251007.ini");
    assert!(!waits);
    assert_eq!(fs::read_to_string(&kept_at).unwrap(), FURTHER);
    let app = harness.state();
    let origins: Vec<Origin> = app
        .rules
        .expanded()
        .iter()
        .map(|rule| rule.origin)
        .collect();
    assert_eq!(origins, [Base::Winapp2, Base::Winapp3].map(Origin::Base));
    assert_eq!(at_hand(app, Base::Winapp3), Some(edition("251007")));
    assert_eq!(app.bases[1].file.as_ref(), Some(&kept_at));
    harness.get_by_label("1 rule · 7 Oct 2025");
    let switch = harness.get_by_role_and_label(Role::CheckBox, "Use Winapp3");
    let toggled = switch.accesskit_node().toggled();
    assert_eq!(toggled, Some(eframe::egui::accesskit::Toggled::True));
    let key = Base::DESKTOP[1].name().to_ascii_lowercase();
    let expected = format!("look=System\n{key}=On\n");
    assert_eq!(kept(folder.path()), expected);
}

#[test]
fn download_can_be_left_while_it_runs_and_so_can_a_rule_base_that_was_shown() {
    let folder = TempDir::new().unwrap();
    let remote = remote(newer, judged_after_a_wait);
    let mut harness = asking(folder.path(), Updates::AtStart, remote);

    ask_for_the_update(&mut harness);
    harness.get_by_label("Winapp2 of 1 Oct 2026");
    harness.get_by_label("Downloading the rule base");
    harness.get_by_label("Cancel").click();
    harness.run();
    let is_left = harness.state().dialog.is_none();
    DOWNLOAD.release();
    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Update").click();
    run_until(&mut harness, is_fetched);
    harness.run();
    harness.get_by_label("Cancel").click();
    harness.run();

    let app = harness.state();
    assert!(is_left && app.dialog.is_none());
    assert_eq!(app.rules.len(), 1);
    assert_eq!(app.newer(Base::Winapp2), Some(edition("261001")));
    assert!(!folder.path().join("home").exists());
}

#[rstest]
#[case::that_is_refused(unnamed, "what came does not say which edition it is", true)]
#[case::that_dies(breaking, "the download ended with no answer", true)]
#[case::with_a_rule_file_that_cannot_be_held_against(judged, "cannot read `", false)]
fn download_that_gives_no_rule_base_says_why_and_changes_nothing(
    #[case] download: Download,
    #[case] why: &str,
    #[case] has_its_rule_file: bool,
) {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::AtStart, remote(newer, download));
    if !has_its_rule_file {
        fs::remove_file(folder.path().join("Winapp2.ini")).unwrap();
    }

    ask_for_the_update(&mut harness);
    run_until(&mut harness, is_fetched);
    harness.run();

    harness.get_by_label("The rule base was not taken");
    harness.get_by_label_contains(why);
    assert!(harness.query_by_label("Use these rules").is_none());
    close(&mut harness);
    let app = harness.state();
    assert!(app.dialog.is_none());
    assert_eq!(
        (app.rules.len(), at_hand(app, Base::Winapp2)),
        (1, Some(edition("260915")))
    );
}

#[test]
fn download_is_held_against_the_edition_its_file_says_by_then() {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::AtStart, remote(newer, judged));
    run_until(&mut harness, is_told);
    fs::write(
        folder.path().join("Winapp2.ini"),
        BASE.replace("260915", "261101"),
    )
    .unwrap();

    ask_for_the_update(&mut harness);
    run_until(&mut harness, is_fetched);
    harness.run();

    harness.get_by_label("The rule base was not taken");
    harness
        .get_by_label("what came is the edition of 1 Oct 2026, no newer than that of 1 Nov 2026");
}

#[rstest]
#[case::there_is_no_folder(false, "there is no folder to keep it in")]
#[case::its_edition_is_kept_already(true, "cannot keep it: ")]
fn rule_base_that_cannot_be_kept_is_not_taken(#[case] has_a_folder: bool, #[case] why: &str) {
    let folder = TempDir::new().unwrap();
    let mut harness = asking(folder.path(), Updates::AtStart, remote(newer, judged));
    let rules = folder.path().join("home").join("rules");
    fs::create_dir_all(&rules).unwrap();
    fs::write(rules.join("Winapp2-261001.ini"), "taken").unwrap();
    if !has_a_folder {
        harness.state_mut().shelf = None;
    }

    ask_for_the_update(&mut harness);
    run_until(&mut harness, is_fetched);
    harness.run();
    harness.get_by_label("Use these rules").click();
    harness.run();

    harness.get_by_label("The rule base was not taken");
    harness.get_by_label_contains(why);
    let app = harness.state();
    assert_eq!(
        (app.rules.len(), at_hand(app, Base::Winapp2)),
        (1, Some(edition("260915")))
    );
    assert!(app.newer(Base::Winapp2).is_some());
    let taken = fs::read_to_string(rules.join("Winapp2-261001.ini")).unwrap();
    assert_eq!(taken, "taken");
}

#[test]
fn bundled_developer_rules_skip_startup_checks_and_refuse_direct_update_requests() {
    let context = egui::Context::default();
    let in_use = vec![
        on(Base::Winapp2, 1, Some("260915")),
        on(Base::Developer, 11, Some("261013")),
    ];
    let app = App::new(
        Base::Winapp2.parse(BASE).rules,
        Environment::default(),
        None,
    );
    let mut app = app
        .with_bases(in_use)
        .with_updates(remote(newer, judged), None);
    app.settings.updates = Updates::AtStart;
    let wait = |app: &mut App, is_through: fn(&App) -> bool| {
        let has_come = (0..400).any(|_| {
            thread::sleep(std::time::Duration::from_millis(5));
            app.poll_news();
            is_through(app)
        });
        assert!(has_come);
    };

    app.ask_at_start(&context);
    let asked_about: Vec<Base> = app.news.keys().copied().collect();
    app.ask_for_news(Base::Developer, &context);
    wait(&mut app, is_told);
    let told = matches!(
        &app.news[&Base::Developer],
        News::Unknown(CheckFailure::Unpublished)
    );
    app.start_update(Base::Developer, &context);
    wait(&mut app, is_fetched);

    assert_eq!(asked_about, [Base::Winapp2]);
    assert!(told);
    let failed = matches!(&app.dialog, Some(Dialog::Update { taking: Taking::Failed(why), .. }) if why == UNPUBLISHED);
    assert!(failed, "{:?}", app.dialog);
    assert!(matches!(app.news[&Base::Winapp2], News::Newer(_)));
}

#[test]
fn window_that_measures_itself_or_has_nothing_to_ask_with_asks_nobody() {
    let smoke = Some((Instant::now(), NonZeroU16::MIN));
    let context = egui::Context::default();
    let in_use = || vec![on(Base::Winapp2, 1, Some("260915"))];
    let rules = || Base::Winapp2.parse(BASE).rules;
    let measuring = App::new(rules(), Environment::default(), smoke).with_bases(in_use());
    let mut measuring = measuring.with_updates(remote(newer, judged), None);
    let mut without = App::new(rules(), Environment::default(), None).with_bases(in_use());
    for app in [&mut measuring, &mut without] {
        app.settings.updates = Updates::AtStart;
    }

    measuring.ask_at_start(&context);
    without.ask_at_start(&context);
    without.start_update(Base::Winapp2, &context);

    assert!(measuring.news.is_empty() && !measuring.is_starting);
    assert!(without.news.is_empty() && without.dialog.is_none());
}
