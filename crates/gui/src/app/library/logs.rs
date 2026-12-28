//! Render journal records without treating an intent as a completed removal.
use std::collections::HashSet;
use std::fs;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(windows)]
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Label, Layout, RichText, ScrollArea, Ui, Vec2};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

use super::Library;
use crate::label::{Widths, fitted_path};
use crate::locale::{message, tr};
use crate::text::{counted, format_size};
use crate::theme::{self, Palette};
use crate::widgets::{BUTTON_HEIGHT, FIELD_HEIGHT, page_button, small_button, strip};

const LIMIT: usize = 32 * 1024;
const PARTIAL: &str = "Preview limited to the first 32 KiB · Open the log for the full record";

#[derive(Debug, Default)]
struct RuleLog {
    name: String,
    totals: Option<(usize, u64)>,
    files: Vec<(String, u64)>,
    kept: HashSet<String>,
    notes: Vec<String>,
}

#[derive(Debug, Default)]
pub(super) struct Preview {
    path: PathBuf,
    moved: bool,
    pub(super) partial: bool,
    stopped: bool,
    rules: Vec<RuleLog>,
    other: Vec<String>,
}

fn regular(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return false;
    }
    meta.is_file()
}

pub(super) fn read(path: &Path) -> io::Result<Preview> {
    #[cfg(windows)]
    let flags = FILE_FLAG_OPEN_REPARSE_POINT;
    #[cfg(unix)]
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    if !regular(&file.metadata()?) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    let partial = bytes.len() > LIMIT;
    if partial {
        bytes.truncate(
            bytes[..LIMIT]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |at| at + 1),
        );
    }
    let mut log = Preview {
        path: path.to_owned(),
        partial,
        ..Preview::default()
    };
    let mut pending_tool = false;
    for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
        if index == 0 && (line.starts_with("deleted ") || line.starts_with("quarantine ")) {
            log.moved = line.starts_with("quarantine ");
        } else if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            log.rules.push(RuleLog {
                name: name.to_owned(),
                ..RuleLog::default()
            });
        } else if line.starts_with("stopped, rules not begun: ") {
            log.stopped = true;
        } else if let Some(action) = line.strip_prefix("managed: requested ") {
            pending_tool = true;
            let tool = action
                .strip_prefix("Ollama delete ")
                .map_or(action, |_| "Ollama");
            log.other.push(format!("{} · {tool}", tr("Managed caches")));
        } else if line == "managed: completed" {
            pending_tool = false;
            log.other.push(tr("Operation complete").to_owned());
        } else if line == "managed: failed" {
            pending_tool = false;
            log.other
                .push(tr("The tool failed or returned invalid data").to_owned());
        } else if let Some(rule) = log.rules.last_mut() {
            log.stopped |= line.starts_with("= stopped before the end, ");
            rule.record(line);
        } else if !line.is_empty() {
            log.other.push(line.to_owned());
        }
    }
    if pending_tool {
        log.other.push(tr("Unconfirmed").to_owned());
    }
    Ok(log)
}

impl RuleLog {
    fn record(&mut self, line: &str) {
        if let Some(summary) = line
            .strip_prefix("= files: ")
            .or_else(|| line.strip_prefix("= stopped before the end, files: "))
            && let Some((files, bytes)) = summary.split_once(", bytes: ")
            && let (Ok(files), Ok(bytes)) = (files.parse(), bytes.parse())
        {
            self.totals = Some((files, bytes));
        } else if let Some((size, path)) = line.split_once('\t')
            && let Ok(bytes) = size.parse()
        {
            self.files.push((path.to_owned(), bytes));
        } else if let Some(path) = line
            .strip_prefix("~ not deleted: ")
            .or_else(|| line.strip_prefix("~ not quarantined: "))
        {
            self.kept.insert(path.to_owned());
        } else if let Some(batch) = line.strip_prefix("- batch ") {
            // Permanent discards from Desilt Trash have one settled file and no rule footer.
            if self.name == "Quarantine"
                && let [(_, size)] = self.files.as_slice()
            {
                self.totals = match batch {
                    "1: deleted 1" => Some((1, *size)),
                    "1: deleted 0" => Some((0, 0)),
                    _ => None,
                };
            }
        } else if let Some(path) = line.strip_prefix("- removed folder: ") {
            self.notes
                .push(format!("{} · {path}", tr("Removed folder")));
        } else if let Some(path) = line.strip_prefix("- kept folder: ") {
            self.notes.push(format!("{} · {path}", tr("Kept")));
        } else if !(line.is_empty()
            || line.starts_with("+ batch ")
            || line.starts_with("+ remove empty folder: "))
        {
            self.notes
                .push(line.strip_prefix("! ").unwrap_or(line).to_owned());
        }
    }

    fn show(&self, ui: &mut Ui, expanded: bool) {
        let title = if self.name == "Quarantine" {
            tr("Desilt Trash")
        } else {
            &self.name
        };
        let info = self.totals.map_or_else(
            || tr("Unconfirmed").to_owned(),
            |(files, bytes)| format!("{} · {}", counted(files, "file"), format_size(bytes)),
        );
        let palette = Palette::of(ui.ctx().theme());
        let header = RichText::new(format!("{title}  ·  {info}"))
            .font(theme::strong(14.0))
            .color(palette.text);
        if self.files.is_empty() {
            ui.label(header);
        } else {
            let kept = self.kept.len();
            let complete = self
                .totals
                .is_some_and(|(count, _)| self.files.len().checked_sub(kept) == Some(count));
            egui::CollapsingHeader::new(header)
                .default_open(expanded)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let widths = Widths::of(ui, egui::TextStyle::Small.resolve(ui.style()));
                    for (path, bytes) in &self.files {
                        strip(ui, 22.0, Layout::right_to_left(Align::Center), |ui| {
                            ui.small(format_size(*bytes));
                            if self.kept.contains(path) {
                                ui.colored_label(palette.caution, tr("Kept"));
                            } else if !complete {
                                ui.colored_label(palette.caution, tr("Unconfirmed"));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                fitted_path(ui, path, &widths, palette.text_muted);
                            });
                        });
                    }
                });
        }
        for note in &self.notes {
            ui.add(Label::new(RichText::new(note).small().color(palette.text_muted)).wrap());
        }
    }
}

impl Preview {
    fn show(&self, ui: &mut Ui) {
        let palette = Palette::of(ui.ctx().theme());
        let total = self
            .rules
            .iter()
            .try_fold((0_usize, 0_u64), |(files, bytes), rule| {
                let (count, size) = rule.totals?;
                Some((files.checked_add(count)?, bytes.checked_add(size)?))
            });
        if self.partial {
            ui.colored_label(palette.caution, tr(PARTIAL));
        } else if !self.rules.is_empty() {
            if let Some((files, size)) = total {
                let action = if self.moved {
                    "Moved to Desilt Trash ·"
                } else {
                    "Deleted"
                };
                let title = format!(
                    "{} {} · {}",
                    tr(action),
                    counted(files, "file"),
                    format_size(size)
                );
                ui.label(RichText::new(title).font(theme::strong(16.0)));
            } else {
                ui.colored_label(palette.caution, tr("Log incomplete"));
            }
        } else if self.other.is_empty() && !self.stopped {
            ui.label(tr("Empty log"));
        }
        if self.stopped {
            ui.colored_label(palette.caution, tr("Cleaning stopped"));
        }
        for line in &self.other {
            ui.add(Label::new(line).wrap());
        }
        for (index, rule) in self.rules.iter().enumerate() {
            ui.separator();
            ui.push_id(index, |ui| {
                rule.show(ui, index == 0 && rule.files.len() <= 10);
            });
        }
    }
}

impl Library {
    pub(super) fn log_list(&mut self, ui: &mut Ui) {
        if self.logs.is_empty() {
            let palette = Palette::of(ui.ctx().theme());
            ui.vertical_centered(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(tr("No cleaning history")).color(palette.text_muted));
                ui.add_space(12.0);
            });
            return;
        }
        crate::prefs::first_section(ui, "Cleaning logs");
        let mut selected = None;
        if let Some(error) = &self.open_error {
            ui.add(Label::new(error).wrap());
        }
        for log in &self.logs {
            strip(
                ui,
                BUTTON_HEIGHT,
                Layout::right_to_left(Align::Center),
                |ui| {
                    open_button(ui, self.opener, log, &mut self.open_error);
                    let size = Vec2::new(ui.available_width(), BUTTON_HEIGHT);
                    if page_button(ui, &log_title(log), size).clicked() {
                        selected = Some(log);
                    }
                },
            );
        }
        if let Some(path) = selected {
            self.open_error = None;
            match read(path) {
                Ok(preview) => self.log = Some(preview),
                Err(error) => {
                    self.detail = message(
                        "Could not read the journal `{}`: {}",
                        &[&path.display(), &error],
                    );
                }
            }
            self.new = true;
        }
    }

    pub(super) fn show_log(&mut self, ui: &mut Ui) {
        let Some(log) = &self.log else {
            return;
        };
        let back = strip(
            ui,
            FIELD_HEIGHT,
            Layout::left_to_right(Align::Center),
            |ui| {
                let back = small_button(ui, "Back to list").clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    open_button(ui, self.opener, &log.path, &mut self.open_error);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(log_title(&log.path)).truncate());
                    });
                });
                back
            },
        );
        ScrollArea::vertical()
            .id_salt(("log", &log.path))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if let Some(error) = &self.open_error {
                    ui.add(Label::new(error).wrap());
                }
                log.show(ui);
            });
        if back {
            self.log = None;
            self.open_error = None;
            self.new = true;
        }
    }
}

fn open_button(ui: &mut Ui, opener: Option<&str>, path: &Path, error: &mut Option<String>) {
    let Some(program) = opener else {
        return;
    };
    let open = small_button(ui, "Open log");
    crate::label::described_tip(&open, &path.to_string_lossy());
    if !open.clicked() {
        return;
    }
    let result = fs::symlink_metadata(path).and_then(|meta| {
        if !regular(&meta) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        crate::clean::open_with(program, path)
    });
    *error = result.err().map(|why| message("Not opened: {}", &[&why]));
}

pub(super) fn log_title(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let stamp = name.strip_prefix("clean-").unwrap_or_default();
    if stamp.is_ascii()
        && stamp.len() >= 16
        && stamp.as_bytes()[8] == b'T'
        && stamp.as_bytes()[15] == b'Z'
    {
        format!(
            "{}-{}-{}   {}:{}:{} UTC{}",
            &stamp[..4],
            &stamp[4..6],
            &stamp[6..8],
            &stamp[9..11],
            &stamp[11..13],
            &stamp[13..15],
            &stamp[16..]
        )
    } else {
        name.into_owned()
    }
}

pub(super) fn history(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut logs = Vec::new();
    let entries = match fs::read_dir(directory) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(logs),
        other => other?,
    };
    for entry in entries {
        let entry = entry?;
        let filename = entry.file_name();
        let filename = filename.to_string_lossy();
        if filename.starts_with("clean-")
            && filename.ends_with(".txt")
            && entry.file_type()?.is_file()
        {
            logs.push(entry.path());
        }
    }
    logs.sort_unstable_by(|a, b| b.cmp(a));
    Ok(logs)
}
