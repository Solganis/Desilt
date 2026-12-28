//! Removal and pruning: what goes, what stays and what is reported.

use super::*;
use crate::journal::testing::{flaky_journal, written};
use crate::scan::RuleScan;
use crate::scan::fixture::{cleaned, file, files, rule, scanner, snapshot};
use crate::testing::{Tree, deleter, entries};
use rstest::rstest;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ};

#[test]
fn a_log_updated_since_listing_survives_the_final_handle_check() {
    let tree = Tree::new();
    let path = tree.file(r"Cache\daemon-1.out.log", 1);
    let change_time = |time| {
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    };
    change_time(std::time::SystemTime::UNIX_EPOCH);
    let cache = tree.open("Cache");
    let entry = entries(&cache).pop().unwrap();
    let record = ((entry.name.as_str(), entry.size), entry.id);
    let age = super::super::developer::Filter::new(crate::rule::DeveloperFilter::GradleLog);
    change_time(std::time::SystemTime::now());
    assert!(!remove(&cache, record, Folding::Narrow, true, Some(age), None).unwrap());
    assert!(path.exists());
}

#[test]
fn clean_removes_exactly_what_scan_lists() {
    let tree = Tree::new();
    tree.file(r"Cache\a.tmp", 1);
    tree.file(r"Cache\Deep\b.tmp", 2);
    tree.file(r"Cache\Deep\Deeper\c.TMP", 3);
    tree.file(r"Cache\keep.txt", 4);
    tree.file(r"Cache\Deep\keep.log", 5);
    tree.file(r"Other\d.tmp", 6);
    tree.file(r"Documents\precious.tmp", 7);
    tree.junction(r"Cache\Link", &tree.path("Documents"));
    let read_only = tree.file(r"Cache\read-only.tmp", 8);
    let mut permissions = fs::metadata(&read_only).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&read_only, permissions).unwrap();
    let scanner = scanner(&tree);
    let rule = rule(r"FileKey1=%Root%\Cache|*.tmp|RECURSE");
    let before = snapshot(&tree.root);

    let listed = scanner.scan(&rule);
    let removed = scanner.clean(&rule);

    let mut expected = before;
    for file in listed.files() {
        assert!(expected.remove(&file.path()).is_some());
    }
    assert_eq!(listed.len(), 4);
    assert_eq!(listed.problems, []);
    assert_eq!(files(&removed), files(&listed));
    assert_eq!(removed.problems, []);
    assert_eq!(snapshot(&tree.root), expected);
    assert_eq!(scanner.scan(&rule), RuleScan::default());
}

#[test]
fn clean_empties_a_directory_whose_listing_does_not_fit_one_buffer() {
    let tree = Tree::new();
    let names = (0..400).map(|number| format!("{number:03}-{}.tmp", "n".repeat(190)));
    let files: Vec<PathBuf> = names
        .map(|name| tree.file(&format!(r"Cache\{name}"), 1))
        .collect();
    tree.file(r"Cache\keep.txt", 1);

    let removed = cleaned(&tree, r"FileKey1=%Root%\Cache|*.tmp");

    assert_eq!(removed, files);
    let left = snapshot(&tree.path("Cache")).into_keys();
    assert_eq!(left.collect::<Vec<_>>(), [tree.path(r"Cache\keep.txt")]);
}

#[test]
fn nothing_is_removed_or_entered_when_the_listing_of_its_directory_failed() {
    let tree = Tree::new();
    let junk = tree.file(r"Cache\a.tmp", 1);
    tree.directory(r"Cache\Deep");
    let (cache, path) = (Arc::new(tree.open("Cache")), tree.path("Cache"));
    let walk = Walk {
        masks: &Masks::new(&[]),
        recursion: Recursion::Recurse,
        shields: &[],
        buffers: &Buffers::default(),
        volume: None,
        pass: Pass {
            excluded: &[],
            filter: None,
            mode: Mode::Remove,
            listed: None,
            keeps_ids: true,
            stop: &AtomicBool::new(false),
            sink: None,
            on_file: None,
            batch: 1024,
        },
    };
    let named = || {
        let mut named = Named::default();
        for entry in entries(&cache) {
            match entry.kind {
                Kind::File => {
                    named.files.push(&entry.name, entry.size, Some(entry.id));
                }
                Kind::Directory | Kind::Link => named.pending.push(Pending {
                    parent: Arc::clone(&cache),
                    above: Arc::from(path.as_path()),
                    steps: Arc::from([]),
                    id: entry.id,
                    name: entry.name,
                }),
            }
        }
        named
    };
    let cut_short = Err(io::Error::other("the listing was cut short"));

    let failed = walk.settle(&cut_short, named(), &cache, &path, Folding::Narrow);
    let stopped = walk.settle(&Ok(false), named(), &cache, &path, Folding::Narrow);
    let stayed = junk.is_file();
    let whole = walk.settle(&Ok(true), named(), &cache, &path, Folding::Narrow);

    assert!(stayed);
    assert_eq!(failed.problems, [ScanProblem::Unreadable(path.clone())]);
    assert_eq!((failed.found, failed.pending.len()), (None, 0));
    assert_eq!((stopped.problems, stopped.was_cut), (Vec::new(), true));
    assert_eq!((stopped.found, stopped.pending.len()), (None, 0));
    assert!(!failed.was_cut);
    let removed = FoundDirectory::new(&path, [("a.tmp", 1)]).unwrap();
    assert_eq!((whole.found, whole.pending.len()), (Some(removed), 1));
    assert_eq!(whole.problems, []);
    assert!(!junk.exists());
}

#[test]
fn clean_reports_a_file_it_cannot_delete_and_leaves_it() {
    let tree = Tree::new();
    let free = tree.file(r"Cache\free.tmp", 1);
    let busy = tree.file(r"Cache\busy.tmp", 2);
    let mut options = fs::OpenOptions::new();
    let held = options.read(true).share_mode(FILE_SHARE_READ).open(&busy);
    let held = held.unwrap();

    let scan = scanner(&tree).clean(&rule(r"FileKey1=%Root%\Cache|*.tmp"));

    assert_eq!(files(&scan), [file(free.clone(), 1)]);
    assert_eq!(scan.problems, [ScanProblem::Undeletable(busy.clone())]);
    drop(held);
    assert!(!free.exists());
    assert_eq!(fs::read(busy).unwrap(), vec![b'x'; 2]);
}

#[test]
fn listed_file_that_vanished_or_became_a_link_is_passed_over() {
    let tree = Tree::new();
    let precious = tree.file(r"Documents\precious.tmp", 9);
    tree.file(r"Cache\stays.tmp", 1);
    tree.file(r"Cache\swapped.tmp", 1);
    tree.file(r"Cache\vanished.tmp", 1);
    let (cache, path) = (tree.open("Cache"), tree.path("Cache"));
    let listed = entries(&cache);
    let mut named = Named::default();
    for entry in &listed {
        named.files.push(&entry.name, entry.size, Some(entry.id));
    }
    let never = AtomicBool::new(false);
    let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
    let walk = Walk {
        masks: &Masks::new(&[]),
        recursion: Recursion::Flat,
        shields: &[],
        buffers: &Buffers::default(),
        volume: None,
        pass: Pass::new(Mode::Remove, &never).telling(&journal),
    };

    fs::remove_file(tree.path(r"Cache\vanished.tmp")).unwrap();
    fs::remove_file(tree.path(r"Cache\swapped.tmp")).unwrap();
    std::os::windows::fs::symlink_file(&precious, tree.path(r"Cache\swapped.tmp")).unwrap();
    let settled = walk.settle(&Ok(true), named, &cache, &path, Folding::Narrow);

    let removed = FoundDirectory::new(&path, [("stays.tmp", 1)]).unwrap();
    assert_eq!(listed.len(), 3);
    assert_eq!(settled.found, Some(removed));
    assert_eq!((settled.problems, settled.unlisted), (Vec::new(), 0));
    assert_eq!(fs::read(precious).unwrap(), vec![b'x'; 9]);
    assert!(tree.path(r"Cache\swapped.tmp").is_symlink());
    let cache = path.display();
    let stayed = format!(
        "- batch 1: deleted 1\n~ not deleted: {cache}\\swapped.tmp\n~ not deleted: {cache}\\vanished.tmp\n"
    );
    let told = written(&journal);
    assert!(told.contains("+ batch 1: about to delete 3\n"), "{told}");
    assert!(told.ends_with(&stayed), "{told}");
}

#[test]
fn remove_self_takes_emptied_directories_and_the_target_itself() {
    let tree = Tree::new();
    tree.file(r"Gone\a.tmp", 1);
    tree.file(r"Gone\Deep\Deeper\b.tmp", 1);
    tree.directory(r"Gone\Hollow\Inner");
    tree.file(r"Stays\a.tmp", 1);
    tree.file(r"Stays\Deep\keep.txt", 1);
    tree.directory(r"Stays\Hollow");
    tree.file("unrelated.tmp", 1);

    let removed = cleaned(
        &tree,
        "FileKey1=%Root%\\Gone|*|REMOVESELF\nFileKey2=%Root%\\Stays|*.tmp|REMOVESELF",
    );

    assert_eq!(removed.len(), 3);
    let left: Vec<PathBuf> = snapshot(&tree.root).into_keys().collect();
    let expected = [
        r"Stays",
        r"Stays\Deep",
        r"Stays\Deep\keep.txt",
        "unrelated.tmp",
    ];
    assert_eq!(left, expected.map(|relative| tree.path(relative)));
}

#[test]
fn pruning_at_the_depth_limit_removes_empty_children_without_descending() {
    let tree = Tree::new();
    let empty = tree.directory(r"Cache\Empty");
    let nested = tree.directory(r"Cache\Parent\Nested");
    let cache = tree.open("Cache");
    let stop = AtomicBool::new(false);
    let mut search = Search::default();

    prune_children(
        &cache,
        &tree.path("Cache"),
        Pass::new(Mode::Remove, &stop),
        &mut search,
        PRUNE_DEPTH,
    );

    assert!(!empty.exists());
    assert!(nested.is_dir());
}

#[test]
fn protected_directory_that_is_empty_is_not_pruned() {
    let tree = Tree::new();
    tree.directory(r"Profile\.ssh");
    tree.directory(r"Profile\Hollow");
    let junk = tree.file(r"Profile\Cache\old.tmp", 1);

    let removed = cleaned(&tree, r"FileKey1=%Root%\Profile|*.tmp|REMOVESELF");

    assert_eq!(removed, [junk]);
    let left: Vec<PathBuf> = snapshot(&tree.root).into_keys().collect();
    assert_eq!(left, [tree.path("Profile"), tree.path(r"Profile\.ssh")]);
}

#[test]
fn directories_stay_when_the_flag_is_recurse_or_the_rule_has_exclusions() {
    let tree = Tree::new();
    tree.file(r"Recursed\Deep\a.tmp", 1);
    tree.file(r"Shielded\Deep\b.tmp", 1);
    tree.directory(r"Shielded\Kept");

    let recursed = cleaned(&tree, r"FileKey1=%Root%\Recursed|*|RECURSE");
    let shielded = cleaned(
        &tree,
        "FileKey1=%Root%\\Shielded|*|REMOVESELF\nExcludeKey1=PATH|%Root%\\Shielded\\Kept\\|*",
    );

    assert_eq!(recursed.len() + shielded.len(), 2);
    let left: Vec<PathBuf> = snapshot(&tree.root).into_keys().collect();
    let expected = [
        "Recursed",
        r"Recursed\Deep",
        "Shielded",
        r"Shielded\Deep",
        r"Shielded\Kept",
    ];
    assert_eq!(left, expected.map(|relative| tree.path(relative)));
}

#[test]
fn pruning_leaves_a_link_and_a_directory_that_still_holds_something() {
    let tree = Tree::new();
    tree.file(r"Cache\a.tmp", 1);
    tree.directory(r"Cache\Locked\Inner");
    tree.directory(r"Cache\Open\Inner");
    tree.directory("Documents");
    tree.junction(r"Cache\Link", &tree.path("Documents"));
    let denied = tree.deny_listing(r"Cache\Locked");

    let scan = scanner(&tree).clean(&rule(r"FileKey1=%Root%\Cache|*|REMOVESELF"));

    drop(denied);
    assert_eq!(scan.len(), 1);
    assert_eq!(
        scan.problems,
        [ScanProblem::Unreadable(tree.path(r"Cache\Locked"))]
    );
    let left: Vec<PathBuf> = snapshot(&tree.root).into_keys().collect();
    let expected = [
        "Cache",
        r"Cache\Link",
        r"Cache\Locked",
        r"Cache\Locked\Inner",
        "Documents",
    ];
    assert_eq!(left, expected.map(|relative| tree.path(relative)));
}

#[test]
fn file_is_passed_over_when_its_directory_became_case_sensitive_since_the_listing() {
    let tree = Tree::new();
    let listed = tree.file(r"Cache\A.TMP", 1);
    let aside = tree.path("A.TMP");
    let cache = tree.open("Cache");
    let [entry] = entries(&cache).try_into().unwrap();

    fs::rename(&listed, &aside).unwrap();
    tree.make_case_sensitive("Cache");
    fs::rename(&aside, &listed).unwrap();
    let record = ((entry.name.as_str(), entry.size), entry.id);
    let listed_without_case = remove(&cache, record, Folding::Narrow, false, None, None);

    assert!(matches!(listed_without_case, Err(OpenError::Absent)));
    assert_eq!(fs::read(&listed).unwrap(), vec![b'x'; 1]);
    let listed_with_case = remove(&cache, record, Folding::Exact, false, None, None);
    assert!(matches!(listed_with_case, Ok(true)));
    assert!(!listed.exists());
}

#[rstest]
#[case::target("Cache")]
#[case::exclusion("Kept")]
fn clean_does_nothing_when_a_target_or_an_exclusion_cannot_be_pinned(#[case] held: &str) {
    let tree = Tree::new();
    tree.file(r"Cache\a.tmp", 1);
    tree.directory("Kept");
    let holder = deleter(&tree.path(held));
    let scanner = scanner(&tree);
    let rule = rule("FileKey1=%Root%\\Cache|*.tmp\nExcludeKey1=PATH|%Root%\\Kept\\|*");
    let before = snapshot(&tree.root);

    let listed = scanner.scan(&rule);
    let removed = scanner.clean(&rule);

    drop(holder);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed.problems, []);
    assert_eq!(files(&removed), []);
    assert_eq!(removed.problems, [ScanProblem::Unreadable(tree.path(held))]);
    assert_eq!(snapshot(&tree.root), before);
}

#[test]
fn clean_stays_out_of_a_directory_another_handle_could_rename() {
    let tree = Tree::new();
    let top = tree.file(r"Cache\a.tmp", 1);
    let deep = tree.file(r"Cache\Held\b.tmp", 1);
    tree.directory(r"Cache\Held\Hollow");
    let held = tree.path(r"Cache\Held");
    let holder = deleter(&held);
    let scanner = scanner(&tree);
    let rule = rule(r"FileKey1=%Root%\Cache|*.tmp|REMOVESELF");

    let listed = scanner.scan(&rule);
    let removed = scanner.clean(&rule);

    drop(holder);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed.problems, []);
    assert_eq!(files(&removed), [file(top, 1)]);
    assert_eq!(
        removed.problems,
        [
            ScanProblem::Unreadable(held.clone()),
            ScanProblem::Unpruned(held.clone())
        ]
    );
    assert_eq!(fs::read(deep).unwrap(), vec![b'x'; 1]);
    assert!(held.join("Hollow").is_dir());
}

#[test]
fn directories_stay_when_the_rule_names_an_exclusion_that_is_not_there() {
    let tree = Tree::new();
    tree.file(r"Cache\Deep\a.tmp", 1);

    let removed = cleaned(
        &tree,
        "FileKey1=%Root%\\Cache|*|REMOVESELF\nExcludeKey1=PATH|%Root%\\Missing\\|*",
    );

    assert_eq!(removed.len(), 1);
    assert!(tree.path(r"Cache\Deep").is_dir());
}

#[test]
fn directory_that_cannot_be_pruned_is_reported() {
    let tree = Tree::new();
    tree.file(r"Cache\a.tmp", 1);
    let held_path = tree.directory(r"Cache\Held");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&held_path)
        .unwrap();

    let scan = scanner(&tree).clean(&rule(r"FileKey1=%Root%\Cache|*|REMOVESELF"));

    drop(held);
    assert_eq!(scan.len(), 1);
    assert_eq!(scan.problems, [ScanProblem::Unpruned(held_path.clone())]);
    assert!(held_path.is_dir());
}

#[test]
fn file_that_grew_since_its_directory_was_listed_is_left_by_a_scan_and_goes_without_one() {
    let tree = Tree::new();
    let junk = tree.file(r"Cache\a.tmp", 1);
    let (cache, path) = (Arc::new(tree.open("Cache")), tree.path("Cache"));
    let (masks, buffers) = (Masks::new(&[]), Buffers::default());
    let (never, some_scan) = (AtomicBool::new(false), RuleScan::default());
    let walk = |pass| Walk {
        masks: &masks,
        recursion: Recursion::Flat,
        shields: &[],
        buffers: &buffers,
        volume: None,
        pass,
    };
    let named = || {
        let mut named = Named::default();
        for entry in entries(&cache) {
            named.files.push(&entry.name, entry.size, Some(entry.id));
        }
        named
    };
    let (listed_once, listed_twice) = (named(), named());
    fs::write(&junk, [b'x'; 6]).unwrap();

    let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
    let by_a_scan = Pass::new(Mode::Remove, &never).only(Some(&some_scan));
    let by_a_scan = walk(by_a_scan.telling(&journal));
    let by_a_scan = by_a_scan.settle(&Ok(true), listed_once, &cache, &path, Folding::Narrow);
    let stayed = junk.is_file();
    let as_it_is = walk(Pass::new(Mode::Remove, &never));
    let as_it_is = as_it_is.settle(&Ok(true), listed_twice, &cache, &path, Folding::Narrow);

    assert_eq!((by_a_scan.found, by_a_scan.unlisted), (None, 1));
    assert!(stayed);
    let left = format!("- batch 1: deleted 0\n~ not deleted: {}\n", junk.display());
    assert!(written(&journal).ends_with(&left));
    let removed = as_it_is.found.map(|found| found.bytes());
    assert_eq!((removed, as_it_is.unlisted), (Some(1), 0));
    assert!(!junk.exists());
}

#[test]
fn across_threads_only_the_batches_the_journal_took_go_and_no_directory_is_pruned() {
    let tree = Tree::new();
    let name = |number: usize| format!(r"Cache\D{number}");
    let junk =
        [0, 1, 2, 3, 4, 5, 6, 7].map(|number| tree.file(&format!(r"{}\a.tmp", name(number)), 1));
    let intent = format!("+ batch 1: about to delete 1\n1\t{}\n", junk[0].display());
    let room = "deleted 19700101T000000Z\n".len() + 3 * intent.len();
    let journal = flaky_journal(room, usize::MAX).unwrap();
    let never = AtomicBool::new(false);
    let pass = Pass::new(Mode::Remove, &never).telling(&journal);

    let cleaned = scanner(&tree).run(&rule(r"FileKey1=%Root%\Cache|*.tmp|REMOVESELF"), pass);

    let told = written(&journal);
    let whole = told
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'));
    let mut told_ahead: Vec<&str> = whole.filter_map(|line| line.strip_prefix("1\t")).collect();
    told_ahead.sort_unstable();
    let gone = junk.iter().filter(|file| !file.exists());
    let gone: Vec<String> = gone.map(|file| file.display().to_string()).collect();
    assert_eq!(gone, told_ahead);
    assert!((1..=3).contains(&gone.len()), "{told}");
    assert_eq!((cleaned.len(), cleaned.was_stopped), (gone.len(), true));
    for number in 0..8 {
        assert!(tree.path(&name(number)).is_dir(), "{number}");
    }
}

#[test]
fn directory_of_more_files_than_go_at_a_time_is_told_and_removed_batch_by_batch() {
    let tree = Tree::new();
    let junk = [0, 1, 2, 3].map(|number| tree.file(&format!(r"Cache\f{number}.tmp"), 1));
    let journal = flaky_journal(usize::MAX, usize::MAX).unwrap();
    let never = AtomicBool::new(false);
    let pass = Pass::new(Mode::Remove, &never).telling(&journal);

    let cleaned = scanner(&tree).run(&rule(r"FileKey1=%Root%\Cache|*.tmp"), pass.in_batches_of(3));

    assert_eq!(cleaned.len(), 4);
    assert_eq!(cleaned.problems, []);
    let lines = junk
        .each_ref()
        .map(|file| format!("1\t{}\n", file.display()));
    let expected = format!(
        "deleted 19700101T000000Z\n+ batch 1: about to delete 3\n{}- batch 1: deleted 3\n\
         + batch 2: about to delete 1\n{}- batch 2: deleted 1\n",
        lines[..3].concat(),
        lines[3]
    );
    assert_eq!(written(&journal), expected);
    assert!(junk.iter().all(|file| !file.exists()));
}
