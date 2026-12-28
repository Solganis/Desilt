use std::fs;

use desilt_core::environment::Environment;
use eframe::egui::{Theme, vec2};
use egui_kittest::kittest::Queryable;
use rstest::rstest;
use tempfile::TempDir;

use super::tests::{exit_window, sized, window};
use super::*;
use crate::program::Phase;
use crate::program::checks::{expecting, feed_name, offered, offered_name};
use crate::testing::{painted_whole, run_until};

fn phase(app: &App) -> &Phase {
    app.program.as_ref().unwrap().phase()
}

#[test]
fn a_restart_request_is_ignored_without_a_package_and_during_a_scan() {
    let folder = TempDir::new().unwrap();
    let mut app = App::new(Vec::new(), Environment::default(), None);
    let restart = crate::prefs::Asked::Program(crate::program::Action::Restart);
    let context = egui::Context::default();
    app.answer_settings(restart, &context);
    let app = app.with_program(Some(expecting(offered(folder.path()), true)));
    let mut harness = window(app);
    harness.state_mut().answer_settings(restart, &context);
    harness
        .state_mut()
        .answer_settings(crate::prefs::Asked::AutoUpdate(true), &context);
    run_until(&mut harness, |app| matches!(phase(app), Phase::Ready(_)));
    let app = harness.state_mut();
    app.start_scan(context.clone());
    app.answer_settings(restart, &context);
    assert!(matches!(phase(app), Phase::Ready(_)));
    app.stop();
    run_until(&mut harness, |app| matches!(app.state, State::Stopped));
}

#[rstest]
#[case(Theme::Dark, 760.0, 420.0)]
#[case(Theme::Light, 1280.0, 720.0)]
fn manual_updates_need_an_explicit_download_then_restart(
    #[case] theme: Theme,
    #[case] width: f32,
    #[case] height: f32,
) {
    let folder = TempDir::new().unwrap();
    let program = expecting(offered(folder.path()), true);
    let app = App::new(Vec::new(), Environment::default(), None)
        .with_settings(Settings::parse("updates=At start"), None, settings::utc)
        .with_program(Some(program));
    let mut harness = sized(app, vec2(width, height));
    harness.ctx.set_theme(theme);
    harness.run();
    assert!(matches!(phase(harness.state()), Phase::Idle));
    harness.get_by_label("Settings").click();
    harness.run();
    let whole = painted_whole(&harness);
    for label in ["About Desilt", "Check app", "Auto-update"] {
        assert!(whole.iter().any(|text| text == label), "{whole:?}");
    }
    harness.get_by_label("Check app").click();
    run_until(&mut harness, |app| {
        matches!(phase(app), Phase::Available(_))
    });
    assert!(!folder.path().join("packages").join(offered_name()).exists());
    harness.get_by_label("Download").click();
    run_until(&mut harness, |app| matches!(phase(app), Phase::Ready(_)));
    assert!(
        painted_whole(&harness)
            .iter()
            .any(|text| text == "Restart & install")
    );
    harness.get_by_label("Restart & install").click();
    harness.run();
    assert!(matches!(phase(harness.state()), Phase::Scheduled));
    exit_window(harness.state_mut());
}

#[test]
fn auto_installs_only_at_exit_and_can_be_switched_off_even_after_download() {
    let folder = TempDir::new().unwrap();
    let program = expecting(offered(folder.path()), false);
    let kept = folder.path().join("settings.txt");
    let app = App::new(Vec::new(), Environment::default(), None)
        .with_settings(Settings::default(), Some(kept.clone()), settings::utc)
        .with_program(Some(program));
    let mut harness = window(app);
    harness.run();
    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Auto-update Desilt").click();
    run_until(&mut harness, |app| matches!(phase(app), Phase::Ready(_)));
    let enabled = Settings::load(&kept);
    assert!(enabled.auto_update);
    assert_eq!(enabled.updates, settings::Updates::Never);
    harness.get_by_label("Auto-update Desilt").click();
    harness.run();
    exit_window(harness.state_mut());
    assert!(!Settings::load(&kept).auto_update);
    assert!(matches!(phase(harness.state()), Phase::Ready(_)));

    let other = TempDir::new().unwrap();
    let next = App::new(Vec::new(), Environment::default(), None)
        .with_settings(enabled, None, settings::utc)
        .with_program(Some(expecting(offered(other.path()), false)));
    let mut next = window(next);
    run_until(&mut next, |app| matches!(phase(app), Phase::Ready(_)));
    exit_window(next.state_mut());
    assert!(matches!(phase(next.state()), Phase::Scheduled));
}

#[test]
fn a_failed_check_can_be_retried_without_changing_the_preference() {
    let folder = TempDir::new().unwrap();
    let program = offered(folder.path());
    let index = folder.path().join(feed_name());
    let data = fs::read_to_string(&index).unwrap();
    fs::write(&index, r#"{"Assets":[]}"#).unwrap();
    let app = App::new(Vec::new(), Environment::default(), None).with_program(Some(program));
    let mut harness = window(app);
    harness.run();
    harness.get_by_label("Settings").click();
    harness.run();
    harness.get_by_label("Check app").click();
    run_until(&mut harness, |app| matches!(phase(app), Phase::Failed(_)));
    harness.get_by_label("No published package found");
    fs::write(index, data.replace("0.2.0", "0.1.0")).unwrap();
    harness.get_by_label("Retry").click();
    run_until(&mut harness, |app| matches!(phase(app), Phase::Current));
    assert!(!harness.state().settings.auto_update);
}
