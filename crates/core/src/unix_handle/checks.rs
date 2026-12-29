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
    let moved = Staged::move_entry(&directory, "file", claim.id, Kind::File, &|_| {
        local::rename(&original, &renamed)?;
        local::write(&original, "new")
    });
    assert!(moved.is_err());
    assert_eq!(local::read_to_string(&renamed).unwrap(), "old");
    assert_eq!(local::read_to_string(&original).unwrap(), "new");
    assert_eq!(local::read_dir(tree.path()).unwrap().count(), 2);
}

#[test]
fn invalid_components_and_unsafe_directories_are_refused() {
    use std::os::unix::fs::PermissionsExt;
    let (tree, directory) = in_tree();
    assert!(Directory::open_root(tree.path()).is_err());
    for name in ["", ".", "..", "a/b", "a\0b"] {
        assert_eq!(
            directory.contains(name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    let long = "a".repeat(4096);
    assert!(directory.contains(&long).is_err());
    assert!(directory.ensure_child(&long).is_err());
    assert!(directory.record(&long).is_err());
    let shared = tree.path().join("shared");
    local::create_dir(&shared).unwrap();
    local::set_permissions(&shared, local::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        directory.ensure_child("shared").unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        directory.record("shared").unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    symlink(&shared, tree.path().join("link")).unwrap();
    assert_eq!(
        directory.record("link").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(matches!(
        not_directory(fs::statat(&directory.0.fd, "link", NO_FOLLOW)),
        OpenError::Link
    ));
    assert!(matches!(
        not_directory(Err(Errno::ACCESS)),
        OpenError::Failed(_)
    ));
    assert!(matches!(open_failure(Errno::LOOP), OpenError::Link));
    assert!(matches!(
        require_exact("Name", "name"),
        Err(OpenError::Absent)
    ));
}

#[test]
fn listing_checks_encoding_volume_identity_and_cancellation() {
    let (tree, directory) = in_tree();
    local::write(tree.path().join("entry"), b"data").unwrap();
    let root = Directory::open_root(Path::new("/")).unwrap();
    assert_eq!(directory.actual_name(&root.0.fd, "entry").unwrap(), "entry");
    assert_eq!(
        directory
            .actual_name(&root.0.fd, "missing")
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert!(matches!(
        directory.open_child("entry", Hold::Pinned),
        Err(OpenError::Absent)
    ));
    assert!(listed_name(c"\xff").is_err());
    assert!(listed_name(c"newline\n").is_err());
    let mut stat = fs::statat(&directory.0.fd, "entry", NO_FOLLOW).unwrap();
    assert!(directory.listed_kind(&stat, stat.st_ino ^ 1).is_err());
    stat.st_dev ^= 1;
    assert_eq!(
        directory.listed_kind(&stat, stat.st_ino).unwrap(),
        Kind::Link
    );
    let mut names = Vec::new();
    let mut visit = |entry: Entry<'_>| names.push(entry.name.to_owned());
    assert!(
        !directory
            .each_entry_while(&mut Buffer::default(), &|| false, &mut visit)
            .unwrap()
    );
    directory.each_entry(&mut Buffer::default(), visit).unwrap();
    assert_eq!(names, ["entry"]);
    assert_eq!(last_activity(0, 1, 2), 0);
}

#[test]
fn stale_identity_and_size_cannot_authorize_removal() {
    let (tree, directory) = in_tree();
    let file = tree.path().join("file");
    local::write(&file, b"original").unwrap();
    let mut claim = directory.open_file("file", sys::INSPECT).unwrap();
    claim.size += 1;
    assert_eq!(
        claim.remove().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(local::read(&file).unwrap(), b"original");
    let mut claim = directory.open_file("file", sys::INSPECT).unwrap();
    claim.id.volume ^= 1;
    assert_eq!(
        claim.rename(&directory, "other").unwrap_err().kind(),
        io::ErrorKind::CrossesDevices
    );
    let claim = directory.open_file("file", sys::INSPECT).unwrap();
    let stat = fs::fstat(&claim.file).unwrap();
    local::rename(&file, tree.path().join("previous")).unwrap();
    local::write(&file, b"new").unwrap();
    assert!(matches!(
        directory.open_named_file("file", sys::INSPECT, &stat),
        Err(OpenError::Absent)
    ));
    assert_eq!(claim.remove().unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(local::read(file).unwrap(), b"new");
}

#[test]
fn rollback_collision_reports_the_current_location_after_a_parent_rename() {
    let (tree, directory) = in_tree();
    let parent = tree.path().join("parent");
    let renamed = tree.path().join("moved");
    let child = directory.ensure_child("parent").unwrap();
    local::write(parent.join("file"), b"original").unwrap();
    let claim = child.open_file("file", sys::INSPECT).unwrap();
    let stage = claim.stage().unwrap();
    local::rename(&parent, &renamed).unwrap();
    local::create_dir(&parent).unwrap();
    local::write(renamed.join("file"), b"replacement").unwrap();
    let error = stage
        .finish(Err(io::Error::other("interrupted")))
        .unwrap_err();
    let message = error.to_string();
    let kept = Path::new(message.split_once("Kept at ").unwrap().1);
    assert!(kept.starts_with(renamed.canonicalize().unwrap()));
    assert_eq!(local::read(kept).unwrap(), b"original");
    assert_eq!(local::read(renamed.join("file")).unwrap(), b"replacement");
    assert_eq!(local::read_dir(parent).unwrap().count(), 0);
}

#[rstest::rstest]
fn rollback_does_not_return_a_replacement_from_the_slot(#[values(false, true)] occupied: bool) {
    let (tree, directory) = in_tree();
    let file = tree.path().join("file");
    local::write(&file, b"original").unwrap();
    let claim = directory.open_file("file", sys::INSPECT).unwrap();
    let stage = claim.stage().unwrap();
    let staged = sys::opened_path(stage.fd()).unwrap().join("file");
    local::rename(&staged, tree.path().join("saved")).unwrap();
    local::write(&staged, b"unrelated").unwrap();
    if occupied {
        local::write(&file, b"replacement").unwrap();
    }
    let error = stage
        .finish(Err(io::Error::other("interrupted")))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Could not verify the staged entry")
    );
    assert!(!error.to_string().contains("Kept at"));
    assert_eq!(local::read(staged).unwrap(), b"unrelated");
    if occupied {
        assert_eq!(local::read(file).unwrap(), b"replacement");
    } else {
        assert_eq!(
            local::symlink_metadata(file).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
    assert_eq!(local::read(tree.path().join("saved")).unwrap(), b"original");
}

#[test]
fn rollback_omits_a_path_that_cannot_be_printed_as_one_line() {
    let (tree, directory) = in_tree();
    let parent = directory.ensure_child("parent").unwrap();
    let renamed = tree.path().join("bad\nname");
    local::write(tree.path().join("parent/file"), b"original").unwrap();
    let claim = parent.open_file("file", sys::INSPECT).unwrap();
    let stage = claim.stage().unwrap();
    local::rename(tree.path().join("parent"), &renamed).unwrap();
    local::write(renamed.join("file"), b"replacement").unwrap();
    let error = stage
        .finish(Err(io::Error::other("interrupted")))
        .unwrap_err();
    assert!(error.to_string().contains("Could not verify its location"));
    assert!(!error.to_string().contains('\n'));
}

#[test]
fn staging_requires_a_new_private_slot_on_the_same_volume() {
    let (tree, directory) = in_tree();
    local::create_dir(tree.path().join("busy")).unwrap();
    let error = |slot: &str| {
        Staged::create_with(&directory, "file", directory.0.id, &|| slot.to_owned())
            .err()
            .unwrap()
            .kind()
    };
    assert_eq!(error("busy"), io::ErrorKind::AlreadyExists);
    assert_ne!(error(&"x".repeat(4096)), io::ErrorKind::AlreadyExists);
    let stage =
        Staged::create_with(&directory, "file", directory.0.id, &|| "slot".to_owned()).unwrap();
    let stat = fs::fstat(stage.fd()).unwrap();
    assert_eq!(
        Staged::slot_identity(&stat, sys::volume(&stat) ^ 1)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    local::rename(tree.path().join("slot"), tree.path().join("moved")).unwrap();
    drop(stage);
    assert!(tree.path().join("moved").is_dir());
}

#[test]
fn failed_transfer_cleans_its_own_record_and_preserves_the_destination() {
    let (tree, directory) = in_tree();
    local::write(tree.path().join("file"), b"original").unwrap();
    local::write(tree.path().join("held"), b"occupied").unwrap();
    let claim = directory.open_file("file", sys::INSPECT).unwrap();
    assert!(
        claim
            .rename_with_record(&directory, "held", "record", b"data")
            .is_err()
    );
    assert!(!tree.path().join("record").exists());
    assert_eq!(local::read(tree.path().join("held")).unwrap(), b"occupied");
    assert_eq!(local::read(tree.path().join("file")).unwrap(), b"original");
}

#[test]
fn a_collision_in_a_shared_destination_reports_the_failed_record_cleanup() {
    use std::os::unix::fs::PermissionsExt;

    let (tree, directory) = in_tree();
    let shared = tree.path().join("shared");
    local::create_dir(&shared).unwrap();
    local::set_permissions(&shared, local::Permissions::from_mode(0o777)).unwrap();
    local::write(tree.path().join("source"), b"original").unwrap();
    local::write(shared.join("held"), b"occupied").unwrap();
    let destination = directory.open_child("shared", Hold::Pinned).unwrap();
    let claim = directory.open_file("source", sys::INSPECT).unwrap();
    let error = claim
        .rename_with_record(&destination, "held", "record", b"data")
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(local::read(shared.join("record")).unwrap(), b"data");
    assert_eq!(local::read(shared.join("held")).unwrap(), b"occupied");
    assert_eq!(
        local::read(tree.path().join("source")).unwrap(),
        b"original"
    );
}

#[test]
fn a_new_directory_entry_blocks_pruning_without_reporting_an_io_failure() {
    let (tree, _) = in_tree();
    local::write(tree.path().join("new"), b"kept").unwrap();
    assert!(!directory_removed(local::remove_dir(tree.path())).unwrap());
    assert!(matches!(
        directory_removed(Err(io::ErrorKind::PermissionDenied.into())),
        Err(OpenError::Failed(_))
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn a_socket_has_no_filesystem_path() {
    let socket = std::os::unix::net::UnixStream::pair().unwrap().0;
    assert!(sys::opened_path(&OwnedFd::from(socket)).is_err());
}
