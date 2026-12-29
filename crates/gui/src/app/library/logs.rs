//! Render journal records without treating an intent as a completed removal.
use std::collections::{HashMap, HashSet};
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
    moved: bool,
    intents: HashMap<u64, std::ops::Range<usize>>,
    folders: HashSet<String>,
    settling: std::ops::Range<usize>,
    kept_left: usize,
    last_batch: u64,
    announced: usize,
    invalid: bool,
    footer: Option<(usize, u64)>,
    files: Vec<(String, u64)>,
    kept: HashSet<usize>,
    notes: Vec<String>,
}

#[derive(Debug, Default)]
pub(super) struct Preview {
    path: PathBuf,
    moved: bool,
    pub(super) warning: Option<&'static str>,
    stopped: bool,
    rules: Vec<RuleLog>,
    other: Vec<String>,
}

fn require_regular(meta: &fs::Metadata) -> io::Result<()> {
    #[cfg(windows)]
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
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
    require_regular(&file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    let warning = if bytes.len() > LIMIT {
        Some(PARTIAL)
    } else if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        Some("Log incomplete")
    } else {
        None
    };
    if warning.is_some() {
        bytes.truncate(
            bytes[..bytes.len().min(LIMIT)]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map_or(0, |at| at + 1),
        );
    }
    let mut log = Preview {
        path: path.to_owned(),
        warning,
        ..Preview::default()
    };
    let mut pending_tool = false;
    for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
        if index == 0 && (line.starts_with("deleted ") || line.starts_with("quarantine ")) {
            log.moved = line.starts_with("quarantine ");
        } else if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            log.rules.push(RuleLog {
                name: name.to_owned(),
                moved: log.moved,
                last_batch: log.rules.last().map_or(0, |rule| rule.last_batch),
                ..RuleLog::default()
            });
        } else if line.starts_with("stopped, rules not begun: ") {
            log.stopped = true;
        } else if let Some(action) = line.strip_prefix("managed: requested ") {
            if pending_tool {
                log.other.push(tr("Unconfirmed").to_owned());
            }
            pending_tool = !action.trim().is_empty();
            let tool = action
                .strip_prefix("Ollama delete ")
                .map_or(action, |_| "Ollama");
            log.other.push(format!("{} · {tool}", tr("Managed caches")));
        } else if matches!(line, "managed: completed" | "managed: failed") {
            let result = match (pending_tool, line) {
                (false, _) => "Unconfirmed",
                (true, "managed: completed") => "Operation complete",
                (true, _) => "The tool failed or returned invalid data",
            };
            pending_tool = false;
            log.other.push(tr(result).to_owned());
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
    fn totals(&self) -> Option<(usize, u64)> {
        if self.invalid
            || !self.intents.is_empty()
            || !self.folders.is_empty()
            || self.kept_left != 0
            || self.files.len() != self.announced
        {
            return None;
        }
        let actual = self
            .files
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.kept.contains(index))
            .try_fold((0_usize, 0_u64), |(count, bytes), (_, (_, size))| {
                Some((count + 1, bytes.checked_add(*size)?))
            })?;
        // A permanent discard has one file and a settlement but no rule footer.
        if self.name == "Quarantine" && !self.moved && self.announced == 1 && self.footer.is_none()
        {
            return Some(actual);
        }
        self.footer.filter(|&totals| totals == actual)
    }

    fn batch(&mut self, line: &str, intent: bool) -> Option<()> {
        let (id, rest) = line.split_once(": ")?;
        let id = id.parse::<u64>().ok()?;
        let action = match (intent, self.moved) {
            (true, false) => "about to delete ",
            (true, true) => "about to quarantine ",
            (false, false) => "deleted ",
            (false, true) => "quarantined ",
        };
        let count = rest.strip_prefix(action)?.parse::<usize>().ok()?;
        if self.files.len() != self.announced {
            return None;
        }
        if intent {
            if id <= self.last_batch || count == 0 {
                return None;
            }
            self.last_batch = id;
            self.announced = self.announced.checked_add(count)?;
            self.intents.insert(id, self.files.len()..self.announced);
        } else {
            self.settling = self.intents.remove(&id)?;
            self.kept_left = self.settling.len().checked_sub(count)?;
        }
        Some(())
    }

    fn record(&mut self, line: &str) {
        if self.footer.is_some() && !line.is_empty() {
            self.invalid = true;
        }
        // Journal::settle writes the result and all its retained paths under the same lock.
        if self.kept_left != 0 {
            let prefix = if self.moved {
                "~ not quarantined: "
            } else {
                "~ not deleted: "
            };
            let matched = line.strip_prefix(prefix).is_some_and(|path| {
                let mut rows = self
                    .settling
                    .clone()
                    .filter(|&index| self.files[index].0 == path);
                rows.next()
                    .is_some_and(|index| rows.next().is_none() && self.kept.insert(index))
            });
            self.invalid |= !matched;
            self.kept_left -= 1;
            return;
        }
        if let Some(batch) = line.strip_prefix("+ batch ") {
            self.invalid |= self.batch(batch, true).is_none();
        } else if let Some(batch) = line.strip_prefix("- batch ") {
            self.invalid |= self.batch(batch, false).is_none();
        } else if let Some(summary) = line
            .strip_prefix("= files: ")
            .or_else(|| line.strip_prefix("= stopped before the end, files: "))
            && let Some((files, bytes)) = summary.split_once(", bytes: ")
            && let (Ok(files), Ok(bytes)) = (files.parse(), bytes.parse())
        {
            self.footer = Some((files, bytes));
        } else if let Some((size, path)) = line.split_once('\t')
            && let Ok(bytes) = size.parse()
        {
            self.files.push((path.to_owned(), bytes));
        } else if let Some(path) = line.strip_prefix("+ remove empty folder: ") {
            self.invalid |= !self.folders.insert(path.to_owned());
        } else if let Some(path) = line.strip_prefix("- removed folder: ") {
            self.folder_result(path, "Removed folder");
        } else if let Some(path) = line.strip_prefix("- kept folder: ") {
            self.folder_result(path, "Kept");
        } else if !line.is_empty() {
            self.invalid |= line.starts_with("~ ") || line.starts_with("= ");
            self.notes
                .push(line.strip_prefix("! ").unwrap_or(line).to_owned());
        }
    }

    fn folder_result(&mut self, path: &str, action: &str) {
        let confirmed = self.folders.remove(path);
        self.invalid |= !confirmed;
        let label = if confirmed { action } else { "Unconfirmed" };
        self.notes.push(format!("{} · {path}", tr(label)));
    }

    fn show(&self, ui: &mut Ui, expanded: bool) {
        let title = if self.name == "Quarantine" {
            tr("Desilt Trash")
        } else {
            &self.name
        };
        let totals = self.totals();
        let info = totals.map_or_else(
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
            let complete = totals.is_some();
            egui::CollapsingHeader::new(header)
                .default_open(expanded)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let widths = Widths::of(ui, egui::TextStyle::Small.resolve(ui.style()));
                    for (index, (path, bytes)) in self.files.iter().enumerate() {
                        strip(ui, 22.0, Layout::right_to_left(Align::Center), |ui| {
                            ui.small(format_size(*bytes));
                            if self.kept.contains(&index) {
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
                let (count, size) = rule.totals()?;
                Some((files.checked_add(count)?, bytes.checked_add(size)?))
            });
        if let Some(warning) = self.warning {
            ui.colored_label(palette.caution, tr(warning));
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
}

impl Preview {
    pub(super) fn show_page(
        &self,
        ui: &mut Ui,
        opener: Option<&str>,
        open_error: &mut Option<String>,
    ) -> bool {
        let back = strip(
            ui,
            FIELD_HEIGHT,
            Layout::left_to_right(Align::Center),
            |ui| {
                let back = small_button(ui, "Back to list").clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    open_button(ui, opener, &self.path, open_error);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(log_title(&self.path)).truncate());
                    });
                });
                back
            },
        );
        ScrollArea::vertical()
            .id_salt(("log", &self.path))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if let Some(error) = open_error.as_ref() {
                    ui.add(Label::new(error).wrap());
                }
                self.show(ui);
            });
        back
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
        require_regular(&meta)?;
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

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use proptest::prelude::*;

    use super::*;
    use crate::testing::{painted_whole, themed};

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 256,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn trash_requires_a_settled_single_file_before_reporting_a_deletion(
            size in any::<u64>(), number in 0..=2_u8, deleted in 0..=2_u8, extra in any::<bool>()
        ) {
            let mut rule = RuleLog { name: "Quarantine".into(), ..RuleLog::default() };
            rule.record("+ batch 1: about to delete 1");
            rule.record(&format!("{size}\tpending.tmp"));
            prop_assert_eq!(rule.totals(), None);
            if extra {
                rule.record("8\tsecond.tmp");
            }
            rule.record(&format!("- batch {number}: deleted {deleted}"));
            if deleted == 0 {
                rule.record("~ not deleted: pending.tmp");
            }
            let expected = match (number, deleted, extra) {
                (1, 1, false) => Some((1, size)),
                (1, 0, false) => Some((0, 0)),
                _ => None,
            };
            prop_assert_eq!(rule.totals(), expected);
        }
    }

    #[test]
    fn every_settlement_order_requires_a_complete_record_even_for_repeated_paths() {
        for (moved, request, result) in [
            (false, "delete", "deleted"),
            (true, "quarantine", "quarantined"),
        ] {
            for order in [[1, 2], [2, 1]] {
                for outcomes in [[0, 0], [0, 1], [1, 0], [1, 1]] {
                    let mut lines = vec![
                        format!("+ batch 1: about to {request} 1"),
                        "0\tsame.tmp".to_owned(),
                        format!("+ batch 2: about to {request} 1"),
                        "7\tsame.tmp".to_owned(),
                    ];
                    for id in order {
                        let count = outcomes[id - 1];
                        lines.push(format!("- batch {id}: {result} {count}"));
                        if count == 0 {
                            lines.push(format!("~ not {result}: same.tmp"));
                        }
                    }
                    let count = outcomes[0] + outcomes[1];
                    let size = if outcomes[1] == 1 { 7 } else { 0 };
                    lines.push(format!("= files: {count}, bytes: {size}"));

                    // Omitting any one record must invalidate the summary, even for zero bytes.
                    for missing in 0..=lines.len() {
                        let mut rule = RuleLog {
                            moved,
                            ..RuleLog::default()
                        };
                        for (index, line) in lines.iter().enumerate() {
                            if index != missing {
                                rule.record(line);
                            }
                        }
                        let expected = (missing == lines.len()).then_some((count, size));
                        assert_eq!(rule.totals(), expected, "{lines:?}, omitted {missing}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_matching_intents_and_settlements_contribute_to_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clean-1.txt");
        let complete = "+ batch 2: about to delete 1\n23\told.log\n- batch 2: deleted 1\n";
        for lines in [
            "23\told.log\n- batch 1: deleted 1\n",
            "+ batch 1: about to delete 1\n23\told.log\n- batch 2: deleted 1\n",
            "+ batch 1: about to delete 2\n23\told.log\n- batch 1: deleted 1\n",
            "+ batch 1: about to delete 1\n23\told.log\n- batch 1: deleted 0\n",
            "+ batch 1: about to delete 1\n23\told.log\n- batch 1: quarantined 1\n",
            "+ batch 1: about to delete 2\n23\ta\n23\ta\n- batch 1: deleted 1\n~ not deleted: a\n= files: 1, bytes: 23\n",
            "+ batch 1: about to delete 2\n18446744073709551615\ta\n1\tb\n- batch 1: deleted 2\n= files: 2, bytes: 0\n",
            &format!("{complete}8\tsecond.tmp\n"),
            &format!("{complete}~ not deleted: other.log\n"),
            &format!("{complete}= files: 1, bytes: 2\n"),
            &format!("{complete}= files: 1, bytes: 23\n8\tsecond.tmp\n"),
            &format!("{complete}+ batch 2: about to delete 1\n8\ta\n- batch 2: deleted 1\n"),
        ] {
            fs::write(&path, format!("[Quarantine]\n{lines}")).unwrap();
            assert_eq!(read(&path).unwrap().rules[0].totals(), None, "{lines}");
        }
        fs::write(&path, format!("[Quarantine]\n{complete}")).unwrap();
        assert_eq!(read(&path).unwrap().rules[0].totals(), Some((1, 23)));
        fs::write(&path, "quarantine 20261218T032735Z\n[Cache]\n\
            + batch 1: about to quarantine 1\n42\ta\n+ batch 2: about to quarantine 1\n19\tb\n\
            - batch 2: quarantined 1\n- batch 1: quarantined 0\n~ not quarantined: a\n= files: 1, bytes: 19\n").unwrap();
        assert_eq!(read(&path).unwrap().rules[0].totals(), Some((1, 19)));
    }

    #[test]
    fn interleaved_batches_cannot_claim_other_files_or_reuse_a_ticket_in_another_rule() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clean-1.txt");
        let record = "[Cache]\n+ batch 1: about to delete 1\n10\ta\n+ batch 2: about to delete 1\n10\tb\n\
            - batch 2: deleted 1\n- batch 1: deleted 0\n~ not deleted: a\n= files: 1, bytes: 10\n";
        for broken in [
            record.replace("deleted: a", "deleted: b"),
            record.replace("not deleted", "not quarantined"),
            record.replace("~ not deleted: a\n", ""),
            record.replace("- batch 1: deleted 0", "- batch 1: deleted 2"),
        ] {
            fs::write(&path, broken).unwrap();
            assert_eq!(read(&path).unwrap().rules[0].totals(), None);
        }
        fs::write(&path, record.repeat(2)).unwrap();
        let shown = read(&path).unwrap();
        assert_eq!(shown.rules[0].totals(), Some((1, 10)));
        assert_eq!(shown.rules[1].totals(), None);
        let second = record
            .replace("batch 1", "batch 3")
            .replace("batch 2", "batch 4");
        fs::write(&path, format!("{record}{second}")).unwrap();
        let shown = read(&path).unwrap();
        assert_eq!(shown.rules[1].totals(), Some((1, 10)));
        fs::write(&path, format!("{record}\n{second}\n")).unwrap();
        let separated = read(&path).unwrap();
        assert_eq!(separated.rules.len(), 2);
        for rule in &separated.rules {
            assert_eq!(rule.totals(), Some((1, 10)));
            assert_eq!(rule.notes, Vec::<String>::new());
        }

        fs::write(&path, record.replace("10\tb", "10\ta")).unwrap();
        let log = read(&path).unwrap();
        assert_eq!(log.rules[0].totals(), Some((1, 10)));
        assert_eq!(log.rules[0].kept, HashSet::from([0]));
        let show = |ui: &mut Ui, log: &mut Preview| log.show(ui);
        let mut view = Harness::new_ui_state(themed(show), log);
        view.run();
        let labels = painted_whole(&view);
        assert_eq!(
            labels.iter().filter(|text| text.as_str() == "Kept").count(),
            1
        );
        assert!(labels.iter().any(|line| line == "Deleted 1 file · 10 B"));
    }

    #[test]
    fn folder_results_require_an_unconsumed_request_for_the_same_path() {
        let mut rule = RuleLog::default();
        rule.record("+ remove empty folder: cache");
        rule.record("- removed folder: other");
        rule.record("- removed folder: cache");
        rule.record("- removed folder: cache");
        rule.record("= files: 0, bytes: 0");
        assert_eq!(rule.totals(), None);
        assert_eq!(
            rule.notes,
            [
                "Unconfirmed · other",
                "Removed folder · cache",
                "Unconfirmed · cache"
            ]
        );
    }

    #[test]
    fn a_truncated_footer_or_orphaned_tool_result_cannot_signal_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clean-1.txt");
        for suffix in ["2", "23"] {
            fs::write(&path, format!(
                "[Cache]\n+ batch 1: about to delete 1\n23\told.log\n- batch 1: deleted 1\n= files: 1, bytes: {suffix}"
            )).unwrap();
            let preview = read(&path).unwrap();
            assert_eq!(preview.warning, Some("Log incomplete"));
            assert_eq!(preview.rules[0].totals(), None);
            let show = |ui: &mut Ui, log: &mut Preview| log.show(ui);
            let mut view = Harness::new_ui_state(themed(show), preview);
            view.run();
            let shown = painted_whole(&view);
            assert!(shown.iter().any(|line| line == "Log incomplete"));
            assert!(!shown.iter().any(|line| line.starts_with("Deleted ")));
        }
        for text in [
            "managed: completed\n",
            "managed: requested uv cache prune\nmanaged: completed",
            "managed: requested first\nmanaged: requested second\n",
        ] {
            fs::write(&path, text).unwrap();
            let log = read(&path).unwrap();
            assert!(log.other.iter().any(|line| line == "Unconfirmed"));
            assert!(!log.other.iter().any(|line| line == "Operation complete"));
        }
    }

    #[test]
    fn preview_distinguishes_empty_partial_and_complete_records_and_keeps_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clean-1.txt");
        let display = |contents: &str| {
            fs::write(&path, contents).unwrap();
            let show = |ui: &mut Ui, log: &mut Preview| log.show(ui);
            let mut view = Harness::builder()
                .with_size(Vec2::new(720.0, 520.0))
                .build_ui_state(themed(show), read(&path).unwrap());
            view.run();
            painted_whole(&view)
        };
        assert_eq!(display(""), ["Empty log"]);
        let text = "deleted 20261218T032735Z\n[Quarantine]\n+ batch 1: about to delete 1\n23\told.log\n- batch 1: deleted 1\n";
        let partial = display(&format!("{text}{}", "x".repeat(LIMIT)));
        assert!(partial.iter().any(|line| line == PARTIAL));
        assert!(partial.iter().all(|line| !line.starts_with("Deleted ")));
        let full = display(&format!(
            "{text}[Temp]\n+ remove empty folder: cache\n- removed folder: cache\n\
             + remove empty folder: busy\n- kept folder: busy\n! access denied\n= files: 0, bytes: 0\n"
        ));
        for label in [
            "Deleted 1 file · 23 B",
            "Removed folder · cache",
            "Kept · busy",
            "access denied",
        ] {
            assert!(full.iter().any(|line| line == label), "{full:?}");
        }
        assert!(full.iter().any(|line| line.starts_with("Desilt Trash")));
        assert!(full.iter().all(|line| !line.starts_with('+')));
    }

    #[cfg(windows)]
    #[test]
    fn log_metadata_rejects_a_junction() {
        use std::os::windows::process::CommandExt;

        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("folder");
        let path = directory.path().join("clean-1.txt");
        fs::create_dir(&target).unwrap();
        let result = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&path)
            .arg(&target)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert_eq!(
            require_regular(&metadata).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(history(directory.path()).unwrap(), Vec::<PathBuf>::new());
    }
}
