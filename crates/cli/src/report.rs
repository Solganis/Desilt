//! What the commands print.

use std::cmp::Reverse;
use std::fmt::Display;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use desilt_core::class::Class;
use desilt_core::rule::Rule;
use desilt_core::scan::{RuleScan, Totals};
use desilt_core::size::format_size;
use desilt_core::winapp2::ParseOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome<'run> {
    Listed,
    Preview,
    /// With the journal that lists what went.
    Deleted(&'run Path),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Totals,
    /// Every file under its rule as well.
    Files,
}

impl From<bool> for Detail {
    fn from(with_files: bool) -> Self {
        if with_files {
            Self::Files
        } else {
            Self::Totals
        }
    }
}

pub fn write_cleaner(
    out: &mut impl Write,
    parsed: &desilt_core::cleanerml::Read,
) -> io::Result<()> {
    writeln!(out, "rules loaded: {}", parsed.rules.len())?;
    for rule in &parsed.rules {
        writeln!(
            out,
            "  {} (targets: {})",
            rule.name,
            rule.file_targets.len()
        )?;
        if let Some(warning) = &rule.warning {
            writeln!(out, "    {warning}")?;
        }
    }
    for problem in &parsed.left_out {
        writeln!(out, "  {problem}")?;
    }
    Ok(())
}

pub fn write_rules(out: &mut impl Write, outcome: &ParseOutcome) -> io::Result<()> {
    let total = |size: fn(&Rule) -> usize| outcome.rules.iter().map(size).sum::<usize>();
    let of_class = |class| {
        let rules = outcome.rules.iter();
        rules.filter(|rule| Class::of(rule) == class).count()
    };
    let totals = [
        ("entries", outcome.entry_count),
        ("rules loaded", outcome.rules.len()),
        ("  junk", of_class(Class::Junk)),
        ("  personal", of_class(Class::Personal)),
        ("  unsorted", of_class(Class::Unsorted)),
        ("entries left out", outcome.skipped_entries()),
        ("detections", total(|rule| rule.detections.len())),
        ("file targets", total(|rule| rule.file_targets.len())),
        (
            "registry targets",
            total(|rule| rule.registry_targets.len()),
        ),
        ("exclusions", total(|rule| rule.exclusions.len())),
    ];
    for (label, count) in totals {
        writeln!(out, "{label:<18}{count:>7}")?;
    }
    if !outcome.diagnostics.is_empty() {
        writeln!(out, "\nproblems:")?;
        for diagnostic in &outcome.diagnostics {
            writeln!(out, "  {diagnostic}")?;
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct ScanReport<'run> {
    pub rules_chosen: usize,
    pub scans: &'run [(&'run Rule, RuleScan)],
    pub unexamined: &'run [PathBuf],
    pub detail: Detail,
    pub outcome: Outcome<'run>,
}

impl ScanReport<'_> {
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut with_files: Vec<&(&Rule, RuleScan)> = self
            .scans
            .iter()
            .filter(|(_, scan)| !scan.is_empty())
            .collect();
        with_files.sort_by_cached_key(|(rule, scan)| (Reverse(scan.bytes()), rule.name.clone()));
        let name_width = with_files
            .iter()
            .map(|(rule, _)| rule.name.chars().count())
            .fold("rule".len(), usize::max);
        if !with_files.is_empty() {
            write_row(out, name_width, [&"rule", &"class", &"files", &"size"])?;
            for (rule, scan) in &with_files {
                let (class, size) = (Class::of(rule), format_size(scan.bytes()));
                let cells: [&dyn Display; 4] = [&rule.name, &class, &scan.len(), &size];
                write_row(out, name_width, cells)?;
            }
            writeln!(out)?;
        }
        self.write_totals(out, with_files.len())?;
        if self.detail == Detail::Files {
            write_files(out, &with_files)?;
        }
        self.write_notes(out)?;
        match self.outcome {
            Outcome::Listed => Ok(()),
            Outcome::Preview => writeln!(out, "\nnothing was deleted, add --confirm to delete"),
            Outcome::Deleted(journal) => {
                let journal = journal.display();
                writeln!(
                    out,
                    "\nthe files counted above were deleted, the list is in `{journal}`"
                )
            }
        }
    }

    fn write_totals(&self, out: &mut impl Write, rules_with_files: usize) -> io::Result<()> {
        let by_class = self
            .scans
            .iter()
            .map(|(rule, scan)| (Class::of(rule), scan));
        let (totals, of_classes) = Totals::by_class(by_class);
        writeln!(out, "{:<20}{:>11}", "rules chosen", self.rules_chosen)?;
        writeln!(out, "{:<20}{:>11}", "rules that apply", self.scans.len())?;
        writeln!(out, "{:<20}{rules_with_files:>11}", "rules with files")?;
        writeln!(out, "{:<20}{:>11}", "files", totals.files)?;
        writeln!(out, "{:<20}{:>11}", "total size", format_size(totals.bytes))?;
        let with_files = Class::ALL.into_iter().zip(of_classes);
        for (class, totals) in with_files.filter(|(_, totals)| totals.files > 0) {
            let label = format!("  {class}");
            writeln!(out, "{label:<20}{:>11}", format_size(totals.bytes))?;
        }
        Ok(())
    }
    fn write_notes(&self, out: &mut impl Write) -> io::Result<()> {
        let unexamined = self.unexamined.iter().map(|base| {
            let base = base.display();
            format!("cannot examine `{base}`, so every recursive target was refused")
        });
        let of_rules = self.scans.iter().flat_map(|(rule, scan)| {
            scan.problems
                .iter()
                .map(move |problem| format!("[{}] {problem}", rule.name))
        });
        let problems: Vec<String> = unexamined.chain(of_rules).collect();
        if !problems.is_empty() {
            writeln!(out, "\nproblems:")?;
            for problem in &problems {
                writeln!(out, "  {problem}")?;
            }
        }
        let warnings = self
            .scans
            .iter()
            .filter_map(|(rule, _)| Some((&rule.name, rule.warning.as_ref()?)));
        for (index, (name, warning)) in warnings.enumerate() {
            let heading = if index == 0 { "\nwarnings:\n" } else { "" };
            writeln!(out, "{heading}  [{name}] {warning}")?;
        }
        Ok(())
    }
}

fn write_row(out: &mut impl Write, width: usize, cells: [&dyn Display; 4]) -> io::Result<()> {
    let [name, class, files, size] = cells;
    writeln!(out, "{name:<width$}  {class:<8}  {files:>8}  {size:>11}")
}

fn write_files(out: &mut impl Write, with_files: &[&(&Rule, RuleScan)]) -> io::Result<()> {
    for (index, (rule, scan)) in with_files.iter().enumerate() {
        let heading = if index == 0 { "\nfiles:\n" } else { "" };
        writeln!(out, "{heading}  [{}]", rule.name)?;
        let largest_first = scan.largest_first().into_iter();
        for file in largest_first.filter_map(|index| scan.file(index)) {
            let (size, path) = (format_size(file.size), file.path());
            writeln!(out, "  {size:>11}  {}", path.display())?;
        }
    }
    Ok(())
}

#[test]
fn a_short_output_buffer_cannot_silently_truncate_a_cleaner_report() {
    let parsed = desilt_core::cleanerml::parse(
        r#"<cleaner id="Editor"><option id="Cache">
            <warning>Close Editor first.</warning>
            <action command="delete" search="walk.files" path="~/Editor/Cache"/>
            <action command="delete" search="walk.files" path="~/Editor" regex="tmp$"/>
        </option></cleaner>"#,
    );
    let expected = "rules loaded: 1\n  Editor Cache (targets: 1)\n";
    let mut buffer = [0; 256];
    let limit = expected.len() - 1;
    let mut short = &mut buffer[..limit];
    let error = write_cleaner(&mut short, &parsed).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    assert_eq!(buffer[..limit], expected.as_bytes()[..limit]);
    let mut full = buffer.as_mut_slice();
    write_cleaner(&mut full, &parsed).unwrap();
    let unused = full.len();
    let report = std::str::from_utf8(&buffer[..buffer.len() - unused]).unwrap();
    assert!(report.starts_with(expected));
    assert!(report.contains("    Close Editor first.\n"));
    assert!(report.contains("line 4 [Editor Cache]") && report.contains("regex"));
    let plain = desilt_core::cleanerml::parse(
        r#"<cleaner id="Editor"><option id="Cache">
            <action command="delete" search="walk.files" path="~/Editor/Cache"/>
        </option></cleaner>"#,
    );
    let mut exact = &mut buffer[..expected.len()];
    write_cleaner(&mut exact, &plain).unwrap();
    assert_eq!(exact.len(), 0);
    assert_eq!(&buffer[..expected.len()], expected.as_bytes());
}
