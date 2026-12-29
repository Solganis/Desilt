//! Window front end for the junk file cleaner.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod about;
mod app;
mod application;
mod chrome;
mod clean;
mod confirm;
mod dialog;
mod draw;
mod files;
mod icon;
mod instance;
mod job;
mod label;
use app::library;
mod locale;
#[cfg(windows)]
mod memory;
mod motion;
#[cfg(windows)]
mod placement;
mod prefs;
mod program;
mod rules;
mod screen;
mod settings;
mod smoke;
mod source;
#[cfg(test)]
mod testing;
mod text;
mod theme;
mod tray;
mod update;
mod widgets;

#[cfg(windows)]
use std::env;
use std::error::Error;
use std::ffi::OsString;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::time::Instant;

use clap::Parser;
use desilt_core::base::Base;
#[cfg(windows)]
use desilt_core::builtin;
use desilt_core::environment::Environment;
use desilt_core::journal;
use desilt_core::rule::Rule;
use desilt_update::Source;
use eframe::egui::ViewportBuilder;
#[cfg(windows)]
use raw_window_handle::HasWindowHandle;
use rfd::FileDialog;
use time::UtcOffset;
#[cfg(windows)]
use velopack::VelopackApp;

use app::{App, Picks};
#[cfg(windows)]
use placement::Window;
use settings::{InUse, Settings};
use source::{Held, Loaded, Standing, Wanted};
use update::Remote;

/// Shows what the cleaning rules would remove and deletes what you choose.
#[derive(Debug, Parser)]
#[command(name = env!("CARGO_BIN_NAME"), version, about)]
struct Arguments {
    /// Use this INI file as the only rule base. By default the program loads the bases
    /// enabled in Settings, including the bundled rules for this operating system.
    #[arg(long)]
    rules: Option<PathBuf>,
    /// Path to a file of rules of your own in the same syntax or, when its name ends in .xml,
    /// in `CleanerML`. A rule of it takes the place of the rule of that name in the rule bases,
    /// the others are added.
    #[arg(long, value_name = "FILE")]
    own_rules: Option<PathBuf>,
    /// Scan at once, jump through the largest rule in this many frames, print how long things
    /// took and exit.
    #[arg(long, value_name = "FRAMES", num_args = 0..=1, default_missing_value = "240")]
    smoke: Option<NonZeroU16>,
}

/// The dialogs of the system, which nothing but a user answers.
const PICKS: Picks = Picks {
    file: FileDialog::pick_file,
    folder: FileDialog::pick_folder,
};

fn main() -> Result<(), Box<dyn Error>> {
    let process_started = Instant::now();
    // First: the installer starts the program with arguments of its own, which clap would refuse.
    #[cfg(windows)]
    VelopackApp::build().set_auto_apply_on_startup(false).run();
    #[cfg(unix)]
    let unix_program = program::Program::installed();
    let arguments = Arguments::parse();
    let smoke = arguments.smoke.map(|frames| (process_started, frames));
    #[cfg(windows)]
    let data = env::var_os("LOCALAPPDATA");
    #[cfg(unix)]
    let data = desilt_core::native::local_data();
    let home = journal::home(data.clone()).ok();
    // A smoke run measures and ends by itself, beside whatever window is open.
    let alone = home.as_deref().filter(|_| smoke.is_none());
    instance::claim(alone).map_or(Ok(()), |first| {
        open_window(
            arguments,
            data,
            home,
            first,
            smoke,
            #[cfg(unix)]
            unix_program,
        )
    })
}

fn open_window(
    arguments: Arguments,
    data: Option<OsString>,
    home: Option<PathBuf>,
    first: instance::First,
    smoke: Option<(Instant, NonZeroU16)>,
    #[cfg(unix)] unix_program: Option<program::Program>,
) -> Result<(), Box<dyn Error>> {
    #[cfg(windows)]
    let program = Some(env::current_exe().unwrap_or_default());
    #[cfg(unix)]
    let program: Option<PathBuf> = None;
    let kept = settings::file(data.clone());
    let settings = kept.as_deref().map_or_default(Settings::load);
    let named = arguments.rules.as_deref();
    let wanted = wanted(named, settings.bases, program.as_deref(), home.as_deref());
    let own = own_rules(named, arguments.own_rules, &settings);
    let built_in = built_in(named);
    let loaded = source::load_with_built_in(wanted, own.as_deref(), &built_in);
    let app = app(loaded, journals(data), smoke)?;
    let app = app.with_built_in(built_in);
    let app = app.with_settings(settings, kept, UtcOffset::local_offset_at);
    let app = app.with_picks(PICKS);
    let remote = Remote {
        source: Source::official,
        published: desilt_update::published,
        download: desilt_update::download,
    };
    let app = app.with_updates(remote, home);
    #[cfg(windows)]
    let app = app.with_program(program::Program::installed());
    #[cfg(unix)]
    let app = app.with_program(unix_program);
    let look = app.look();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_min_inner_size([760.0, 420.0])
            .with_decorations(false)
            .with_icon(icon::icon()),
        ..Default::default()
    };
    #[cfg(unix)]
    let options = app.restore_geometry(options);
    let creator: eframe::AppCreator<'_> = Box::new(move |creation| {
        #[cfg(target_os = "linux")]
        motion::initialize();
        theme::install(&creation.egui_ctx, theme::system_fonts().as_deref());
        creation.egui_ctx.set_theme(look.preference());
        #[cfg(windows)]
        let rest = memory::release_once_settled;
        #[cfg(unix)]
        let rest: tray::Rest = drop;
        #[cfg(target_os = "linux")]
        let (put, wayland) = tray::system::for_window(creation);
        #[cfg(target_os = "linux")]
        let app = app.with_wayland(wayland);
        #[cfg(not(target_os = "linux"))]
        let put: Option<tray::Put> = Some(tray::system::put);
        let app = app.with_tray(put, rest, &creation.egui_ctx);
        #[cfg(windows)]
        let window = creation.window_handle().ok().map(|handle| handle.as_raw());
        #[cfg(windows)]
        let app = app.with_window(window.and_then(Window::of), &creation.egui_ctx);
        first.serve(app.relay());
        Ok(Box::new(app))
    });
    eframe::run_native(app::TITLE, options, creator)?;
    Ok(())
}

/// A named file replaces the bases from settings for this run.
fn wanted(
    named: Option<&Path>,
    in_use: InUse,
    program: Option<&Path>,
    home: Option<&Path>,
) -> [Wanted; 3] {
    let requested = named.map(|path| {
        if path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Developer.ini"))
        {
            Base::Developer
        } else {
            Base::DESKTOP[0]
        }
    });
    Base::DESKTOP.map(|base| {
        let is_named = requested == Some(base);
        let file = match named {
            Some(named) => is_named.then(|| named.to_owned()),
            None => program.and_then(|program| source::at_hand(base, program, home)),
        };
        let is_on = is_named || (named.is_none() && in_use.has(base));
        Wanted { base, file, is_on }
    })
}

/// A run whose rule file was named takes only what was named.
fn built_in(named: Option<&Path>) -> Vec<Rule> {
    #[cfg(windows)]
    {
        named.map_or_else(builtin::rules, |_| Vec::new())
    }
    #[cfg(unix)]
    {
        let _ = named;
        Vec::new()
    }
}

/// The file of own rules of this run: the one named on the command line, or else the one the
/// user chose in the window. A run whose rule file was named takes only what was named.
fn own_rules(
    named_rules: Option<&Path>,
    named: Option<PathBuf>,
    settings: &Settings,
) -> Option<PathBuf> {
    let chosen = settings.own_rules.clone().filter(|_| named_rules.is_none());
    named.or(chosen)
}

/// Where the logs of clean runs go, or why the window cannot clean.
fn journals(local_data: Option<OsString>) -> Result<PathBuf, String> {
    journal::directory(local_data).map_err(|error| error.to_string())
}

/// A window without rules opens to say why. A smoke run fails without rules, and with a rule
/// base that is on and was not read: it would measure something else than was asked for.
fn app(
    loaded: Loaded,
    journals: Result<PathBuf, String>,
    smoke: Option<(Instant, NonZeroU16)>,
) -> Result<App, String> {
    let is_unread = |held: &Held| matches!(held.standing, Standing::Unread(_));
    let is_whole = !loaded.rules.is_empty() && !loaded.bases.iter().any(is_unread);
    if smoke.is_some() && !is_whole {
        return Err(source::why_none(&loaded.bases));
    }
    let app = App::new(loaded.rules, Environment::from_system(), smoke);
    let app = app.with_bases(loaded.bases).with_own(loaded.own);
    #[cfg(windows)]
    let opener = "explorer";
    #[cfg(unix)]
    let opener = desilt_core::native::OPENER;
    Ok(app.with_journals(journals, opener))
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn smoke_takes_a_number_of_frames_and_measures_240_without_one() {
        let frames = |given: &[&str]| {
            let arguments = Arguments::try_parse_from([&["gui"], given].concat());
            let smoke = arguments.map(|arguments| arguments.smoke.map(NonZeroU16::get));
            smoke.ok()
        };

        assert_eq!(frames(&[]), Some(None));
        assert_eq!(frames(&["--smoke"]), Some(Some(240)));
        assert_eq!(frames(&["--smoke", "4"]), Some(Some(4)));
        assert_eq!(frames(&["--smoke", "0"]), None);
    }

    #[test]
    fn logs_go_into_the_local_data_of_the_user_and_without_it_the_window_says_so() {
        let local = journals(Some(OsString::from("C:/Local")));
        let unset = journals(None);

        assert_eq!(
            local,
            Ok(Path::new("C:/Local").join("desilt").join("journal"))
        );
        assert_eq!(unset, Err("%LocalAppData% is not set".to_owned()));
    }

    #[test]
    fn window_without_rules_opens_and_a_smoke_run_without_rules_fails() {
        let folder = TempDir::new().unwrap();
        let file = folder.path().join("Winapp2.ini");
        fs::write(
            &file,
            "[Some Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Some|*\n",
        )
        .unwrap();
        let smoke = Some((Instant::now(), NonZeroU16::MIN));
        let wanted = |file: Option<&Path>| Wanted {
            base: Base::Winapp2,
            file: file.map(Path::to_owned),
            is_on: true,
        };
        let with_rules = || source::load([wanted(Some(&file))], None);
        let without = || source::load([wanted(None)], None);
        let gone = folder.path().join("gone.ini");
        let further = Wanted {
            base: Base::Winapp3,
            ..wanted(Some(&gone))
        };
        let with_one_unread = || source::load([wanted(Some(&file)), further.clone()], None);
        let logs = || journals(None);

        assert!(app(with_rules(), logs(), smoke).is_ok());
        assert!(app(with_rules(), logs(), None).is_ok());
        assert!(app(without(), logs(), None).is_ok());
        let why = app(without(), logs(), smoke).unwrap_err();
        assert!(
            why.starts_with(r"Could not find `rules\Winapp2.ini` "),
            "{why}"
        );
        assert!(app(with_one_unread(), logs(), None).is_ok());
        let why = app(with_one_unread(), logs(), smoke).unwrap_err();
        assert!(why.starts_with("cannot read `"), "{why}");
    }

    #[test]
    fn file_named_on_the_command_line_is_the_only_rule_base_of_the_run() {
        let folder = TempDir::new().unwrap();
        let program = folder.path().join("desilt.exe");
        fs::create_dir(folder.path().join("rules")).unwrap();
        let shipped = |name: &str| {
            let file = folder.path().join("rules").join(name);
            fs::write(&file, "; Version: 260915\n").unwrap();
            file
        };
        let (main, own) = (shipped("Winapp2.ini"), shipped("Developer.ini"));
        let named = Path::new("named.ini");
        let mut both = InUse::default();
        both.set(Base::Winapp3, true);
        both.set(Base::Developer, true);
        both.set(Base::Winapp2, false);

        let with_a_name = wanted(Some(named), both, Some(&program), None);
        let without = wanted(None, InUse::default(), Some(&program), None);

        let files = |wanted: &[Wanted; 3]| wanted.each_ref().map(|wanted| wanted.file.clone());
        let developer = wanted(Some(&own), InUse::default(), Some(&program), None);
        assert_eq!(files(&developer), [None, None, Some(own.clone())]);
        assert!(developer[2].is_on);
        assert_eq!(files(&with_a_name), [Some(named.to_owned()), None, None]);
        assert_eq!(files(&without), [Some(main), None, Some(own)]);
        assert_eq!(
            with_a_name.each_ref().map(|wanted| wanted.is_on),
            [true, false, false]
        );
        let at_first = without.each_ref().map(|wanted| wanted.is_on);
        assert_eq!(at_first, [true, false, false]);
        let (chosen, own) = (PathBuf::from("chosen.ini"), PathBuf::from("own.ini"));
        let settings = Settings {
            own_rules: Some(chosen.clone()),
            ..Settings::default()
        };
        let own_of =
            |rules: Option<&Path>, own: Option<&PathBuf>| own_rules(rules, own.cloned(), &settings);
        assert_eq!(own_of(None, None), Some(chosen));
        let of_the_program = |named: Option<&Path>| {
            let rules = built_in(named);
            rules.into_iter().map(|rule| rule.name).collect::<Vec<_>>()
        };
        let of_its_own = ["Windows Recycle Bin", "Recycle Bin of Removed Accounts"];
        assert_eq!(of_the_program(None), of_its_own);
        assert_eq!(of_the_program(Some(named)), [""; 0]);
        assert_eq!(own_of(Some(named), None), None);
        assert_eq!(own_of(Some(named), Some(&own)), Some(own.clone()));
        assert_eq!(own_of(None, Some(&own)), Some(own));
    }
}

#[cfg(unix)]
#[test]
fn a_named_developer_file_replaces_all_bundled_bases() {
    let tree = tempfile::tempdir().unwrap();
    let program = tree.path().join("desilt");
    let developer = tree.path().join("rules/Developer.ini");
    std::fs::create_dir(tree.path().join("rules")).unwrap();
    std::fs::write(&developer, "; Developer.ini").unwrap();
    let shipped = wanted(None, InUse::default(), Some(&program), None);
    assert_eq!(shipped[2].file.as_deref(), Some(developer.as_path()));
    let defaults = wanted(None, InUse::default(), None, None);
    assert_eq!(
        defaults.each_ref().map(|item| item.is_on),
        [true, false, false]
    );
    assert!(defaults.iter().all(|item| item.file.is_none()));
    let custom = tree.path().join("custom.ini");
    let single = wanted(Some(&custom), InUse::default(), None, None);
    assert_eq!(single[0].base, Base::System);
    assert_eq!(single[0].file.as_deref(), Some(custom.as_path()));
    assert!(single[0].is_on);
    assert!(
        single[1..]
            .iter()
            .all(|base| !base.is_on && base.file.is_none())
    );
    let named = wanted(Some(&developer), InUse::default(), None, None);
    assert_eq!(
        named.each_ref().map(|item| item.is_on),
        [false, false, true]
    );
    assert_eq!(named[2].base, Base::Developer);
    let saved = Settings {
        own_rules: Some(tree.path().join("personal.ini")),
        ..Settings::default()
    };
    assert_eq!(own_rules(None, None, &saved), saved.own_rules);
    assert_eq!(own_rules(Some(&developer), None, &saved), None);
    assert_eq!(named[2].file, Some(developer));
}

#[test]
fn a_window_without_settings_only_accepts_later_launches_after_the_relay_is_attached() {
    let app = App::new(Vec::new(), Environment::default(), None);
    assert!(app.relay().is_none());
    let first = instance::claim(None).unwrap();
    first.serve(app.relay());
    let app = app.with_tray(None, drop, &eframe::egui::Context::default());
    assert!(app.relay().unwrap().pass(tray::Wake::Show));
}

#[cfg(unix)]
#[test]
fn journal_location_requires_application_data() {
    assert_eq!(
        journals(Some(OsString::from("/tmp/data"))),
        Ok(PathBuf::from("/tmp/data/desilt/journal"))
    );
    assert_eq!(
        journals(None).unwrap_err(),
        "No absolute application data directory is available"
    );
}
