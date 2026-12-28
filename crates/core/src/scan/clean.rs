//! Clean runs: a rule as it matches now or only what a scan listed, and many rules with a journal.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Mode, Pass, RuleScan, Scanner};
use crate::journal::Journal;
use crate::registry::Registry;
use crate::rule::Rule;

/// A rule of a clean run and, when nothing else may go, what a scan listed for it.
pub type Chosen<'run> = (&'run Rule, Option<&'run RuleScan>);

/// How a clean run of many rules ended.
#[derive(Debug)]
pub struct Ended {
    /// A stop left a rule cleaned in part or not begun.
    pub was_stopped: bool,
    /// What the journal answered last. After an error no rule more was cleaned.
    pub written: io::Result<()>,
}

impl<R: Registry> Scanner<R> {
    /// Removes what `scan` would list at this moment. The result holds what was removed.
    pub fn clean(&self, rule: &Rule) -> RuleScan {
        self.run(rule, Pass::new(Mode::Remove, &AtomicBool::new(false)))
    }

    /// Removes the files of `listed` that are still its own by volume, id and size, and counts
    /// what else matches. A stop is heeded before each file: one another thread is at is finished.
    pub fn clean_listed(&self, rule: &Rule, listed: &RuleScan, stop: &AtomicBool) -> RuleScan {
        let pass = Pass::new(Mode::Remove, stop);
        self.run(rule, pass.only(Some(listed)))
    }

    /// Each rule as `clean` or, with a scan, as `clean_listed`, each batch told to the journal,
    /// which this run alone writes, before it goes. A stop is looked at before a rule and a file.
    pub fn clean_all<'run>(
        &self,
        chosen: impl IntoIterator<Item = Chosen<'run>, IntoIter: ExactSizeIterator>,
        journal: &mut Journal<impl Write + Send>,
        stop: &AtomicBool,
        each: impl FnMut(&'run Rule, RuleScan),
    ) -> Ended {
        self.clean_all_watched(chosen, journal, stop, None, each)
    }

    /// After each attempted file, workers report its deleted size or `None` if it stayed.
    pub fn clean_all_watched<'run>(
        &self,
        chosen: impl IntoIterator<Item = Chosen<'run>, IntoIter: ExactSizeIterator>,
        journal: &mut Journal<impl Write + Send>,
        stop: &AtomicBool,
        on_file: Option<&(dyn Fn(Option<u64>) + Sync)>,
        mut each: impl FnMut(&'run Rule, RuleScan),
    ) -> Ended {
        let (journal, mut chosen) = (&*journal, chosen.into_iter());
        let (mut was_stopped, mut written) = (false, Ok(()));
        while written.is_ok()
            && !stop.load(Ordering::Relaxed)
            && let Some((rule, listed)) = chosen.next()
        {
            written = journal.open(rule).and_then(|()| {
                let mut pass = Pass::new(Mode::Remove, stop).only(listed);
                pass.on_file = on_file;
                let scan = self.run(rule, pass.telling(journal));
                // A rule only the journal cut short was not stopped by anyone.
                was_stopped |= scan.was_stopped && stop.load(Ordering::Relaxed);
                let closed = journal.close(&scan);
                each(rule, scan);
                closed
            });
        }
        if written.is_ok() && chosen.len() > 0 {
            was_stopped = true;
            written = journal.stop(chosen.len());
        }
        Ended {
            was_stopped,
            written,
        }
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::fs;

    use rstest::rstest;

    use super::*;
    use crate::handle::Directory;
    use crate::journal::testing::{flaky_journal, written};
    use crate::scan::fixture::{file, files, rule, rules, scanner};
    use crate::scan::{FoundDirectory, ScanProblem};
    use crate::testing::Tree;

    const TMP_BELOW_CACHE: &str = "FileKey1=%Root%\\Cache|*.tmp|RECURSE";

    fn never() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn matching_now(rules: &[Rule]) -> impl ExactSizeIterator<Item = Chosen<'_>> {
        rules.iter().map(|rule| (rule, None))
    }

    fn three_rules(tree: &Tree) -> (Vec<Rule>, [std::path::PathBuf; 3]) {
        let names = ["First", "Second", "Third"];
        let files = names.map(|name| tree.file(&format!(r"{name}\a.tmp"), 4));
        let sections = names
            .map(|name| format!("[{name} *]\nDetectFile=%Root%\nFileKey1=%Root%\\{name}|*.tmp\n"));
        (rules(&sections.join("\n")), files)
    }

    #[test]
    fn journal_that_lies_where_a_rule_cleans_is_kept_and_the_rule_says_so() {
        let tree = Tree::new();
        let junk = tree.file(r"Logs\old.txt", 4);
        let moment = std::time::UNIX_EPOCH;
        let mut journal = Journal::create_in(&tree.root.join("Logs"), moment).unwrap();
        let path = journal.path().to_owned();
        let rules = rules("[Logs *]\nDetectFile=%Root%\nFileKey1=%Root%\\Logs|*.txt\n");
        let mut problems = Vec::new();

        let cleaned =
            scanner(&tree).clean_all(matching_now(&rules), &mut journal, &never(), |_, scan| {
                problems.extend(scan.problems);
            });
        drop(journal);

        assert!(!cleaned.was_stopped);
        cleaned.written.unwrap();
        assert_eq!(problems, [ScanProblem::Undeletable(path.clone())]);
        assert!(!junk.exists());
        let listed = std::fs::read_to_string(&path).unwrap();
        let stayed = format!("- batch 1: deleted 1\n~ not deleted: {}\n", path.display());
        assert!(
            listed.contains("+ batch 1: about to delete 2\n"),
            "{listed}"
        );
        assert!(listed.contains(&stayed), "{listed}");
        assert!(listed.contains("\n= files: 1, bytes: 4\n"), "{listed}");
    }

    #[test]
    fn rules_are_cleaned_in_turn_and_nothing_goes_once_the_journal_cannot_take_a_batch() {
        let tree = Tree::new();
        let (rules, files) = three_rules(&tree);
        let header = "deleted 19700101T000000Z\n";
        let first_record = format!(
            "[First]\n+ batch 1: about to delete 1\n4\t{}\n- batch 1: deleted 1\n\
             = files: 1, bytes: 4\n",
            files[0].display()
        );
        let room = header.len() + first_record.len() + 12;
        let mut journal = flaky_journal(room, usize::MAX).unwrap();
        let mut handed = Vec::new();

        let cleaned = scanner(&tree).clean_all(
            matching_now(&rules),
            &mut journal,
            &never(),
            |rule, scan| {
                handed.push((rule.name.as_str(), scan.len()));
            },
        );

        assert_eq!(cleaned.written.unwrap_err().to_string(), "the disk is full");
        assert!(!cleaned.was_stopped);
        assert_eq!(handed, [("First", 1), ("Second", 0)]);
        assert_eq!(
            files.each_ref().map(|file| file.exists()),
            [false, true, true]
        );
        let kept = written(&journal);
        assert_eq!(kept, format!("{header}{first_record}[Second]\n+ b"));
    }

    #[test]
    fn only_empty_folders_from_the_scan_go_and_the_journal_names_them() {
        let tree = Tree::new();
        let empty = tree.directory(r"Cache\Empty");
        let old = tree.directory(r"Cache\Old");
        let rule = rule(r"FileKey1=%Root%\Cache|*.tmp|REMOVESELF");
        let scanner = scanner(&tree).identifying();
        let listed = scanner.scan(&rule);
        fs::rename(&old, tree.path("Moved")).unwrap();
        let replacement = tree.directory(r"Cache\Old");
        let fresh = tree.directory(r"Cache\New");
        let mut journal = flaky_journal(usize::MAX, usize::MAX).unwrap();

        let ended = scanner.clean_all([(&rule, Some(&listed))], &mut journal, &never(), |_, _| {});
        ended.written.unwrap();
        assert!(!ended.was_stopped && !empty.exists());
        assert!(fresh.is_dir() && replacement.is_dir());
        let log = written(&journal);
        let path = empty.display();
        assert!(log.contains(&format!(
            "+ remove empty folder: {path}\n- removed folder: {path}\n"
        )));
        assert!(log.contains(&format!(
            "- kept folder: {}\n",
            tree.path("Cache").display()
        )));
        assert!(!log.contains(r"\New") && !log.contains(r"\Old"));
    }

    #[test]
    fn a_replacement_of_the_scanned_root_stays_even_when_empty() {
        let tree = Tree::new();
        let old = tree.directory("Cache");
        let rule = rule(r"FileKey1=%Root%\Cache|*.tmp|REMOVESELF");
        let scanner = scanner(&tree).identifying();
        let listed = scanner.scan(&rule);
        fs::rename(&old, tree.path("Moved")).unwrap();
        let replacement = tree.directory("Cache");

        let cleaned = scanner.clean_listed(&rule, &listed, &never());

        assert_eq!(cleaned.problems, []);
        assert!(replacement.is_dir());
    }

    #[test]
    fn a_folder_stays_if_the_journal_cannot_record_the_intent() {
        let tree = Tree::new();
        let empty = tree.directory(r"Cache\Empty");
        let rule = rule(r"FileKey1=%Root%\Cache|*.tmp|REMOVESELF");
        let header_rule_and_sync = 3;
        let mut journal = flaky_journal(usize::MAX, header_rule_and_sync).unwrap();
        let ended = scanner(&tree).clean_all([(&rule, None)], &mut journal, &never(), |_, _| {});
        assert!(ended.written.is_err());
        assert!(written(&journal).contains(&format!("+ remove empty folder: {}", empty.display())));
        assert!(empty.is_dir());
    }

    #[test]
    fn rule_that_cannot_be_opened_in_the_journal_is_not_begun_and_prunes_nothing() {
        let tree = Tree::new();
        let empty = tree.directory(r"Cache\Empty");
        let target = "FileKey1=%Root%\\Cache|*.tmp|REMOVESELF\n";
        let rules = rules(&format!("[Cache *]\nDetectFile=%Root%\n{target}"));
        let of_the_header = 1;
        let (mut handed, scanner) = (0, scanner(&tree));
        let mut count = |_: &Rule, _: RuleScan| handed += 1;

        let mut journal = flaky_journal(usize::MAX, of_the_header).unwrap();
        let refused = scanner.clean_all(matching_now(&rules), &mut journal, &never(), &mut count);
        let stayed = empty.is_dir();
        let mut journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let taken = scanner.clean_all(matching_now(&rules), &mut journal, &never(), &mut count);

        assert_eq!(refused.written.unwrap_err().to_string(), "the disk is full");
        assert!(!refused.was_stopped && stayed);
        taken.written.unwrap();
        assert!(!tree.path("Cache").exists());
        assert_eq!(handed, 1);
    }

    #[test]
    fn nothing_of_a_batch_goes_when_the_journal_cannot_write_it_through() {
        let tree = Tree::new();
        let (rules, files) = three_rules(&tree);
        let of_the_header_and_the_rule = 2;
        let mut journal = flaky_journal(usize::MAX, of_the_header_and_the_rule).unwrap();
        let mut handed = Vec::new();

        let cleaned = scanner(&tree).clean_all(
            matching_now(&rules),
            &mut journal,
            &never(),
            |rule, scan| {
                handed.push((rule.name.as_str(), scan.len(), scan.was_stopped));
            },
        );

        assert_eq!(cleaned.written.unwrap_err().to_string(), "the disk is full");
        assert!(!cleaned.was_stopped);
        assert_eq!(handed, [("First", 0, true)]);
        assert_eq!(files.each_ref().map(|file| file.is_file()), [true; 3]);
    }

    #[test]
    fn batch_the_journal_cannot_take_stays_and_the_one_before_it_is_gone_and_settled() {
        let tree = Tree::new();
        let (first, second) = (tree.file(r"First\a.tmp", 4), tree.file(r"Second\a.tmp", 4));
        let two_targets = "FileKey1=%Root%\\First|*.tmp\nFileKey2=%Root%\\Second|*.tmp\n";
        let rules = rules(&format!("[Both *]\nDetectFile=%Root%\n{two_targets}"));
        let header = "deleted 19700101T000000Z\n";
        let taken = format!(
            "[Both]\n+ batch 1: about to delete 1\n4\t{}\n- batch 1: deleted 1\n",
            first.display()
        );
        let mut journal = flaky_journal(header.len() + taken.len() + 5, usize::MAX).unwrap();
        let mut handed = Vec::new();

        let cleaned = scanner(&tree).clean_all(
            matching_now(&rules),
            &mut journal,
            &never(),
            |rule, scan| {
                handed.push((rule.name.as_str(), scan.len()));
            },
        );

        assert_eq!(cleaned.written.unwrap_err().to_string(), "the disk is full");
        assert!(!cleaned.was_stopped);
        assert_eq!(handed, [("Both", 1)]);
        assert!(!first.exists() && second.is_file());
        assert_eq!(written(&journal), format!("{header}{taken}+ bat"));
    }

    #[test]
    fn no_directory_is_pruned_when_what_came_of_the_batches_cannot_be_written_through() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\a.tmp", 1);
        let empty = tree.directory(r"Cache\Empty");
        let target = "FileKey1=%Root%\\Cache|*.tmp|REMOVESELF\n";
        let rules = rules(&format!("[Cache *]\nDetectFile=%Root%\n{target}"));
        let told_ahead = format!(
            "deleted 19700101T000000Z\n[Cache]\n+ batch 1: about to delete 1\n1\t{}\n",
            junk.display()
        );
        let mut journal = flaky_journal(told_ahead.len() + 3, usize::MAX).unwrap();
        let mut handed = Vec::new();

        let cleaned = scanner(&tree).clean_all(
            matching_now(&rules),
            &mut journal,
            &never(),
            |rule, scan| {
                handed.push((rule.name.as_str(), scan.len(), scan.was_stopped));
            },
        );

        assert!(cleaned.written.is_err() && !cleaned.was_stopped);
        assert_eq!(handed, [("Cache", 1, true)]);
        assert!(!junk.exists() && empty.is_dir());
        assert_eq!(written(&journal), format!("{told_ahead}- b"));
    }

    #[test]
    fn clean_by_a_scan_removes_what_it_listed_and_leaves_what_came_or_changed_since() {
        let tree = Tree::new();
        let old = tree.file(r"Cache\old.tmp", 3);
        let deep = tree.file(r"Cache\Deep\old.tmp", 2);
        let grown = tree.file(r"Cache\grown.tmp", 4);
        let replaced = tree.file(r"Cache\replaced.tmp", 5);
        let gone = tree.file(r"Cache\gone.tmp", 1);
        let rule = rule(TMP_BELOW_CACHE);
        let scanner = scanner(&tree).identifying();
        let listed = scanner.scan(&rule);

        fs::write(&grown, [b'x'; 6]).unwrap();
        fs::remove_file(&replaced).unwrap();
        fs::write(&replaced, [b'x'; 5]).unwrap();
        fs::remove_file(&gone).unwrap();
        let new = tree.file(r"Cache\new.tmp", 7);
        let fresh = tree.file(r"Cache\Fresh\new.tmp", 8);
        let cleaned = scanner.clean_listed(&rule, &listed, &never());

        assert_eq!(listed.len(), 5);
        assert_eq!(
            files(&cleaned),
            [file(old.clone(), 3), file(deep.clone(), 2)]
        );
        assert_eq!((cleaned.unlisted, cleaned.was_stopped), (4, false));
        assert_eq!(cleaned.problems, []);
        let left = [&grown, &replaced, &new, &fresh].map(|file| file.is_file());
        assert_eq!(left, [true; 4]);
        assert!(!old.exists() && !deep.exists());
    }

    #[test]
    fn clean_by_a_listing_made_by_hand_removes_nothing() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\a.tmp", 1);
        let rule = rule(TMP_BELOW_CACHE);
        let scanner = scanner(&tree).identifying();
        let by_a_scan = scanner.scan(&rule);
        let path = by_a_scan.directories()[0].path();
        let by_hand = FoundDirectory::new(path, [("a.tmp", 1)]).unwrap();
        let listed = RuleScan::new(vec![by_hand], Vec::new());

        let cleaned = scanner.clean_listed(&rule, &listed, &never());
        let stayed = junk.is_file();
        let by_the_scan = scanner.clean_listed(&rule, &by_a_scan, &never());

        assert_eq!((cleaned.len(), cleaned.unlisted), (0, 1));
        assert!(stayed);
        assert_eq!((by_the_scan.len(), by_the_scan.unlisted), (1, 0));
    }

    #[test]
    fn clean_that_was_told_to_stop_removes_nothing_and_says_it_was_stopped() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\a.tmp", 1);
        let rule = rule(TMP_BELOW_CACHE);
        let scanner = scanner(&tree).identifying();
        let listed = scanner.scan(&rule);

        let stopped = scanner.clean_listed(&rule, &listed, &AtomicBool::new(true));
        let stayed = junk.is_file();
        let whole = scanner.clean_listed(&rule, &listed, &never());

        assert!(stayed);
        assert_eq!((stopped.len(), stopped.was_stopped), (0, true));
        assert_eq!((whole.len(), whole.was_stopped), (1, false));
        assert!(!junk.exists());
    }

    #[test]
    fn progress_can_stop_a_batch_after_the_first_empty_file() {
        let tree = Tree::new();
        let files = ["a", "b"].map(|name| tree.file(&format!(r"Cache\{name}.tmp"), 0));
        let rule = rule(TMP_BELOW_CACHE);
        let scanner = scanner(&tree).identifying();
        let listed = scanner.scan(&rule);
        let stop = never();
        let mut journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let observe = |size| {
            assert_eq!(size, Some(0));
            assert_eq!(files.iter().filter(|path| path.exists()).count(), 1);
            stop.store(true, Ordering::Relaxed);
        };
        let ended = scanner.clean_all_watched(
            [(&rule, Some(&listed))],
            &mut journal,
            &stop,
            Some(&observe),
            |_, scan| assert_eq!((scan.len(), scan.bytes()), (1, 0)),
        );
        ended.written.unwrap();
        assert!(ended.was_stopped);
        assert!(written(&journal).contains("- batch 1: deleted 1\n~ not deleted: "));
    }

    #[test]
    fn run_that_is_stopped_after_a_rule_leaves_the_rest_and_the_journal_says_how_many() {
        let tree = Tree::new();
        let (rules, files) = three_rules(&tree);
        let scanner = scanner(&tree).identifying();
        let listed = scanner.scan(&rules[0]);
        let chosen = [
            (&rules[0], Some(&listed)),
            (&rules[1], None),
            (&rules[2], None),
        ];
        let mut journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let stop = never();
        let mut handed = Vec::new();

        let ended = scanner.clean_all(chosen, &mut journal, &stop, |rule, scan| {
            handed.push((rule.name.as_str(), scan.len()));
            stop.store(true, Ordering::Relaxed);
        });

        assert!(ended.was_stopped);
        ended.written.unwrap();
        assert_eq!(handed, [("First", 1)]);
        assert_eq!(
            files.each_ref().map(|file| file.exists()),
            [false, true, true]
        );
        let kept = written(&journal);
        let ending = "- batch 1: deleted 1\n= files: 1, bytes: 4\nstopped, rules not begun: 2\n";
        assert!(kept.ends_with(ending), "{kept}");
    }

    /// One call for both cases: llvm-cov counts the lines of a generic function per instantiation.
    #[rstest]
    #[case::the_only_rule(1, "")]
    #[case::the_first_of_two(2, "stopped, rules not begun: 1\n")]
    fn run_whose_rule_was_stopped_inside_is_stopped_and_the_record_of_the_rule_says_so(
        #[case] chosen: usize,
        #[case] closing: &str,
    ) {
        let tree = Tree::new();
        let (rules, files) = three_rules(&tree);
        let mut journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let stop = never();
        let ask = |_: &Chosen<'_>| stop.store(true, Ordering::Relaxed);
        let asked_as_the_first_begins = matching_now(&rules[..chosen]).inspect(ask);

        let ended =
            scanner(&tree).clean_all(asked_as_the_first_begins, &mut journal, &stop, |_, _| {});

        assert!(ended.was_stopped);
        ended.written.unwrap();
        assert_eq!(files.each_ref().map(|file| file.is_file()), [true; 3]);
        let kept = written(&journal);
        let record = "[First]\n= stopped before the end, files: 0, bytes: 0\n";
        assert!(kept.ends_with(&format!("{record}{closing}")), "{kept}");
    }

    #[test]
    fn scan_that_keeps_no_ids_is_nothing_a_clean_run_can_go_by() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\a.tmp", 1);
        let rule = rule(TMP_BELOW_CACHE);
        let scanner = scanner(&tree);
        let listed = scanner.scan(&rule);

        let cleaned = scanner.clean_listed(&rule, &listed, &never());

        assert_eq!((listed.len(), cleaned.len(), cleaned.unlisted), (1, 0, 1));
        assert!(junk.is_file());
    }

    #[rstest]
    #[case::and_the_journal_takes_its_record(false)]
    #[case::and_the_journal_fails_at_what_came_of_its_batch(true)]
    fn stop_that_comes_after_the_last_rule_does_not_make_a_run_a_stopped_one(#[case] fails: bool) {
        let tree = Tree::new();
        let (rules, files) = three_rules(&tree);
        let told_ahead = format!(
            "deleted 19700101T000000Z\n[First]\n+ batch 1: about to delete 1\n4\t{}\n",
            files[0].display()
        );
        let room = if fails {
            told_ahead.len() + 3
        } else {
            usize::MAX
        };
        let mut journal = flaky_journal(room, usize::MAX).unwrap();
        let stop = never();
        let ask = |_, _| stop.store(true, Ordering::Relaxed);

        let ended = scanner(&tree).clean_all(matching_now(&rules[..1]), &mut journal, &stop, ask);

        assert!(!ended.was_stopped);
        assert_eq!(ended.written.is_err(), fails);
        assert!(!files[0].exists());
    }

    fn of_none_below_first(directory: &Directory) -> io::Result<u64> {
        if directory.path()?.ends_with("First") {
            return Err(io::Error::other("the volume cannot be told"));
        }
        Ok(directory.identity()?.volume())
    }

    #[test]
    fn root_whose_volume_cannot_be_told_says_so_and_a_clean_run_goes_by_none_of_its_files() {
        let tree = Tree::new();
        let (first, second) = (tree.file(r"First\a.tmp", 1), tree.file(r"Second\a.tmp", 1));
        let rule = rule("FileKey1=%Both%|*.tmp");
        let scanner = scanner(&tree).identifying();
        let scanner = scanner.telling_volumes_by(of_none_below_first);

        let listed = scanner.scan(&rule);
        let cleaned = scanner.clean_listed(&rule, &listed, &never());

        let unreadable = [ScanProblem::Unreadable(tree.path("First"))];
        assert_eq!((listed.len(), &listed.problems[..]), (2, &unreadable[..]));
        assert_eq!((cleaned.len(), cleaned.unlisted), (1, 1));
        assert_eq!(cleaned.problems, unreadable);
        assert!(first.is_file() && !second.exists());
    }
}
