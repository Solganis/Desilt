use desilt_core::class::Class;
use desilt_core::scan::Totals;
use eframe::egui::accesskit::Role;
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

fn focused(harness: &Harness<'_, Asked>) -> Vec<String> {
    let buttons = harness.query_all_by_role(Role::Button);
    let focused = buttons.filter(egui_kittest::Node::is_focused);
    focused
        .filter_map(|button| button.accesskit_node().label())
        .collect()
}

#[test]
fn dialog_says_what_would_go_and_stands_in_the_middle_over_a_dimmed_window() {
    let mut harness = window(Some(Confirm::new(plan(&[]))));
    let palette = Palette::of(harness.ctx.theme());

    let title = harness
        .get_by_label("Permanently delete 1,104 files?")
        .rect();
    let (cancel, delete) = (
        harness.get_by_label("Cancel").rect(),
        harness.get_by_label("Delete permanently").rect(),
    );
    let card = filled(&harness, palette.background);
    let card = card.iter().find(|card| card.contains_rect(title)).unwrap();

    assert_eq!(
        filled(&harness, palette.scrim),
        [harness.ctx.content_rect()]
    );
    assert!((card.width() - WIDTH).abs() < 0.6, "{card:?}");
    assert!((card.center().x - 640.0).abs() < 1.0 && (card.center().y - 338.0).abs() < 1.0);
    assert!((title.left() - card.left() - 20.0).abs() < 1.1, "{title:?}");
    assert_eq!(delete.size(), cancel.size());
    assert_eq!(delete.height(), 44.0);
    assert!(
        (delete.right() - card.right() + 20.0).abs() < 1.1,
        "{delete:?}"
    );
    assert!(
        (delete.left() - cancel.right() - 12.0).abs() < 0.6,
        "{cancel:?}"
    );
    assert_eq!(focused(&harness), ["Cancel"]);
    assert!(harness.query_by_role(Role::CheckBox).is_none());
    assert_eq!(filled(&harness, palette.danger), [delete]);
    assert!(harness.query_by_label("NVIDIA Shader Cache").is_none());
    harness.get_by_label_contains(SELECTION).click();
    harness.run();
    assert_eq!(focused(&harness), ["Back"]);
    assert!(harness.query_by_label("Delete permanently").is_none());
    harness.get_by_label(PERMANENT);
    harness.get_by_label(ONLY_LISTED);
    let cells = ["Junk", "5 rules", "1,000 files", "2.0 MiB"].map(|cell| {
        let cell = harness.get_by_label(cell).rect();
        (cell.left().round(), cell.center().y.round())
    });
    assert!(cells.iter().all(|cell| (cell.1 - cells[0].1).abs() < 0.5));
    let left = cells[0].0;
    assert_eq!(cells.map(|c| c.0)[..3], [left, left + 118.0, left + 226.0]);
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
    harness.get_by_label("Delete permanently").click();
    harness.run();

    assert_eq!(behind, []);
    assert_eq!(harness.state().1, [Answer::Cancel, Answer::Delete]);
}

#[test]
fn personal_cleanerml_warnings_are_in_selection_details() {
    use crate::rules::{Found, Scanned, testing::scan};

    let xml = r#"<cleaner id="Editor"><running type="exe">editor</running>
            <option id="History"><warning>Clears recent files, Editor Cookies</warning>
            <action command="delete" search="file" path="~/Editor/history"/></option>
            <option id="Cookies"><warning>Signs you out</warning>
            <action command="delete" search="file" path="~/Editor/cookies"/></option></cleaner>"#;
    let read = desilt_core::cleanerml::parse(xml);
    let rows =
        read.rules.iter().enumerate().map(|(index, rule)| {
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

    view.get_by_label_contains(SELECTION).click();
    view.run();
    view.get_by_label_contains("Personal data (2)").click();
    view.run();
    let visible = painted_whole(&view);
    for label in ["Editor History", &history, "Editor Cookies", &cookies] {
        assert!(visible.iter().any(|line| line == label), "{visible:?}");
    }
    view.get_by_label("Back").click();
    view.run();
    assert_eq!(focused(&view), ["View selection · 2 rules"]);
    assert_eq!(view.state().1, []);
}

#[test]
fn only_dangerous_rules_need_an_extra_confirmation() {
    let mut plan = plan(&["Edge History"]);
    plan.unreviewed = vec!["Windows Event Logs".into()];
    plan.rules.truncate(NAMED);
    let mut view = window(Some(Confirm::new(plan)));
    let submit = "Delete permanently";
    view.get_by_label(submit).click();
    view.run();
    assert_eq!(view.state().1, []);
    view.get_by_label_contains(SELECTION).click();
    view.run();
    view.get_by_label("Windows Event Logs");
    assert!(view.query_by_label_contains("more rule").is_none());
    view.key_press(Key::Escape);
    view.run();
    assert_eq!(view.state().1, []);
    view.get_by_role_and_label(Role::CheckBox, DANGEROUS)
        .click();
    view.run();
    view.get_by_label(submit).click();
    view.run();
    assert_eq!(view.state().1, [Answer::Delete]);
}

#[test]
fn running_apps_do_not_block_a_mixed_selection_or_change_what_is_chosen() {
    let mut selection = plan(&["Edge History"]);
    selection.developer = vec!["npm Logs".to_owned()];
    selection.restricted = vec!["Windows Logs".to_owned()];
    let mut confirm = Confirm::new(selection);
    confirm.running = Some(vec!["node.exe".into(), "firefox.exe".into()]);
    let mut view = window(Some(confirm));
    assert!(view.query_by_role(Role::CheckBox).is_none());
    assert!(view.query_by_label("node.exe").is_none());
    view.get_by_label_contains(APPS).click();
    view.run();
    view.get_by_label("node.exe");
    view.get_by_label("firefox.exe");
    assert!(view.query_by_label("Delete permanently").is_none());
    view.key_press(Key::Escape);
    view.run();
    assert!(focused(&view)[0].contains("2 processes"));
    view.get_by_label_contains(SELECTION).click();
    view.run();
    for (group, rule) in [
        ("Files to review (1)", "Windows Logs"),
        ("Developer files (1)", "npm Logs"),
    ] {
        view.get_by_label_contains(group).click();
        view.run();
        view.get_by_label(rule);
    }
    view.key_press(Key::Escape);
    view.run();
    view.get_by_label("Delete permanently").click();
    view.run();
    assert_eq!(view.state().1, [Answer::Delete]);
}

#[test]
fn failure_to_list_processes_is_not_a_process_or_a_veto() {
    let mut confirm = Confirm::new(plan(&[]));
    confirm.running = None;
    let mut view = window(Some(confirm));
    view.get_by_label("Could not check running applications");
    assert!(view.query_by_label_contains(APPS).is_none());
    view.get_by_label("Delete permanently").click();
    view.run();
    assert_eq!(view.state().1, [Answer::Delete]);
}

#[test]
fn trash_details_do_not_offer_permanent_deletion() {
    let mut confirm = Confirm::new(plan(&[]));
    confirm.quarantine = true;
    confirm.running = Some(vec!["chrome.exe".into()]);
    let mut view = window(Some(confirm));
    view.get_by_label_contains(APPS).click();
    view.run();
    view.get_by_label("chrome.exe");
    view.get_by_label("Back").click();
    view.run();
    view.get_by_label_contains(SELECTION).click();
    view.run();
    view.get_by_label_contains("Files in Desilt Trash still use disk space");
    view.key_press(Key::Escape);
    view.run();
    view.get_by_label("Move to Trash").click();
    view.run();
    assert_eq!(view.state().1, [Answer::Delete]);
}

#[test]
fn enter_cancels_and_never_deletes_and_the_keyboard_stays_in_the_dialog() {
    let mut harness = window(Some(Confirm::new(plan(&[]))));
    let mut walked = Vec::new();

    for _ in 0..4 {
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

    let delete = "Delete permanently";
    assert_eq!(
        walked,
        [delete, "View selection · 6 rules", "Cancel", delete]
    );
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
        "Delete permanently",
        "View selection",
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

#[test]
fn long_selection_can_be_read_by_keyboard_without_triggering_a_clean() {
    let rules: Vec<_> = (0..50)
        .map(|index| format!("Browser History {index}"))
        .collect();
    let mut view = window(Some(Confirm::new(plan(
        &rules.iter().map(String::as_str).collect::<Vec<_>>(),
    ))));
    view.get_by_label_contains(SELECTION).click();
    view.run();
    view.get_by_label_contains("Personal data (50)").click();
    view.run();
    let first = "Browser History 0".to_owned();
    assert!(painted_whole(&view).contains(&first));
    view.key_press(Key::PageDown);
    view.run_steps(20);
    assert!(!painted_whole(&view).contains(&first));
    view.key_press(Key::PageUp);
    view.run_steps(20);
    assert!(painted_whole(&view).contains(&first));
    assert_eq!(view.state().1, []);
}

#[test]
fn both_actions_remain_visible_with_large_counts_and_open_apps() {
    use crate::locale::Language;
    let show = |ui: &mut Ui, confirm: &mut Confirm| {
        let ctx = ui.ctx();
        confirm.show(ctx, ctx.content_rect());
    };
    let mut selection = plan(&["Browser History"]);
    selection.files = 123_026;
    let mut confirm = Confirm::new(selection);
    confirm.running = Some(
        ["cargo.exe", "firefox.exe", "node.exe", "python.exe"]
            .map(str::to_owned)
            .to_vec(),
    );
    let mut view = Harness::builder()
        .with_size(Vec2::new(760.0, 376.0))
        .build_ui_state(themed(show), confirm);
    view.run();
    for language in Language::ALL {
        theme::select_language(&view.ctx, language, false);
        for trash in [true, false] {
            let confirm = view.state_mut();
            confirm.quarantine = trash;
            confirm.is_new = true;
            view.run_steps(3);
            let painted = painted_whole(&view);
            let action = if trash {
                "Move to Trash"
            } else {
                "Delete permanently"
            };
            for expected in [
                tr(APPS),
                tr(SKIP),
                tr(SELECTION),
                tr("Cancel"),
                tr(action),
                &counted(4, "process"),
            ] {
                assert!(
                    painted.iter().any(|label| label == expected),
                    "{language:?}: {expected}: {painted:?}"
                );
            }
            let button = view.get_by_label(tr(action)).rect();
            assert!(
                button.bottom() <= 376.0 && button.right() <= 760.0,
                "{language:?}: {button:?}"
            );
        }
    }
    crate::locale::set(Language::English);
}
