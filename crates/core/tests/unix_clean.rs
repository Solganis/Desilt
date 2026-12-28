#![cfg(unix)]

#[cfg(target_os = "linux")]
use std::ffi::OsStr;
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use desilt_core::base::Base;
use desilt_core::environment::Environment;
use desilt_core::journal::Journal;
use desilt_core::quarantine::Vault;
use desilt_core::registry::SystemRegistry;
use desilt_core::rule::Rule;
#[cfg(target_os = "linux")]
use desilt_core::scan::ScanProblem;
use desilt_core::scan::Scanner;
use tempfile::TempDir;

#[expect(
    clippy::unwrap_used,
    reason = "a setup step that fails should fail the test"
)]
fn cache_tree() -> (TempDir, PathBuf, Scanner<SystemRegistry>, Rule) {
    let tree = tempfile::tempdir().unwrap();
    let root = tree.path().canonicalize().unwrap();
    let cache = root.join("cache");
    fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
    let environment = Environment::default().with("Home", root.to_str());
    let scanner = Scanner::new(environment, SystemRegistry).identifying();
    let parsed =
        Base::System.parse("[Cache *]\nDetectFile=%Home%/cache\nFileKey1=%Home%/cache|*|RECURSE\n");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let [rule] = parsed.rules.try_into().unwrap();
    (tree, cache, scanner, rule)
}

#[test]
fn only_selected_files_enter_quarantine_and_restore_to_the_original_parent() {
    let (_tree, cache, scanner, rule) = cache_tree();
    let home = cache.parent().unwrap();
    let selected = cache.join("данные");
    let excluded = cache.join("excluded");
    let kept = cache.join("kept");
    let subtree = cache.join("private");
    fs::create_dir(&subtree).unwrap();
    let nested = subtree.join("nested");
    for file in [&selected, &excluded, &kept, &nested] {
        fs::write(file, b"data").unwrap();
    }
    symlink(&kept, cache.join("link")).unwrap();
    symlink(home, cache.join("loop")).unwrap();
    let scanner = scanner.excluding(&[excluded.clone(), subtree]);
    assert!(scanner.applies(&rule));
    let listed = scanner.scan(&rule);
    assert!(listed.problems.is_empty(), "{listed:?}");
    assert_eq!((listed.len(), listed.bytes()), (2, 8));
    let chosen = listed.subset(|file| file.path() == selected);
    let mut journal =
        Journal::for_cleaning(home, UNIX_EPOCH, Some(Vault::open(home).unwrap())).unwrap();
    let ended = scanner.clean_all(
        [(&rule, Some(&chosen))],
        &mut journal,
        &AtomicBool::new(false),
        |_, removed| assert_eq!(removed.len(), 1, "{removed:?}"),
    );
    ended.written.unwrap();
    assert!(!selected.exists());
    assert!(excluded.exists() && kept.exists() && nested.exists());
    assert!(cache.join("link").is_symlink() && cache.join("loop").is_symlink());
    let vault = Vault::open(home).unwrap();
    let (items, skipped) = vault.inventory().unwrap();
    assert_eq!((items.len(), skipped), (1, 0));
    let item = &items[0];
    assert_eq!(item.path(), selected);
    let moved = home.join("moved");
    fs::rename(&cache, &moved).unwrap();
    fs::create_dir(&cache).unwrap();
    assert!(vault.restore(item).is_err());
    assert!(!selected.exists());
    fs::remove_dir(&cache).unwrap();
    fs::rename(moved, &cache).unwrap();
    vault.restore(item).unwrap().recorded.unwrap();
    assert_eq!(fs::read(selected).unwrap(), b"data");
}

#[test]
fn listed_cleanup_skips_new_resized_and_same_size_replacements() {
    let (_tree, cache, scanner, rule) = cache_tree();
    let [stable, replaced, resized, new] =
        ["stable", "replaced", "resized", "new"].map(|name| cache.join(name));
    for file in [&stable, &replaced, &resized] {
        fs::write(file, b"old").unwrap();
    }
    let listed = scanner.scan(&rule);
    assert_eq!(listed.len(), 3);
    fs::rename(&replaced, cache.with_file_name("original")).unwrap();
    fs::write(&replaced, b"new").unwrap();
    fs::write(&resized, b"longer").unwrap();
    fs::write(&new, b"new").unwrap();
    let removed = scanner.clean_listed(&rule, &listed, &AtomicBool::new(false));
    assert_eq!((removed.len(), removed.unlisted), (1, 3), "{removed:?}");
    assert!(!stable.exists());
    assert_eq!(fs::read(replaced).unwrap(), b"new");
    assert_eq!(fs::read(resized).unwrap(), b"longer");
    assert!(new.exists());
}

#[test]
fn cancellation_stops_the_current_batch_after_one_file() {
    let (_tree, cache, scanner, rule) = cache_tree();
    for name in ["first", "second"] {
        fs::write(cache.join(name), b"data").unwrap();
    }
    let stop = AtomicBool::new(false);
    let mut journal = Journal::create_in(cache.parent().unwrap(), UNIX_EPOCH).unwrap();
    let ended = scanner.clean_all_watched(
        [(&rule, None)],
        &mut journal,
        &stop,
        Some(&|size| {
            assert_eq!(size, Some(4));
            stop.store(true, Ordering::Relaxed);
        }),
        |_, removed| assert_eq!(removed.len(), 1),
    );
    ended.written.unwrap();
    assert!(ended.was_stopped);
    assert_eq!(fs::read_dir(cache).unwrap().count(), 1);
}

#[test]
fn an_unwritable_batch_intent_prevents_removal() {
    let (_tree, cache, scanner, rule) = cache_tree();
    let file = cache.join("old");
    fs::write(&file, b"data").unwrap();
    let mut storage = [0; 48];
    let mut journal = Journal::start(
        &mut storage[..],
        cache.with_file_name("journal"),
        UNIX_EPOCH,
    )
    .unwrap();
    let ended = scanner.clean_all(
        [(&rule, None)],
        &mut journal,
        &AtomicBool::new(false),
        |_, removed| assert!(removed.is_empty()),
    );
    assert!(ended.written.is_err());
    assert!(storage.starts_with(b"deleted 19700101T000000Z\n[Cache]\n+ batch"));
    assert_eq!(fs::read(file).unwrap(), b"data");
}

#[test]
fn missing_or_replaced_journal_stops_the_clean_before_any_file_is_removed() {
    for replace in [false, true] {
        let (_tree, cache, scanner, rule) = cache_tree();
        let file = cache.join("old");
        fs::write(&file, b"data").unwrap();
        let mut journal = Journal::create_in(cache.parent().unwrap(), UNIX_EPOCH).unwrap();
        fs::remove_file(journal.path()).unwrap();
        if replace {
            fs::write(journal.path(), "replacement").unwrap();
        }
        let ended = scanner.clean_all(
            [(&rule, None)],
            &mut journal,
            &AtomicBool::new(false),
            |_, _| panic!("cleaning cannot proceed without its journal"),
        );
        assert!(ended.written.is_err());
        assert_eq!(fs::read(&file).unwrap(), b"data");
        if replace {
            assert_eq!(fs::read(journal.path()).unwrap(), b"replacement");
        }
    }
}

#[test]
fn a_matching_rule_keeps_its_open_journal() {
    let (_tree, cache, scanner, rule) = cache_tree();
    let file = cache.join("old");
    fs::write(&file, b"data").unwrap();
    let mut journal = Journal::create_in(&cache, UNIX_EPOCH).unwrap();
    let path = journal.path().to_owned();
    let ended = scanner.clean_all(
        [(&rule, None)],
        &mut journal,
        &AtomicBool::new(false),
        |_, removed| assert_eq!(removed.len(), 1, "{removed:?}"),
    );
    ended.written.unwrap();
    assert!(!file.exists());
    assert!(
        fs::read_to_string(path)
            .unwrap()
            .contains("files: 1, bytes: 4")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn an_unrepresentable_name_invalidates_the_entire_directory_listing() {
    let (_tree, cache, scanner, rule) = cache_tree();
    let ordinary = cache.join("old");
    let invalid = cache.join(OsStr::from_bytes(b"bad-\xff"));
    fs::write(&ordinary, b"data").unwrap();
    fs::write(&invalid, b"other").unwrap();
    for result in [scanner.scan(&rule), scanner.clean(&rule)] {
        assert!(result.is_empty());
        assert_eq!(result.problems, [ScanProblem::Unreadable(cache.clone())]);
    }
    assert!(ordinary.exists() && invalid.exists());
}
