//! A stop: what is left once one is asked for, and what the result says of it.

use super::*;
use crate::journal::Journal;
use crate::journal::testing::{Flaky, flaky_journal, written};
use crate::scan::fixture::{rule, scanner, snapshot};
use crate::testing::Tree;
use rstest::rstest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[test]
fn walk_that_was_told_to_stop_lists_no_directory_more() {
    let tree = Tree::new();
    tree.file(r"Cache\a.tmp", 1);
    tree.file(r"Cache\Deep\b.tmp", 1);
    let stop = AtomicBool::new(false);
    let walk = Walk {
        masks: &Masks::new(&["*.tmp".parse().unwrap()]),
        recursion: Recursion::Recurse,
        shields: &[],
        buffers: &Buffers::default(),
        volume: None,
        pass: Pass::new(Mode::List, &stop),
    };
    let root = Found {
        directory: Arc::new(tree.open("Cache")),
        parent: None,
        path: tree.path("Cache"),
    };
    let opened = Opened {
        directory: Arc::clone(&root.directory),
        path: tree.path("Cache").into(),
        steps: Arc::from([]),
    };
    let [deep] = walk
        .list(opened, &[], &mut Buffer::default())
        .pending
        .try_into()
        .ok()
        .unwrap();
    let mut whole = Search::default();
    let mut stopped = Search::default();

    walk.run(&root, &mut whole);
    stop.store(true, Ordering::Relaxed);
    walk.run(&root, &mut stopped);
    let visited = walk.visit(deep, &[]);

    assert_eq!((whole.found.len(), stopped.found.len()), (2, 0));
    let was_cut = (whole.was_cut, stopped.was_cut, visited.was_cut);
    assert_eq!(was_cut, (false, true, true));
    assert_eq!((visited.found, visited.pending.len()), (None, 0));
    assert_eq!(visited.problems, []);
}

#[test]
fn removal_that_is_told_to_stop_leaves_the_files_it_has_not_come_to() {
    let tree = Tree::new();
    let junk = tree.file(r"Cache\a.tmp", 1);
    tree.directory(r"Cache\Deep");
    let stop = AtomicBool::new(true);
    let walk = Walk {
        masks: &Masks::new(&["*.tmp".parse().unwrap()]),
        recursion: Recursion::Recurse,
        shields: &[],
        buffers: &Buffers::default(),
        volume: None,
        pass: Pass::new(Mode::Remove, &stop),
    };
    let cache = || Opened {
        directory: Arc::new(tree.open("Cache")),
        path: tree.path("Cache").into(),
        steps: Arc::from([]),
    };

    let stopped = walk.list(cache(), &[], &mut Buffer::default());
    let stayed = junk.is_file();
    stop.store(false, Ordering::Relaxed);
    let whole = walk.list(cache(), &[], &mut Buffer::default());

    assert!(stayed);
    assert_eq!((stopped.found, stopped.was_cut), (None, true));
    assert_eq!((stopped.pending.len(), whole.pending.len()), (0, 1));
    let removed = whole.found.map(|found| found.len());
    assert_eq!((removed, whole.was_cut), (Some(1), false));
    assert!(!junk.exists());
}

/// Asks for a stop from its `from`th asking on. What the tree it watches held when it first
/// did is kept.
struct StopsFrom<'tree> {
    from: usize,
    asked: AtomicUsize,
    watched: Option<&'tree Path>,
    held_then: Mutex<Option<BTreeMap<PathBuf, Option<Vec<u8>>>>>,
}

impl<'tree> StopsFrom<'tree> {
    fn new(from: usize, watched: Option<&'tree Path>) -> Self {
        Self {
            from,
            asked: AtomicUsize::new(0),
            watched,
            held_then: Mutex::new(None),
        }
    }

    /// How often it was asked after it first asked for a stop, when it did.
    fn asked_after(&self) -> Option<usize> {
        self.asked.load(Ordering::Relaxed).checked_sub(self.from)
    }
}

impl Stop for StopsFrom<'_> {
    fn is_asked(&self) -> bool {
        let is_asked = self.asked.fetch_add(1, Ordering::Relaxed) + 1 >= self.from;
        let mut held_then = self.held_then.lock().unwrap();
        let is_first = is_asked && held_then.is_none();
        if let Some(root) = self.watched.filter(|_| is_first) {
            *held_then = Some(snapshot(root));
        }
        is_asked
    }
}

/// Every case goes on one thread: no level of its tree has two directories to enter.
#[rstest]
#[case::a_tree_that_goes_with_its_directories(
    "FileKey1=%Root%\\Cache|*.tmp|REMOVESELF",
    &[r"Cache\a.tmp", r"Cache\b.tmp", r"Cache\Deep\c.tmp", r"Cache\Deep\Deeper\d.tmp"],
    45,
    7
)]
#[case::the_files_of_one_directory(
    "FileKey1=%Root%\\Cache|*.tmp",
    &[r"Cache\a.tmp", r"Cache\b.tmp", r"Cache\c.tmp"],
    8,
    0
)]
#[case::three_targets(
    "FileKey1=%Root%\\T1|*.tmp\nFileKey2=%Root%\\T2|*.tmp\nFileKey3=%Root%\\T3|*.tmp",
    &[r"T1\a.tmp", r"T2\a.tmp", r"T3\a.tmp"],
    12,
    0
)]
#[case::a_target_with_two_roots(
    "FileKey1=%Both%|*.tmp",
    &[r"First\a.tmp", r"Second\a.tmp"],
    8,
    0
)]
#[case::a_stop_above_five_directories(
    "FileKey1=%Root%\\Cache|*.tmp|RECURSE",
    &[r"Cache\a.tmp", r"Cache\S1\b.tmp", r"Cache\S2\b.tmp", r"Cache\S3\b.tmp"],
    3,
    0
)]
fn on_one_thread_nothing_is_removed_once_a_stop_is_asked_for_and_the_result_holds_what_went(
    #[case] lines: &str,
    #[case] files: &[&str],
    #[case] last_stop: usize,
    #[case] asked_after: usize,
) {
    let mut removed_by = Vec::new();
    for from in (1..=last_stop).chain([usize::MAX]) {
        let tree = Tree::new();
        let junk: Vec<PathBuf> = files.iter().map(|file| tree.file(file, 1)).collect();
        tree.directory(r"Cache\Deep\Deeper\Empty");
        let stop = StopsFrom::new(from, Some(&tree.root));

        let cleaned = scanner(&tree).run(&rule(lines), Pass::new(Mode::Remove, &stop));

        let left = snapshot(&tree.root);
        let asked_more = stop.asked_after();
        let held_then = stop.held_then.into_inner().unwrap();
        assert_eq!(
            cleaned.was_stopped,
            held_then.is_some(),
            "stopped from {from}"
        );
        let is_bounded = asked_more.is_none_or(|more| more <= asked_after);
        assert!(
            is_bounded,
            "stopped from {from}: asked {asked_more:?} times more"
        );
        let held_then = held_then.unwrap_or_else(|| left.clone());
        assert_eq!(held_then, left, "stopped from asking {from}");
        let removed: Vec<PathBuf> = cleaned.files().map(|file| file.path()).collect();
        for file in &junk {
            assert_eq!(removed.contains(file), !file.exists(), "{from}: {file:?}");
        }
        assert_eq!(cleaned.problems, [], "stopped from asking {from}");
        removed_by.push(removed.len());
    }

    let whole = removed_by.len() - 1;
    assert_eq!((removed_by[0], removed_by[whole]), (0, files.len()));
    assert!(removed_by.is_sorted(), "{removed_by:?}");
}

#[test]
fn across_threads_a_stop_is_told_and_the_result_holds_exactly_what_went() {
    let lines = "FileKey1=%Root%\\Cache|*.tmp|RECURSE";
    for from in [1, 4, 6, 9, 14, 22, 40, usize::MAX] {
        let tree = Tree::new();
        let names = (0..12).flat_map(|directory| {
            (0..3).map(move |file| format!(r"Cache\D{directory:02}\f{file}.tmp"))
        });
        let junk: Vec<PathBuf> = names.map(|name| tree.file(&name, 1)).collect();
        let stop = StopsFrom::new(from, None);

        let cleaned = scanner(&tree).run(&rule(lines), Pass::new(Mode::Remove, &stop));

        let was_asked = stop.asked_after().is_some();
        assert_eq!(cleaned.was_stopped, was_asked, "stopped from asking {from}");
        let removed: Vec<PathBuf> = cleaned.files().map(|file| file.path()).collect();
        for file in &junk {
            assert_eq!(removed.contains(file), !file.exists(), "{from}: {file:?}");
        }
        assert_eq!(
            removed.len() == junk.len(),
            !was_asked,
            "stopped from asking {from}"
        );
        assert_eq!(cleaned.problems, [], "stopped from asking {from}");
    }
}

#[test]
fn stop_inside_a_batch_is_told_with_the_files_that_stayed_and_no_batch_follows() {
    let header = "deleted 19700101T000000Z\n";
    let mut gone_when_told = BTreeSet::new();
    for from in 1..=16 {
        let tree = Tree::new();
        let junk =
            [0, 1, 2, 3, 4, 5, 6].map(|number| tree.file(&format!(r"Cache\f{number}.tmp"), 1));
        let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
        let stop = StopsFrom::new(from, None);
        let pass = Pass::new(Mode::Remove, &stop).telling(&journal);

        let rule = rule(r"FileKey1=%Root%\Cache|*.tmp");
        let cleaned = scanner(&tree).run(&rule, pass.in_batches_of(3));

        let gone = junk.iter().filter(|file| !file.exists()).count();
        let mut expected = header.to_owned();
        let begun = junk
            .chunks(3)
            .zip(1..)
            .take_while(|(_, number)| (number - 1) * 3 <= gone);
        for (batch, number) in begun {
            let deleted = (gone - (number - 1) * 3).min(batch.len());
            writeln!(
                expected,
                "+ batch {number}: about to delete {}",
                batch.len()
            )
            .unwrap();
            for file in batch {
                writeln!(expected, "1\t{}", file.display()).unwrap();
            }
            writeln!(expected, "- batch {number}: deleted {deleted}").unwrap();
            for file in &batch[deleted..] {
                writeln!(expected, "~ not deleted: {}", file.display()).unwrap();
            }
        }
        let told = written(&journal);
        if told == header {
            assert_eq!(gone, 0, "stopped from asking {from}");
        } else {
            assert_eq!(told, expected, "stopped from asking {from}");
            gone_when_told.insert(gone);
        }
        assert_eq!(cleaned.len(), gone, "stopped from asking {from}");
    }

    assert_eq!(Vec::from_iter(gone_when_told), Vec::from_iter(0..=7));
}

/// Never asks for a stop. At its first asking after a batch was told ahead it uses up the
/// journal, as a write of another thread that fails would.
struct FailsTheJournal<'run> {
    journal: &'run Journal<Flaky>,
    has_failed: AtomicBool,
}

impl Stop for FailsTheJournal<'_> {
    fn is_asked(&self) -> bool {
        let is_told = written(self.journal).contains("+ batch 1");
        if is_told && !self.has_failed.swap(true, Ordering::Relaxed) {
            self.journal.stop(0).unwrap_err();
        }
        false
    }
}

#[rstest]
#[case::and_another_batch_was_to_follow(4, "REMOVESELF")]
#[case::and_it_was_the_last_of_a_rule_that_prunes_nothing(3, "RECURSE")]
fn batch_told_ahead_is_finished_when_the_journal_fails_meanwhile_and_nothing_goes_after_it(
    #[case] files: usize,
    #[case] flag: &str,
) {
    let tree = Tree::new();
    let junk = [0, 1, 2, 3].map(|number| tree.path(&format!(r"Cache\f{number}.tmp")));
    for number in 0..files {
        tree.file(&format!(r"Cache\f{number}.tmp"), 1);
    }
    let empty = tree.directory(r"Cache\Empty");
    let lines = junk
        .each_ref()
        .map(|file| format!("1\t{}\n", file.display()));
    let told_ahead = format!(
        "deleted 19700101T000000Z\n+ batch 1: about to delete 3\n{}",
        lines[..3].concat()
    );
    let journal = flaky_journal(told_ahead.len(), usize::MAX).unwrap();
    let stop = FailsTheJournal {
        journal: &journal,
        has_failed: AtomicBool::new(false),
    };
    let pass = Pass::new(Mode::Remove, &stop).telling(&journal);

    let rule = rule(&format!(r"FileKey1=%Root%\Cache|*.tmp|{flag}"));
    let cleaned = scanner(&tree).run(&rule, pass.in_batches_of(3));

    let left = junk.each_ref().map(|file| file.is_file());
    assert_eq!(left, [false, false, false, files == 4]);
    assert!(empty.is_dir());
    assert_eq!((cleaned.len(), cleaned.was_stopped), (3, true));
    assert_eq!(written(&journal), told_ahead);
}

#[test]
fn a_stop_after_the_folder_intent_records_that_the_folder_stayed() {
    let tree = Tree::new();
    let empty = tree.directory(r"Cache\Empty");
    let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
    let stop = StopsFrom::new(1, None);
    let pass = Pass::new(Mode::Remove, &stop).telling(&journal);
    let mut search = Search::default();
    let removed = prune_one(
        tree.open(r"Cache\Empty"),
        &empty,
        &tree.open("Cache"),
        "Empty",
        pass,
        &mut search,
    );
    assert!(matches!(removed, Err(OpenError::Absent)));
    assert!(search.was_cut && empty.is_dir());
    let path = empty.display();
    assert!(written(&journal).ends_with(&format!(
        "+ remove empty folder: {path}\n- kept folder: {path}\n"
    )));
}

#[test]
fn pruning_goes_to_no_directory_more_once_a_stop_is_asked_for() {
    for from in (1..=110).step_by(4).chain([usize::MAX]) {
        let tree = Tree::new();
        for number in 0..20 {
            tree.directory(&format!(r"Cache\Empty\D{number:02}"));
        }
        let root = Found {
            directory: Arc::new(tree.open(r"Cache\Empty")),
            parent: Some((Arc::new(tree.open("Cache")), "Empty".to_owned())),
            path: tree.path(r"Cache\Empty"),
        };
        let stop = StopsFrom::new(from, Some(&tree.root));
        let mut search = Search::default();

        prune(root, Pass::new(Mode::Remove, &stop), &mut search);

        let asked = stop.asked.load(Ordering::Relaxed);
        let left = snapshot(&tree.root);
        let held_then = stop.held_then.into_inner().unwrap();
        assert_eq!(search.was_cut, held_then.is_some(), "stopped from {from}");
        let asked_on = held_then.is_some() && asked > from + 3;
        assert!(!asked_on, "asked {asked} times, stopped from asking {from}");
        let is_whole = held_then.is_none();
        assert_eq!(left.len(), if is_whole { 1 } else { left.len() });
        let held_then = held_then.unwrap_or_else(|| left.clone());
        assert_eq!(held_then, left, "stopped from asking {from}");
        assert_eq!(search.problems, []);
    }
}
