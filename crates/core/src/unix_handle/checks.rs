use super::*;
use std::fs as local;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

fn opened(path: &Path) -> Directory {
    let absolute = local::canonicalize(path).unwrap();
    let mut directory = Directory::open_root(Path::new("/")).unwrap();
    for part in absolute.iter().skip(1) {
        directory = directory
            .open_child(part.to_str().unwrap(), Hold::Pinned)
            .unwrap();
    }
    directory
}

fn in_tree() -> (TempDir, Directory) {
    let tree = tempfile::tempdir().unwrap();
    let directory = opened(tree.path());
    (tree, directory)
}

#[test]
fn removes_only_the_claimed_regular_file_and_empty_directory() {
    let (tree, directory) = in_tree();
    let file = tree.path().join("old");
    let empty = tree.path().join("empty");
    let full = tree.path().join("full");
    local::write(&file, "old").unwrap();
    local::create_dir(&empty).unwrap();
    local::create_dir(&full).unwrap();
    symlink(&file, tree.path().join("link")).unwrap();
    local::write(full.join("remaining"), "kept").unwrap();
    let mut listed = Vec::new();
    directory
        .each_entry(&mut Buffer::default(), |entry| {
            listed.push((
                entry.name.to_owned(),
                entry.id,
                entry.snapshot,
                entry.last_write,
            ));
        })
        .unwrap();
    let info = |name| listed.iter().find(|(shown, ..)| shown == name).unwrap();
    let (_, id, snapshot, written) = info("old");
    let claim = directory.claim_file("old", *id).unwrap();
    assert_eq!(claim.snapshot(), *snapshot);
    assert_eq!(*written, metadata_times(&claim.metadata().unwrap()).0);
    assert!(matches!(
        directory.claim_file("link", *id),
        Err(OpenError::Link)
    ));
    assert!(
        !directory
            .remove_empty_directory("full", info("full").1)
            .unwrap()
    );
    assert!(
        directory
            .remove_empty_directory("empty", info("empty").1)
            .unwrap()
    );
    claim.remove().unwrap();
    assert!(!file.exists() && !empty.exists());
    assert!(full.join("remaining").exists());
}

#[test]
fn a_claim_cannot_remove_from_a_replaced_ancestor() {
    let (tree, directory) = in_tree();
    let parent = tree.path().join("old-parent");
    let renamed = tree.path().join("renamed");
    let replacement = tree.path().join("replacement");
    local::create_dir(&parent).unwrap();
    local::create_dir(&replacement).unwrap();
    local::write(parent.join("file"), "listed").unwrap();
    local::write(replacement.join("file"), "unrelated").unwrap();
    let opened = directory.open_child("old-parent", Hold::Pinned).unwrap();
    let (_, id) = opened.record("file").unwrap();
    let claim = opened.claim_file("file", id).unwrap();
    local::rename(&parent, &renamed).unwrap();
    symlink(&replacement, &parent).unwrap();
    assert!(claim.remove().is_err());
    assert_eq!(
        local::read_to_string(renamed.join("file")).unwrap(),
        "listed"
    );
    assert_eq!(
        local::read_to_string(replacement.join("file")).unwrap(),
        "unrelated"
    );
}

#[test]
fn a_move_collision_leaves_both_files_at_their_original_names() {
    let (tree, directory) = in_tree();
    let old = tree.path().join("old");
    let existing = tree.path().join("existing");
    local::write(&old, "original").unwrap();
    local::write(&existing, "kept").unwrap();
    let (_, id) = directory.record("old").unwrap();
    let claim = directory.claim_file("old", id).unwrap();
    assert_eq!(
        claim.rename(&directory, "existing").unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(local::read_to_string(old).unwrap(), "original");
    assert_eq!(local::read_to_string(existing).unwrap(), "kept");
    assert_eq!(local::read_dir(tree.path()).unwrap().count(), 2);
}

#[test]
fn a_replacement_during_the_move_is_returned_without_unlinking_it() {
    let (tree, directory) = in_tree();
    let original = tree.path().join("file");
    let renamed = tree.path().join("old-file");
    local::write(&original, "old").unwrap();
    let (_, id) = directory.record("file").unwrap();
    let claim = directory.claim_file("file", id).unwrap();
    let moved = Staged::move_entry(&directory, "file", claim.id, Kind::File, |_| {
        local::rename(&original, &renamed)?;
        local::write(&original, "new")
    });
    assert!(moved.is_err());
    assert_eq!(local::read_to_string(&renamed).unwrap(), "old");
    assert_eq!(local::read_to_string(&original).unwrap(), "new");
    assert_eq!(local::read_dir(tree.path()).unwrap().count(), 2);
}
