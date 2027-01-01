use desilt_core::environment::Environment;
use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use tempfile::TempDir;

use super::logs::{history, log_title};
use super::*;
use crate::app::tests::{is_done, two_files_of_a_base, window};
use crate::app::{Dialog, State};
use crate::locale::Language;
use crate::settings::{self, Profile, Settings};
use crate::testing::{filled, inked, painted_whole, run_until};

fn fixture() -> (TempDir, Harness<'static, App>) {
    let (directory, loaded) = two_files_of_a_base();
    let root = directory.path();
    let settings = root.join("settings.txt");
    fs::create_dir_all(root.join(".m2/repository")).unwrap();
    let env = Environment::default().with("UserProfile", [root.display().to_string()]);
    let app = App::new(loaded.rules, env, None)
        .with_journals(Ok(root.join("journal")), "attrib")
        .with_bases(loaded.bases)
        .with_settings(Settings::default(), Some(settings), settings::utc)
        .with_picks(Picks {
            file: |_| Some(std::env::temp_dir().join("file.txt")),
            folder: |_| Some(std::env::temp_dir().join("project")),
        });
    (directory, window(app))
}

fn press(harness: &mut Harness<'_, App>, label: &str) {
    harness.get_by_label(label).click();
    harness.run_steps(3);
}

fn show_cache_files(view: &mut Harness<'_, App>) {
    view.get_by_role_and_label(Role::Label, "Program Caches")
        .click();
    run_until(
        view,
        |app| matches!(&app.state, State::Done(found) if found.chosen().is_some_and(crate::files::Chosen::is_largest_first)),
    );
}

fn load(harness: &mut Harness<'_, App>, name: &str) {
    harness.get_by_label(name).click();
    run_until(
        harness,
        |app| matches!(&app.dialog,Some(Dialog::Library(page)) if page.job.is_none()),
    );
}

#[test]
fn preferences_persist_and_translate_the_window() {
    let (dir, mut view) = fixture();
    press(&mut view, "Settings");
    press(&mut view, "Preferences");
    load(&mut view, "Managed caches");
    view.get_by_label("Enable Developer in Settings to inspect caches");
    assert!(view.query_by_label("Inspect").is_none());
    view.get_by_label_contains(".m2/repository");
    view.get_by_label_contains("docker system df");
    press(&mut view, "Back to preferences");
    for control in [
        "Add file",
        "Add folder",
        "Add folder",
        "Add project",
        "Manual",
        "Group rules by application",
        "Move files to Desilt Trash",
    ] {
        if matches!(
            control,
            "Group rules by application" | "Move files to Desilt Trash"
        ) {
            view.get_by_role_and_label(Role::CheckBox, control).click();
            view.run_steps(3);
        } else {
            press(&mut view, control);
        }
    }
    view.get_by_role(Role::ComboBox).click();
    view.run_steps(3);
    assert!(painted_whole(&view).contains(&"Русский".to_owned()));
    press(&mut view, "Русский");
    press(&mut view, "К настройкам");
    assert!(painted_whole(&view).iter().any(|s| s == "Настройки"));
    let settings = Settings::load(&dir.path().join("settings.txt"));
    let prefs = &settings.preferences;
    assert_eq!(prefs.profile, Profile::Manual);
    assert_eq!(prefs.language, Language::Russian);
    assert!(prefs.grouped && prefs.quarantine);
    assert_eq!(prefs.paths.len(), 2);
    assert_eq!(prefs.projects.len(), 1);
    assert!(!settings.auto_update);
    press(&mut view, "Параметры");
    view.get_all_by_label("Убрать").next().unwrap().click();
    view.run();
    press(&mut view, "Только кеши");
    press(&mut view, "К настройкам");
    let prefs = Settings::load(&dir.path().join("settings.txt")).preferences;
    assert_eq!(prefs.paths.len(), 1);
    assert_eq!(prefs.profile, Profile::Caches);
    view.key_press(Key::Escape);
    view.run();
    press(&mut view, "Сканировать");
    run_until(&mut view, is_done);
    view.get_by_label("Очистить 2,0 KiB");
    view.key_press(Key::Delete);
    view.run();
    view.get_by_label("Переместить 2 файла в корзину Desilt?");
    crate::locale::set(Language::English);
}

#[test]
fn enabled_developer_lists_managed_tools_and_returns_to_preferences_in_two_steps() {
    let (_dir, mut view) = fixture();
    view.state_mut().settings.bases.set(Base::Developer, true);
    // Without a configured home, inspection cannot launch a program on the host.
    view.state_mut().environment = Environment::default();
    press(&mut view, "Settings");
    press(&mut view, "Preferences");
    view.get_by_label_contains("Desilt checks added projects");
    load(&mut view, "Managed caches");
    assert_eq!(view.get_all_by_label("Inspect").count(), 4);
    view.get_all_by_label("Inspect").next().unwrap().click();
    let inspected = |app: &App| {
        matches!(&app.dialog, Some(Dialog::Library(page))
        if page.panel.as_ref().is_some_and(|panel| panel.back_label() == "Back to list" && !panel.busy()))
    };
    run_until(&mut view, inspected);
    view.get_by_label("Tool not found");
    press(&mut view, "Back to list");
    assert_eq!(view.get_all_by_label("Inspect").count(), 4);
    press(&mut view, "Back to preferences");
    view.get_by_label("Add project");
}

#[test]
fn preference_switches_use_the_whole_row_and_one_tab_stop_each() {
    let (_dir, mut view) = fixture();
    press(&mut view, "Settings");
    press(&mut view, "Preferences");
    let group = "Group rules by application";
    let quarantine = "Move files to Desilt Trash";
    let first = view.get_by_role_and_label(Role::CheckBox, group);
    assert!(first.rect().width() >= 500.0);
    first.focus();
    view.run_steps(2);
    view.key_press(Key::Tab);
    view.run_steps(2);
    let second = view.get_by_role_and_label(Role::CheckBox, quarantine);
    assert!(second.is_focused());
    assert!(second.rect().width() >= 500.0);
    view.key_press(Key::Space);
    view.run_steps(2);
    press(&mut view, "Back to settings");
    let prefs = &view.state().settings.preferences;
    assert!(!prefs.grouped && prefs.quarantine);
}

#[rstest::rstest]
fn language_popup_fits_the_small_window_and_escape_only_closes_the_list(
    #[values(egui::Theme::Light, egui::Theme::Dark)] theme: egui::Theme,
) {
    let (_dir, loaded) = two_files_of_a_base();
    let app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
    let mut view = crate::app::tests::sized(app, egui::vec2(760.0, 420.0));
    view.ctx.set_theme(theme);
    view.state_mut().open_settings();
    view.run_steps(3);
    press(&mut view, "Preferences");
    view.get_by_role_and_label(Role::ComboBox, "Language")
        .click();
    view.run_steps(3);
    let painted = painted_whole(&view);
    let palette = theme::Palette::of(theme);
    let option = view.get_by_label("Deutsch").rect();
    let panels = filled(&view, palette.background);
    assert!(
        panels.iter().any(|rect| rect.width() < 220.0
            && rect.height() > 190.0
            && rect.contains(option.center())),
        "{theme:?}: {panels:?}"
    );
    assert!(
        inked(&view, "Deutsch")
            .iter()
            .any(|(ink, _)| *ink == palette.text_muted || *ink == palette.text)
    );
    for language in Language::ALL {
        assert!(
            painted
                .iter()
                .any(|text| text == theme::language_name(&view.ctx, language)),
            "{language:?}: {painted:?}"
        );
    }
    view.key_press(Key::Escape);
    view.run_steps(3);
    view.get_by_role(Role::ComboBox);
    assert!(view.query_by_label("Deutsch").is_none());
    view.run();
}

#[test]
fn switching_languages_preserves_the_selected_files_and_updates_the_confirmation() {
    let (dir, mut view) = fixture();
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    show_cache_files(&mut view);
    press(&mut view, "Select file 1");
    for language in [Language::German, Language::Ukrainian, Language::English] {
        press(&mut view, tr("Settings"));
        press(&mut view, tr("Preferences"));
        view.get_by_role(Role::ComboBox).click();
        view.run_steps(3);
        press(&mut view, language.name());
        assert_eq!(crate::locale::current(), language);
        assert_eq!(
            Settings::load(&dir.path().join("settings.txt"))
                .preferences
                .language,
            language
        );
        view.get_by_role_and_label(Role::CheckBox, tr("Group rules by application"))
            .click();
        view.run_steps(3);
        press(&mut view, tr("Back to settings"));
        view.key_press(Key::Escape);
        view.run_steps(3);
        assert!(matches!(&view.state().state, State::Done(found) if found.plan().files == 1));
        view.key_press(Key::Delete);
        view.run_steps(3);
        let file = crate::text::counted(1, "file");
        view.get_by_label(&message("Permanently delete {}?", &[&file]));
        press(&mut view, tr("Cancel"));
    }
}

#[test]
fn catalogue_explains_targets_and_only_excludes_after_an_explicit_choice() {
    let (dir, mut view) = fixture();
    let empty = dir.path().join("empty.ini");
    fs::write(&empty, "").unwrap();
    let [first, second, _] = Base::DESKTOP;
    let bases = &mut view.state_mut().bases;
    bases[0].base = first;
    bases[1].base = second;
    bases[1].file = Some(empty);
    press(&mut view, "Settings");
    load(&mut view, "Browse rules");
    press(&mut view, second.name());
    view.get_by_label("No matching rules installed");
    press(&mut view, first.name());
    view.get_by_role(Role::TextInput).focus();
    view.run();
    view.get_by_role(Role::TextInput)
        .type_text("not-a-known-rule");
    view.run_steps(3);
    view.get_by_label("No matching rules installed");
    press(&mut view, "Clear search");
    press(&mut view, "Program Caches");
    view.get_by_label_contains("*.tmp");
    press(&mut view, "Back to list");
    view.get_all_by_label("Exclude").next().unwrap().click();
    view.run();
    press(&mut view, "Include");
    view.get_all_by_label("Exclude").next().unwrap().click();
    view.run();
    press(&mut view, "Back to settings");
    assert_eq!(
        Settings::load(&dir.path().join("settings.txt"))
            .preferences
            .rules,
        ["Program Cookies"]
    );
    press(&mut view, "Preferences");
    press(&mut view, "Remove");
    press(&mut view, "Back to settings");
    load(&mut view, "History");
    view.get_by_label("No cleaning history");
    press(&mut view, "Back to settings");
    let log = dir.path().join("journal").join("clean-1.txt");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "test log").unwrap();
    load(&mut view, "History");
    fs::remove_file(&log).unwrap();
    press(&mut view, "clean-1");
    view.get_by_label("Back to list");
}

#[test]
fn quarantine_through_the_window_records_restores_and_discards_only_after_confirmation() {
    let (dir, mut view) = fixture();
    view.state_mut().settings.preferences.quarantine = true;
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    press(&mut view, "Clean 2.0 KiB");
    press(&mut view, "Move to Trash");
    run_until(&mut view, |app| matches!(app.state, State::Cleaned(_)));
    view.state_mut().settings.preferences.quarantine = false;
    view.run_steps(2);
    view.get_by_label("Moved to Desilt Trash · 2 files, 2.0 KiB");
    assert!(view.state().settings.last_clean.is_none());
    let home = dir.path();
    let vault = Vault::open(home).unwrap();
    let items = vault.inventory().unwrap().0;
    assert_eq!(items.len(), 2);
    press(&mut view, "Settings");
    load(&mut view, "History");
    let logs = history(&home.join("journal")).unwrap();
    view.get_by_label(&log_title(&logs[0])).click();
    view.run();
    view.get_by_label("Moved to Desilt Trash · 2 files · 2.0 KiB");
    assert!(
        view.query_by_label_contains("about to quarantine")
            .is_none()
    );
    press(&mut view, "Back to list");
    view.get_all_by_label("Restore").next().unwrap().click();
    view.run();
    press(&mut view, "Cancel");
    assert_eq!(vault.inventory().unwrap().0.len(), 2);
    view.get_all_by_label("Restore").next().unwrap().click();
    view.run();
    fs::write(items[0].path(), b"replacement").unwrap();
    press(&mut view, "Restore file");
    assert_eq!(fs::read(items[0].path()).unwrap(), b"replacement");
    fs::remove_file(items[0].path()).unwrap();
    view.get_all_by_label("Restore").next().unwrap().click();
    view.run();
    press(&mut view, "Restore file");
    assert!(items[0].path().exists());
    press(&mut view, "Delete");
    press(&mut view, "Delete permanently");
    assert_eq!(vault.inventory().unwrap().0, []);
    let records = history(&home.join("journal")).unwrap();
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .any(|file| fs::read_to_string(file).unwrap().contains("[Quarantine]"))
    );
    assert!(record_warning(Some(io::Error::other("full"))).ends_with("full"));
}

#[test]
fn a_failed_discard_keeps_the_item_in_history_and_explains_the_failure() {
    let (dir, mut view) = fixture();
    view.state_mut().settings.preferences.quarantine = true;
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    press(&mut view, "Clean 2.0 KiB");
    press(&mut view, "Move to Trash");
    run_until(&mut view, |app| matches!(app.state, State::Cleaned(_)));
    press(&mut view, "Settings");
    let blocked = dir.path().join("wrong");
    fs::write(&blocked, b"occupied").unwrap();
    let home = dir.path();
    let vault = Vault::open(home).unwrap();
    for (target, reason) in [
        (None, "No log folder"),
        (Some(blocked), "cannot create the journal"),
        (Some(home.join("journal")), "Could not permanently delete"),
    ] {
        view.state_mut().journals = target.ok_or_else(|| "No log folder".to_owned());
        load(&mut view, "History");
        if reason.starts_with("Could not") {
            // Another window restored the file after this window read the list.
            let items = vault.inventory().unwrap().0;
            vault.restore(&items[0]).unwrap().recorded.unwrap();
        }
        view.get_all_by_label("Delete").next().unwrap().click();
        view.run_steps(3);
        press(&mut view, "Delete permanently");
        assert!(matches!(&view.state().dialog, Some(Dialog::Library(page))
            if page.message.contains(reason) && page.vault.as_ref().unwrap().1.len() == 2));
        press(&mut view, "Back to settings");
    }
    assert_eq!(vault.inventory().unwrap().0.len(), 1);
}

#[test]
fn search_and_partial_clean_preserve_the_unticked_file() {
    let (dir, mut view) = fixture();
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    show_cache_files(&mut view);
    let field = view.get_all_by_role(Role::TextInput).last().unwrap();
    field.focus();
    view.run();
    view.get_all_by_role(Role::TextInput)
        .last()
        .unwrap()
        .type_text("LARGE");
    run_until(
        &mut view,
        |app| matches!(&app.state,State::Done(found) if found.chosen().is_some_and(|c|c.rows()==1)),
    );
    press(&mut view, "Select file 1");
    press(&mut view, "Clean 10 B");
    press(&mut view, "Delete permanently");
    run_until(&mut view, |app| matches!(app.state, State::Cleaned(_)));
    assert!(dir.path().join("Cache/b-large.tmp").exists());
    assert!(!dir.path().join("Cache/a-small.tmp").exists());
}

#[test]
fn rule_scrollbar_stays_at_the_right_edge_when_names_change() {
    let (_dir, mut view) = fixture();
    let mut page = Library::new(Page::Rules, view.state(), &view.ctx);
    page.job.take().unwrap().wait();
    page.rules = (0..400)
        .map(|index| {
            let name = if index < 200 {
                format!("R{index}")
            } else {
                format!("Another example with a longer name {index}")
            };
            (Base::DESKTOP[0], Rule::new(name))
        })
        .collect();
    view.state_mut().dialog = Some(Dialog::Library(Box::new(page)));
    view.run();
    let bar = view.get_by_role(Role::ScrollBar).rect();
    let back = view.get_by_label("Back to settings").rect();
    assert!(
        (bar.right() - back.right()).abs() <= 1.0,
        "{bar:?} {back:?}"
    );
    assert!(bar.width() >= 11.0);
    let handle = |view: &Harness<'_, App>| {
        let ink = theme::Palette::of(view.ctx.theme()).text_muted;
        let thumb = filled(view, ink)
            .into_iter()
            .find(|rect| rect.height() >= 43.0 && bar.contains(rect.center()))
            .unwrap();
        assert!((thumb.width() - 9.0).abs() <= 0.5, "{thumb:?}");
        thumb
    };
    let top = handle(&view);
    view.hover_at(view.get_by_label("R0").rect().center());
    view.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -24000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    view.run_steps(16);
    let bottom = handle(&view);
    assert_eq!(view.get_by_role(Role::ScrollBar).rect(), bar);
    assert!(bottom.top() > top.bottom(), "{bottom:?}");
    assert!(
        painted_whole(&view)
            .iter()
            .any(|text| text.ends_with("399"))
    );
}

#[test]
fn developer_history_distinguishes_a_request_from_a_finished_operation() {
    let (dir, mut view) = fixture();
    let journal = dir.path().join("journal");
    fs::create_dir_all(&journal).unwrap();
    let path = journal.join("clean-20261218T032735Z.txt");
    let requested = "deleted 20261218T032735Z\nmanaged: requested uv cache prune\n";
    fs::write(&path, requested).unwrap();
    press(&mut view, "Settings");
    load(&mut view, "History");
    let title = log_title(&path);
    press(&mut view, &title);
    view.get_by_label("Managed caches · uv cache prune");
    view.get_by_label("Unconfirmed");
    assert!(view.query_by_label("Operation complete").is_none());
    press(&mut view, "Back to list");
    fs::write(&path, format!("{requested}managed: completed\n")).unwrap();
    press(&mut view, &title);
    view.get_by_label("Operation complete");
    press(&mut view, "Back to list");
    fs::write(&path, format!("Legacy log\n\n{requested}managed: failed\n")).unwrap();
    press(&mut view, &title);
    view.get_by_label("Legacy log");
    view.get_by_label("The tool failed or returned invalid data");
    assert!(view.query_by_label("Unconfirmed").is_none());
    assert!(view.query_by_label("Operation complete").is_none());
}

#[test]
fn log_list_rejects_a_replaced_file_and_works_without_a_system_opener() {
    let (dir, mut view) = fixture();
    let journal = dir.path().join("journal");
    fs::create_dir_all(&journal).unwrap();
    let path = journal.join("clean-1.txt");
    fs::write(&path, "").unwrap();
    press(&mut view, "Settings");
    load(&mut view, "History");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    press(&mut view, "Open log");
    view.get_by_label_contains("Not opened");
    press(&mut view, "clean-1");
    view.get_by_label_contains("Could not read the journal");
    press(&mut view, "Back to settings");
    fs::remove_dir(&path).unwrap();
    fs::write(&path, "").unwrap();
    view.state_mut().opener = None;
    load(&mut view, "History");
    assert!(view.query_by_label("Open log").is_none());
    press(&mut view, "clean-1");
    view.get_by_label("Empty log");
    assert!(view.query_by_label("Open log").is_none());
}

#[test]
fn history_can_open_the_original_log_and_reports_an_incomplete_operation() {
    let (dir, mut view) = fixture();
    let journal = dir.path().join("journal");
    fs::create_dir_all(&journal).unwrap();
    let path = journal.join("clean-20261218T032735Z.txt");
    fs::write(
        &path,
        "deleted 20261218T032735Z\n[Cache]\n+ batch 1: about to delete 1\n12\tpending.tmp\n",
    )
    .unwrap();
    view.state_mut().opener = Some(crate::app::options::tests::recording_opener(dir.path()));
    press(&mut view, "Settings");
    load(&mut view, "History");
    let title = log_title(&path);
    press(&mut view, "Open log");
    let note = dir.path().join("opened.txt");
    run_until(&mut view, |_| {
        fs::read_to_string(&note).is_ok_and(|text| text.trim() == path.to_string_lossy())
    });
    press(&mut view, &title);
    let painted = painted_whole(&view);
    for expected in ["Log incomplete", "Unconfirmed", "pending.tmp"] {
        assert!(painted.iter().any(|text| text == expected), "{painted:?}");
    }
    assert!(!painted.iter().any(|label| label.starts_with("Deleted ")));
    fs::remove_file(&path).unwrap();
    press(&mut view, "Open log");
    view.get_by_label_contains("Not opened");
}

#[test]
fn history_totals_exclude_kept_files_and_mark_a_stopped_rule() {
    let (dir, mut view) = fixture();
    let folder = dir.path().join("journal");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("clean-1.txt");
    fs::write(
        &path,
        "deleted 20261218T032735Z\n[Cache]\n+ batch 1: about to delete 2\n\
        28\tremoved.tmp\n120\tbusy.tmp\n- batch 1: deleted 1\n~ not deleted: busy.tmp\n\
        = stopped before the end, files: 1, bytes: 28\nstopped, rules not begun: 2\n",
    )
    .unwrap();
    press(&mut view, "Settings");
    load(&mut view, "History");
    press(&mut view, "clean-1");
    let painted = painted_whole(&view);
    for expected in [
        "Deleted 1 file · 28 B",
        "Cleaning stopped",
        "Kept",
        "busy.tmp",
    ] {
        assert!(painted.iter().any(|text| text == expected), "{painted:?}");
    }
    assert!(painted.iter().all(|line| !line.contains("batch ")));
}

#[test]
fn histories_ignore_unrelated_files_and_limit_long_previews() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("other.txt"), "other").unwrap();
    let log = root.join("clean-1.txt");
    assert_eq!(log_title(&log), "clean-1");
    fs::write(&log, vec![b'a'; 40_000]).unwrap();
    fs::write(root.join("clean-2.txt"), "two").unwrap();
    assert_eq!(
        history(root).unwrap(),
        [root.join("clean-2.txt"), log.clone()]
    );
    assert!(logs::read(&log).unwrap().warning.is_some());
}

#[test]
fn context_menu_and_rule_exclusions_preserve_file_choices_and_apply_on_rescan() {
    for (action, left) in [
        ("Always exclude file", 1),
        ("Always exclude folder", 0),
        ("Exclude rule", 0),
        ("Open folder", 2),
    ] {
        let (_dir, mut view) = fixture();
        view.state_mut().opener = Some("desilt-nonexistent-test-opener.exe");
        view.key_press(Key::F5);
        run_until(&mut view, is_done);
        show_cache_files(&mut view);
        press(&mut view, "Select file 1");
        if action != "Exclude rule" {
            view.get_by_label("a-small.tmp").click_secondary();
            view.run_steps(4);
        }
        press(&mut view, action);
        if action == "Open folder" {
            view.get_by_label_contains("Not opened:");
        }
        assert!(
            matches!(&view.state().state,State::Done(found) if found.plan().files==usize::from(left == 2))
        );
        view.key_press(Key::F5);
        run_until(&mut view, is_done);
        assert!(matches!(&view.state().state,State::Done(found) if found.plan().files==left));
    }
}

#[test]
fn history_reports_an_unavailable_journal_directory() {
    let (_dir, mut view) = fixture();
    view.state_mut().journals = Err("No log folder".into());
    press(&mut view, "Settings");
    load(&mut view, "History");
    view.get_by_label_contains("No log folder");
}

#[test]
fn unreadable_sources_and_missing_quarantine_metadata_are_reported() {
    let (dir, mut view) = fixture();
    let root = dir.path();
    let missing = root.join("Winapp2.ini");
    fs::remove_file(&missing).unwrap();
    fs::write(root.join("journal"), "wrong").unwrap();
    let vault = root.join(".desilt-quarantine");
    fs::write(&vault, "wrong").unwrap();
    press(&mut view, "Settings");
    load(&mut view, "Browse rules");
    let expected = format!(
        "Could not read rule base Winapp2 at `{}`: ",
        missing.display()
    );
    assert!(
        matches!(&view.state().dialog, Some(Dialog::Library(page)) if page.message.starts_with(&expected))
    );
    press(&mut view, "Back to settings");
    load(&mut view, "History");
    view.get_by_label_contains("Could not read Desilt Trash in `");
    press(&mut view, "Back to settings");
    fs::remove_file(&vault).unwrap();
    drop(Vault::open(root).unwrap());
    fs::write(vault.join("1.held"), "unknown").unwrap();
    load(&mut view, "History");
    view.get_by_label_contains("Unreadable Desilt Trash records");
    let job = Job::start(view.ctx.clone(), || panic!("no response"));
    let mut library = Library::new(Page::Preferences, view.state(), &view.ctx);
    library.job = Some(job);
    view.state_mut().dialog = Some(Dialog::Library(Box::new(library)));
    run_until(
        &mut view,
        |app| matches!(&app.dialog,Some(Dialog::Library(page)) if page.job.is_none()),
    );
    view.get_by_label("Could not read local data");
}

#[test]
fn changing_profile_invalidates_results_and_does_not_enable_project_deletion() {
    let (dir, mut view) = fixture();
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    press(&mut view, "Settings");
    press(&mut view, "Preferences");
    press(&mut view, "Manual");
    press(&mut view, "Back to settings");
    assert!(matches!(view.state().state, State::Idle));
    view.key_press(Key::Escape);
    view.run_steps(3);
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    assert!(matches!(&view.state().state,State::Done(found) if !found.has_files_to_clean()));
    view.state_mut().settings.preferences.quarantine = true;
    fs::write(dir.path().join(".desilt-quarantine"), "blocked").unwrap();
    view.get_by_role_and_label(Role::CheckBox, "Program Caches")
        .click();
    view.run_steps(3);
    press(&mut view, "Clean 2.0 KiB");
    press(&mut view, "Move to Trash");
    view.get_by_label_contains("Desilt Trash unavailable");
    assert!(dir.path().join("Cache/b-large.tmp").exists());
}

#[test]
fn absent_project_and_no_picker_leave_an_empty_local_preview() {
    let mut preferences = Preferences {
        language: Language::Russian,
        ..Default::default()
    };
    preferences.rules.push("bad\nupdates=At start".into());
    let settings = Settings {
        preferences,
        ..Default::default()
    };
    assert_eq!(
        Settings::parse(&settings.to_text()).updates,
        settings::Updates::Never
    );
    let rules = Base::Developer
        .parse(include_str!("../../../../../rules/Developer.ini"))
        .rules;
    let mut app =
        App::new(rules, Environment::default(), None).with_settings(settings, None, settings::utc);
    app.bases[0].standing = crate::source::Standing::Off;
    let mut view = window(app);
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    view.get_by_label("Ненужных файлов нет");
    press(&mut view, "Настройки");
    view.get_by_label("Отключено");
    press(&mut view, "Параметры");
    assert!(view.query_by_label("Добавить проект").is_none());
    crate::locale::set(Language::English);
}

#[rstest::rstest]
#[case(1280., 720., egui::Theme::Light)]
#[case(1280., 720., egui::Theme::Dark)]
#[case(760., 420., egui::Theme::Light)]
#[case(760., 420., egui::Theme::Dark)]
fn localized_controls_are_painted_inside_the_window(
    #[case] width: f32,
    #[case] height: f32,
    #[case] theme: egui::Theme,
    #[values(
        Language::English,
        Language::Russian,
        Language::Ukrainian,
        Language::German,
        Language::French,
        Language::Spanish,
        Language::Polish,
        Language::Portuguese,
        Language::Italian,
        Language::Turkish,
        Language::Chinese,
        Language::Japanese,
        Language::Korean
    )]
    language: Language,
) {
    let (_root, loaded) = two_files_of_a_base();
    let mut app = App::new(loaded.rules, Environment::default(), None).with_bases(loaded.bases);
    app.settings.preferences.language = language;
    app.settings.preferences.grouped = true;
    app.settings.preferences.quarantine = true;
    let mut view = crate::app::tests::sized(app, egui::vec2(width, height));
    view.ctx.set_theme(theme);
    view.run_steps(3);
    assert!(painted_whole(&view).contains(&tr("Scan").into()));
    view.key_press(Key::F5);
    run_until(&mut view, is_done);
    let painted = painted_whole(&view);
    let cleaning = message("Clean {}", &[&crate::text::format_size(2048)]);
    for expected in [
        tr("Rule"),
        tr("Find a rule"),
        tr("Size"),
        tr("Selected"),
        "Program Caches",
        &cleaning,
    ] {
        assert!(
            painted.iter().any(|text| text == expected),
            "{expected}: {painted:?}"
        );
    }
    show_cache_files(&mut view);
    let painted = painted_whole(&view);
    for expected in [
        tr("Find a file"),
        tr("Exclude rule"),
        "b-large.tmp",
        "a-small.tmp",
    ] {
        assert!(
            painted.iter().any(|text| text == expected),
            "{expected}: {painted:?}"
        );
    }
    let tick = view.get_by_label(&message("Select file {}", &[&1])).rect();
    assert!(
        tick.left() >= 0.0 && tick.right() <= width && tick.bottom() <= height,
        "{tick:?}"
    );
    view.key_press(Key::Delete);
    view.run_steps(3);
    let painted = painted_whole(&view);
    let files = crate::text::counted(2, "file");
    let question = message("Move {} to Desilt Trash?", &[&files]);
    let action = tr("Move to Trash");
    for expected in [
        question.as_str(),
        action,
        tr("Cancel"),
        tr("View selection"),
        tr("Space is freed when you empty Desilt Trash"),
    ] {
        assert!(
            painted.iter().any(|text| text == expected),
            "{expected}: {painted:?}"
        );
    }
    view.key_press(Key::Escape);
    view.run_steps(3);
    view.state_mut().open_settings();
    view.run_steps(3);
    let painted = painted_whole(&view);
    for page in ["Preferences", "Browse rules", "History"] {
        let label = tr(page);
        view.get_by_role_and_label(Role::Button, label);
        assert!(
            painted.contains(&label.into()),
            "{language:?} {label}: {painted:?}"
        );
    }
    press(&mut view, tr("Preferences"));
    let painted = painted_whole(&view);
    for expected in [
        tr("Back to settings"),
        theme::language_name(&view.ctx, language),
        tr("Reviewed"),
        tr("Rules for the same app appear together in scan results"),
        tr("Move files to Desilt Trash"),
    ] {
        assert!(
            painted.iter().any(|text| text == expected),
            "{expected}: {painted:?}"
        );
    }
    crate::locale::set(Language::English);
}
