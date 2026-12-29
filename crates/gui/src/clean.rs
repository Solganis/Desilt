//! A clean run: the ticked rules in turn, each written to the journal, off the thread that draws.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{self, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};

use desilt_core::journal::Journal;
use desilt_core::registry::Registry;
use desilt_core::rule::Rule;
use desilt_core::scan::{Chosen, RuleScan, ScanProblem, Scanner};

/// How far a clean run has come.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Step {
    pub quarantine: bool,
    /// The rule that is being cleaned, counted from one. Nought before the first.
    pub rule: usize,
    pub name: String,
    pub files: usize,
    pub bytes: u64,
    /// The bar counts matches in the scan, including overlaps between rules.
    pub expected: usize,
    pub processed: usize,
    /// Files that could not be deleted.
    pub kept: usize,
    pub unreadable: usize,
    pub unpruned: usize,
    pub unresolved: usize,
    /// Matches skipped because the file changed or a safety check no longer passed.
    pub unlisted: usize,
}

#[derive(Debug, Default)]
struct Told {
    step: Step,
    rule_end: usize,
}

/// The worker writes it and the window reads it.
#[derive(Debug, Default)]
pub struct Progress(Mutex<Told>);

impl Progress {
    pub fn new(quarantine: bool) -> Self {
        let progress = Self::default();
        progress.lock().step.quarantine = quarantine;
        progress
    }
    pub fn step(&self) -> Step {
        self.lock().step.clone()
    }

    fn begin(&self, rule: &Rule, listed: Option<&RuleScan>) {
        let mut told = self.lock();
        told.rule_end += listed.map_or(0, RuleScan::len);
        told.step.rule += 1;
        told.step.name.clone_from(&rule.name);
    }

    fn attempted(&self, removed: Option<u64>) {
        let mut told = self.lock();
        told.step.processed = (told.step.processed + 1).min(told.rule_end);
        if let Some(size) = removed {
            told.step.files += 1;
            told.step.bytes = told.step.bytes.saturating_add(size);
        }
    }

    fn finish_rule(&self, cleaned: &RuleScan, kept: &mut HashSet<PathBuf>) {
        if !kept.is_empty() {
            for file in cleaned.files() {
                kept.remove(&file.path());
            }
        }
        let (mut unreadable, mut unpruned, mut unresolved) = (0, 0, 0);
        for problem in &cleaned.problems {
            match problem {
                ScanProblem::Undeletable(path) => {
                    kept.insert(path.clone());
                }
                ScanProblem::Unreadable(_) => unreadable += 1,
                ScanProblem::Unpruned(_) => unpruned += 1,
                ScanProblem::Unresolved { .. } => unresolved += 1,
                ScanProblem::Protected(_) => {}
            }
        }
        let mut told = self.lock();
        // A previous rule can already have deleted part of this rule's list.
        if !cleaned.was_stopped {
            told.step.processed = told.rule_end;
        }
        told.step.kept = kept.len();
        told.step.unreadable += unreadable;
        told.step.unpruned += unpruned;
        told.step.unresolved += unresolved;
        told.step.unlisted += cleaned.unlisted;
    }

    /// A rule begun and what it deleted, with one file kept, as a test tells it.
    #[cfg(test)]
    pub fn note(&self, rule: &str, files: usize, bytes: u64) {
        let mut told = self.lock();
        told.step.rule += 1;
        rule.clone_into(&mut told.step.name);
        (told.step.files, told.step.bytes, told.step.kept) = (files, bytes, 1);
    }

    fn lock(&self) -> MutexGuard<'_, Told> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The journal took no more, so no batch more was begun.
    Log,
    /// The worker ended without a result.
    Died,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub done: Step,
    pub journal: PathBuf,
    /// A stop left a rule cleaned in part or not begun.
    pub was_stopped: bool,
    pub trouble: Option<Trouble>,
}

/// Looks at `stop` before each rule and inside it. What a rule deleted by then is recorded.
pub fn run<R: Registry>(
    scanner: &Scanner<R>,
    chosen: &[Chosen<'_>],
    mut journal: Journal<impl Write + Send>,
    stop: &AtomicBool,
    progress: &Progress,
) -> Report {
    let expected = chosen
        .iter()
        .filter_map(|(_, scan)| *scan)
        .map(RuleScan::len)
        .sum();
    progress.lock().step.expected = expected;
    let begun = chosen
        .iter()
        .copied()
        .inspect(|(rule, listed)| progress.begin(rule, *listed));
    let mut kept = HashSet::new();
    let finish = |_, cleaned: RuleScan| progress.finish_rule(&cleaned, &mut kept);
    let ended = scanner.clean_all_watched(
        begun,
        &mut journal,
        stop,
        Some(&|removed| progress.attempted(removed)),
        finish,
    );
    Report {
        done: progress.step(),
        journal: journal.path().to_owned(),
        was_stopped: ended.was_stopped,
        trouble: ended.written.is_err().then_some(Trouble::Log),
    }
}

/// Starts `program` with a file or an address as its one argument and does not wait for it.
pub fn open_with(program: &str, what: impl AsRef<OsStr>) -> io::Result<()> {
    let mut command = Command::new(program);
    // The viewer can outlive Desilt and must not keep its caller's pipes open.
    #[cfg(windows)]
    command.inherit_handles(false);
    #[cfg(unix)]
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.arg(what).spawn()?;
    #[cfg(windows)]
    drop(child);
    #[cfg(unix)]
    std::thread::spawn(move || {
        let mut child = child;
        child.wait().ok();
    });
    Ok(())
}

pub fn open_error(program: Option<&str>, what: impl AsRef<OsStr>) -> Option<String> {
    let error = open_with(program?, what).err()?;
    Some(crate::locale::message("Not opened: {}", &[&error]))
}

#[cfg(test)]
mod viewer_checks {
    use std::env;
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_for(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !path.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(path.exists(), "missing viewer signal: {path:?}");
    }

    #[test]
    fn output_reaches_eof_while_the_viewer_is_still_open() {
        const DIRECTORY: &str = "DESILT_VIEWER_DIRECTORY";
        let executable = env::current_exe().unwrap();
        let current = thread::current();
        let test = current.name().unwrap();
        if let Some(directory) = env::var_os(DIRECTORY) {
            let root = Path::new(&directory);
            // Only the launcher receives --exact. The viewer receives a single argument.
            if env::args_os().any(|arg| arg == "--exact") {
                open_with(executable.to_str().unwrap(), test).unwrap();
            } else {
                fs::write(root.join("started"), []).unwrap();
                wait_for(&root.join("release"));
                fs::write(root.join("finished"), []).unwrap();
            }
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut launcher = Command::new(executable);
        launcher.args(["--exact", test]).env(DIRECTORY, root);
        let (send, output) = mpsc::channel();
        let reader = thread::spawn(move || send.send(launcher.output()).unwrap());
        wait_for(&root.join("started"));
        let result = output.recv_timeout(Duration::from_secs(5));
        fs::write(root.join("release"), []).unwrap();
        wait_for(&root.join("finished"));
        reader.join().unwrap();
        let result = result.unwrap().unwrap();
        assert!(result.status.success(), "{result:?}");
    }
}

#[cfg(test)]
mod progress_checks {
    use desilt_core::environment::ExpandError;

    use super::*;
    use crate::rules::testing::scan;

    #[test]
    fn unreadable_directories_do_not_count_as_files_kept() {
        let problems = vec![
            ScanProblem::Unreadable("Cache".into()),
            ScanProblem::Unpruned("Cache".into()),
            ScanProblem::Unresolved {
                template: "%Unknown%".parse().unwrap(),
                error: ExpandError::UnknownVariable("Unknown".into()),
            },
            ScanProblem::Protected("logins.json".into()),
        ];
        let progress = Progress::default();

        progress.finish_rule(&RuleScan::new(Vec::new(), problems), &mut HashSet::new());

        assert_eq!(progress.step().kept, 0);
        assert_eq!(progress.step().unresolved, 1);
        assert_eq!(
            (progress.step().unreadable, progress.step().unpruned),
            (1, 1)
        );
    }

    #[test]
    fn a_failed_attempt_advances_progress_and_a_later_success_clears_the_kept_file() {
        let path = PathBuf::from("Cache").join("busy.tmp");
        let listed = scan("Cache", &[("busy.tmp", 7)], Vec::new());
        let failed = RuleScan::new(Vec::new(), vec![ScanProblem::Undeletable(path.clone())]);
        let progress = Progress::new(false);
        let mut kept = HashSet::new();
        progress.begin(&Rule::new("Cache"), Some(&listed));
        progress.attempted(None);
        let attempted = progress.step();
        assert_eq!(
            (attempted.processed, attempted.files, attempted.bytes),
            (1, 0, 0)
        );
        progress.finish_rule(&failed, &mut kept);
        assert_eq!(kept, HashSet::from([path]));
        assert_eq!(progress.step().kept, 1);

        progress.begin(&Rule::new("Temporary files"), Some(&listed));
        progress.attempted(Some(7));
        progress.finish_rule(&listed, &mut kept);
        let done = progress.step();
        assert_eq!(
            (done.processed, done.files, done.bytes, done.kept),
            (2, 1, 7, 0)
        );
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::UNIX_EPOCH;

    use desilt_core::environment::Environment;
    use desilt_core::journal::testing::flaky_journal;
    use desilt_core::registry::SystemRegistry;
    use desilt_core::winapp2;
    use tempfile::TempDir;

    use super::*;

    /// Three rules, each over a folder of its own with two files of four bytes.
    fn three_rules() -> (TempDir, Vec<Rule>) {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        let names = ["First", "Second", "Third"];
        for name in names {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("a.tmp"), "junk").unwrap();
            fs::write(root.join(name).join("b.tmp"), "junk").unwrap();
        }
        let sections = names.map(|name| {
            let root = root.display();
            format!("[{name} *]\nDetectFile={root}\nFileKey1={root}\\{name}|*.tmp\n")
        });
        (directory, winapp2::parse(&sections.join("\n")).rules)
    }

    fn matching_now<'rules>(rules: impl IntoIterator<Item = &'rules Rule>) -> Vec<Chosen<'rules>> {
        rules.into_iter().map(|rule| (rule, None)).collect()
    }

    fn left(directory: &TempDir) -> Vec<usize> {
        let folders = ["First", "Second", "Third"].map(|name| directory.path().join(name));
        folders
            .map(|folder| fs::read_dir(folder).unwrap().count())
            .to_vec()
    }

    #[test]
    fn rules_are_cleaned_in_turn_and_the_report_counts_what_went() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let chosen = matching_now(rules.iter().take(2));
        let journal = Journal::create_in(directory.path(), UNIX_EPOCH).unwrap();
        let (stop, progress) = (AtomicBool::new(false), Progress::default());
        let before = progress.step();

        let report = run(&scanner, &chosen, journal, &stop, &progress);

        let done = Step {
            rule: 2,
            name: "Second".to_owned(),
            files: 4,
            bytes: 16,
            ..Step::default()
        };
        assert_eq!(before, Step::default());
        assert_eq!((&report.done, report.trouble), (&done, None));
        assert!(!report.was_stopped);
        assert_eq!(progress.step(), done);
        assert_eq!(left(&directory), [0, 0, 2]);
        let listed = fs::read_to_string(&report.journal).unwrap();
        assert_eq!(listed.matches("\n= files: 2, bytes: 8").count(), 2);
        let name = "clean-19700101T000000Z.txt";
        assert_eq!(report.journal, directory.path().join(name));
    }

    #[test]
    fn rules_after_a_stop_are_left_alone() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let chosen = matching_now(&rules);
        let journal = Journal::create_in(directory.path(), UNIX_EPOCH).unwrap();
        let (stop, progress) = (AtomicBool::new(true), Progress::default());

        let report = run(&scanner, &chosen, journal, &stop, &progress);

        assert_eq!((report.done, report.trouble), (Step::default(), None));
        assert!(report.was_stopped);
        assert_eq!(left(&directory), [2, 2, 2]);
    }

    #[test]
    fn journal_that_takes_no_more_ends_the_run_and_the_report_says_so() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let chosen = matching_now(&rules);
        let header = "deleted 19700101T000000Z\n";
        let journal = flaky_journal(header.len() + 10, usize::MAX).unwrap();
        let (stop, progress) = (AtomicBool::new(false), Progress::default());

        let report = run(&scanner, &chosen, journal, &stop, &progress);

        assert_eq!(report.trouble, Some(Trouble::Log));
        assert!(!report.was_stopped);
        assert_eq!((report.done.rule, report.done.files), (1, 0));
        assert_eq!(left(&directory), [2, 2, 2]);
    }

    #[test]
    fn run_that_was_stopped_says_so_also_when_the_journal_cannot_take_it() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let chosen = matching_now(&rules);
        let header = "deleted 19700101T000000Z\n";
        let journal = flaky_journal(header.len() + 10, usize::MAX).unwrap();
        let (stop, progress) = (AtomicBool::new(true), Progress::default());

        let report = run(&scanner, &chosen, journal, &stop, &progress);

        assert_eq!(
            (report.was_stopped, report.trouble),
            (true, Some(Trouble::Log))
        );
        assert_eq!(left(&directory), [2, 2, 2]);
    }

    #[test]
    fn a_folder_locked_after_the_scan_has_separate_read_and_removal_errors() {
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let directory = TempDir::new().unwrap();
        let cache = directory.path().join("Cache");
        let busy = cache.join("Busy");
        fs::create_dir_all(&busy).unwrap();
        fs::write(busy.join("a.tmp"), "junk").unwrap();
        let source = format!(
            "[Cache]\nDetectFile={0}\nFileKey1={0}|*.tmp|REMOVESELF\n",
            cache.display()
        );
        let rules = winapp2::parse(&source).rules;
        let scanner = Scanner::new(Environment::default(), SystemRegistry).identifying();
        let listed = scanner.scan(&rules[0]);
        assert_eq!(listed.len(), 1);
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&busy)
            .unwrap();
        let journal = Journal::create_in(directory.path(), UNIX_EPOCH).unwrap();
        let (stop, progress) = (AtomicBool::new(false), Progress::default());
        let report = run(
            &scanner,
            &[(&rules[0], Some(&listed))],
            journal,
            &stop,
            &progress,
        );
        drop(held);
        assert!(busy.join("a.tmp").exists());
        assert_eq!((report.done.files, report.done.kept), (0, 0));
        assert_eq!((report.done.unreadable, report.done.unpruned), (1, 1));
        let log = fs::read_to_string(report.journal).unwrap();
        assert_eq!(log.lines().filter(|line| line.starts_with("! ")).count(), 2);
    }

    #[test]
    fn file_that_cannot_be_deleted_is_counted_as_kept() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let busy = directory.path().join("First").join("a.tmp");
        let mut without_sharing_deletion = fs::OpenOptions::new();
        without_sharing_deletion.read(true).share_mode(1);
        let held = without_sharing_deletion.open(busy).unwrap();
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let (stop, progress) = (AtomicBool::new(false), Progress::default());

        let both = matching_now([&rules[0], &rules[0]]);
        let twice = run(&scanner, &both, journal, &stop, &progress);
        drop(held);
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let released = run(&scanner, &both[..1], journal, &stop, &progress);

        assert_eq!((twice.done.files, twice.done.kept), (1, 1));
        assert_eq!((released.done.files, released.done.kept), (2, 0));
        assert_eq!(left(&directory), [0, 2, 2]);
    }

    #[test]
    fn a_later_rule_can_delete_a_file_that_was_busy() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let busy = directory.path().join(r"First\a.tmp");
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&busy)
            .unwrap();
        let progress = Progress::default();
        let mut kept = HashSet::new();
        progress.finish_rule(&scanner.clean(&rules[0]), &mut kept);
        assert_eq!(progress.step().kept, 1);
        assert!(busy.exists());
        drop(held);
        progress.finish_rule(&scanner.clean(&rules[0]), &mut kept);
        assert_eq!(progress.step().kept, 0);
        assert!(!busy.exists());
    }

    #[test]
    fn overlapping_lists_finish_without_counting_a_deletion_twice() {
        let (_directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry).identifying();
        let listed = scanner.scan(&rules[0]);
        let chosen = [(&rules[0], Some(&listed)); 2];
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let (stop, progress) = (AtomicBool::new(false), Progress::default());
        let done = run(&scanner, &chosen, journal, &stop, &progress).done;
        assert_eq!((done.processed, done.expected), (4, 4));
        assert_eq!((done.files, done.bytes), (2, 8));
    }

    #[test]
    fn run_by_a_scan_leaves_a_file_that_came_after_it_and_counts_it() {
        let (directory, rules) = three_rules();
        let scanner = Scanner::new(Environment::default(), SystemRegistry).identifying();
        let listed = scanner.scan(&rules[0]);
        fs::write(directory.path().join("First").join("new.tmp"), "junk").unwrap();
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let (stop, progress) = (AtomicBool::new(false), Progress::default());

        let chosen = [(&rules[0], Some(&listed))];
        let report = run(&scanner, &chosen, journal, &stop, &progress);

        assert_eq!((report.done.files, report.done.unlisted), (2, 1));
        assert_eq!(left(&directory), [1, 2, 2]);
    }

    #[test]
    fn progress_survives_a_worker_that_died_holding_it() {
        let progress = std::sync::Arc::new(Progress::default());
        let held = std::sync::Arc::clone(&progress);
        let died = std::thread::spawn(move || {
            let _step = held.lock();
            panic!("the worker of this test dies on purpose");
        });

        assert!(died.join().is_err());
        assert_eq!(progress.step(), Step::default());
    }

    #[test]
    fn opening_starts_the_program_and_tells_when_there_is_none() {
        let directory = TempDir::new().unwrap();
        let file = directory.path().join("log.txt");
        fs::write(&file, "deleted").unwrap();

        let started = open_with("attrib", &file);
        let missing = open_with("no-such-program-of-desilt", &file);

        started.unwrap();
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
