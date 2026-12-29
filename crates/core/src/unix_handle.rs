//! Descriptor-relative walking and mutation on Unix.

use std::collections::hash_map::DefaultHasher;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};
use rustix::io::Errno;

#[path = "unix_handle/stage.rs"]
mod stage;
#[path = "unix_handle/sys.rs"]
mod sys;

use stage::Staged;

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const NO_FOLLOW: AtFlags = AtFlags::SYMLINK_NOFOLLOW;
const PRIVATE_DIRECTORY: Mode = Mode::RWXU;

#[derive(Clone, Debug)]
pub struct Directory(Arc<Located>);

#[derive(Debug)]
struct Located {
    fd: OwnedFd,
    id: Identity,
    path: PathBuf,
    parent: Option<(Directory, String)>,
}

impl Directory {
    pub fn open_root(root: &Path) -> io::Result<Self> {
        if root != Path::new("/") {
            return Err(invalid_name());
        }
        let fd = fs::open(root, DIRECTORY, Mode::empty())?;
        let id = Identity::of(&fs::fstat(&fd)?);
        Ok(Self(Arc::new(Located {
            fd,
            id,
            path: root.to_owned(),
            parent: None,
        })))
    }

    /// `Pinned` revalidates the chain. Unix holds a directory open without preventing a rename.
    pub fn open_child(&self, name: &str, hold: Hold) -> Result<Self, OpenError> {
        self.open_directory(name, hold, false)
    }

    pub fn open_entry(&self, name: &str, listed: FileId, hold: Hold) -> Result<Self, OpenError> {
        let child = self.open_directory(name, hold, true)?;
        (child.0.id.file == listed)
            .then_some(child)
            .ok_or(OpenError::Absent)
    }

    fn open_directory(&self, name: &str, hold: Hold, exact: bool) -> Result<Self, OpenError> {
        check_name(name)?;
        let fd = fs::openat(&self.0.fd, name, DIRECTORY, Mode::empty()).map_err(|error| {
            if error == Errno::NOTDIR {
                not_directory(fs::statat(&self.0.fd, name, NO_FOLLOW))
            } else {
                open_failure(error)
            }
        })?;
        let stat = fs::fstat(&fd).map_err(io::Error::from)?;
        let actual = self.actual_name(&fd, name)?;
        if exact {
            require_exact(&actual, name)?;
        }
        let child = Self(Arc::new(Located {
            fd,
            id: Identity::of(&stat),
            path: self.0.path.join(&actual),
            parent: Some((self.clone(), actual)),
        }));
        child.verify_entry()?;
        if hold == Hold::Pinned {
            self.verify()?;
        }
        Ok(child)
    }

    fn actual_name(&self, fd: &OwnedFd, requested: &str) -> io::Result<String> {
        if let Ok(path) = sys::opened_path(fd)
            && let Some(name) = path.file_name().and_then(OsStr::to_str)
        {
            check_name(name)?;
            return Ok(name.to_owned());
        }
        let mut entries = Dir::read_from(&self.0.fd)?;
        for entry in &mut entries {
            if entry?.file_name().to_bytes() == requested.as_bytes() {
                return Ok(requested.to_owned());
            }
        }
        Err(io::ErrorKind::NotFound.into())
    }

    fn verify_entry(&self) -> io::Result<()> {
        let Some((parent, name)) = &self.0.parent else {
            return Ok(());
        };
        let current = fs::statat(&parent.0.fd, name.as_str(), NO_FOLLOW)?;
        if kind_of(&current) != Kind::Directory || Identity::of(&current) != self.0.id {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(())
    }

    fn verify(&self) -> io::Result<()> {
        let mut current = self;
        loop {
            current.verify_entry()?;
            let Some((parent, _)) = &current.0.parent else {
                return Ok(());
            };
            current = parent;
        }
    }

    pub(crate) fn ensure_child(&self, name: &str) -> io::Result<Self> {
        check_name(name)?;
        self.verify()?;
        match fs::mkdirat(&self.0.fd, name, PRIVATE_DIRECTORY) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(error.into()),
        }
        let prepared = self
            .open_directory(name, Hold::Pinned, false)
            .map_err(OpenError::into_io)?;
        let stat = fs::fstat(&prepared.0.fd)?;
        if !private_mode(&stat) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(prepared)
    }

    pub fn contains(&self, name: &str) -> io::Result<bool> {
        check_name(name)?;
        match fs::statat(&self.0.fd, name, NO_FOLLOW) {
            Ok(_) => Ok(true),
            Err(Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub fn record(&self, name: &str) -> io::Result<(File, FileId)> {
        let claim = self
            .open_file(name, OFlags::RDONLY)
            .map_err(OpenError::into_io)?;
        Ok((claim.file, claim.id.file))
    }

    pub(crate) fn claim_record(&self, name: &str, expected: FileId) -> io::Result<(Claim, File)> {
        let claim = self
            .open_file(name, OFlags::RDONLY)
            .map_err(OpenError::into_io)?;
        if claim.id.file != expected {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let file = claim.file.try_clone()?;
        Ok((claim, file))
    }

    pub fn claim_file(&self, name: &str, listed: FileId) -> Result<Claim, OpenError> {
        let claim = self.open_file(name, sys::INSPECT)?;
        (claim.id.file == listed)
            .then_some(claim)
            .ok_or(OpenError::Absent)
    }

    fn open_file(&self, name: &str, access: OFlags) -> Result<Claim, OpenError> {
        check_name(name)?;
        self.verify()?;
        let named = fs::statat(&self.0.fd, name, NO_FOLLOW).map_err(io::Error::from)?;
        self.open_named_file(name, access, &named)
    }

    fn open_named_file(
        &self,
        name: &str,
        access: OFlags,
        named: &Stat,
    ) -> Result<Claim, OpenError> {
        if kind_of(named) != Kind::File {
            return Err(if kind_of(named) == Kind::Link {
                OpenError::Link
            } else {
                OpenError::Absent
            });
        }
        let flags = access | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fd = fs::openat(&self.0.fd, name, flags, Mode::empty()).map_err(open_failure)?;
        let stat = fs::fstat(&fd).map_err(io::Error::from)?;
        let id = Identity::of(&stat);
        if kind_of(&stat) != Kind::File
            || id != Identity::of(named)
            || self.actual_name(&fd, name)? != name
        {
            return Err(OpenError::Absent);
        }
        Ok(Claim {
            file: fd.into(),
            parent: self.clone(),
            name: name.to_owned(),
            id,
            snapshot: snapshot(&stat),
            size: stat.st_size,
            written: written(&stat),
        })
    }

    pub fn remove_empty_directory(&self, name: &str, expected: FileId) -> Result<bool, OpenError> {
        let child = self.open_entry(name, expected, Hold::Pinned)?;
        let mut listed = Dir::read_from(&child.0.fd).map_err(io::Error::from)?;
        for entry in &mut listed {
            if !matches!(
                entry.map_err(io::Error::from)?.file_name().to_bytes(),
                b"." | b".."
            ) {
                return Ok(false);
            }
        }
        let stage = Staged::move_entry(self, name, child.0.id, Kind::Directory, &|_| Ok(()))?;
        let result = fs::unlinkat(stage.fd(), name, AtFlags::REMOVEDIR).map_err(io::Error::from);
        directory_removed(stage.finish(result))
    }

    fn listed_kind(&self, stat: &Stat, inode: u64) -> io::Result<Kind> {
        if sys::volume(stat) != self.0.id.volume {
            return Ok(Kind::Link);
        }
        (stat.st_ino == inode)
            .then(|| kind_of(stat))
            .ok_or(io::ErrorKind::InvalidData.into())
    }

    pub fn each_entry(&self, buffer: &mut Buffer, visit: impl FnMut(Entry<'_>)) -> io::Result<()> {
        self.each_entry_while(buffer, &|| true, visit).map(drop)
    }

    pub fn each_entry_while(
        &self,
        _buffer: &mut Buffer,
        goes_on: &dyn Fn() -> bool,
        mut visit: impl FnMut(Entry<'_>),
    ) -> io::Result<bool> {
        let mut listed = Dir::read_from(&self.0.fd)?;
        while goes_on() {
            let Some(entry) = listed.read() else {
                return Ok(true);
            };
            let entry = entry?;
            let name = listed_name(entry.file_name())?;
            if matches!(name, "." | "..") {
                continue;
            }
            let stat = fs::statat(&self.0.fd, entry.file_name(), NO_FOLLOW)?;
            let id = Identity::of(&stat);
            let kind = self.listed_kind(&stat, entry.ino())?;
            let last_write = write_time(&stat);
            let changed = windows_ticks(stat.st_ctime.into(), stat.st_ctime_nsec.into());
            let accessed = windows_ticks(stat.st_atime.into(), stat.st_atime_nsec.into());
            visit(Entry {
                name,
                size: u64::try_from(stat.st_size).unwrap_or_default(),
                last_write,
                last_activity: last_activity(last_write, changed, accessed),
                kind,
                id: id.file,
                snapshot: snapshot(&stat),
            });
        }
        Ok(false)
    }

    #[must_use]
    pub fn is_case_sensitive(&self) -> bool {
        sys::case_sensitivity(&self.0.fd)
    }

    pub(crate) fn case_sensitivity(&self) -> io::Result<bool> {
        self.verify_entry()?;
        Ok(self.is_case_sensitive())
    }

    pub fn identity(&self) -> io::Result<Identity> {
        self.verify()?;
        Ok(self.0.id)
    }

    pub fn path(&self) -> io::Result<PathBuf> {
        self.verify()?;
        Ok(self.0.path.clone())
    }
}

#[derive(Debug)]
pub struct Claim {
    file: File,
    parent: Directory,
    name: String,
    id: Identity,
    snapshot: FileId,
    size: i64,
    written: (i128, i128),
}

impl Claim {
    pub fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    pub(crate) fn snapshot(&self) -> FileId {
        self.snapshot
    }

    fn check_before_move(&self, stat: &Stat) -> io::Result<()> {
        (snapshot(stat) == self.snapshot())
            .then_some(())
            .ok_or(io::ErrorKind::NotFound.into())
    }

    fn stage(&self) -> io::Result<Staged<'_>> {
        let stage = Staged::move_entry(&self.parent, &self.name, self.id, Kind::File, &|stat| {
            self.check_before_move(stat)
        })?;
        let inspected = fs::fstat(&self.file)
            .map_err(io::Error::from)
            .and_then(|stat| {
                (stat.st_size == self.size && written(&stat) == self.written)
                    .then_some(())
                    .ok_or(io::ErrorKind::InvalidData.into())
            });
        if let Err(error) = inspected {
            return Err(stage.rollback(error));
        }
        Ok(stage)
    }

    pub(crate) fn rename_with_record(
        self,
        parent: &Directory,
        destination: &str,
        record: &str,
        content: &[u8],
    ) -> io::Result<()> {
        check_name(record)?;
        check_name(destination)?;
        parent.verify()?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut out = File::from(fs::openat(
            &parent.0.fd,
            record,
            flags,
            Mode::RUSR | Mode::WUSR,
        )?);
        let id = Identity::of(&fs::fstat(&out)?);
        let result = out
            .write_all(content)
            .and_then(|()| out.sync_all())
            .and_then(|()| fs::fsync(&parent.0.fd).map_err(io::Error::from))
            .and_then(|()| self.rename(parent, destination));
        if result.is_err() {
            parent
                .claim_file(record, id.file)
                .map_err(OpenError::into_io)?
                .remove()?;
        }
        result
    }

    pub(crate) fn rename(self, parent: &Directory, destination: &str) -> io::Result<()> {
        check_name(destination)?;
        parent.verify()?;
        if self.id.volume != parent.0.id.volume {
            return Err(io::ErrorKind::CrossesDevices.into());
        }
        let stage = self.stage()?;
        let result = parent
            .verify()
            .and_then(|()| stage.rename_to(parent, destination));
        stage.finish(result)
    }

    pub fn remove(self) -> io::Result<()> {
        let stage = self.stage()?;
        let result = self.parent.verify().and_then(|()| {
            fs::unlinkat(stage.fd(), self.name.as_str(), AtFlags::empty()).map_err(io::Error::from)
        });
        stage.finish(result)
    }
}

fn directory_removed(result: io::Result<()>) -> Result<bool, OpenError> {
    match result {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn listed_name(name: &std::ffi::CStr) -> io::Result<&str> {
    let name = name.to_str().map_err(|_| io::ErrorKind::InvalidData)?;
    if name.contains(char::is_control) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(name)
}

fn require_exact(actual: &str, expected: &str) -> Result<(), OpenError> {
    (actual == expected).then_some(()).ok_or(OpenError::Absent)
}

fn not_directory(named: Result<Stat, Errno>) -> OpenError {
    match named {
        Ok(stat) if kind_of(&stat) == Kind::Link => OpenError::Link,
        Ok(_) | Err(Errno::NOENT) => OpenError::Absent,
        Err(error) => io::Error::from(error).into(),
    }
}

fn open_failure(error: Errno) -> OpenError {
    match error {
        Errno::LOOP => OpenError::Link,
        error => io::Error::from(error).into(),
    }
}

fn check_name(name: &str) -> io::Result<()> {
    if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
        return Err(invalid_name());
    }
    Ok(())
}

fn invalid_name() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

fn private_mode(stat: &Stat) -> bool {
    let mode = Mode::from_raw_mode(stat.st_mode);
    stat.st_uid == sys::effective_user() && !mode.intersects(Mode::RWXG | Mode::RWXO)
}

fn kind_of(stat: &Stat) -> Kind {
    match FileType::from_raw_mode(stat.st_mode) {
        FileType::RegularFile => Kind::File,
        FileType::Directory => Kind::Directory,
        _ => Kind::Link,
    }
}

fn windows_ticks(seconds: i128, nanoseconds: i128) -> u64 {
    let ticks = (seconds + 11_644_473_600) * 10_000_000 + nanoseconds / 100;
    u64::try_from(ticks).unwrap_or_default()
}

fn write_time(stat: &Stat) -> u64 {
    let (seconds, nanoseconds) = written(stat);
    windows_ticks(seconds, nanoseconds)
}

fn written(stat: &Stat) -> (i128, i128) {
    (stat.st_mtime.into(), stat.st_mtime_nsec.into())
}

fn last_activity(written: u64, changed: u64, accessed: u64) -> u64 {
    if [written, changed, accessed].contains(&0) {
        return 0;
    }
    written.max(changed).max(accessed)
}

pub(crate) fn metadata_times(metadata: &Metadata) -> (u64, u64) {
    let written = windows_ticks(metadata.mtime().into(), metadata.mtime_nsec().into());
    let changed = windows_ticks(metadata.ctime().into(), metadata.ctime_nsec().into());
    let accessed = windows_ticks(metadata.atime().into(), metadata.atime_nsec().into());
    (written, last_activity(written, changed, accessed))
}

fn snapshot(stat: &Stat) -> FileId {
    let mut hasher = DefaultHasher::new();
    (
        stat.st_dev,
        stat.st_ctime,
        stat.st_ctime_nsec,
        stat.st_mtime,
        stat.st_mtime_nsec,
    )
        .hash(&mut hasher);
    FileId((u128::from(hasher.finish()) << 64) | u128::from(stat.st_ino))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    volume: u64,
    file: FileId,
}

impl Identity {
    fn of(stat: &Stat) -> Self {
        let volume = sys::volume(stat);
        Self {
            volume,
            file: FileId((u128::from(volume) << 64) | u128::from(stat.st_ino)),
        }
    }

    #[must_use]
    pub fn file(self) -> FileId {
        self.file
    }

    #[must_use]
    pub fn volume(self) -> u64 {
        self.volume
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(u128);

impl FileId {
    pub(crate) fn of_open_file(file: &File) -> io::Result<Self> {
        Ok(Identity::of(&fs::fstat(file)?).file)
    }

    pub(crate) fn still_at(self, path: &Path) -> io::Result<bool> {
        let named = fs::statat(fs::CWD, path, NO_FOLLOW)?;
        Ok(kind_of(&named) == Kind::File && Identity::of(&named).file == self)
    }

    pub fn bits(self) -> u128 {
        self.0
    }

    pub fn from_bits(bits: u128) -> Self {
        Self(bits)
    }
}

#[derive(Debug, Default)]
pub struct Buffer {
    _private: (),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'listing> {
    pub name: &'listing str,
    pub size: u64,
    pub last_write: u64,
    pub last_activity: u64,
    pub kind: Kind,
    pub id: FileId,
    pub snapshot: FileId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Shared,
    Pinned,
}

#[derive(Debug)]
pub enum OpenError {
    Absent,
    Link,
    Failed(io::Error),
}

impl OpenError {
    fn into_io(self) -> io::Error {
        match self {
            Self::Absent => io::ErrorKind::NotFound.into(),
            Self::Link => io::ErrorKind::InvalidData.into(),
            Self::Failed(error) => error,
        }
    }
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Self::Absent,
            _ => Self::Failed(error),
        }
    }
}

#[cfg(test)]
#[path = "unix_handle/checks.rs"]
mod checks;
