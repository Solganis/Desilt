mod logs;
mod managed;
mod preferences;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::text::format_size;
use desilt_core::base::Base;
use desilt_core::quarantine::{Item, Vault};
use desilt_core::rule::Rule;
use eframe::egui::{
    self, Align, Context, Id, Key, Label, Layout, Modifiers, Rect, RichText, ScrollArea, Ui,
};

use super::{App, Picks};
use crate::application;
use crate::dialog;
use crate::job::{Job, Poll};
use crate::label::{Widths, fitted_path};
use crate::locale::{diagnostics, message, tr};
use crate::settings::Preferences;
use crate::theme;
use crate::widgets::{
    BUTTON_HEIGHT, FIELD_HEIGHT, Kind, button, choice, search, small_button, strip,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Preferences,
    Rules,
    History,
}

#[derive(Debug)]
pub struct Library {
    page: Page,
    new: bool,
    pub preferences: Preferences,
    base: usize,
    query: String,
    rules: Vec<(Base, Rule)>,
    logs: Vec<PathBuf>,
    directory: Option<PathBuf>,
    vault: Option<(Vault, Vec<Item>)>,
    job: Option<Job<Contents>>,
    detail: String,
    panel: Option<managed::Panel>,
    developer_enabled: bool,
    opener: Option<&'static str>,
    log: Option<logs::Preview>,
    open_error: Option<String>,
    message: String,
    pending: Option<(usize, bool)>,
    user: Option<PathBuf>,
    cache: Option<PathBuf>,
}

#[derive(Debug, Default)]
struct Contents {
    managed: Option<Vec<(&'static str, PathBuf)>>,
    rules: Vec<(Base, Rule)>,
    logs: Vec<PathBuf>,
    vault: Option<(Vault, Vec<Item>)>,
    errors: Vec<String>,
}

impl Contents {
    fn load_rules(&mut self, files: Vec<(Base, PathBuf)>) {
        #[cfg(unix)]
        for base in Base::DESKTOP {
            if !files.iter().any(|(selected, _)| *selected == base)
                && let Some(text) = desilt_core::native::bundled(base)
            {
                self.rules
                    .extend(base.parse(&text).rules.into_iter().map(|rule| (base, rule)));
            }
        }
        for (base, path) in files {
            match fs::read_to_string(&path) {
                Ok(text) => self
                    .rules
                    .extend(base.parse(&text).rules.into_iter().map(|rule| (base, rule))),
                Err(error) => {
                    self.errors.push(message(
                        "Could not read rule base {} at `{}`: {}",
                        &[&tr(base.name()), &path.display(), &error],
                    ));
                }
            }
        }
    }
}

impl Library {
    pub(super) fn new(page: Page, app: &App, ctx: &Context) -> Self {
        let path = |key: &str| {
            app.environment
                .expand(&key.parse().ok()?)
                .ok()?
                .into_iter()
                .next()
        };
        let files = app
            .bases
            .iter()
            .filter_map(|held| Some((held.base, held.file.clone()?)))
            .collect::<Vec<_>>();
        let logs = app.journals.clone();
        let home = app
            .kept
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned);
        let job = (page != Page::Preferences).then(|| {
            Job::start(ctx.clone(), move || {
                let mut contents = Contents::default();
                if page == Page::Rules {
                    contents.load_rules(files);
                } else {
                    let logs = logs.map_err(|reason| tr(&reason).to_owned());
                    match logs.and_then(|dir| {
                        logs::history(&dir).map_err(|error| {
                            message(
                                "Could not read history in `{}`: {}",
                                &[&dir.display(), &error],
                            )
                        })
                    }) {
                        Ok(paths) => contents.logs = paths,
                        Err(error) => contents.errors.push(error),
                    }
                    if let Some(home) = home.filter(|path| path.join(".desilt-quarantine").exists())
                    {
                        let loaded =
                            Vault::open(&home).and_then(|vault| Ok((vault.inventory()?, vault)));
                        match loaded {
                            Ok(((items, skipped), vault)) => {
                                if skipped > 0 {
                                    contents.errors.push(message(
                                        "Unreadable Desilt Trash records · {}",
                                        &[&skipped],
                                    ));
                                }
                                contents.vault = Some((vault, items));
                            }
                            Err(error) => contents.errors.push(message(
                                "Could not read Desilt Trash in `{}`: {}",
                                &[&home.display(), &error],
                            )),
                        }
                    }
                }
                contents
            })
        });
        Self {
            page,
            new: true,
            preferences: app.settings.preferences.clone(),
            base: 0,
            query: String::new(),
            rules: Vec::new(),
            logs: Vec::new(),
            directory: app.journals.clone().ok(),
            vault: None,
            job,
            detail: String::new(),
            panel: None,
            developer_enabled: app.settings.bases.has(Base::Developer),
            opener: app.opener,
            log: None,
            open_error: None,
            message: String::new(),
            pending: None,
            user: path("%UserProfile%"),
            cache: path("%LocalAppData%"),
        }
    }

    pub fn show(&mut self, ctx: &Context, behind: Rect, picks: Option<Picks>) -> bool {
        if let Some(job) = &self.job {
            match job.poll() {
                Poll::Running => {}
                Poll::Died => {
                    self.job = None;
                    self.message = tr("Could not read local data").into();
                }
                Poll::Done(contents) => {
                    if let Some(stores) = contents.managed {
                        self.panel = Some(managed::Panel::new(self, managed(&stores)));
                    }
                    self.rules = contents.rules;
                    self.logs = contents.logs;
                    self.vault = contents.vault;
                    self.message = contents.errors.join("\n");
                    self.job = None;
                    self.new = true;
                }
            }
        }
        let new = std::mem::take(&mut self.new);
        let popup_open = egui::Popup::is_any_open(ctx);
        let (clicked, first) = dialog::show(ctx, behind, 640.0, new, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let ideal = match self.page {
                Page::Preferences | Page::Rules => 560.0,
                Page::History if self.log.is_some() => 510.0,
                Page::History => 344.0,
            };
            let height = (behind.height() - 68.0).min(ideal);
            if self.page != Page::Rules && self.detail.is_empty() && self.job.is_none() {
                ui.set_max_height(height);
            } else {
                ui.set_height(height);
            }
            let title = match self.page {
                Page::Rules => "Rule bases",
                Page::Preferences if self.panel.is_some() => "Managed caches",
                Page::Preferences => "Preferences",
                Page::History => "History",
            };
            let back = strip(
                ui,
                BUTTON_HEIGHT,
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(RichText::new(tr(title)).font(theme::strong(18.0)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = self
                            .panel
                            .as_ref()
                            .map_or("Back to settings", managed::Panel::back_label);
                        ui.add_enabled_ui(
                            !self.panel.as_ref().is_some_and(managed::Panel::busy),
                            |ui| button(ui, Kind::Secondary, label),
                        )
                        .inner
                    })
                    .inner
                },
            );
            if new {
                back.request_focus();
            }
            ui.add_space(8.0);
            self.contents(ui, height - BUTTON_HEIGHT - 16.0, picks);
            (back.clicked(), back.id)
        });
        dialog::keep_focus(ctx, behind, first);
        let leave = clicked
            || (!popup_open
                && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)));
        if leave && let Some(panel) = &mut self.panel {
            if panel.leave() {
                self.panel = None;
            }
            self.new = true;
            return false;
        }
        leave
    }

    fn contents(&mut self, ui: &mut Ui, room: f32, picks: Option<Picks>) {
        if self.job.is_some() {
            loading(ui);
        } else if let Some(panel) = &mut self.panel {
            panel.show(ui, room);
        } else if let Some(log) = &self.log {
            if log.show_page(ui, self.opener, &mut self.open_error) {
                self.log = None;
                self.open_error = None;
                self.new = true;
            }
        } else if !self.detail.is_empty() {
            if small_button(ui, "Back to list").clicked() {
                self.detail.clear();
            }
            ScrollArea::vertical()
                .id_salt("detail")
                .auto_shrink([false, true])
                .max_height(room - 42.0)
                .show(ui, |ui| {
                    ui.add(Label::new(&self.detail).wrap());
                });
        } else if self.page == Page::Rules {
            if !self.message.is_empty() {
                crate::screen::caution_within(
                    ui,
                    &self.message,
                    Align::Min,
                    theme::Palette::of(ui.ctx().theme()),
                    2,
                );
            }
            self.catalog(ui);
        } else {
            ScrollArea::vertical()
                .id_salt(("library", self.page == Page::History))
                .auto_shrink([false, true])
                .max_height(room)
                .show(ui, |ui| {
                    if !self.message.is_empty() {
                        ui.add(Label::new(&self.message).wrap());
                    }
                    if self.page == Page::Preferences {
                        self.options(ui, picks);
                    } else {
                        self.quarantine(ui, room);
                        self.log_list(ui);
                    }
                });
        }
    }

    fn catalog(&mut self, ui: &mut Ui) {
        strip(
            ui,
            FIELD_HEIGHT,
            Layout::left_to_right(Align::Center),
            |ui| {
                let names = Base::DESKTOP.map(Base::name);
                if let Some(index) = choice(ui, &names, self.base) {
                    self.base = index;
                    self.query.clear();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    search(ui, Id::unique("catalog"), &mut self.query, "Find a rule");
                });
            },
        );
        let query = self.query.to_lowercase();
        let rules: Vec<_> = self
            .rules
            .iter()
            .filter(|(base, rule)| {
                *base == Base::DESKTOP[self.base]
                    && (query.is_empty() || rule.name.to_lowercase().contains(&query))
            })
            .collect();
        if rules.is_empty() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                let palette = theme::Palette::of(ui.ctx().theme());
                ui.label(
                    RichText::new(tr("No matching rules installed")).color(palette.text_muted),
                );
                if !self.query.is_empty() && small_button(ui, "Clear search").clicked() {
                    self.query.clear();
                }
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 4.0;
        ScrollArea::vertical()
            .id_salt(("base", self.base, &self.query))
            .auto_shrink([false, false])
            .show_rows(ui, FIELD_HEIGHT, rules.len(), |ui, range| {
                for index in range {
                    let rule = &rules[index].1;
                    strip(
                        ui,
                        FIELD_HEIGHT,
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            let excluded = &mut self.preferences.rules;
                            let position = excluded
                                .iter()
                                .position(|name| name.eq_ignore_ascii_case(&rule.name));
                            let text = if position.is_some() {
                                "Include"
                            } else {
                                "Exclude"
                            };
                            if small_button(ui, text).clicked() {
                                if let Some(index) = position {
                                    excluded.remove(index);
                                } else {
                                    excluded.push(rule.name.clone());
                                }
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                if crate::widgets::rule_button(ui, &rule.name).clicked() {
                                    self.detail =
                                        format!("{}\n\n{}", rule.name, application::describe(rule));
                                }
                            });
                        },
                    );
                }
            });
    }

    fn quarantine(&mut self, ui: &mut Ui, room: f32) {
        if let Some((vault, items)) = &mut self.vault
            && !items.is_empty()
        {
            ui.label(
                RichText::new(format!(
                    "{} · {}",
                    crate::locale::tr("Desilt Trash"),
                    items.len()
                ))
                .font(theme::strong(14.0)),
            );
            if let Some((index, discard)) = self.pending {
                let item = &items[index];
                ui.add(Label::new(item.path().display().to_string()).wrap());
                ui.horizontal(|ui| {
                    if button(ui, Kind::Secondary, "Cancel").clicked() {
                        self.pending = None;
                    }
                    let (kind, action) = if discard {
                        (Kind::Danger, "Delete permanently")
                    } else {
                        (Kind::Primary, "Restore file")
                    };
                    if button(ui, kind, action).clicked() {
                        let result = if discard {
                            let directory = self
                                .directory
                                .as_deref()
                                .ok_or_else(|| tr("No log folder").to_owned());
                            directory
                                .and_then(|directory| {
                                    desilt_core::journal::Journal::create_in(
                                        directory,
                                        std::time::SystemTime::now(),
                                    )
                                    .map_err(|error| diagnostics::journal(&error))
                                })
                                .and_then(|journal| {
                                    self.logs.insert(0, journal.path().to_owned());
                                    vault.discard(&items[index], &journal).map_err(|error| {
                                        message(
                                            "Could not permanently delete `{}`: {}",
                                            &[&items[index].path().display(), &error],
                                        )
                                    })
                                })
                        } else {
                            vault.restore(&items[index]).map_err(|error| {
                                message(
                                    "Could not restore `{}`: {}",
                                    &[&items[index].path().display(), &error],
                                )
                            })
                        };
                        match result {
                            Ok(completed) => {
                                items.remove(index);
                                self.message = record_warning(completed.recorded.err());
                            }
                            Err(error) => self.message = error,
                        }
                        self.pending = None;
                    }
                });
                return;
            }
            ScrollArea::vertical()
                .id_salt("held")
                .max_height(room * 0.45)
                .auto_shrink([false, true])
                .show_rows(ui, FIELD_HEIGHT, items.len(), |ui, range| {
                    for index in range {
                        let item = &items[index];
                        ui.horizontal(|ui| {
                            if small_button(ui, "Restore").clicked() {
                                self.pending = Some((index, false));
                            }
                            if small_button(ui, "Delete").clicked() {
                                self.pending = Some((index, true));
                            }
                            ui.label(format_size(item.size()));
                            let path = item.path().display().to_string();
                            let widths = Widths::of(ui, egui::TextStyle::Body.resolve(ui.style()));
                            fitted_path(
                                ui,
                                &path,
                                &widths,
                                theme::Palette::of(ui.ctx().theme()).text,
                            );
                        });
                    }
                });
            ui.separator();
        }
    }
}

fn loading(ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(16.0);
        crate::draw::spinner(ui, 24.0);
    });
}

fn record_warning(warning: Option<io::Error>) -> String {
    warning.map_or_else(String::new, |error| {
        format!(
            "{} · {error}",
            crate::locale::tr("File action completed but the record could not be saved")
        )
    })
}

fn managed(stores: &[(&str, PathBuf)]) -> String {
    let mut lines = Vec::new();
    for (tool, path) in stores {
        lines.push(format!("{tool} · {}", path.display()));
    }
    lines.push(crate::locale::tr("Inspection commands and project paths").into());
    for (tool, command) in desilt_core::platform::MANAGED {
        lines.push(format!("{tool} · {command}"));
    }
    lines.join("\n")
}

fn add(paths: &mut Vec<PathBuf>, path: Option<PathBuf>) {
    if let Some(path) = path
        && !paths.contains(&path)
    {
        paths.push(path);
    }
}

#[cfg(test)]
mod checks;
