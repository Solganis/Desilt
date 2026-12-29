use super::*;
use crate::resolve;
use crate::rule::DeveloperFilter;
use crate::scan::{RuleScan, developer::Filter};
use std::fs;
use std::sync::atomic::AtomicBool;

#[expect(
    clippy::unwrap_used,
    reason = "a failed temporary directory setup must fail the test"
)]
fn opened() -> (tempfile::TempDir, Found) {
    let tree = tempfile::tempdir().unwrap();
    let root = tree.path().canonicalize().unwrap();
    let mut found = resolve::directories(
        &root,
        resolve::Purpose::Target(crate::wildcard::Syntax::Winapp2),
        Hold::Pinned,
        &mut Buffer::default(),
    )
    .unwrap();
    (tree, found.pop().unwrap())
}

#[test]
fn filename_masks_follow_the_directory_case_policy() {
    let masks = Masks::new(&["*.tmp".parse().unwrap()]);
    assert!(!masks.folded(Folding::Exact)[0].matches("LOG.TMP"));
    assert!(masks.folded(Folding::Narrow)[0].matches("LOG.TMP"));
}

#[test]
fn failed_and_missing_children_are_not_visited() {
    let (_tree, root) = opened();
    let run = AtomicBool::new(false);
    let walk = Walk {
        masks: &Masks::new(&[]),
        recursion: Recursion::Recurse,
        shields: &[],
        buffers: &Buffers::default(),
        pass: Pass::new(Mode::List, &run),
        volume: None,
    };
    let visit = |name: String| {
        walk.visit(
            Pending {
                parent: Arc::clone(&root.directory),
                above: root.path.clone().into(),
                name,
                id: FileId::from_bits(0),
                steps: Arc::from([]),
            },
            &[],
        )
    };
    assert_eq!(visit("vanished".into()).problems, []);
    let long = "a".repeat(4096);
    assert_eq!(
        visit(long.clone()).problems,
        [ScanProblem::Unreadable(root.path.join(long))]
    );
}

#[test]
fn a_batch_keeps_new_unlisted_and_missing_entries_out_of_the_deleted_total() {
    let (_tree, root) = opened();
    let path = root.path.join("new");
    fs::write(&path, b"new").unwrap();
    let directory = &root.directory;
    let (_, id) = directory.record("new").unwrap();
    let folding = Folding::of_targets(directory.is_case_sensitive());
    let listed = RuleScan::default();
    let run = AtomicBool::new(false);
    let walk = Walk {
        masks: &Masks::new(&[]),
        recursion: Recursion::Flat,
        shields: &[],
        buffers: &Buffers::default(),
        pass: Pass::new(Mode::Remove, &run).only(Some(&listed)),
        volume: None,
    };
    let mut gone = Gone::default();
    let batch = [(("new", 3), id), (("missing", 3), id)];
    walk.remove_batch(&batch, directory, &root.path, folding, &mut gone);
    assert_eq!(gone.unlisted, 1);
    assert!(gone.removed.is_empty() && gone.problems.is_empty());
    let age = Filter::new(DeveloperFilter::GradleLog);
    assert!(!remove(directory, batch[0], folding, false, None, Some(age), None).unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"new");
    let vault = crate::quarantine::Vault::open(&root.path).unwrap();
    assert!(
        remove(
            directory,
            batch[0],
            folding,
            false,
            None,
            None,
            Some((&vault, &root.path))
        )
        .unwrap()
    );
    assert!(!path.exists());
    let (items, skipped) = vault.inventory().unwrap();
    assert_eq!((items.len(), skipped), (1, 0));
    assert_eq!(items[0].path(), path);
}

#[test]
fn pruning_stops_on_cancellation_and_leaves_an_incomplete_listing_intact() {
    let (_tree, root) = opened();
    let empty = root.path.join("empty");
    fs::create_dir(&empty).unwrap();
    let mut search = Search::default();
    let stop = AtomicBool::new(true);
    let pass = Pass::new(Mode::Remove, &stop);
    prune_children(&root.directory, &root.path, pass, &mut search, 0);
    assert!(empty.exists());
    search.was_cut = true;
    let run = AtomicBool::new(false);
    let pass = Pass::new(Mode::Remove, &run);
    prune_children(&root.directory, &root.path, pass, &mut search, 0);
    assert!(empty.exists());
    let mut search = Search::default();
    fs::write(root.path.join("bad\nname"), b"kept").unwrap();
    prune_children(&root.directory, &root.path, pass, &mut search, 0);
    assert!(empty.exists());
    let walk = Walk {
        masks: &Masks::new(&["*".parse().unwrap()]),
        recursion: Recursion::RemoveSelf,
        shields: &[],
        buffers: &Buffers::default(),
        pass,
        volume: None,
    };
    walk.run(&root, &mut search);
    assert_eq!(search.problems, [ScanProblem::Unreadable(root.path)]);
    assert_eq!(search.found, []);
}

#[test]
fn unjournaled_prune_checks_the_depth_bound_and_preserves_populated_children() {
    let (_tree, root) = opened();
    let inner = root.path.join("parent/empty");
    let populated = root.path.join("populated");
    let kept = populated.join("kept");
    fs::create_dir_all(&inner).unwrap();
    fs::create_dir(&populated).unwrap();
    fs::write(&kept, b"original").unwrap();
    let run = AtomicBool::new(false);
    let pass = Pass::new(Mode::Remove, &run);
    let mut search = Search::default();
    prune_children(&root.directory, &root.path, pass, &mut search, PRUNE_DEPTH);
    assert!(inner.exists());
    assert_eq!(fs::read(&kept).unwrap(), b"original");
    prune_children(&root.directory, &root.path, pass, &mut search, 0);
    assert!(!inner.exists());
    assert_eq!(fs::read(kept).unwrap(), b"original");
    assert_eq!(search.problems, []);
}
