//! What the tests of the rules share: a scan that was made up, and the window around it.

use std::path::Path;

use desilt_core::scan::FoundDirectory;
use desilt_core::winapp2;
use eframe::egui::accesskit::{Role, Toggled};
use eframe::egui::{Align, Color32, Layout, Ui, UiBuilder, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use super::*;
use crate::testing::{filled, themed};

const RULES: &str = "[App Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Cache|*\n\n\
                     [App Cookies *]\nDetectFile=C:\\\nWarning=Signs you out.\nFileKey1=C:\\Cookies|*\n\n\
                     [App Logs *]\nDetectFile=C:\\\nFileKey1=C:\\Cache|*.log\n\n\
                     [Tool *]\nDetectFile=C:\\\nFileKey1=C:\\Tool|*\n";

pub fn scan(directory: &str, files: &[(&str, u64)], problems: Vec<ScanProblem>) -> RuleScan {
    let files = files.iter().copied();
    let directory = FoundDirectory::new(Path::new(directory), files).unwrap();
    RuleScan::new(vec![directory], problems)
}

/// Caches and logs are junk and share `app.log`. Cookies are personal, with a warning, a
/// folder that could not be read and a file that is kept. Tool is unsorted, with six files.
pub fn found(unexamined: &[PathBuf]) -> Found {
    let rules = winapp2::parse(RULES).rules;
    let locked = ScanProblem::Unreadable(PathBuf::from(r"C:\Cookies\Locked"));
    let kept = ScanProblem::Protected(PathBuf::from(r"C:\Cookies\Login Data"));
    let tool: Vec<(String, u64)> = (1..=6).map(|size| (format!("t{size}.dat"), size)).collect();
    let tool: Vec<(&str, u64)> = tool
        .iter()
        .map(|(name, size)| (name.as_str(), *size))
        .collect();
    let scans = [
        scan(
            r"C:\Cache",
            &[("app.log", 1024), ("data.bin", 2048)],
            Vec::new(),
        ),
        scan(r"C:\Cookies", &[("cookies.db", 5000)], vec![locked, kept]),
        scan(r"C:\Cache", &[("app.log", 1024)], Vec::new()),
        scan(r"C:\Tool", &tool, Vec::new()),
    ];
    let scanned = rules.iter().zip(scans).enumerate();
    let scanned = scanned.map(|(place, (rule, scan))| Scanned::of(place, rule, scan));
    Found::new(scanned.collect(), unexamined)
}

/// The rules of `found` and two that found nothing: Aaa Caches is junk with a file that is
/// kept, Old Cookies is personal.
pub fn with_nothing_found() -> Found {
    let mut scanned = found(&[]).scanned;
    let source = "[Aaa Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Gone|*\n\n\
                  [Old Cookies *]\nDetectFile=C:\\\nFileKey1=C:\\Old|*\n";
    let rules = winapp2::parse(source).rules;
    let kept = ScanProblem::Protected(PathBuf::from(r"C:\Gone\Login Data"));
    let scans = [
        scan(r"C:\Gone", &[], vec![kept]),
        scan(r"C:\Old", &[], Vec::new()),
    ];
    let empty = rules.iter().zip(scans).enumerate();
    scanned.extend(empty.map(|(place, (rule, scan))| Scanned::of(4 + place, rule, scan)));
    Found::new(scanned, &[])
}

pub type Window = (Found, bool);

/// The summary, the rules and the files as the window lays them out, narrow or wide.
pub fn window(found: Found, is_narrow: bool) -> Harness<'static, Window> {
    let show = |ui: &mut Ui, (found, is_narrow): &mut Window| {
        let whole_window = UiBuilder::new().max_rect(ui.ctx().content_rect());
        ui.scope_builder(whole_window, |ui| {
            found.poll();
            let asked = found.show_summary(ui, *is_narrow);
            if let Some(asked) = asked {
                found.query = format!("asked for {asked:?}");
            }
            if *is_narrow && found.is_showing_files() {
                found.show_files(ui, None, true);
            } else if *is_narrow {
                found.show_rules(ui, true);
            } else {
                ui.horizontal_top(|ui| {
                    let half = Vec2::new(620.0, ui.available_height());
                    let down = Layout::top_down(Align::Min);
                    ui.allocate_ui_with_layout(half, down, |ui| found.show_rules(ui, false));
                    ui.vertical(|ui| found.show_files(ui, None, false));
                });
            }
        });
    };
    let size = if is_narrow {
        Vec2::new(760.0, 420.0)
    } else {
        Vec2::new(1280.0, 720.0)
    };
    let sized = Harness::builder().with_size(size);
    let mut harness = sized.build_ui_state(themed(show), (found, is_narrow));
    harness.run();
    harness
}

pub fn is_ticked(harness: &Harness<'_, Window>, name: &str) -> bool {
    let tick = harness.get_by_role_and_label(Role::CheckBox, name);
    tick.accesskit_node().toggled() == Some(Toggled::True)
}

/// How many cells of rows the last frame filled with `color`.
pub fn cells_filled(harness: &Harness<'_, Window>, color: Color32) -> usize {
    let rects = filled(harness, color).into_iter();
    rects.filter(|rect| rect.height() >= 32.0).count()
}

pub fn is_in_order(window: &Window) -> bool {
    window.0.chosen().is_some_and(|chosen| !chosen.is_sorting())
}
