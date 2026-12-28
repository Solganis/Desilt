//! What a walk lists, and what it stays out of whatever a rule asks for.

use super::*;
use crate::scan::Totals;
use crate::scan::fixture::{cleaned, file, files, found, rule, scanner, snapshot};
use crate::testing::{Tree, short_name};
use rstest::rstest;
use std::ffi::OsString;
use std::fs;
use std::mem;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::AtomicBool;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

#[test]
fn browser_extension_storage_is_never_listed_or_removed() {
    let tree = Tree::new();
    let site = tree.file(r"Profile\IndexedDB\https_site_0\000003.log", 1);
    let cache = tree.file(r"Profile\Cache\data_0", 1);
    tree.file(r"Profile\IndexedDB\chrome-extension_abc\000003.log", 1);
    tree.file(r"Profile\IndexedDB\CHROME-EXTENSION_def\000003.log", 1);
    tree.file(r"Profile\Local Extension Settings\wallet\000005.ldb", 1);
    tree.file(r"Profile\Sync Extension Settings\wallet\000005.ldb", 1);
    tree.file(r"Profile\Managed Extension Settings\policy\000005.ldb", 1);
    tree.file(
        r"Profile\storage\default\moz-extension+++uuid\idb\data.sqlite",
        1,
    );
    tree.file(r"Profile\browser-extension-data\id\storage.js", 1);
    tree.file(r"Profile\Local Storage\leveldb\000003.log", 1);
    tree.file(r"Profile\Other\chrome-extension_looks-alike", 1);
    let lines = r"FileKey1=%Root%\Profile|*|REMOVESELF";
    let mut expected = snapshot(&tree.root);

    let listed = found(&tree, lines);
    let removed = cleaned(&tree, lines);

    let looks_alike = tree.path(r"Profile\Other\chrome-extension_looks-alike");
    assert_eq!(listed, [cache, site, looks_alike]);
    assert_eq!(removed, listed);
    for gone in removed.iter().chain(&[
        tree.path(r"Profile\Cache"),
        tree.path(r"Profile\IndexedDB\https_site_0"),
        tree.path(r"Profile\Other"),
    ]) {
        assert!(expected.remove(gone).is_some(), "{}", gone.display());
    }
    assert_eq!(snapshot(&tree.root), expected);
}

#[rstest]
#[case::the_storage_itself(r"Profile\Local Extension Settings")]
#[case::inside_the_storage(r"Profile\Local Extension Settings\wallet")]
#[case::wildcard_inside_the_storage(r"Profile\Local Extension Settings\*")]
#[case::indexed_db_of_an_extension(r"Profile\IndexedDB\chrome-extension_abc")]
#[case::local_storage_database(r"Profile\Local Storage\leveldb")]
fn target_inside_browser_extension_storage_is_refused(#[case] directory: &str) {
    let tree = Tree::new();
    tree.file(r"Profile\Local Extension Settings\wallet\000005.ldb", 1);
    tree.file(r"Profile\IndexedDB\chrome-extension_abc\000003.log", 1);
    tree.file(r"Profile\Local Storage\leveldb\000003.log", 1);
    let before = snapshot(&tree.root);
    let lines = format!(r"FileKey1=%Root%\{directory}|*|RECURSE");

    let scan = scanner(&tree).clean(&rule(&lines));

    assert_eq!(files(&scan), []);
    assert!(matches!(
        scan.problems.as_slice(),
        [ScanProblem::Protected(_)]
    ));
    assert_eq!(snapshot(&tree.root), before);
}

#[test]
fn wildcard_does_not_stand_for_browser_extension_storage() {
    let tree = Tree::new();
    tree.file(r"Profile\Local Extension Settings\wallet\000005.ldb", 1);
    let ordinary = tree.file(r"Profile\Cache\wallet\000005.ldb", 1);

    assert_eq!(
        found(&tree, r"FileKey1=%Root%\Profile\*\wallet|*"),
        [ordinary]
    );
}

#[test]
fn short_name_of_browser_extension_storage_does_not_get_past_the_protection() {
    let tree = Tree::new();
    tree.file(r"Profile\Local Extension Settings\wallet\000005.ldb", 1);
    tree.file(r"Profile\IndexedDB\chrome-extension_abc\000003.log", 1);
    let storage = short_name(&tree.path(r"Profile\Local Extension Settings"));
    let indexed = short_name(&tree.path(r"Profile\IndexedDB"));
    let before = snapshot(&tree.root);
    assert_ne!(storage, "Local Extension Settings");
    assert_ne!(indexed, "IndexedDB");
    let directories = [
        storage.clone(),
        format!(r"{storage}\wallet"),
        format!(r"{storage}\*"),
        format!(r"{indexed}\chrome-extension_abc"),
    ];

    for directory in directories {
        let lines = format!(r"FileKey1=%Root%\Profile\{directory}|*|REMOVESELF");
        let scan = scanner(&tree).clean(&rule(&lines));

        assert_eq!(files(&scan), [], "{directory}");
        assert!(
            matches!(scan.problems.as_slice(), [ScanProblem::Protected(_)]),
            "{directory}"
        );
    }
    assert_eq!(snapshot(&tree.root), before);
}

#[test]
fn stores_of_passwords_and_keys_stay_whichever_way_a_rule_reaches_them() {
    let tree = Tree::new();
    let guarded = [
        r"Profile\Login Data-journal",
        r"Profile\cert9.db",
        r"Profile\key4.db",
        r"Profile\logins.json",
        r"Profile\storage.sqlite",
    ];
    for file in guarded {
        tree.file(file, 1);
    }
    tree.file(r"Profile\storage\temporary\origin\data.sqlite", 1);
    tree.file(r"Profile\.ssh\id_ed25519", 1);
    tree.file(r"Profile\.gnupg\private-keys-v1.d\key", 1);
    let junk = tree.file(r"Profile\Cache\old.tmp", 1);
    let alias = short_name(&tree.path(r"Profile\.gnupg"));
    assert_ne!(alias, ".gnupg");
    let scanner = scanner(&tree);
    let clean = |lines: &str| scanner.clean(&rule(lines));
    let protected = |files: &[&str]| {
        let problems = files
            .iter()
            .map(|file| ScanProblem::Protected(tree.path(file)));
        problems.collect::<Vec<_>>()
    };
    let mut expected = snapshot(&tree.root);

    let named = clean(r"FileKey1=%Root%\Profile|key4.db;logins.json;cert9.db");
    let inside = clean(r"FileKey1=%Root%\Profile\.ssh|*|RECURSE");
    let through_an_alias = clean(&format!(r"FileKey1=%Root%\Profile\{alias}|*|REMOVESELF"));
    let mut from_above = clean(r"FileKey1=%Root%\Profile|*|REMOVESELF");
    from_above.problems.sort_by_key(ToString::to_string);

    let named_files = [
        r"Profile\cert9.db",
        r"Profile\key4.db",
        r"Profile\logins.json",
    ];
    assert_eq!(
        (files(&named), named.problems),
        (vec![], protected(&named_files))
    );
    assert_eq!(inside.problems, protected(&[r"Profile\.ssh"]));
    assert_eq!(through_an_alias.problems, protected(&[r"Profile\.gnupg"]));
    assert_eq!(files(&from_above), [file(junk.clone(), 1)]);
    assert_eq!(from_above.problems, protected(&guarded));
    for gone in [junk, tree.path(r"Profile\Cache")] {
        assert!(expected.remove(&gone).is_some());
    }
    assert_eq!(snapshot(&tree.root), expected);
}

#[test]
fn wildcard_root_with_recursion_takes_only_what_its_masks_name() {
    let tree = Tree::new();
    let backup = tree.file(r"Finance\book.gnucash.20240101120000.gnucash", 1);
    let log = tree.file(r"Finance\Deep\book.gnucash.20240101120000.log", 1);
    let translog = tree.file(r"Other\translog.1.log", 1);
    tree.file(r"Finance\book.gnucash", 1);
    tree.file(r"Finance\notes.txt", 1);
    tree.file(r".ssh\translog.2.log", 1);
    tree.file("translog.3.log", 1);
    let mut expected = snapshot(&tree.root);
    let masks = "*.gnucash.*.gnucash;*.gnucash.*.log;translog.*.log";

    let mut removed = cleaned(&tree, &format!(r"FileKey1=%Root%\*|{masks}|RECURSE"));
    removed.sort();

    assert_eq!(removed, [log.clone(), backup.clone(), translog.clone()]);
    for gone in [backup, log, translog] {
        assert!(expected.remove(&gone).is_some());
    }
    assert_eq!(snapshot(&tree.root), expected);
}

#[test]
fn mask_in_a_case_sensitive_directory_fits_the_exact_spelling_only() {
    let tree = Tree::new();
    tree.directory("Cache");
    tree.make_case_sensitive("Cache");
    let lower = tree.file(r"Cache\a.tmp", 1);
    let upper = tree.file(r"Cache\A.TMP", 2);
    tree.file(r"Cache\B.TMP", 4);
    tree.file(r"Cache\Inherits\c.TMP", 8);
    let nested = tree.file(r"Cache\Inherits\d.tmp", 3);
    let insensitive = tree.file(r"Plain\E.TMP", 5);

    let scan = scanner(&tree).scan(&rule(
        "FileKey1=%Root%\\Cache|A.TMP;*.tmp|RECURSE\nFileKey2=%Root%\\Plain|*.tmp",
    ));

    let expected = [
        file(upper, 2),
        file(lower, 1),
        file(nested, 3),
        file(insensitive, 5),
    ];
    assert_eq!(files(&scan), expected);
}

#[test]
fn names_the_file_system_tells_apart_are_listed_separately() {
    let tree = Tree::new();
    let dotless = tree.file(r"Cache\ı.tmp", 1);
    let capital = tree.file(r"Cache\I.tmp", 2);

    let scan = scanner(&tree).scan(&rule(r"FileKey1=%Root%\Cache|*.tmp"));

    assert_eq!(files(&scan), [file(capital, 2), file(dotless, 1)]);
    assert_eq!(Totals::of([&scan]), Totals { files: 2, bytes: 3 });
}

#[test]
fn hard_links_are_listed_and_counted_under_each_of_their_names() {
    let tree = Tree::new();
    let first = tree.file(r"Cache\first.tmp", 5);
    let second = tree.path(r"Cache\second.tmp");
    fs::hard_link(&first, &second).unwrap();

    let scan = scanner(&tree).scan(&rule(r"FileKey1=%Root%\Cache|*.tmp"));

    assert_eq!(files(&scan), [file(first, 5), file(second, 5)]);
    assert_eq!(scan.bytes(), 10);
}

#[test]
fn name_that_is_not_valid_unicode_is_left_alone() {
    let tree = Tree::new();
    let ordinary = tree.file(r"Cache\ordinary.tmp", 1);
    let broken_file = [0xD800, 0x2E, 0x74, 0x6D, 0x70];
    fs::write(
        tree.path("Cache").join(OsString::from_wide(&broken_file)),
        b"x",
    )
    .unwrap();
    let broken_directory = tree.path("Cache").join(OsString::from_wide(&[0xD800]));
    fs::create_dir(&broken_directory).unwrap();
    fs::write(broken_directory.join("inner.tmp"), b"x").unwrap();

    let files = found(&tree, "FileKey1=%Root%\\Cache|*.tmp;\u{fffd}.tmp|RECURSE");

    assert_eq!(files, [ordinary]);
}

#[test]
fn junction_below_a_target_is_not_entered() {
    let tree = Tree::new();
    let inside = tree.file(r"Cache\inside.tmp", 1);
    tree.file(r"Documents\precious.tmp", 1);
    tree.junction(r"Cache\Link", &tree.path("Documents"));

    assert!(tree.path(r"Cache\Link\precious.tmp").is_file());
    assert_eq!(
        found(&tree, r"FileKey1=%Root%\Cache|*|REMOVESELF"),
        [inside]
    );
}

#[test]
fn directory_that_cannot_be_listed_is_reported() {
    let tree = Tree::new();
    let open = tree.file(r"Cache\open.tmp", 1);
    tree.file(r"Cache\Locked\hidden.tmp", 1);
    let _denied = tree.deny_listing(r"Cache\Locked");

    let scan = scanner(&tree).scan(&rule(r"FileKey1=%Root%\Cache|*.tmp|RECURSE"));

    assert_eq!(
        scan.problems,
        [ScanProblem::Unreadable(tree.path(r"Cache\Locked"))]
    );
    assert_eq!(files(&scan), [file(open, 1)]);
}

#[test]
fn directory_that_another_program_holds_exclusively_is_reported() {
    let tree = Tree::new();
    let open = tree.file(r"Cache\open.tmp", 1);
    tree.file(r"Cache\Held\hidden.tmp", 1);
    let _exclusive = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(tree.path(r"Cache\Held"))
        .unwrap();

    let scan = scanner(&tree).scan(&rule(r"FileKey1=%Root%\Cache|*.tmp|RECURSE"));

    assert_eq!(
        scan.problems,
        [ScanProblem::Unreadable(tree.path(r"Cache\Held"))]
    );
    assert_eq!(files(&scan), [file(open, 1)]);
}

#[test]
fn queued_directory_that_became_something_else_or_vanished_is_not_entered() {
    let tree = Tree::new();
    tree.file(r"Documents\precious.tmp", 1);
    for name in ["Real", "Replaced", "Swapped", "Vanished"] {
        tree.directory(&format!(r"Cache\{name}"));
    }
    let walk = Walk {
        masks: &Masks::new(&[]),
        recursion: Recursion::Recurse,
        shields: &[],
        buffers: &Buffers::default(),
        volume: None,
        pass: Pass {
            excluded: &[],
            filter: None,
            mode: Mode::List,
            listed: None,
            keeps_ids: false,
            stop: &AtomicBool::new(false),
            sink: None,
            on_file: None,
            batch: 1024,
        },
    };
    let cache = Opened {
        directory: Arc::new(tree.open("Cache")),
        path: tree.path("Cache").into(),
        steps: Arc::from([]),
    };
    let mut listing = walk.list(cache, &[], &mut Buffer::default());
    let mut queued = mem::take(&mut listing.pending);
    queued.sort_by(|left, right| left.name.cmp(&right.name));
    let [real, replaced, swapped, vanished] = queued.try_into().ok().unwrap();

    fs::rename(tree.path(r"Cache\Replaced"), tree.path(r"Cache\Elsewhere")).unwrap();
    fs::create_dir(tree.path(r"Cache\Replaced")).unwrap();
    fs::remove_dir(tree.path(r"Cache\Swapped")).unwrap();
    tree.junction(r"Cache\Swapped", &tree.path("Documents"));
    fs::remove_dir(tree.path(r"Cache\Vanished")).unwrap();

    assert!(tree.path(r"Cache\Swapped\precious.tmp").is_file());
    assert!(walk.enter(real, &mut listing.problems).is_some());
    assert!(walk.enter(replaced, &mut listing.problems).is_none());
    assert!(walk.enter(swapped, &mut listing.problems).is_none());
    assert!(walk.enter(vanished, &mut listing.problems).is_none());
    assert_eq!(listing.problems, []);
}
