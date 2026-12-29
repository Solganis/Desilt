//! A reversible move of the claimed file. A failed move never falls back to deletion.

use std::io::{self, Read, Write};
#[cfg(windows)]
use std::path::Prefix;
use std::path::{Component, Components, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use crate::handle::{Buffer, Claim, Directory, FileId, Hold, Kind, OpenError};
use crate::journal::{Journal, Sink};
use crate::protect::{QUARANTINE, lies_in_protected};

#[derive(Debug)]
pub struct Vault {
    held: Vec<Directory>,
    next: AtomicU64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    slot: String,
    record_id: FileId,
    original: PathBuf,
    id: FileId,
    parent_id: FileId,
    volume: u64,
    size: u64,
    modified: Option<i128>,
}

const RECORD_LIMIT: u64 = 131_072;

fn modified(metadata: &std::fs::Metadata) -> io::Result<i128> {
    let since_epoch = metadata.modified()?.duration_since(SystemTime::UNIX_EPOCH);
    Ok(since_epoch.map_or_else(
        |before| -before.duration().as_nanos().cast_signed(),
        |after| after.as_nanos().cast_signed(),
    ))
}

#[cfg(windows)]
fn device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return true;
    }
    stem.split_at_checked(3).is_some_and(|(prefix, digit)| {
        (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
            && matches!(
                digit,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
    })
}

fn reversible(path: &Path) -> io::Result<()> {
    let mut components = path.components();
    starting_root(&mut components)?;
    let valid = components.all(|part| match part {
        Component::Normal(value) => value.to_str().is_some_and(reversible_name),
        _ => false,
    });
    if !valid || path.file_name().is_none() || lies_in_protected(path) {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(windows)]
fn reversible_name(name: &str) -> bool {
    !name.ends_with([' ', '.'])
        && !name.contains(':')
        && !name.contains(char::is_control)
        && !device_name(name)
}

#[cfg(unix)]
fn reversible_name(name: &str) -> bool {
    !name.contains(char::is_control)
}

fn check_length(text: &str) -> io::Result<()> {
    (text.len() as u64 <= RECORD_LIMIT)
        .then_some(())
        .ok_or_else(invalid)
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn opening(error: OpenError) -> io::Error {
    match error {
        OpenError::Failed(error) => error,
        OpenError::Absent | OpenError::Link => invalid(),
    }
}

#[cfg(windows)]
fn starting_root(parts: &mut Components<'_>) -> io::Result<PathBuf> {
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(invalid());
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    let mut drive = PathBuf::from(prefix.as_os_str());
    drive.push(r"\");
    Ok(drive)
}

#[cfg(unix)]
fn starting_root(parts: &mut Components<'_>) -> io::Result<PathBuf> {
    (parts.next() == Some(Component::RootDir))
        .then(|| PathBuf::from("/"))
        .ok_or_else(invalid)
}

fn pin(path: &Path, exact: bool) -> io::Result<Vec<Directory>> {
    let mut parts = path.components();
    let root = starting_root(&mut parts)?;
    let mut chain = vec![Directory::open_root(&root)?];
    for part in parts {
        let name = match part {
            Component::Normal(name) => Some(name),
            _ => None,
        }
        .ok_or_else(invalid)?;
        let parent = chain.last().ok_or_else(invalid)?;
        chain.push(
            parent
                .open_child(name.to_str().ok_or_else(invalid)?, Hold::Pinned)
                .map_err(opening)?,
        );
    }
    let actual = chain.last().ok_or_else(invalid)?.path()?;
    #[cfg(windows)]
    let matches = dunce::simplified(&actual)
        .as_os_str()
        .eq_ignore_ascii_case(path.as_os_str());
    #[cfg(unix)]
    let matches = actual == path;
    (!exact || matches).then_some(chain).ok_or_else(invalid)
}

impl Vault {
    pub fn open(home: &Path) -> io::Result<Self> {
        let mut held = pin(home, false)?;
        let vault = held.last().ok_or_else(invalid)?.ensure_child(QUARANTINE)?;
        held.push(vault);
        let now = SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_nanos();
        let next = AtomicU64::new(u64::try_from(now).map_err(io::Error::other)?);
        Ok(Self { held, next })
    }

    pub(crate) fn store(
        &self,
        claim: Claim,
        parent: &Directory,
        path: &Path,
        id: FileId,
        size: u64,
    ) -> io::Result<()> {
        reversible(path)?;
        let original = path.to_str().ok_or_else(invalid)?;
        let actual = parent.path()?;
        let identity = parent.identity()?;
        #[cfg(windows)]
        let actual = dunce::simplified(&actual);
        #[cfg(unix)]
        let actual = actual.as_path();
        let metadata = claim.metadata()?;
        let unchanged = actual == path.parent().ok_or_else(invalid)?
            && identity.volume() == self.held.last().ok_or_else(invalid)?.identity()?.volume()
            && metadata.len() == size;
        unchanged.then_some(()).ok_or_else(invalid)?;
        let slot = self.next.fetch_add(1, Ordering::Relaxed);
        let content = format!(
            "v2\t{}\t{}\t{}\t{size}\t{}\t{original}",
            identity.volume(),
            identity.file().bits(),
            id.bits(),
            modified(&metadata)?
        );
        check_length(&content)?;
        claim.rename_with_record(
            self.held.last().ok_or_else(invalid)?,
            &format!("{slot}.held"),
            &format!("{slot}.info"),
            content.as_bytes(),
        )
    }

    pub fn inventory(&self) -> io::Result<(Vec<Item>, usize)> {
        let mut items = Vec::new();
        let mut skipped = 0;
        let root = self.held.last().ok_or_else(invalid)?;
        root.each_entry(&mut Buffer::default(), |entry| {
            if entry.kind == Kind::File
                && let Some(slot) = entry.name.strip_suffix(".held")
            {
                match self.read_item(slot) {
                    Ok(item) => items.push(item),
                    Err(_) => skipped += 1,
                }
            }
        })?;
        items.sort_by(|a, b| b.slot.cmp(&a.slot));
        Ok((items, skipped))
    }

    fn read_item(&self, slot: &str) -> io::Result<Item> {
        slot.parse::<u64>().map_err(|_| invalid())?;
        let (info, record_id) = self
            .held
            .last()
            .ok_or_else(invalid)?
            .record(&format!("{slot}.info"))?;
        Self::decode(slot, record_id, info)
    }

    fn decode(slot: &str, record_id: FileId, info: impl Read) -> io::Result<Item> {
        let mut text = String::new();
        info.take(RECORD_LIMIT + 1).read_to_string(&mut text)?;
        check_length(&text)?;
        let versioned = text.strip_prefix("v2\t");
        let mut fields = versioned.unwrap_or(&text).split('\t');
        let mut number = || {
            fields
                .next()
                .and_then(|field| field.parse::<u128>().ok())
                .ok_or_else(invalid)
        };
        let volume = u64::try_from(number()?).map_err(io::Error::other)?;
        let parent_id = FileId::from_bits(number()?);
        let id = FileId::from_bits(number()?);
        let size = u64::try_from(number()?).map_err(io::Error::other)?;
        let modified = if versioned.is_some() {
            Some(
                fields
                    .next()
                    .ok_or_else(invalid)?
                    .parse()
                    .map_err(|_| invalid())?,
            )
        } else {
            None
        };
        let original = PathBuf::from(fields.next().ok_or_else(invalid)?);
        if fields.next().is_some() {
            return Err(invalid());
        }
        reversible(&original)?;
        Ok(Item {
            record_id,
            slot: slot.to_owned(),
            original,
            id,
            parent_id,
            volume,
            size,
            modified,
        })
    }

    fn claim(&self, item: &Item) -> io::Result<Claim> {
        let folder = self.held.last().ok_or_else(invalid)?;
        let claim = folder
            .claim_file(&format!("{}.held", item.slot), item.id)
            .map_err(opening)?;
        let metadata = claim.metadata()?;
        if folder.identity()?.volume() != item.volume || metadata.len() != item.size {
            return Err(invalid());
        }
        if let Some(expected) = item.modified
            && modified(&metadata)? != expected
        {
            return Err(invalid());
        }
        Ok(claim)
    }

    pub fn restore(&self, item: &Item) -> io::Result<Completed> {
        let original = &item.original;
        let parent = original.parent().ok_or_else(invalid)?;
        reversible(original)?;
        let held = pin(parent, true)?;
        let destination = held.last().ok_or_else(invalid)?;
        let identity = destination.identity()?;
        if identity.file() != item.parent_id || identity.volume() != item.volume {
            return Err(invalid());
        }
        let record = self.claim_record(item)?;
        let name = original
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(invalid)?;
        self.claim(item)?.rename(destination, name)?;
        Ok(Completed {
            recorded: record.remove(),
        })
    }

    /// A failed final write cannot undo an already completed removal.
    pub fn discard(
        &self,
        item: &Item,
        journal: &Journal<impl Write + Send>,
    ) -> io::Result<Completed> {
        self.discard_with(item, journal, Claim::remove)
    }

    fn discard_with(
        &self,
        item: &Item,
        journal: &Journal<impl Write + Send>,
        remove: fn(Claim) -> io::Result<()>,
    ) -> io::Result<Completed> {
        let record = self.claim_record(item)?;
        let claim = self.claim(item)?;
        let folder = item.original.parent().ok_or_else(invalid)?;
        let file = item
            .original
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(invalid)?;
        journal.open(&crate::rule::Rule::new("Quarantine"))?;
        let ticket = journal.intend(folder, &[(file, item.size)])?;
        let result = remove(claim);
        let failed = [file];
        let left = if result.is_ok() { &[][..] } else { &failed[..] };
        let settled = journal
            .settle(ticket, folder, usize::from(result.is_ok()), left)
            .and_then(|()| journal.sync());
        result?;
        Ok(Completed {
            recorded: settled.and(record.remove()),
        })
    }

    fn claim_record(&self, item: &Item) -> io::Result<Claim> {
        let (record, info) = self
            .held
            .last()
            .ok_or_else(invalid)?
            .claim_record(&format!("{}.info", item.slot), item.record_id)?;
        if Self::decode(&item.slot, item.record_id, info)? != *item {
            return Err(invalid());
        }
        Ok(record)
    }
}

#[derive(Debug)]
#[must_use = "the file action succeeded but the journal or recovery record may need attention"]
pub struct Completed {
    pub recorded: io::Result<()>,
}

impl Item {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.original
    }

    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Journal;
    use crate::scan::fixture::{rule, scanner};
    use crate::testing::Tree;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn subset_exclusions_quarantine_and_no_clobber_restore() {
        let tree = Tree::new();
        let home = tree.directory("App");
        let paths = [
            "Cache\\A",
            "Cache\\B",
            "Cache\\C",
            "Cache\\D",
            "Cache\\Keep\\A",
        ]
        .map(|name| tree.file(name, 2));
        let scan = scanner(&tree)
            .identifying()
            .excluding(&[tree.path("Cache\\b"), tree.path("Cache\\keep")]);
        let rule = rule(r"FileKey1=%Root%\Cache|*|REMOVESELF");
        let listed = scan.scan(&rule);
        assert_eq!(listed.len(), 3);
        let chosen = listed.subset(|file| file.name != "A");
        let now = SystemTime::now();
        let _earlier = Journal::create_in(&home, now).unwrap();
        let mut journal =
            Journal::for_cleaning(&home, now, Some(Vault::open(&home).unwrap())).unwrap();
        let result = scan.clean_all(
            [(&rule, Some(&chosen))],
            &mut journal,
            &AtomicBool::new(false),
            |_, cleaned| {
                assert_eq!(cleaned.len(), 2, "{cleaned:?}");
            },
        );
        result.written.unwrap();
        assert_eq!(
            paths.each_ref().map(|p| p.exists()),
            [true, true, false, false, true]
        );
        let vault = Vault::open(&home).unwrap();
        fs::write(home.join(QUARANTINE).join("0.held"), b"orphan").unwrap();
        fs::write(home.join(QUARANTINE).join("bogus.held"), b"unknown").unwrap();
        let (items, skipped) = vault.inventory().unwrap();
        assert_eq!(skipped, 2);
        assert_eq!(items.len(), 2);
        let first = &items[0];
        assert_eq!(first.size(), 2);
        fs::write(first.path(), b"new").unwrap();
        assert!(vault.restore(first).is_err());
        assert_eq!(fs::read(first.path()).unwrap(), b"new");
        fs::remove_file(first.path()).unwrap();
        let parent = first.path().parent().unwrap();
        let moved = tree.path("renamed");
        fs::rename(parent, &moved).unwrap();
        assert!(vault.restore(first).is_err());
        tree.junction("Cache", &moved);
        assert!(vault.restore(first).is_err());
        fs::remove_dir(parent).unwrap();
        fs::create_dir(parent).unwrap();
        assert!(vault.restore(first).is_err());
        fs::remove_dir(parent).unwrap();
        fs::rename(moved, parent).unwrap();
        vault.restore(first).unwrap().recorded.unwrap();
        assert_eq!(fs::read(first.path()).unwrap(), b"xx");
        let record = home
            .join(QUARANTINE)
            .join(format!("{}.info", items[1].slot));
        let lock = fs::File::options()
            .read(true)
            .share_mode(0)
            .open(record)
            .unwrap();
        let removal = Journal::create_in(&home, SystemTime::now()).unwrap();
        assert!(vault.discard(&items[1], &removal).is_err());
        drop(lock);
        let refused = vault.discard_with(&items[1], &removal, |_| {
            Err(io::ErrorKind::PermissionDenied.into())
        });
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        let failed = fs::read_to_string(removal.path()).unwrap();
        assert!(failed.contains("deleted 0") && failed.contains("~ not deleted: "));
        let broken = crate::journal::testing::flaky_journal(128, 2).unwrap();
        assert!(vault.discard(&items[1], &broken).is_err());
        assert_eq!(vault.inventory().unwrap().0.len(), 1);
        vault
            .discard(&items[1], &removal)
            .unwrap()
            .recorded
            .unwrap();
        let event = fs::read_to_string(removal.path()).unwrap();
        assert!(
            event.contains("[Quarantine]")
                && event.contains("about to delete 1")
                && event.contains("deleted 1")
        );
        assert_eq!(vault.inventory().unwrap().0, []);
        let moved = fs::read_to_string(journal.path()).unwrap();
        assert!(moved.starts_with("quarantine ") && moved.contains("quarantined 2"));
        assert!(!moved.contains("deleted"));
    }

    #[test]
    fn restore_and_discard_recheck_the_record_and_same_size_payload() {
        let tree = Tree::new();
        let home = tree.directory("Home");
        let original = tree.file(r"Cache\item", 2);
        let scan = scanner(&tree).identifying();
        let rule = rule(r"FileKey1=%Root%\Cache|*");
        let listed = scan.scan(&rule);
        let vault = Vault::open(&home).unwrap();
        let mut journal = Journal::for_cleaning(&home, SystemTime::now(), Some(vault)).unwrap();
        scan.clean_all(
            [(&rule, Some(&listed))],
            &mut journal,
            &AtomicBool::new(false),
            |_, cleaned| assert_eq!(cleaned.len(), 1),
        )
        .written
        .unwrap();
        let vault = Vault::open(&home).unwrap();
        let item = vault.inventory().unwrap().0.pop().unwrap();
        let record = home.join(QUARANTINE).join(format!("{}.info", item.slot));
        let held = record.with_extension("held");
        let saved = fs::read_to_string(&record).unwrap();
        let removal = Journal::create_in(&home, SystemTime::now()).unwrap();
        let refused = || {
            assert!(vault.restore(&item).is_err());
            assert!(vault.discard(&item, &removal).is_err());
            assert!(!original.exists() && held.exists() && record.exists());
        };
        fs::write(&record, saved.replace(r"\item", r"\copy")).unwrap();
        refused();
        fs::write(&record, saved).unwrap();
        fs::write(&held, b"larger").unwrap();
        refused();
        fs::write(&held, b"zz").unwrap();
        fs::File::options()
            .write(true)
            .open(&held)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        refused();
        assert_eq!(fs::read(held).unwrap(), b"zz");
        assert!(
            !fs::read_to_string(removal.path())
                .unwrap()
                .contains("about to delete")
        );
    }

    #[test]
    fn old_records_remain_readable_and_truncated_paths_are_never_used() {
        let id = FileId::from_bits(1);
        let row = "1\t2\t3\t4\tC:\\cache\\item";
        let item = Vault::decode("1", id, row.as_bytes()).unwrap();
        assert_eq!(item.modified, None);
        assert_eq!(item.original, Path::new(r"C:\cache\item"));
        let oversized = format!("{row}{}", "x".repeat(131_072));
        for value in [
            oversized.as_str(),
            "1\t2\t3\t4\tC:\\cache\\item\textra",
            "v2\t1\t2\t3\t4\tbad\tC:\\cache\\item",
        ] {
            assert!(Vault::decode("1", id, value.as_bytes()).is_err());
        }
    }

    #[test]
    fn move_collision_rolls_back_only_the_new_record() {
        let tree = Tree::new();
        let home = tree.directory("Home");
        let original = tree.file(r"Cache\source", 2);
        let vault = Vault::open(&home).unwrap();
        let slot = vault.next.load(Ordering::Relaxed);
        let existing = home.join(QUARANTINE).join(format!("{slot}.held"));
        fs::write(&existing, b"occupied").unwrap();
        let scan = scanner(&tree).identifying();
        let rule = rule(r"FileKey1=%Root%\Cache|*");
        let listed = scan.scan(&rule);
        assert_eq!(listed.len(), 1);
        let mut journal = Journal::for_cleaning(&home, SystemTime::now(), Some(vault)).unwrap();
        scan.clean_all(
            [(&rule, Some(&listed))],
            &mut journal,
            &AtomicBool::new(false),
            |_, cleaned| assert_eq!(cleaned.len(), 0),
        )
        .written
        .unwrap();
        assert!(original.exists());
        assert_eq!(fs::read(&existing).unwrap(), b"occupied");
        assert!(!existing.with_extension("info").exists());
    }

    #[test]
    fn unreadable_inventory_does_not_look_empty() {
        let tree = Tree::new();
        let home = tree.directory("Home");
        let root = tree.directory(r"Home\.desilt-quarantine");
        let _denied = tree.deny_listing(r"Home\.desilt-quarantine");
        assert!(Vault::open(&home).is_err());
        let limited = Vault {
            held: pin(&root, true).unwrap(),
            next: AtomicU64::new(0),
        };
        assert_eq!(
            limited.inventory().unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn existing_quarantine_keeps_its_original_case() {
        let tree = Tree::new();
        let home = tree.directory("Home");
        let existing = tree.directory(r"Home\.DESILT-QUARANTINE");
        fs::write(existing.join("1.held"), b"no record").unwrap();
        let vault = Vault::open(&home).unwrap();
        assert_eq!(vault.inventory().unwrap().1, 1);
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }

    #[test]
    fn rejects_junctions_and_invalid_roots() {
        let tree = Tree::new();
        let home = tree.directory("Home");
        tree.junction(r"Home\.desilt-quarantine", &tree.directory("other"));
        assert!(Vault::open(&home).is_err());
        for name in [
            r"C:\cache\name.",
            r"C:\cache\nUl.tmp",
            r"C:\cache\LpT².logs",
            r"C:\cache\CON .log",
            r"C:\cache\Com1",
            r"C:\cache\name ",
            r"\\?\C:\cache\name",
            r"C:\cache\..\name",
            r"C:\.ssh\key",
        ] {
            assert!(reversible(Path::new(name)).is_err());
        }
        assert!(reversible(Path::new(r"C:\cache\compare.log")).is_ok());
        assert!(pin(&tree.path(r"other\..\other"), true).is_err());
        let file = tree.file("record", 1);
        let folder = tree.open("");
        assert!(folder.record("RECORD").is_err());
        assert!(file.exists());
        assert!(Vault::open(Path::new("relative")).is_err());
        assert!(Vault::open(Path::new("C:relative")).is_err());
        assert_eq!(
            opening(OpenError::Failed(invalid())).kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::*;
    use std::fs;

    #[test]
    fn round_trips_on_one_volume_without_replacing_the_destination() {
        let temporary = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(temporary.path()).unwrap();
        let original = home.join("archive");
        fs::write(&original, b"kept").unwrap();
        let held = pin(&home, true).unwrap();
        let parent = held.last().unwrap();
        let (_, id) = parent.record("archive").unwrap();
        let vault = Vault::open(&home).unwrap();
        let store = || {
            let claim = parent.claim_file("archive", id).unwrap();
            vault.store(claim, parent, &original, id, 4).unwrap();
        };
        store();
        let (mut items, skipped) = vault.inventory().unwrap();
        assert_eq!(skipped, 0);
        assert_eq!(items.len(), 1);
        let item = items.pop().unwrap();
        assert_eq!(item.path(), original);
        fs::write(&original, b"replacement").unwrap();
        assert!(vault.restore(&item).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"replacement");
        fs::remove_file(&original).unwrap();
        vault.restore(&item).unwrap().recorded.unwrap();
        assert_eq!(fs::read(&original).unwrap(), b"kept");
        store();
        let (mut items, skipped) = vault.inventory().unwrap();
        assert_eq!(skipped, 0);
        let journal = Journal::create_in(&home, SystemTime::now()).unwrap();
        vault
            .discard(&items.pop().unwrap(), &journal)
            .unwrap()
            .recorded
            .unwrap();
        assert!(!original.exists());
        assert_eq!(vault.inventory().unwrap().0, []);
        assert!(
            fs::read_to_string(journal.path())
                .unwrap()
                .contains("deleted 1")
        );
    }
}

#[cfg(test)]
mod record_tests {
    use super::*;
    #[cfg(unix)]
    use std::fs;
    use std::fs::File;
    use std::time::Duration;

    #[test]
    fn timestamps_before_the_epoch_keep_their_sign() {
        let file = tempfile::tempfile().unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH - Duration::from_secs(1))
            .unwrap();
        assert_eq!(modified(&file.metadata().unwrap()).unwrap(), -1_000_000_000);
    }

    #[test]
    fn rejects_a_mismatched_record_id_without_removing_the_record() {
        let tree = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let home = dunce::canonicalize(tree.path()).unwrap();
        #[cfg(unix)]
        let home = fs::canonicalize(tree.path()).unwrap();
        let path = home.join("record");
        File::create(&path).unwrap();
        let held = pin(&home, true).unwrap();
        let parent = held.last().unwrap();
        let (_, id) = parent.record("record").unwrap();
        let other = FileId::from_bits(id.bits() ^ 1);
        assert_eq!(
            parent.claim_record("record", other).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn invalid_paths_and_malformed_records_are_rejected() {
        let id = FileId::from_bits(1);
        let decode = |text: &str| Vault::decode("1", id, text.as_bytes());
        assert_eq!(decode("1\t2\t3\t4\t/tmp/file").unwrap().modified, None);
        for text in [
            "v2\t1\t2\t3\t4\tbad\t/tmp/file",
            "1\t2\t3\t4\t/tmp/file\textra",
            "1\t2\t3\t4\t/tmp/../file",
        ] {
            assert_eq!(decode(text).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
        let oversized = "x".repeat(usize::try_from(RECORD_LIMIT).unwrap() + 1);
        assert_eq!(
            decode(&oversized).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(pin(Path::new("/../file"), true).is_err());
        assert_eq!(
            opening(OpenError::Failed(io::ErrorKind::PermissionDenied.into())).kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[cfg(unix)]
    #[test]
    fn inventory_skips_invalid_slot_names_and_timestamps_without_hiding_valid_items() {
        let tree = tempfile::tempdir().unwrap();
        let home = tree.path().canonicalize().unwrap();
        let vault = Vault::open(&home).unwrap();
        let root = home.join(QUARANTINE);
        for (slot, time) in [("1", "12"), ("invalid", "12"), ("2", "bad"), ("3", "34")] {
            let record = format!("v2\t1\t2\t3\t4\t{time}\t{}/archive", home.display());
            fs::write(root.join(format!("{slot}.info")), record).unwrap();
            fs::write(root.join(format!("{slot}.held")), b"kept").unwrap();
        }
        let (items, skipped) = vault.inventory().unwrap();
        assert_eq!(skipped, 2);
        assert_eq!(
            items
                .iter()
                .map(|item| item.slot.as_str())
                .collect::<Vec<_>>(),
            ["3", "1"]
        );
        assert_eq!(fs::read(root.join("invalid.held")).unwrap(), b"kept");
        assert_eq!(fs::read(root.join("2.held")).unwrap(), b"kept");

        fs::write(root.join("bad\nname"), b"unknown").unwrap();
        assert_eq!(
            vault.inventory().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum Change {
        Record,
        Size,
        Modified,
        Identity,
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::record(Change::Record)]
    #[case::size(Change::Size)]
    #[case::modified(Change::Modified)]
    #[case::identity(Change::Identity)]
    fn a_changed_inventory_or_payload_prevents_restore(#[case] change: Change) {
        let tree = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(tree.path()).unwrap();
        let original = home.join("archive");
        fs::write(&original, b"kept").unwrap();
        let held = pin(&home, true).unwrap();
        let parent = held.last().unwrap();
        let (_, id) = parent.record("archive").unwrap();
        let vault = Vault::open(&home).unwrap();
        vault
            .store(
                parent.claim_file("archive", id).unwrap(),
                parent,
                &original,
                id,
                4,
            )
            .unwrap();
        let item = vault.inventory().unwrap().0.pop().unwrap();
        let root = home.join(QUARANTINE);
        let payload = root.join(format!("{}.held", item.slot));
        let info = root.join(format!("{}.info", item.slot));
        let saved = root.join("original");
        let record = fs::read_to_string(&info).unwrap();
        let modified = fs::metadata(&payload).unwrap().modified().unwrap();
        let set_time = |time| {
            File::options()
                .write(true)
                .open(&payload)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        match change {
            Change::Record => {
                let prefix = record.strip_suffix("archive").unwrap();
                fs::write(&info, format!("{prefix}other")).unwrap();
            }
            Change::Size => {
                fs::write(&payload, b"larger").unwrap();
                set_time(modified);
            }
            Change::Modified => set_time(SystemTime::UNIX_EPOCH),
            Change::Identity => {
                fs::rename(&payload, &saved).unwrap();
                fs::write(&payload, b"kept").unwrap();
                set_time(modified);
            }
        }
        let before = fs::read(&payload).unwrap();
        let before_info = fs::read(&info).unwrap();
        assert_eq!(
            vault.restore(&item).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!original.exists());
        assert_eq!(fs::read(&payload).unwrap(), before);
        assert_eq!(fs::read(&info).unwrap(), before_info);
        match change {
            Change::Record => fs::write(&info, record).unwrap(),
            Change::Size => {
                fs::write(&payload, b"kept").unwrap();
                set_time(modified);
            }
            Change::Modified => set_time(modified),
            Change::Identity => fs::rename(&saved, &payload).unwrap(),
        }
        vault.restore(&item).unwrap().recorded.unwrap();
        assert_eq!(fs::read(original).unwrap(), b"kept");
        assert!(!info.exists() && !payload.exists());
    }
}
