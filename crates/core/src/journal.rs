//! The list of the files a clean run deletes: each batch written before it goes, then what came
//! of it. Each attempt to remove an empty directory has its own pair of records.

use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::quarantine::Vault;
use crate::rule::Rule;
use crate::scan::RuleScan;

const APPLICATION_DIRECTORY: &str = "desilt";

#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[cfg_attr(windows, error("%LocalAppData% is not set"))]
    #[cfg_attr(unix, error("No absolute application data directory is available"))]
    NoLocalData,
    #[error("cannot create the journal `{}`", path.display())]
    Unwritable { path: PathBuf, source: io::Error },
}

/// `[rule]`, then per batch `+ batch N: about to delete K` and K lines, written through before a
/// file goes, and `- batch N: deleted D` with `~ not deleted: path` lines after. `=` closes a rule.
#[derive(Debug)]
pub struct Journal<W> {
    path: PathBuf,
    #[cfg(unix)]
    identity: Option<crate::handle::FileId>,
    vault: Option<Box<Vault>>,
    written: Mutex<Written<W>>,
}

#[derive(Debug)]
struct Written<W> {
    out: W,
    /// What was said and is not written through yet. A write that fails drops it.
    text: String,
    batches: u64,
    /// Why the first write that failed did. It is told again to every write after it.
    failure: Option<String>,
}

const TORN: &str = "the journal was left in the middle of a record";

/// Told of each batch of files a clean run removes: before it goes, and what came of it.
pub(crate) trait Sink: Sync {
    #[cfg(unix)]
    fn identity(&self) -> Option<crate::handle::FileId>;
    #[cfg(unix)]
    fn failed(&self, path: &Path, error: &io::Error) -> io::Result<()>;
    fn vault(&self) -> Option<&Vault>;
    /// The files of `directory`, each with its size, are about to go. `Err` forbids it.
    fn intend(&self, directory: &Path, files: &[(&str, u64)]) -> io::Result<u64>;

    /// Of the batch, `deleted` files went and this run removed none of `left`. `Err` ends it.
    fn settle(&self, batch: u64, dir: &Path, deleted: usize, left: &[&str]) -> io::Result<()>;

    fn intend_folder(&self, path: &Path) -> io::Result<()>;
    fn finish_folder(&self, path: &Path, removed: bool) -> io::Result<()>;

    /// Writes through what came of the batches so far. `Err` forbids removing directories.
    fn sync(&self) -> io::Result<()>;
}

impl Journal<File> {
    /// Writes the first line through to a new file, so that a journal that cannot be written
    /// stops the run before anything is deleted. Windows denies deletion while the file is open.
    /// On Unix the scanner protects it by device and inode, including any hard links.
    pub fn create(path: PathBuf, now: SystemTime) -> Result<Self, JournalError> {
        Self::create_for(path, now, &mut None)
    }

    fn create_for(
        path: PathBuf,
        now: SystemTime,
        vault: &mut Option<Vault>,
    ) -> Result<Self, JournalError> {
        let directory = path.parent().unwrap_or(Path::new(""));
        let mut new_and_held = OpenOptions::new();
        new_and_held.write(true).create_new(true);
        #[cfg(windows)]
        new_and_held.share_mode(FILE_SHARE_READ);
        #[cfg(unix)]
        new_and_held.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        let created = fs::create_dir_all(directory).and_then(|()| new_and_held.open(&path));
        let started = created.and_then(|file| {
            #[cfg(unix)]
            let identity = crate::handle::FileId::of_open_file(&file)?;
            let journal = Self::start_for(file, path.clone(), now, vault.take())?;
            #[cfg(unix)]
            let journal = Self {
                identity: Some(identity),
                ..journal
            };
            Ok(journal)
        });
        started.map_err(|source| JournalError::Unwritable { path, source })
    }

    /// A new file in `directory`, named after the moment, with a number from the second run of
    /// one second on.
    pub fn create_in(directory: &Path, now: SystemTime) -> Result<Self, JournalError> {
        Self::for_cleaning(directory, now, None)
    }

    pub fn for_cleaning(
        directory: &Path,
        now: SystemTime,
        mut vault: Option<Vault>,
    ) -> Result<Self, JournalError> {
        let stamp = stamp(now);
        let named = |turn: u32| match turn {
            1 => format!("clean-{stamp}.txt"),
            later => format!("clean-{stamp}-{later}.txt"),
        };
        let is_taken = |created: &Result<Self, JournalError>| match created {
            Err(JournalError::Unwritable { source, .. }) => {
                source.kind() == io::ErrorKind::AlreadyExists
            }
            _ => false,
        };
        let mut turns =
            (1..=9).map(|turn| Self::create_for(directory.join(named(turn)), now, &mut vault));
        let free = turns.find(|created| !is_taken(created));
        free.unwrap_or_else(|| Self::create_for(directory.join(named(1)), now, &mut vault))
    }
}

impl<W: Write> Journal<W> {
    /// `path` is only told back. A writer that buffers may write what it holds after a failure.
    pub fn start(out: W, path: PathBuf, now: SystemTime) -> io::Result<Self> {
        Self::start_for(out, path, now, None)
    }

    fn start_for(
        mut out: W,
        path: PathBuf,
        now: SystemTime,
        vault: Option<Vault>,
    ) -> io::Result<Self> {
        let action = if vault.is_some() {
            "quarantine"
        } else {
            "deleted"
        };
        out.write_all(format!("{action} {}\n", stamp(now)).as_bytes())?;
        out.flush()?;
        let written = Written {
            out,
            text: String::new(),
            batches: 0,
            failure: None,
        };
        let written = Mutex::new(written);
        Ok(Self {
            path,
            written,
            #[cfg(unix)]
            identity: None,
            vault: vault.map(Box::new),
        })
    }

    /// Opens the record of a rule, written through. Nothing of the rule may go when it fails.
    pub fn open(&self, rule: &Rule) -> io::Result<()> {
        self.say(true, &mut |to| writeln!(to.text, "[{}]", rule.name))
    }

    /// Closes the record of a rule with its problems and what went, written through.
    pub fn close(&self, scan: &RuleScan) -> io::Result<()> {
        self.say(true, &mut |to| {
            for problem in &scan.problems {
                writeln!(to.text, "! {problem}")?;
            }
            if scan.unlisted > 0 {
                let skipped = scan.unlisted;
                writeln!(to.text, "! matches skipped against the scan: {skipped}")?;
            }
            let (files, bytes) = (scan.len(), scan.bytes());
            let ending = if scan.was_stopped {
                "stopped before the end, "
            } else {
                ""
            };
            writeln!(to.text, "= {ending}files: {files}, bytes: {bytes}")
        })
    }

    /// Writes through that a stop left `left` of the chosen rules not begun.
    pub fn stop(&self, left: usize) -> io::Result<()> {
        self.say(true, &mut |to| {
            writeln!(to.text, "stopped, rules not begun: {left}")
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn managed(&self, line: &str) -> io::Result<()> {
        self.say(true, &mut |to| writeln!(to.text, "managed: {line}"))
    }

    /// Takes a record and, when `through`, writes all that is held. Once a write failed, or a
    /// writer panicked in one, nothing more is taken and nothing more is handed to the writer.
    fn say(
        &self,
        through: bool,
        record: &mut dyn FnMut(&mut Written<W>) -> fmt::Result,
    ) -> io::Result<()> {
        let Ok(mut to) = self.written.lock() else {
            return Err(io::Error::other(TORN));
        };
        if let Some(why) = &to.failure {
            return Err(io::Error::other(why.clone()));
        }
        record(&mut to).map_err(io::Error::other)?;
        if !through {
            return Ok(());
        }
        let Written { out, text, .. } = &mut *to;
        let done = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        #[cfg(unix)]
        let done = done.and_then(|()| {
            if let Some(identity) = self.identity
                && !identity.still_at(&self.path)?
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        });
        text.clear();
        to.failure = done.as_ref().err().map(ToString::to_string);
        done
    }
}

impl<W: Write + Send> Sink for Journal<W> {
    #[cfg(unix)]
    fn identity(&self) -> Option<crate::handle::FileId> {
        self.identity
    }
    #[cfg(unix)]
    fn failed(&self, path: &Path, error: &io::Error) -> io::Result<()> {
        self.say(true, &mut |to| {
            writeln!(to.text, "! {}: {error}", path.display())
        })
    }
    fn vault(&self) -> Option<&Vault> {
        self.vault.as_deref()
    }
    fn intend(&self, directory: &Path, files: &[(&str, u64)]) -> io::Result<u64> {
        let mut batch = 0;
        self.say(true, &mut |to| {
            to.batches += 1;
            batch = to.batches;
            let count = files.len();
            let action = if self.vault.is_some() {
                "quarantine"
            } else {
                "delete"
            };
            writeln!(to.text, "+ batch {batch}: about to {action} {count}")?;
            for (name, size) in files {
                writeln!(to.text, "{size}\t{}", directory.join(name).display())?;
            }
            Ok(())
        })?;
        Ok(batch)
    }

    /// Held until the next batch is told ahead or the rule is closed, which writes it through.
    fn settle(&self, batch: u64, dir: &Path, deleted: usize, left: &[&str]) -> io::Result<()> {
        self.say(false, &mut |to| {
            let action = if self.vault.is_some() {
                "quarantined"
            } else {
                "deleted"
            };
            writeln!(to.text, "- batch {batch}: {action} {deleted}")?;
            for name in left {
                writeln!(to.text, "~ not {action}: {}", dir.join(name).display())?;
            }
            Ok(())
        })
    }

    fn intend_folder(&self, path: &Path) -> io::Result<()> {
        self.say(true, &mut |to| {
            writeln!(to.text, "+ remove empty folder: {}", path.display())
        })
    }

    fn finish_folder(&self, path: &Path, removed: bool) -> io::Result<()> {
        let action = if removed { "removed" } else { "kept" };
        self.say(false, &mut |to| {
            writeln!(to.text, "- {action} folder: {}", path.display())
        })
    }

    fn sync(&self) -> io::Result<()> {
        self.say(true, &mut |_| Ok(()))
    }
}

/// The folder of the program in the local data of the user, which `local_data` is.
pub fn home(local_data: Option<OsString>) -> Result<PathBuf, JournalError> {
    let local = local_data.filter(|value| !value.is_empty());
    let local = local.ok_or(JournalError::NoLocalData)?;
    Ok(Path::new(&local).join(APPLICATION_DIRECTORY))
}

/// Where journals go when no file is named. `local_data` is what `%LocalAppData%` holds.
pub fn directory(local_data: Option<OsString>) -> Result<PathBuf, JournalError> {
    Ok(home(local_data)?.join("journal"))
}

/// `YYYYMMDDThhmmssZ`, the moment in UTC.
fn stamp(now: SystemTime) -> String {
    let since_epoch = now.duration_since(UNIX_EPOCH);
    let seconds = since_epoch.map_or(0, |elapsed| elapsed.as_secs());
    let (days, second_of_day) = (seconds / 86_400, seconds % 86_400);
    // Days to a civil date, Howard Hinnant's `civil_from_days` for dates from 1970 on.
    let shifted = days + 719_468;
    let (era, day_of_era) = (shifted / 146_097, shifted % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    let (hour, minute, second) = (
        second_of_day / 3_600,
        second_of_day % 3_600 / 60,
        second_of_day % 60,
    );
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use std::io::{self, Write};
    use std::path::PathBuf;
    use std::sync::PoisonError;
    use std::time::UNIX_EPOCH;

    use super::Journal;

    /// Takes `budget` bytes and `flushes` flushes and fails from then on, as a disk that fills
    /// up does.
    #[derive(Debug)]
    pub struct Flaky {
        pub written: Vec<u8>,
        pub budget: usize,
        pub flushes: usize,
    }

    impl Write for Flaky {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let taken = bytes.len().min(self.budget);
            if taken == 0 {
                return Err(io::Error::other("the disk is full"));
            }
            self.budget -= taken;
            self.written.extend_from_slice(&bytes[..taken]);
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            let flushes = self.flushes.checked_sub(1);
            self.flushes = flushes.ok_or_else(|| io::Error::other("the disk is full"))?;
            Ok(())
        }
    }

    pub fn flaky_journal(budget: usize, flushes: usize) -> io::Result<Journal<Flaky>> {
        let out = Flaky {
            written: Vec::new(),
            budget,
            flushes,
        };
        Journal::start(out, PathBuf::from("journal.txt"), UNIX_EPOCH)
    }

    /// What the journal holds, written through or not yet.
    #[must_use]
    pub fn written(journal: &Journal<Flaky>) -> String {
        let held = journal.written.lock();
        let held = held.unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&held.out.written).into_owned() + &held.text
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::time::Duration;

    use tempfile::TempDir;

    use crate::scan::{FoundDirectory, ScanProblem};
    use crate::winapp2;

    use super::testing::{flaky_journal, written};
    use super::*;

    const HEADER: &str = "deleted 19700101T000000Z\n";

    fn rule() -> Rule {
        let source = "[Program Caches *]\nDetectFile=C:\\\nFileKey1=C:\\Cache|*";
        let [rule] = winapp2::parse(source).rules.try_into().unwrap();
        rule
    }

    fn scan() -> RuleScan {
        let files = [("a.tmp", 10), ("b.tmp", 20)];
        let cache = FoundDirectory::new(Path::new(r"C:\Cache"), files).unwrap();
        let busy = PathBuf::from(r"C:\Cache\busy.tmp");
        RuleScan::new(vec![cache], vec![ScanProblem::Undeletable(busy)])
    }

    #[test]
    fn rule_is_opened_its_batches_are_told_ahead_and_settled_and_it_closes_with_the_totals() {
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let cache = Path::new(r"C:\Cache");
        let three = [("a.tmp", 10), ("b.tmp", 20), ("busy.tmp", 5)];

        journal.open(&rule()).unwrap();
        let first = journal.intend(cache, &three).unwrap();
        let second = journal.intend(cache, &[("c.tmp", 1)]).unwrap();
        journal.settle(second, cache, 1, &[]).unwrap();
        journal.settle(first, cache, 2, &["busy.tmp"]).unwrap();
        journal.close(&scan()).unwrap();
        journal.open(&rule()).unwrap();
        journal.close(&RuleScan::default()).unwrap();

        let expected = "[Program Caches]\n+ batch 1: about to delete 3\n10\tC:\\Cache\\a.tmp\n\
                        20\tC:\\Cache\\b.tmp\n5\tC:\\Cache\\busy.tmp\n\
                        + batch 2: about to delete 1\n1\tC:\\Cache\\c.tmp\n- batch 2: deleted 1\n\
                        - batch 1: deleted 2\n~ not deleted: C:\\Cache\\busy.tmp\n\
                        ! cannot delete `C:\\Cache\\busy.tmp`\n= files: 2, bytes: 30\n\
                        [Program Caches]\n= files: 0, bytes: 0\n";
        assert_eq!(written(&journal), format!("{HEADER}{expected}"));
        assert_eq!((first, second), (1, 2));
        assert_eq!(journal.path(), Path::new("journal.txt"));
    }

    #[test]
    fn rule_that_was_stopped_or_skipped_matches_says_so_and_so_does_a_stopped_run() {
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let mut stopped = RuleScan::default();
        (stopped.was_stopped, stopped.unlisted) = (true, 3);

        journal.open(&rule()).unwrap();
        journal.close(&stopped).unwrap();
        journal.stop(2).unwrap();

        let expected = "[Program Caches]\n! matches skipped against the scan: 3\n\
                        = stopped before the end, files: 0, bytes: 0\n\
                        stopped, rules not begun: 2\n";
        assert_eq!(written(&journal), format!("{HEADER}{expected}"));
    }

    #[test]
    fn journal_that_cannot_write_or_flush_its_first_line_does_not_start() {
        let cut_short = flaky_journal(HEADER.len() - 1, usize::MAX);
        let not_flushed = flaky_journal(usize::MAX, 0);

        assert_eq!(cut_short.unwrap_err().to_string(), "the disk is full");
        assert_eq!(not_flushed.unwrap_err().to_string(), "the disk is full");
    }

    #[test]
    fn what_cannot_be_written_through_fails_and_nothing_is_written_after_it() {
        let journal = |flushes| flaky_journal(usize::MAX, flushes).unwrap();
        let (unopened, untold) = (journal(1), journal(2));
        let (unclosed, unstopped) = (journal(2), journal(1));
        let cache = Path::new(r"C:\Cache");

        let unopened = unopened.open(&rule());
        untold.open(&rule()).unwrap();
        let told = untold.intend(cache, &[("a.tmp", 10)]).map(drop);
        let closed_after = untold.close(&scan());
        unclosed.open(&rule()).unwrap();
        let closed = unclosed.close(&scan());
        let stopped = unstopped.stop(1);

        for refused in [unopened, told, closed_after, closed, stopped] {
            assert_eq!(refused.unwrap_err().to_string(), "the disk is full");
        }
        assert!(!written(&untold).contains("\n= "));
    }

    #[test]
    fn journal_that_failed_takes_nothing_more_and_tells_why_again() {
        let journal = flaky_journal(HEADER.len() + 30, usize::MAX).unwrap();
        let cache = Path::new(r"C:\Cache");

        journal.open(&rule()).unwrap();
        let cut_short = journal.intend(cache, &[("a.tmp", 10)]);
        let after = [
            journal.open(&rule()),
            journal.intend(cache, &[("b.tmp", 20)]).map(drop),
            journal.settle(7, cache, 0, &["a.tmp"]),
            journal.close(&scan()),
            journal.stop(1),
        ];

        assert_eq!(cut_short.unwrap_err().to_string(), "the disk is full");
        let told = after.map(|refused| refused.unwrap_err().to_string());
        assert_eq!(told, ["the disk is full"; 5]);
        let kept = written(&journal);
        assert_eq!(kept, format!("{HEADER}[Program Caches]\n+ batch 1: ab"));
    }

    #[test]
    fn threads_told_they_may_begin_are_in_the_journal_and_none_is_told_so_after_a_failure() {
        let cache = Path::new(r"C:\Cache");
        let names = ["a.tmp", "b.tmp", "c.tmp", "d.tmp"];
        let intent = "+ batch 1: about to delete 1\n1\tC:\\Cache\\a.tmp\n";
        let journal = flaky_journal(HEADER.len() + 4 * intent.len(), usize::MAX).unwrap();
        let (begin, fail) = (Barrier::new(4), Barrier::new(4));
        let work = |name: &'static str| {
            begin.wait();
            let first = journal.intend(cache, &[(name, 1)]).unwrap();
            fail.wait();
            journal.settle(first, cache, 1, &[]).ok();
            let second = journal.intend(cache, &[(name, 1)]).map(drop);
            let after = [second, journal.settle(first, cache, 1, &[]), journal.sync()];
            (first, name, after.map(|refused| refused.is_err()))
        };

        let mut told = std::thread::scope(|scope| {
            let threads = names.map(|name| scope.spawn(move || work(name)));
            threads.map(|thread| thread.join().unwrap())
        });

        told.sort_unstable();
        let mut expected = HEADER.to_owned();
        for (batch, name, refused_after) in told {
            assert_eq!(refused_after, [true; 3], "{name}");
            writeln!(
                expected,
                "+ batch {batch}: about to delete 1\n1\tC:\\Cache\\{name}"
            )
            .unwrap();
        }
        assert_eq!(told.map(|(batch, _, _)| batch), [1, 2, 3, 4]);
        assert_eq!(written(&journal), expected);
    }

    /// One call site for the journal of the other tests: llvm-cov counts `say` per writer type.
    #[test]
    fn journal_that_something_panicked_in_while_writing_takes_nothing_more() {
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let cache = Path::new(r"C:\Cache");

        let died = std::thread::scope(|scope| {
            let writing = scope.spawn(|| {
                let _held = journal.written.lock();
                panic!("the writer of this test dies on purpose");
            });
            writing.join()
        });
        let after = [
            journal.open(&rule()),
            journal.intend(cache, &[("a.tmp", 10)]).map(drop),
            journal.settle(1, cache, 1, &[]),
            journal.close(&scan()),
        ];

        assert!(died.is_err());
        let told = after.map(|refused| refused.unwrap_err().to_string());
        assert_eq!(told, [TORN; 4]);
    }

    #[test]
    fn stamp_is_the_utc_date_and_time() {
        let cases = [
            (0, "19700101T000000Z"),
            (951_782_400, "20000229T000000Z"),
            (1_735_689_599, "20241231T235959Z"),
            (1_791_210_153, "20261005T142233Z"),
            (4_107_542_400, "21000301T000000Z"),
        ];

        for (seconds, expected) in cases {
            let moment = UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(stamp(moment), expected, "{seconds}");
        }
    }

    #[test]
    fn created_journal_has_its_first_line_on_disk_and_does_not_replace_a_file() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join(r"deep\down\journal.txt");

        let journal = Journal::create(path.clone(), UNIX_EPOCH).unwrap();
        let on_disk = fs::read_to_string(&path).unwrap();
        let again = Journal::create(path.clone(), UNIX_EPOCH).unwrap_err();
        let taken = directory.path().join("taken.txt");
        fs::write(&taken, "kept").unwrap();
        let onto_a_file = Journal::create(taken.clone(), UNIX_EPOCH).unwrap_err();

        assert!(matches!(onto_a_file, JournalError::Unwritable { .. }));
        assert_eq!(fs::read_to_string(&taken).unwrap(), "kept");
        assert_eq!((journal.path(), on_disk.as_str()), (path.as_path(), HEADER));
        let expected = format!("cannot create the journal `{}`", path.display());
        assert_eq!(again.to_string(), expected);
        assert!(matches!(again, JournalError::Unwritable { .. }));
    }

    #[test]
    fn journal_created_in_a_directory_is_named_after_the_moment() {
        let directory = TempDir::new().unwrap();
        let moment = UNIX_EPOCH + Duration::from_secs(1_791_210_153);

        let journal = Journal::create_in(directory.path(), moment).unwrap();

        let expected = directory.path().join("clean-20261005T142233Z.txt");
        assert_eq!(journal.path(), expected);
        assert!(expected.is_file());
    }

    #[test]
    fn journals_go_into_the_local_data_of_the_user_when_there_is_one() {
        let local = directory(Some(OsString::from(r"C:\Users\Anna\AppData\Local")));
        let unset = directory(None).unwrap_err();
        let empty = directory(Some(OsString::new())).unwrap_err();

        let expected = Path::new(r"C:\Users\Anna\AppData\Local\desilt\journal");
        assert_eq!(local.unwrap(), expected);
        let home = home(Some(OsString::from(r"C:\Users\Anna\AppData\Local")));
        assert_eq!(home.unwrap(), expected.parent().unwrap());
        assert_eq!(unset.to_string(), "%LocalAppData% is not set");
        assert!(matches!(empty, JournalError::NoLocalData));
    }

    #[test]
    fn journals_of_one_second_get_numbers_and_the_tenth_is_refused() {
        let directory = TempDir::new().unwrap();

        let created: Vec<_> = (0..10)
            .map(|_| Journal::create_in(directory.path(), UNIX_EPOCH))
            .collect();

        let names = created.iter().flatten().map(|journal| {
            let name = journal.path().file_name().unwrap();
            name.to_str().unwrap().to_owned()
        });
        let names: Vec<String> = names.collect();
        assert_eq!(names.len(), 9);
        assert_eq!(names[0], "clean-19700101T000000Z.txt");
        assert_eq!(names[1], "clean-19700101T000000Z-2.txt");
        assert_eq!(names[8], "clean-19700101T000000Z-9.txt");
        let refused = created[9].as_ref().unwrap_err().to_string();
        assert!(
            refused.ends_with("clean-19700101T000000Z.txt`"),
            "{refused}"
        );
    }

    #[test]
    fn open_journal_can_be_read_and_cannot_be_deleted_or_written_by_another() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("journal.txt");
        let journal = Journal::create(path.clone(), UNIX_EPOCH).unwrap();

        let read = fs::read_to_string(&path);
        let deleted = fs::remove_file(&path);
        let written = OpenOptions::new().append(true).open(&path);
        journal.open(&rule()).unwrap();
        journal.close(&RuleScan::default()).unwrap();
        drop(journal);

        assert_eq!(read.unwrap(), HEADER);
        assert!(deleted.is_err() && written.is_err());
        let whole = fs::read_to_string(&path).unwrap();
        assert_eq!(
            whole,
            format!("{HEADER}[Program Caches]\n= files: 0, bytes: 0\n")
        );
        fs::remove_file(&path).unwrap();
    }
}

#[cfg(all(test, unix))]
#[test]
fn a_torn_journal_cannot_append_a_stop_record() {
    let tree = tempfile::tempdir().unwrap();
    let path = tree.path().join("journal");
    let journal = Journal::create(path.clone(), SystemTime::now()).unwrap();
    journal.failed(&path, &io::Error::other("denied")).unwrap();
    journal.stop(2).unwrap();
    let before = std::fs::read_to_string(&path).unwrap();
    assert!(before.contains("denied"));
    assert!(before.ends_with("stopped, rules not begun: 2\n"));
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let _held = journal.written.lock().unwrap();
            panic!("interrupted journal writer");
        });
        assert!(writer.join().is_err());
    });
    assert_eq!(journal.stop(1).unwrap_err().to_string(), TORN);
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn replacing_the_journal_permanently_refuses_new_batches() {
    let tree = tempfile::tempdir().unwrap();
    let folder = tree.path();
    let path = folder.join("journal");
    let moved = folder.join("old");
    let journal = Journal::create(path.clone(), UNIX_EPOCH).unwrap();
    let batch = journal.intend(folder, &[("first", 1)]).unwrap();
    journal.settle(batch, folder, 1, &[]).unwrap();
    fs::rename(&path, &moved).unwrap();
    fs::write(&path, b"replacement").unwrap();
    let failure = journal.intend(folder, &[("second", 2)]).unwrap_err();
    assert_eq!(failure.kind(), io::ErrorKind::InvalidData);
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
    fs::remove_file(&path).unwrap();
    fs::rename(moved, &path).unwrap();
    let before = fs::read_to_string(&path).unwrap();
    assert!(before.contains("deleted 1"));
    let retry = journal.intend(folder, &[("third", 3)]).unwrap_err();
    assert_eq!(retry.to_string(), failure.to_string());
    assert_eq!(fs::read_to_string(path).unwrap(), before);
}
