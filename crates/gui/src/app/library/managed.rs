use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use desilt_core::journal::Journal;
use desilt_core::managed::{Error, Inventory, Preview, Tool};
use eframe::egui::{Align, Label, Layout, RichText, ScrollArea, Ui};

use crate::job::{Job, Poll};
use crate::locale::{diagnostics, message, tr};
use crate::text::format_size;
use crate::theme;
use crate::widgets::{BUTTON_HEIGHT, Kind, button, small_button, strip};

#[derive(Debug)]
pub(super) struct Panel {
    reference: String,
    enabled: bool,
    home: Option<PathBuf>,
    cache: Option<PathBuf>,
    directory: Option<PathBuf>,
    tool: Option<Tool>,
    job: Option<Job<Report>>,
    stop: Arc<AtomicBool>,
    report: Report,
    confirming: Option<Target>,
}

#[derive(Debug, Default)]
struct Report {
    preview: Option<Preview>,
    notice: String,
}

#[derive(Debug, Clone, Copy)]
enum Target {
    Cache,
    Model(usize),
}

impl Panel {
    pub(super) fn new(library: &super::Library, reference: String) -> Self {
        Self {
            reference,
            enabled: library.developer_enabled,
            home: library.user.clone(),
            cache: library.cache.clone(),
            directory: library.directory.clone(),
            tool: None,
            job: None,
            stop: Arc::default(),
            report: Report::default(),
            confirming: None,
        }
    }

    pub(super) fn back_label(&self) -> &'static str {
        if self.tool.is_some() {
            "Back to list"
        } else {
            "Back to preferences"
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn leave(&mut self) -> bool {
        if self.busy() || self.confirming.take().is_some() {
            return false;
        }
        self.report = Report::default();
        self.tool.take().is_none()
    }

    fn start(&mut self, ui: &Ui, tool: Tool, removal: Option<(Preview, Target)>) {
        let home = self.home.clone();
        let cache = self.cache.clone();
        let directory = self.directory.clone();
        self.report = Report::default();
        self.tool = Some(tool);
        let stop = Arc::clone(&self.stop);
        self.job = Some(Job::start(ui.ctx().clone(), move || {
            let result = update(
                tool,
                home.as_deref(),
                cache.as_deref(),
                directory.as_deref(),
                removal,
                &stop,
            );
            result.unwrap_or_else(|notice| Report {
                preview: None,
                notice,
            })
        }));
    }

    pub(super) fn show(&mut self, ui: &mut Ui, room: f32) {
        if let Some(job) = &self.job {
            self.report = match job.poll() {
                Poll::Running => {
                    super::loading(ui);
                    return;
                }
                Poll::Done(report) => report,
                Poll::Died => Report {
                    preview: None,
                    notice: tr("Could not read local data").into(),
                },
            };
            self.job = None;
        }
        ScrollArea::vertical()
            .id_salt(("managed", self.tool.is_some(), self.confirming.is_some()))
            .auto_shrink([false, true])
            .max_height(room)
            .show(ui, |ui| {
                if let Some(tool) = self.tool {
                    self.details(ui, tool);
                    return;
                }
                if self.enabled {
                    for tool in [Tool::Uv, Tool::Conda, Tool::Docker, Tool::Ollama] {
                        ui.push_id(name(tool), |ui| {
                            if heading(ui, tool) {
                                self.start(ui, tool, None);
                            }
                        });
                    }
                } else {
                    ui.add(Label::new(tr("Enable Developer in Settings to inspect caches")).wrap());
                }
                ui.separator();
                eframe::egui::CollapsingHeader::new(tr("Other tools and locations"))
                    .default_open(!self.enabled)
                    .show(ui, |ui| {
                        ui.add(Label::new(&self.reference).wrap());
                    });
            });
    }

    fn details(&mut self, ui: &mut Ui, tool: Tool) {
        if let (Some(target), Some(preview)) = (self.confirming, self.report.preview.as_ref()) {
            ui.label(RichText::new(tr(name(tool))).font(theme::strong(16.0)));
            describe(ui, preview.inventory(), preview.location(), Some(target));
            crate::screen::caution(
                ui,
                tr("Remove permanently without using Desilt Trash?"),
                Align::Min,
                theme::Palette::of(ui.ctx().theme()),
            );
            if matches!(target, Target::Cache) {
                ui.add(Label::new(tr("The size may change when the tool checks again")).wrap());
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if button(ui, Kind::Secondary, "Cancel").clicked() {
                    self.confirming = None;
                }
                if button(ui, Kind::Danger, "Delete").clicked()
                    && let Some(preview) = self.report.preview.take()
                {
                    self.confirming = None;
                    self.start(ui, tool, Some((preview, target)));
                }
            });
            return;
        }
        if heading(ui, tool) {
            self.start(ui, tool, None);
            return;
        }
        if !self.report.notice.is_empty() {
            ui.add(Label::new(&self.report.notice).wrap());
        }
        if let Some(preview) = &self.report.preview {
            self.confirming = describe(ui, preview.inventory(), preview.location(), None);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            self.stop.store(true, Ordering::Relaxed);
            job.wait();
        }
    }
}

fn update(
    tool: Tool,
    home: Option<&Path>,
    cache: Option<&Path>,
    directory: Option<&Path>,
    removal: Option<(Preview, Target)>,
    stop: &AtomicBool,
) -> Result<Report, String> {
    let refresh = removal.is_some();
    if let Some((preview, target)) = removal {
        let directory = directory.ok_or_else(|| tr("No log folder").to_owned())?;
        let journal = Journal::create_in(directory, SystemTime::now())
            .map_err(|error| diagnostics::journal(&error))?;
        let index = match target {
            Target::Model(index) => Some(index),
            Target::Cache => None,
        };
        preview.remove(index, &journal, stop).map_err(reason)?;
    }
    let result = home
        .ok_or(Error::Missing)
        .and_then(|home| tool.inspect(home, cache, stop));
    inspection_report(result, refresh)
}

fn inspection_report(result: Result<Preview, Error>, refresh: bool) -> Result<Report, String> {
    if refresh {
        let mut notice = tr("Operation complete").to_owned();
        let preview = result
            .map_err(|error| {
                notice.push_str(" · ");
                notice.push_str(tr("Could not refresh"));
                notice.push_str(" · ");
                notice.push_str(&reason(error));
            })
            .ok();
        Ok(Report { preview, notice })
    } else {
        result
            .map(|preview| Report {
                preview: Some(preview),
                notice: String::new(),
            })
            .map_err(reason)
    }
}

fn reason(error: Error) -> String {
    tr(match error {
        Error::Environments => {
            "Cleanup is disabled because this uv cache contains project \
                                environments"
        }
        Error::Missing => "Tool not found",
        Error::Offline => "Local service unavailable",
        Error::Invalid => "The tool failed or returned invalid data",
        Error::Timeout => "The operation timed out",
        Error::Changed => "Inspect the data again because it has changed",
        Error::Record => "Could not finish the record",
    })
    .to_owned()
}

fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::Uv => "Unused uv cache entries",
        Tool::Conda => "Conda package archives",
        Tool::Docker => "Dangling Docker build cache",
        Tool::Ollama => "Local Ollama models",
    }
}

fn heading(ui: &mut Ui, tool: Tool) -> bool {
    strip(
        ui,
        BUTTON_HEIGHT,
        Layout::right_to_left(Align::Center),
        |ui| {
            let clicked = small_button(ui, "Inspect").clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new(tr(name(tool))).font(theme::strong(14.0)));
            });
            clicked
        },
    )
}

fn describe(
    ui: &mut Ui,
    inventory: &Inventory,
    location: Option<&Path>,
    confirming: Option<Target>,
) -> Option<Target> {
    if let Some(path) = location {
        ui.add(Label::new(path.display().to_string()).wrap());
    }
    let summary = match inventory {
        Inventory::Models(models) if !models.is_empty() => {
            let mut chosen = None;
            for (index, model) in models.iter().enumerate() {
                if let Some(Target::Model(selected)) = confirming
                    && selected != index
                {
                    continue;
                }
                ui.separator();
                ui.add(Label::new(&model.name).wrap());
                ui.horizontal(|ui| {
                    ui.label(format_size(model.size));
                    ui.label(if model.loaded {
                        tr("Loaded")
                    } else {
                        tr("Idle")
                    });
                    if !model.loaded && confirming.is_none() && small_button(ui, "Remove").clicked()
                    {
                        chosen = Some(Target::Model(index));
                    }
                });
            }
            return chosen;
        }
        Inventory::Cache(size @ 1..) => message("Cache size · {}", &[&format_size(*size)]),
        Inventory::Archives(size @ 1..) => message("Estimated space · {}", &[&format_size(*size)]),
        Inventory::BuildCache(size) if !size.is_empty() => message("Cache size · {}", &[size]),
        _ => {
            ui.label(tr("Nothing to remove"));
            return None;
        }
    };
    ui.label(summary);
    (confirming.is_none() && small_button(ui, "Remove").clicked()).then_some(Target::Cache)
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::testing::{painted_whole, run_until, themed};

    fn panel(tool: Tool, directory: &Path) -> Panel {
        Panel {
            reference: String::new(),
            enabled: true,
            home: Some(directory.to_owned()),
            cache: None,
            directory: Some(directory.to_owned()),
            tool: Some(tool),
            job: None,
            stop: Arc::default(),
            report: Report {
                preview: Some(Preview::sample(tool)),
                notice: String::new(),
            },
            confirming: None,
        }
    }

    #[test]
    fn only_the_selected_idle_model_reaches_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let panel = panel(Tool::Ollama, dir.path());
        let show = |ui: &mut Ui, panel: &mut Panel| panel.show(ui, 260.0);
        let mut view = Harness::builder()
            .with_size(eframe::egui::vec2(580.0, 280.0))
            .build_ui_state(themed(show), panel);
        view.get_by_label("Loaded");
        view.get_by_label("Idle");
        assert!(view.query_by_label("Delete").is_none());
        view.get_by_label("Remove").click();
        view.run_steps(3);
        let visible = painted_whole(&view);
        assert!(visible.iter().any(|label| label == "qwen3:8b"));
        assert!(visible.iter().any(|label| label == "Delete"));
        assert!(view.query_by_label("llama3.2:latest").is_none());
        view.get_by_label("Cancel").click();
        view.run_steps(3);
        assert!(dir.path().read_dir().unwrap().next().is_none());
        view.get_by_label("Remove").click();
        view.run_steps(3);
        view.get_by_label("Delete").click();
        run_until(&mut view, |panel| !panel.report.notice.is_empty());
        view.get_by_label("Inspect the data again because it has changed");
        assert!(view.query_by_label("Delete").is_none());
    }

    #[test]
    fn cache_sizes_require_confirmation_and_back_cancels_without_creating_a_journal() {
        let dir = tempfile::tempdir().unwrap();
        for (tool, size) in [
            (Tool::Uv, "Cache size · 1.8 GiB"),
            (Tool::Conda, "Estimated space · 500.2 MiB"),
            (Tool::Docker, "Cache size · 2.5GB"),
        ] {
            let show = |ui: &mut Ui, panel: &mut Panel| panel.show(ui, 360.0);
            let mut view = Harness::new_ui_state(themed(show), panel(tool, dir.path()));
            view.get_by_label(size);
            view.get_by_label("Remove").click();
            view.run_steps(3);
            view.get_by_label("The size may change when the tool checks again");
            view.get_by_label("Delete");
            assert!(!view.state_mut().leave());
            view.run_steps(2);
            assert!(view.query_by_label("Delete").is_none());
            view.get_by_label("Remove");
        }
        assert!(dir.path().read_dir().unwrap().next().is_none());
    }

    #[test]
    fn inspecting_again_replaces_the_previous_inventory_even_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = panel(Tool::Uv, dir.path());
        state.home = None;
        let show = |ui: &mut Ui, panel: &mut Panel| panel.show(ui, 360.0);
        let mut view = Harness::new_ui_state(themed(show), state);
        view.get_by_label("Remove");
        assert!(view.query_by_label("Tool not found").is_none());
        view.get_by_label("Inspect").click();
        run_until(&mut view, |panel| {
            !panel.busy() && panel.report.preview.is_none()
        });
        view.get_by_label("Tool not found");
        assert!(view.query_by_label("Remove").is_none());
    }

    #[test]
    fn empty_cache_still_identifies_the_path_and_offers_no_removal() {
        let mut view = Harness::new_ui_state(
            themed(|ui, chosen: &mut Option<Target>| {
                *chosen = describe(ui, &Inventory::Cache(0), Some(Path::new("uv-cache")), None);
            }),
            None,
        );
        view.run();
        view.get_by_label("uv-cache");
        view.get_by_label("Nothing to remove");
        assert!(view.query_by_label("Remove").is_none());
        assert!(view.state().is_none());
    }

    #[test]
    fn a_failed_refresh_does_not_reclassify_a_completed_cleanup_as_failed() {
        let report = inspection_report(Ok(Preview::sample(Tool::Uv)), false).unwrap();
        assert_eq!(report.preview, Some(Preview::sample(Tool::Uv)));
        assert_eq!(report.notice, "");
        let report = inspection_report(Ok(Preview::sample(Tool::Docker)), true).unwrap();
        assert_eq!(report.preview, Some(Preview::sample(Tool::Docker)));
        assert_eq!(report.notice, "Operation complete");
        let report = inspection_report(Err(Error::Offline), true).unwrap();
        assert!(report.preview.is_none());
        assert_eq!(
            report.notice,
            "Operation complete · Could not refresh · Local service unavailable"
        );
        for (error, expected) in [
            (
                Error::Environments,
                "Cleanup is disabled because this uv cache contains project environments",
            ),
            (Error::Invalid, "The tool failed or returned invalid data"),
            (Error::Timeout, "The operation timed out"),
            (Error::Record, "Could not finish the record"),
        ] {
            assert_eq!(inspection_report(Err(error), false).unwrap_err(), expected);
        }
    }

    #[test]
    fn cache_removal_requires_a_writable_journal_and_a_current_preview() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("file");
        std::fs::write(&blocked, "unchanged").unwrap();
        let remove = |path| {
            update(
                Tool::Uv,
                None,
                None,
                path,
                Some((Preview::sample(Tool::Uv), Target::Cache)),
                &AtomicBool::new(false),
            )
            .unwrap_err()
        };
        assert_eq!(remove(None), "No log folder");
        assert!(remove(Some(&blocked)).contains("file"));
        assert_eq!(std::fs::read_to_string(&blocked).unwrap(), "unchanged");
        assert_eq!(
            remove(Some(dir.path())),
            "Inspect the data again because it has changed"
        );
        let stop = AtomicBool::new(true);
        assert_eq!(
            update(Tool::Uv, Some(dir.path()), None, None, None, &stop).unwrap_err(),
            reason(Error::Changed)
        );
    }

    #[test]
    fn active_worker_blocks_back_and_a_worker_failure_drops_the_stale_preview() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = panel(Tool::Docker, dir.path());
        let (release, ready) = std::sync::mpsc::channel();
        state.job = Some(Job::start(eframe::egui::Context::default(), move || {
            ready
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            panic!("inspection failed")
        }));
        let mut view =
            Harness::new_ui_state(themed(|ui, panel: &mut Panel| panel.show(ui, 360.0)), state);
        assert!(!view.state_mut().leave());
        assert!(view.query_by_label("Remove").is_none());
        release.send(()).unwrap();
        run_until(&mut view, |panel| !panel.busy());
        view.get_by_label("Could not read local data");
        assert!(view.state().report.preview.is_none());
        let stop = Arc::clone(&view.state().stop);
        view.state_mut().job = Some(Job::start(view.ctx.clone(), Report::default));
        drop(view);
        assert!(stop.load(Ordering::Relaxed));
    }
}
