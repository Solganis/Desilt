//! Directories held by handle, so a path swapped for a link later cannot redirect what is listed.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::OwnedHandle;
use std::path::{Path, PathBuf};

use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
    NTCREATEFILE_CREATE_OPTIONS,
};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_FILES};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, SYNCHRONIZE,
};
use windows_sys::Win32::System::SystemServices::FILE_CS_FLAG_CASE_SENSITIVE_DIR;

mod listing;
mod sys;

pub(crate) use listing::last_activity;
pub use listing::{Buffer, Entry, Kind};
use sys::Part;
#[cfg(test)]
pub(crate) use sys::testing::handles;
pub(crate) use sys::{processes, user_of_the_process};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const LIST: FILE_ACCESS_RIGHTS = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const PASS_THROUGH: FILE_ACCESS_RIGHTS = FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const REMOVE: FILE_ACCESS_RIGHTS = DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const NAME_WORDS: usize = 160;

#[derive(Debug)]
pub struct Directory {
    handle: OwnedHandle,
}

impl Directory {
    /// `root` must be a real drive or share root, not a mapped drive that lands on a directory.
    pub fn open_root(root: &Path) -> io::Result<Self> {
        let invalid = io::Error::from(io::ErrorKind::InvalidInput);
        let wide: Vec<u16> = root.as_os_str().encode_wide().collect();
        if root.parent().is_some() || !root.has_root() || wide.contains(&0) {
            return Err(invalid);
        }
        let handle = sys::open_path(wide, LIST, SHARE_ALL)?;
        let root = Self { handle };
        let kind = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
        let is_real = sys::attributes(&root.handle)? & kind == FILE_ATTRIBUTE_DIRECTORY;
        let is_volume_root = root.path()?.parent().is_none();
        (is_real && is_volume_root).then_some(root).ok_or(invalid)
    }

    /// Opens a directory inside this one. A junction or symlink is refused, never followed.
    pub fn open_child(&self, name: &str, hold: Hold) -> Result<Self, OpenError> {
        let share = match hold {
            Hold::Shared => SHARE_ALL,
            Hold::Pinned => FILE_SHARE_READ | FILE_SHARE_WRITE,
        };
        let opened = match self.open_relative(name, LIST, share, FILE_DIRECTORY_FILE) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                self.open_relative(name, PASS_THROUGH, share, FILE_DIRECTORY_FILE)
            }
            opened => opened,
        };
        match opened {
            Ok(handle) if is_link(&handle).map_err(OpenError::Failed)? => Err(OpenError::Link),
            Ok(handle) => Ok(Self { handle }),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
                let other = self.open_relative(name, PASS_THROUGH, SHARE_ALL, 0);
                let names_a_link = other.is_ok_and(|handle| is_link(&handle).unwrap_or(true));
                Err(if names_a_link {
                    OpenError::Link
                } else {
                    OpenError::Absent
                })
            }
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn ensure_child(&self, name: &str) -> io::Result<Self> {
        check_name(name)?;
        let handle = sys::open_in(
            &self.handle,
            name,
            LIST,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_DIRECTORY_FILE,
            FILE_OPEN_IF,
        )?;
        if is_link(&handle)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let child = Self { handle };
        let actual = child.path()?;
        let expected = std::ffi::OsStr::new(name);
        let matches = actual.file_name().is_some_and(|long| {
            long == expected || (long.eq_ignore_ascii_case(expected) && !self.is_case_sensitive())
        });
        matches
            .then_some(child)
            .ok_or(io::ErrorKind::InvalidData.into())
    }

    pub fn record(&self, name: &str) -> io::Result<(File, FileId)> {
        self.open_record(name, PASS_THROUGH)
    }

    pub(crate) fn claim_record(&self, name: &str, expected: FileId) -> io::Result<(Claim, File)> {
        let (file, id) = self.open_record(name, REMOVE)?;
        if id != expected {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((Claim(file.try_clone()?), file))
    }

    fn open_record(&self, name: &str, access: FILE_ACCESS_RIGHTS) -> io::Result<(File, FileId)> {
        use windows_sys::Win32::Storage::FileSystem::FILE_READ_DATA;
        let handle = self.open_relative(
            name,
            access | FILE_READ_DATA,
            FILE_SHARE_READ,
            FILE_NON_DIRECTORY_FILE,
        )?;
        if is_link(&handle)? || !is_named(&handle, name)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let id = identity(&handle)?.file();
        Ok((File::from(handle), id))
    }

    /// Tells whether a file, directory or link of that name is inside this directory.
    pub fn contains(&self, name: &str) -> io::Result<bool> {
        match self.open_relative(name, PASS_THROUGH, SHARE_ALL, 0) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Opens the directory a listing of this one showed. Anything else under its name is absent,
    /// and so is the listed directory itself once it has another name.
    pub fn open_entry(&self, name: &str, listed: FileId, hold: Hold) -> Result<Self, OpenError> {
        let directory = self.open_child(name, hold)?;
        let is_listed = is_listed(&directory.handle, name, listed)?;
        is_listed.then_some(directory).ok_or(OpenError::Absent)
    }

    /// Holds the file a listing of this directory showed. A link is refused, never followed.
    /// Anything else under the name is absent, and so is the file once it has another name.
    pub fn claim_file(&self, name: &str, listed: FileId) -> Result<Claim, OpenError> {
        let handle = self.open_for_removal(name, FILE_NON_DIRECTORY_FILE, listed)?;
        Ok(Claim(File::from(handle)))
    }

    /// Removes the directory if it is `expected`, still has that name, is empty and is not a
    /// link. Tells whether it did. Another directory under the name counts as absent.
    pub fn remove_empty_directory(&self, name: &str, expected: FileId) -> Result<bool, OpenError> {
        let handle = self.open_for_removal(name, FILE_DIRECTORY_FILE, expected)?;
        let disposed = sys::dispose(&handle);
        let is_not_empty = |error: &io::Error| error.kind() == io::ErrorKind::DirectoryNotEmpty;
        if disposed.as_ref().is_err_and(is_not_empty) {
            return Ok(false);
        }
        disposed.map(|()| true).map_err(OpenError::Failed)
    }

    /// While the handle lives no other handle can rename what it names or open it for writing.
    fn open_for_removal(
        &self,
        name: &str,
        options: NTCREATEFILE_CREATE_OPTIONS,
        expected: FileId,
    ) -> Result<OwnedHandle, OpenError> {
        let handle = self.open_relative(name, REMOVE, FILE_SHARE_READ, options)?;
        if is_link(&handle).map_err(OpenError::Failed)? {
            return Err(OpenError::Link);
        }
        let is_expected = is_listed(&handle, name, expected)?;
        is_expected.then_some(handle).ok_or(OpenError::Absent)
    }
    /// Names that are not valid Unicode are left out, as are `.` and `..`.
    pub fn each_entry(&self, buffer: &mut Buffer, visit: impl FnMut(Entry<'_>)) -> io::Result<()> {
        self.each_entry_while(buffer, &|| true, visit).map(drop)
    }

    /// As `each_entry`, and asks `goes_on` before each part of the listing is read. `false` ends
    /// the listing there, and `Ok(false)` says it is not whole.
    pub fn each_entry_while(
        &self,
        buffer: &mut Buffer,
        goes_on: &dyn Fn() -> bool,
        mut visit: impl FnMut(Entry<'_>),
    ) -> io::Result<bool> {
        let (bytes, name) = buffer.parts()?;
        let finished = [ERROR_NO_MORE_FILES, ERROR_FILE_NOT_FOUND].map(u32::cast_signed);
        let mut part = Part::First;
        loop {
            if !goes_on() {
                return Ok(false);
            }
            if let Err(error) = sys::list(&self.handle, part, bytes) {
                let is_end = error
                    .raw_os_error()
                    .is_some_and(|code| finished.contains(&code));
                return if is_end { Ok(true) } else { Err(error) };
            }
            listing::parse(bytes, name, &mut visit)?;
            part = Part::Next;
        }
    }

    /// Also `true` when the file system cannot say, so that masks then match exactly.
    #[must_use]
    pub fn is_case_sensitive(&self) -> bool {
        !self
            .case_sensitivity()
            .is_ok_and(|is_sensitive| !is_sensitive)
    }

    pub(crate) fn case_sensitivity(&self) -> io::Result<bool> {
        Ok(sys::case_flags(&self.handle)? & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0)
    }

    pub fn identity(&self) -> io::Result<Identity> {
        identity(&self.handle)
    }

    /// The real path of the directory at this moment, in the `\\?\` form.
    pub fn path(&self) -> io::Result<PathBuf> {
        let mut buffer = vec![0_u16; 512];
        loop {
            let length = sys::final_path(&self.handle, &mut buffer)?;
            if let Some(path) = buffer.get(..length) {
                return Ok(PathBuf::from(OsString::from_wide(path)));
            }
            buffer.resize(length + 1, 0);
        }
    }

    fn open_relative(
        &self,
        name: &str,
        access: FILE_ACCESS_RIGHTS,
        share: u32,
        options: NTCREATEFILE_CREATE_OPTIONS,
    ) -> io::Result<OwnedHandle> {
        check_name(name)?;
        sys::open_in(&self.handle, name, access, share, options, FILE_OPEN)
    }
}

fn check_name(name: &str) -> io::Result<()> {
    if matches!(name, "" | "." | "..") || name.contains(['\\', '/', ':', '\0']) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

fn identity(handle: &OwnedHandle) -> io::Result<Identity> {
    let (volume, file) = sys::id(handle)?;
    Ok(Identity {
        volume,
        file: FileId(u128::from_le_bytes(file)),
    })
}

/// Whether the handle is to the listed object and that object still has the listed name.
fn is_listed(handle: &OwnedHandle, name: &str, listed: FileId) -> Result<bool, OpenError> {
    let identity = identity(handle).map_err(OpenError::Failed)?;
    let is_named = is_named(handle, name).map_err(OpenError::Failed)?;
    Ok(identity.file == listed && is_named)
}

/// Whether the long name the object has now is `name`, whichever spelling opened it.
fn is_named(handle: &OwnedHandle, name: &str) -> io::Result<bool> {
    let mut storage = vec![0_u32; NAME_WORDS];
    let is_short = |error: &io::Error| error.raw_os_error() == Some(ERROR_MORE_DATA.cast_signed());
    loop {
        let read = sys::name(handle, &mut storage);
        let is_filled = read.is_ok();
        read.or_else(|error| is_short(&error).then_some(()).ok_or(error))?;
        let bytes = storage.first().map_or(0, |&bytes| bytes as usize);
        if is_filled {
            let words = storage.iter().skip(1);
            let units = words.flat_map(|word| {
                let [first, second, third, fourth] = word.to_le_bytes();
                [[first, second], [third, fourth]].map(u16::from_le_bytes)
            });
            let path: Vec<u16> = units.take(bytes / 2).collect();
            let mut names = path.rsplit(|&unit| unit == u16::from(b'\\'));
            let last = names.next().unwrap_or_default();
            return Ok(name.encode_utf16().eq(last.iter().copied()));
        }
        storage.resize(bytes.div_ceil(4) + 2, 0);
    }
}

fn is_link(handle: &OwnedHandle) -> io::Result<bool> {
    Ok(sys::attributes(handle)? & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// A file held for removal. Until it is removed or dropped nobody else can rename it or write
/// to it, and its directory cannot become empty.
#[derive(Debug)]
pub struct Claim(File);

impl Claim {
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.0.metadata()
    }

    /// Keep the recovery record exclusive until the move finishes. Roll back by handle on failure.
    pub(crate) fn rename_with_record(
        self,
        parent: &Directory,
        destination: &str,
        record: &str,
        content: &[u8],
    ) -> io::Result<()> {
        use std::io::Write;
        use windows_sys::Win32::Foundation::GENERIC_WRITE;

        check_name(record)?;
        let mut out = File::from(sys::open_in(
            &parent.handle,
            record,
            GENERIC_WRITE | DELETE | SYNCHRONIZE,
            0,
            FILE_NON_DIRECTORY_FILE,
            FILE_CREATE,
        )?);
        let result = out
            .write_all(content)
            .and_then(|()| out.sync_data())
            .and_then(|()| self.rename(parent, destination));
        if result.is_err() {
            Self(out).remove()?;
        }
        result
    }

    pub(crate) fn rename(self, parent: &Directory, destination: &str) -> io::Result<()> {
        check_name(destination)?;
        let wide: Vec<_> = destination.encode_utf16().collect();
        sys::rename(&OwnedHandle::from(self.0), &parent.handle, &wide)
    }

    pub fn remove(self) -> io::Result<()> {
        sys::dispose(&OwnedHandle::from(self.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// Other programs keep every right over the directory.
    Shared,
    /// Nobody can rename or delete the directory until the handle is dropped. Opening fails
    /// while another handle could.
    Pinned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    volume: u64,
    file: FileId,
}

impl Identity {
    #[must_use]
    pub fn file(self) -> FileId {
        self.file
    }

    /// The serial number of the volume, which a file id is unique on.
    #[must_use]
    pub fn volume(self) -> u64 {
        self.volume
    }
}

/// Tells one file or directory of a volume from every other, whatever names lead to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(u128);

impl FileId {
    pub fn bits(self) -> u128 {
        self.0
    }

    pub fn from_bits(bits: u128) -> Self {
        Self(bits)
    }
}

#[derive(Debug)]
pub enum OpenError {
    Absent,
    Link,
    Failed(io::Error),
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
mod tests {
    use std::any::Any;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    use rstest::rstest;
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_APPEND_DATA, FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
    };

    use super::*;
    use crate::testing::{Tree, deleter, entries, missing_drive, open, set_short_name, short_name};

    fn identity_of(directory: &Directory, name: &str) -> FileId {
        let child = directory.open_child(name, Hold::Shared).unwrap();
        child.identity().unwrap().file()
    }

    /// The id the listing gives the name, or an id that fits nothing when the name is not listed.
    fn listed(directory: &Directory, name: &str) -> FileId {
        let entries = entries(directory);
        let entry = entries
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name));
        entry.map_or(FileId(u128::MAX), |entry| entry.id)
    }

    fn remove_named(directory: &Directory, name: &str) -> Result<(), OpenError> {
        let claim = directory.claim_file(name, listed(directory, name))?;
        claim.remove().map_err(OpenError::Failed)
    }

    fn names(directory: &Directory) -> Vec<String> {
        let entries = entries(directory).into_iter();
        let mut names: Vec<String> = entries.map(|entry| entry.name).collect();
        names.sort();
        names
    }

    fn failure_code<T>(result: Result<T, OpenError>) -> Option<i32> {
        match result {
            Err(OpenError::Failed(error)) => error.raw_os_error(),
            _ => None,
        }
    }

    #[test]
    fn root_is_opened_and_knows_its_path() {
        let tree = Tree::new();
        let root = tree.root.ancestors().last().unwrap();

        let directory = Directory::open_root(root).unwrap();

        assert_eq!(directory.path().unwrap(), fs::canonicalize(root).unwrap());
        assert!(!directory.is_case_sensitive());
    }

    #[rstest]
    #[case::not_a_root(r"C:\Windows", io::ErrorKind::InvalidInput)]
    #[case::relative("Windows", io::ErrorKind::InvalidInput)]
    #[case::drive_without_separator("C:", io::ErrorKind::InvalidInput)]
    #[case::nul_inside("C:\0\\", io::ErrorKind::InvalidInput)]
    fn root_that_is_not_an_existing_volume_root_is_refused(
        #[case] root: &str,
        #[case] expected: io::ErrorKind,
    ) {
        let error = Directory::open_root(Path::new(root)).unwrap_err();

        assert_eq!(error.kind(), expected, "{error}");
    }

    #[test]
    fn root_of_a_drive_that_does_not_exist_is_not_found() {
        let error = Directory::open_root(&missing_drive()).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn drive_mapped_onto_a_directory_is_not_accepted_as_a_root() {
        let tree = Tree::new();
        tree.file(r"Jump\Cache\junk.tmp", 1);
        let mapped = tree.map_drive(r"Jump\Cache");

        assert!(mapped.root.join("junk.tmp").is_file());
        let error = Directory::open_root(&mapped.root).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn child_that_is_a_file_symlink_is_a_link_not_an_absence() {
        let tree = Tree::new();
        tree.directory("Target");
        tree.file("target.txt", 1);
        std::os::windows::fs::symlink_file(tree.path("target.txt"), tree.path("to-file")).unwrap();
        std::os::windows::fs::symlink_file(tree.path("Target"), tree.path("to-directory")).unwrap();
        std::os::windows::fs::symlink_dir(tree.path("Target"), tree.path("directory-link"))
            .unwrap();
        let root = tree.open("");

        assert!(matches!(
            root.open_child("to-file", Hold::Shared),
            Err(OpenError::Link)
        ));
        assert!(matches!(
            root.open_child("to-directory", Hold::Shared),
            Err(OpenError::Link)
        ));
        assert!(matches!(
            root.open_child("directory-link", Hold::Shared),
            Err(OpenError::Link)
        ));
        assert!(matches!(
            root.open_child("target.txt", Hold::Shared),
            Err(OpenError::Absent)
        ));
    }

    #[test]
    fn child_directory_is_opened_by_name_whatever_the_letter_case() {
        let tree = Tree::new();
        let cache = tree.directory(r"Vendor\Cache");
        tree.file(r"Vendor\Cache\a.tmp", 1);
        let vendor = tree.open("Vendor");

        let child = vendor.open_child("CACHE", Hold::Shared).unwrap();

        assert_eq!(child.path().unwrap(), fs::canonicalize(cache).unwrap());
        assert_eq!(names(&child), ["a.tmp"]);
    }

    #[test]
    fn child_that_is_missing_or_a_file_is_absent() {
        let tree = Tree::new();
        tree.file("file.txt", 1);
        let root = tree.open("");

        assert!(matches!(
            root.open_child("Missing", Hold::Shared),
            Err(OpenError::Absent)
        ));
        assert!(matches!(
            root.open_child("file.txt", Hold::Shared),
            Err(OpenError::Absent)
        ));
    }

    #[test]
    fn child_that_is_a_junction_is_refused() {
        let tree = Tree::new();
        tree.file(r"Documents\precious.tmp", 1);
        tree.junction("Link", &tree.path("Documents"));
        let root = tree.open("");

        assert!(tree.path(r"Link\precious.tmp").is_file());
        assert!(matches!(
            root.open_child("Link", Hold::Shared),
            Err(OpenError::Link)
        ));
    }

    #[rstest]
    #[case::empty("")]
    #[case::this_directory(".")]
    #[case::parent("..")]
    #[case::two_levels(r"Vendor\Cache")]
    #[case::two_levels_with_a_forward_slash("Vendor/Cache")]
    #[case::stream("Vendor:stream")]
    #[case::nul("Ven\0dor")]
    fn child_name_that_is_not_one_plain_name_is_refused(#[case] name: &str) {
        let tree = Tree::new();
        tree.directory(r"Vendor\Cache");
        let root = tree.open("");

        let Err(OpenError::Failed(error)) = root.open_child(name, Hold::Shared) else {
            panic!("`{name}` was not refused");
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            root.contains(name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn child_name_too_long_for_the_system_call_is_refused() {
        let tree = Tree::new();
        let root = tree.open("");

        let result = root.open_child(&"a".repeat(40_000), Hold::Shared);

        assert!(
            matches!(result, Err(OpenError::Failed(error)) if error.kind() == io::ErrorKind::InvalidInput)
        );
    }

    #[test]
    fn contains_sees_files_directories_and_links() {
        let tree = Tree::new();
        tree.file("file.txt", 1);
        tree.directory("Folder");
        tree.junction("Link", &tree.path("Folder"));
        let root = tree.open("");

        assert!(root.contains("file.txt").unwrap());
        assert!(root.contains("FOLDER").unwrap());
        assert!(root.contains("Link").unwrap());
        assert!(!root.contains("Missing").unwrap());
    }

    #[test]
    fn entries_tell_files_directories_and_links_apart_and_carry_sizes() {
        let tree = Tree::new();
        tree.file("big.bin", 5000);
        tree.file("empty.bin", 0);
        tree.directory("Folder");
        tree.junction("Link", &tree.path("Folder"));
        let root = tree.open("");

        let mut entries = entries(&root);
        entries.sort_by(|left, right| left.name.cmp(&right.name));

        let summary: Vec<(&str, u64, Kind)> = entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.size, entry.kind))
            .collect();
        let expected = [
            ("Folder", 0, Kind::Directory),
            ("Link", 0, Kind::Link),
            ("big.bin", 5000, Kind::File),
            ("empty.bin", 0, Kind::File),
        ];
        assert_eq!(summary, expected);
    }

    #[test]
    fn entries_of_an_empty_directory_are_none_and_listing_can_be_repeated() {
        let tree = Tree::new();
        tree.directory("Empty");
        tree.file(r"Full\a.tmp", 1);
        let mut buffer = Buffer::default();

        let mut seen = Vec::new();
        let full = tree.open("Full");

        let mut seen_after = Vec::new();
        for directory in [&tree.open("Empty"), &full, &full] {
            let visit = |entry: Entry<'_>| seen.push(entry.name.to_owned());
            directory.each_entry(&mut buffer, visit).unwrap();
            seen_after.push(seen.len());
        }

        assert_eq!(seen_after, [0, 1, 2]);
        assert_eq!(seen, ["a.tmp", "a.tmp"]);
    }

    #[test]
    fn buffer_takes_its_memory_at_the_first_listing() {
        let tree = Tree::new();
        tree.file("a.tmp", 1);
        let mut buffer = Buffer::default();
        let capacity_at_first = buffer.capacity();
        let mut listed = 0;

        let root = tree.open("");
        root.each_entry(&mut buffer, |_| listed += 1).unwrap();

        assert_eq!((capacity_at_first, listed), (0, 1));
        assert!(buffer.capacity() >= listing::BUFFER_SIZE);
    }

    #[test]
    fn listing_into_bytes_that_do_not_start_at_a_multiple_of_eight_is_refused() {
        let tree = Tree::new();
        tree.file("a.tmp", 1);
        let root = tree.open("");
        let mut bytes = [0_u8; 512];
        let aligned = bytes.as_ptr().align_offset(8);

        let off_by_one = sys::list(&root.handle, Part::First, &mut bytes[aligned + 1..]);
        let at_eight = sys::list(&root.handle, Part::First, &mut bytes[aligned..]);

        let refused = off_by_one.unwrap_err().kind();
        assert_eq!(refused, io::ErrorKind::InvalidInput);
        at_eight.unwrap();
    }

    #[test]
    fn entries_that_do_not_fit_one_buffer_are_all_returned() {
        let tree = Tree::new();
        let expected: Vec<String> = (0..400)
            .map(|index| format!("{index:03}-{}.tmp", "n".repeat(190)))
            .collect();
        for name in &expected {
            tree.file(&format!(r"Many\{name}"), 0);
        }

        assert_eq!(names(&tree.open("Many")), expected);
    }

    #[test]
    fn entry_whose_name_is_not_valid_unicode_is_left_out() {
        let tree = Tree::new();
        tree.file("ordinary.tmp", 1);
        fs::write(tree.root.join(OsString::from_wide(&[0xD800, 0x61])), b"x").unwrap();

        assert_eq!(names(&tree.open("")), ["ordinary.tmp"]);
    }

    #[test]
    fn directory_swapped_for_a_junction_after_it_was_listed_is_refused() {
        let tree = Tree::new();
        tree.file(r"Cache\Deep\junk.tmp", 1);
        tree.file(r"Documents\precious.tmp", 1);
        let cache = tree.open("Cache");
        let listed = entries(&cache);
        assert_eq!(listed[0].kind, Kind::Directory);

        fs::rename(tree.path(r"Cache\Deep"), tree.path(r"Cache\Moved")).unwrap();
        tree.junction(r"Cache\Deep", &tree.path("Documents"));

        assert!(matches!(
            cache.open_child(&listed[0].name, Hold::Shared),
            Err(OpenError::Link)
        ));
    }

    #[test]
    fn move_and_record_stay_in_the_open_destination_when_a_junction_takes_its_name() {
        let tree = Tree::new();
        tree.file(r"Cache\entry", 2);
        let source = tree.open("Cache");
        tree.directory("Vault");
        let destination = tree.open("Vault");
        let other = tree.directory("Other");
        fs::rename(tree.path("Vault"), tree.path("Moved")).unwrap();
        tree.junction("Vault", &other);

        source
            .claim_file("entry", listed(&source, "entry"))
            .unwrap()
            .rename_with_record(&destination, "1.held", "1.info", b"record")
            .unwrap();

        assert_eq!(fs::read(tree.path(r"Moved\1.info")).unwrap(), b"record");
        assert_eq!(fs::metadata(tree.path(r"Moved\1.held")).unwrap().len(), 2);
        assert_eq!(fs::read_dir(other).unwrap().count(), 0);
    }

    #[test]
    fn open_directory_keeps_listing_itself_after_a_junction_takes_its_name() {
        let tree = Tree::new();
        tree.file(r"Cache\Deep\junk.tmp", 1);
        tree.file(r"Documents\precious.tmp", 1);
        let deep = tree.open(r"Cache\Deep");

        fs::rename(tree.path(r"Cache\Deep"), tree.path(r"Cache\Moved")).unwrap();
        tree.junction(r"Cache\Deep", &tree.path("Documents"));

        assert!(tree.path(r"Cache\Deep\precious.tmp").is_file());
        assert_eq!(names(&deep), ["junk.tmp"]);
        assert_eq!(
            deep.path().unwrap(),
            fs::canonicalize(tree.path(r"Cache\Moved")).unwrap()
        );
    }

    #[rstest]
    fn ancestor_cannot_be_renamed_through_an_earlier_handle_while_anything_below_it_is_open(
        #[values(0, FILE_RENAME_POSIX_SEMANTICS)] flags: u32,
        #[values("directory", "pinned directory", "file", "removal handle")] descendant: &str,
    ) {
        let tree = Tree::new();
        let cache = tree.directory("Cache");
        let junk = tree.file(r"Cache\Deep\junk.tmp", 1);
        let ancestor = deleter(&cache);
        let junk_id = listed(&tree.open(r"Cache\Deep"), "junk.tmp");
        let held: Box<dyn Any> = match descendant {
            "directory" => Box::new(tree.open(r"Cache\Deep")),
            "pinned directory" => {
                Box::new(tree.open("Cache").open_child("Deep", Hold::Pinned).unwrap())
            }
            "file" => Box::new(fs::File::open(&junk).unwrap()),
            _ => {
                let removal = tree.open(r"Cache\Deep").open_for_removal(
                    "junk.tmp",
                    FILE_NON_DIRECTORY_FILE,
                    junk_id,
                );
                Box::new(removal.unwrap())
            }
        };

        let while_held = sys::testing::rename(&ancestor, &tree.path("Moved"), flags);

        assert_eq!(while_held.unwrap_err().raw_os_error(), Some(5));
        assert!(junk.is_file());
        drop(held);
        sys::testing::rename(&ancestor, &tree.path("Moved"), flags).unwrap();
        assert!(tree.path(r"Moved\Deep\junk.tmp").is_file());
    }

    #[test]
    fn remove_file_deletes_exactly_the_named_file() {
        let tree = Tree::new();
        let doomed = tree.file(r"Cache\doomed.tmp", 10);
        let kept = tree.file(r"Cache\kept.tmp", 10);
        let read_only = tree.file(r"Cache\read-only.tmp", 10);
        let mut permissions = fs::metadata(&read_only).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&read_only, permissions).unwrap();
        let cache = tree.open("Cache");

        let another_spelling = remove_named(&cache, "DOOMED.tmp");
        remove_named(&cache, "doomed.tmp").unwrap();
        remove_named(&cache, "read-only.tmp").unwrap();

        assert!(matches!(another_spelling, Err(OpenError::Absent)));
        assert!(!doomed.exists());
        assert!(!read_only.exists());
        assert_eq!(fs::read(kept).unwrap(), vec![b'x'; 10]);
        assert_eq!(names(&cache), ["kept.tmp"]);
    }

    #[test]
    fn remove_file_refuses_what_is_not_an_ordinary_file_of_that_name() {
        let tree = Tree::new();
        tree.file(r"Documents\precious.tmp", 1);
        tree.file("target.txt", 1);
        tree.directory(r"Cache\Folder");
        tree.junction(r"Cache\Junction", &tree.path("Documents"));
        std::os::windows::fs::symlink_file(tree.path("target.txt"), tree.path(r"Cache\link.tmp"))
            .unwrap();
        let cache = tree.open("Cache");

        assert!(matches!(
            remove_named(&cache, "missing.tmp"),
            Err(OpenError::Absent)
        ));
        assert!(matches!(
            remove_named(&cache, "link.tmp"),
            Err(OpenError::Link)
        ));
        assert!(matches!(
            remove_named(&cache, "Folder"),
            Err(OpenError::Failed(_))
        ));
        assert!(matches!(
            remove_named(&cache, "Junction"),
            Err(OpenError::Failed(_))
        ));
        assert!(matches!(
            remove_named(&cache, r"Folder\x"),
            Err(OpenError::Failed(_))
        ));
        assert_eq!(names(&cache), ["Folder", "Junction", "link.tmp"]);
        assert!(tree.path(r"Documents\precious.tmp").is_file());
        assert!(tree.path("target.txt").is_file());
    }

    #[test]
    fn remove_file_takes_one_hard_link_name_and_leaves_the_other() {
        let tree = Tree::new();
        let original = tree.file(r"Documents\precious.tmp", 7);
        tree.directory("Cache");
        fs::hard_link(&original, tree.path(r"Cache\alias.tmp")).unwrap();

        remove_named(&tree.open("Cache"), "alias.tmp").unwrap();

        assert!(!tree.path(r"Cache\alias.tmp").exists());
        assert_eq!(fs::read(original).unwrap(), vec![b'x'; 7]);
    }

    #[test]
    fn remove_file_fails_on_a_file_another_program_holds_without_sharing_deletion() {
        let tree = Tree::new();
        let busy = tree.file(r"Cache\busy.tmp", 3);
        let shared = tree.file(r"Cache\shared.tmp", 3);
        let written = tree.file(r"Cache\written.tmp", 3);
        let mut options = fs::OpenOptions::new();
        let held = options.read(true).share_mode(FILE_SHARE_READ).open(&busy);
        let held = held.unwrap();
        let writer = fs::OpenOptions::new().append(true).open(&written).unwrap();
        let reader = fs::File::open(&shared).unwrap();
        let cache = tree.open("Cache");

        for name in ["busy.tmp", "written.tmp"] {
            assert_eq!(failure_code(remove_named(&cache, name)), Some(32), "{name}");
        }
        assert_eq!(failure_code(remove_named(&cache, "shared.tmp")), None);
        drop((held, writer, reader));
        assert_eq!(fs::read(busy).unwrap(), vec![b'x'; 3]);
        assert_eq!(fs::read(written).unwrap(), vec![b'x'; 3]);
        assert!(!shared.exists());
    }

    #[test]
    fn no_new_handle_can_rename_or_write_a_file_while_its_removal_handle_is_open() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\junk.tmp", 3);
        let cache = tree.open("Cache");
        let junk_id = listed(&cache, "junk.tmp");
        let open_with = |access: u32| fs::OpenOptions::new().access_mode(access).open(&junk);
        let guarded = [DELETE, FILE_WRITE_DATA, FILE_APPEND_DATA];

        let removal = cache
            .open_for_removal("junk.tmp", FILE_NON_DIRECTORY_FILE, junk_id)
            .unwrap();
        let while_held = guarded.map(|access| open_with(access).map(drop));
        let renamed = fs::rename(&junk, tree.path(r"Cache\keep.txt"));
        let read = fs::read(&junk);
        let attributes_only = open_with(FILE_WRITE_ATTRIBUTES).map(drop);
        drop(removal);
        let afterwards = guarded.map(|access| open_with(access).is_ok());

        for refused in while_held {
            assert_eq!(refused.unwrap_err().raw_os_error(), Some(32));
        }
        assert_eq!(renamed.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(read.unwrap(), vec![b'x'; 3]);
        assert!(attributes_only.is_ok());
        assert_eq!(afterwards, [true; 3]);
    }

    #[test]
    fn renamed_file_no_longer_answers_to_its_old_name_or_its_old_short_name() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\junk file.tmp", 1);
        let kept = tree.path(r"Cache\kept database.db");
        let cache = tree.open("Cache");
        let junk_id = listed(&cache, "junk file.tmp");
        let old_alias = short_name(&junk);
        assert_ne!(old_alias, "junk file.tmp");

        fs::rename(&junk, &kept).unwrap();
        let by_old_name = cache.claim_file("junk file.tmp", junk_id).map(drop);
        let by_old_alias = cache.claim_file(&old_alias, junk_id).map(drop);

        assert_ne!(short_name(&kept), old_alias);
        assert!(matches!(by_old_name, Err(OpenError::Absent)));
        assert!(matches!(by_old_alias, Err(OpenError::Absent)));
        assert_eq!(fs::read(kept).unwrap(), vec![b'x'; 1]);
    }
    #[rstest]
    #[case::plain(FILE_RENAME_REPLACE_IF_EXISTS, 5)]
    #[case::posix(FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS, 32)]
    fn another_file_cannot_take_the_name_of_a_file_whose_removal_handle_is_open(
        #[case] flags: u32,
        #[case] code: i32,
    ) {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\junk.tmp", 3);
        let other = tree.file(r"Cache\other.tmp", 5);
        let cache = tree.open("Cache");
        let junk_id = listed(&cache, "junk.tmp");
        let mover = deleter(&other);

        let removal = cache
            .open_for_removal("junk.tmp", FILE_NON_DIRECTORY_FILE, junk_id)
            .unwrap();
        let replaced = sys::testing::rename(&mover, &junk, flags);
        sys::dispose(&removal).unwrap();
        drop((removal, mover));

        assert_eq!(replaced.unwrap_err().raw_os_error(), Some(code));
        assert_eq!(names(&cache), ["other.tmp"]);
        assert_eq!(fs::read(other).unwrap(), vec![b'x'; 5]);
    }

    #[test]
    fn listed_id_is_the_id_of_what_the_name_opens() {
        let tree = Tree::new();
        tree.file(r"Cache\junk.tmp", 1);
        tree.directory(r"Cache\Deep");
        let cache = tree.open("Cache");

        let deep = cache.open_entry("Deep", listed(&cache, "Deep"), Hold::Pinned);
        let another_spelling = cache.open_entry("deep", listed(&cache, "Deep"), Hold::Shared);

        assert!(matches!(another_spelling, Err(OpenError::Absent)));
        assert_eq!(listed(&cache, "Deep"), identity_of(&cache, "Deep"));
        assert_ne!(listed(&cache, "Deep"), listed(&cache, "junk.tmp"));
        assert_eq!(names(&deep.unwrap()), Vec::<String>::new());
    }

    #[test]
    fn open_entry_takes_another_directory_under_the_listed_name_for_absent() {
        let tree = Tree::new();
        let listed_path = tree.directory(r"Cache\Listed");
        tree.file(r"Cache\Local Extension Settings\vault.ldb", 1);
        let cache = tree.open("Cache");
        let listed_id = listed(&cache, "Listed");
        let alias = short_name(&tree.path(r"Cache\Local Extension Settings"));
        assert_ne!(alias, "Local Extension Settings");

        fs::rename(&listed_path, tree.path(r"Cache\Moved")).unwrap();
        fs::create_dir(&listed_path).unwrap();
        let replaced = cache.open_entry("Listed", listed_id, Hold::Shared);
        let through_an_alias = cache.open_entry(&alias, listed_id, Hold::Shared);
        let moved = cache.open_entry("Moved", listed_id, Hold::Shared);

        assert!(matches!(replaced, Err(OpenError::Absent)));
        assert!(matches!(through_an_alias, Err(OpenError::Absent)));
        assert_eq!(names(&moved.unwrap()), Vec::<String>::new());
    }

    #[test]
    fn remove_file_takes_another_file_under_the_listed_name_for_absent() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\junk.tmp", 1);
        let kept = tree.file(r"Cache\kept database.db", 2);
        let cache = tree.open("Cache");
        let junk_id = listed(&cache, "junk.tmp");
        let alias = short_name(&kept);
        assert_ne!(alias, "kept database.db");

        fs::remove_file(&junk).unwrap();
        fs::write(&junk, "new").unwrap();
        let replaced = cache.claim_file("junk.tmp", junk_id).map(drop);
        let through_an_alias = cache.claim_file(&alias, junk_id).map(drop);

        assert!(matches!(replaced, Err(OpenError::Absent)));
        assert!(matches!(through_an_alias, Err(OpenError::Absent)));
        assert_eq!(fs::read(junk).unwrap(), b"new");
        assert_eq!(fs::read(kept).unwrap(), vec![b'x'; 2]);
    }

    #[test]
    fn removal_and_pinning_fail_while_another_handle_could_rename_the_same_thing() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\junk.tmp", 3);
        let kept = tree.directory(r"Cache\Kept");
        let cache = tree.open("Cache");
        let holders = (deleter(&junk), deleter(&kept));

        let removed = remove_named(&cache, "junk.tmp");
        let pinned = cache.open_child("Kept", Hold::Pinned);
        let shared = cache.open_child("Kept", Hold::Shared);

        assert_eq!(failure_code(removed), Some(32));
        assert_eq!(failure_code(pinned), Some(32));
        assert!(shared.is_ok());
        drop(holders);
        assert_eq!(fs::read(junk).unwrap(), vec![b'x'; 3]);
        assert!(cache.open_child("Kept", Hold::Pinned).is_ok());
    }

    #[test]
    fn pinned_directory_cannot_be_renamed_or_removed_until_it_is_dropped() {
        let tree = Tree::new();
        let kept = tree.directory(r"Cache\Kept");
        let moved = tree.path(r"Cache\OldKept");
        let cache = tree.open("Cache");

        let pinned = cache.open_child("Kept", Hold::Pinned).unwrap();
        let renamed = fs::rename(&kept, &moved);
        let removed = fs::remove_dir(&kept);
        let kept_id = pinned.identity().unwrap().file();
        let removed_by_handle = cache.remove_empty_directory("Kept", kept_id);

        assert_eq!(renamed.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(removed.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(failure_code(removed_by_handle), Some(32));
        assert_eq!(names(&pinned), Vec::<String>::new());
        drop(pinned);
        fs::rename(&kept, &moved).unwrap();
        fs::remove_dir(&moved).unwrap();
    }

    #[test]
    fn shared_directory_can_be_renamed_while_its_handle_is_held() {
        let tree = Tree::new();
        let kept = tree.directory(r"Cache\Kept");

        let shared = tree.open("Cache").open_child("Kept", Hold::Shared).unwrap();
        fs::rename(&kept, tree.path(r"Cache\OldKept")).unwrap();

        assert_eq!(names(&shared), Vec::<String>::new());
    }

    #[test]
    fn file_swapped_for_a_link_after_it_was_listed_is_not_removed() {
        let tree = Tree::new();
        tree.file(r"Cache\junk.tmp", 1);
        let precious = tree.file(r"Documents\precious.tmp", 9);
        let cache = tree.open("Cache");
        let listed = entries(&cache);
        assert_eq!(listed[0].kind, Kind::File);

        fs::remove_file(tree.path(r"Cache\junk.tmp")).unwrap();
        std::os::windows::fs::symlink_file(&precious, tree.path(r"Cache\junk.tmp")).unwrap();

        assert!(matches!(
            cache.claim_file(&listed[0].name, listed[0].id).map(drop),
            Err(OpenError::Link)
        ));
        assert_eq!(fs::read(precious).unwrap(), vec![b'x'; 9]);
    }

    #[test]
    fn remove_empty_directory_removes_only_an_empty_real_directory() {
        let tree = Tree::new();
        tree.directory(r"Cache\Empty");
        tree.file(r"Cache\Full\kept.tmp", 1);
        tree.file(r"Cache\file.tmp", 1);
        tree.file(r"Documents\precious.tmp", 1);
        tree.junction(r"Cache\Junction", &tree.path("Documents"));
        let cache = tree.open("Cache");
        let empty = identity_of(&cache, "Empty");
        let full = identity_of(&cache, "Full");

        assert!(matches!(
            cache.remove_empty_directory("EMPTY", empty),
            Err(OpenError::Absent)
        ));
        assert!(matches!(
            cache.remove_empty_directory("Empty", empty),
            Ok(true)
        ));
        assert!(matches!(
            cache.remove_empty_directory("Full", full),
            Ok(false)
        ));
        assert!(matches!(
            cache.remove_empty_directory("Junction", full),
            Err(OpenError::Link)
        ));
        assert!(matches!(
            cache.remove_empty_directory("file.tmp", full),
            Err(OpenError::Absent)
        ));
        assert!(matches!(
            cache.remove_empty_directory("Missing", full),
            Err(OpenError::Absent)
        ));
        assert_eq!(names(&cache), ["Full", "Junction", "file.tmp"]);
        assert!(tree.path(r"Documents\precious.tmp").is_file());
    }

    #[test]
    fn remove_empty_directory_leaves_another_directory_that_took_the_name() {
        let tree = Tree::new();
        let examined = tree.directory(r"Cache\Empty");
        let cache = tree.open("Cache");
        let identity = identity_of(&cache, "Empty");

        fs::rename(&examined, tree.path(r"Cache\Moved")).unwrap();
        fs::create_dir(&examined).unwrap();
        let removed = cache.remove_empty_directory("Empty", identity);

        assert!(matches!(removed, Err(OpenError::Absent)));
        assert_eq!(names(&cache), ["Empty", "Moved"]);
        assert!(matches!(
            cache.remove_empty_directory("Moved", identity),
            Ok(true)
        ));
    }

    #[test]
    fn remove_empty_directory_fails_on_a_directory_another_program_holds_exclusively() {
        let tree = Tree::new();
        let held_path = tree.directory(r"Cache\Held");
        let cache = tree.open("Cache");
        let identity = identity_of(&cache, "Held");
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&held_path)
            .unwrap();

        let result = cache.remove_empty_directory("Held", identity);

        assert_eq!(failure_code(result), Some(32));
        drop(held);
        assert!(held_path.is_dir());
    }

    #[test]
    fn case_sensitive_directory_is_recognised_and_looked_up_exactly() {
        let tree = Tree::new();
        tree.directory("Sensitive");
        tree.make_case_sensitive("Sensitive");
        tree.directory(r"Sensitive\Cache");
        tree.directory(r"Sensitive\CACHE");
        let sensitive = tree.open("Sensitive");

        assert!(sensitive.is_case_sensitive());
        assert!(!tree.open("").is_case_sensitive());
        assert_eq!(names(&sensitive), ["CACHE", "Cache"]);
        assert!(sensitive.open_child("Cache", Hold::Shared).is_ok());
        assert!(matches!(
            sensitive.open_child("cache", Hold::Shared),
            Err(OpenError::Absent)
        ));
    }

    #[test]
    fn identity_is_the_same_for_one_directory_and_differs_between_two() {
        let tree = Tree::new();
        tree.directory("First");
        tree.directory("Second");

        let first = tree.open("First").identity().unwrap();

        assert_eq!(tree.open("FIRST").identity().unwrap(), first);
        assert_ne!(tree.open("Second").identity().unwrap(), first);
    }

    #[test]
    fn name_at_the_end_of_a_path_longer_than_the_first_buffer_is_compared_whole() {
        let tree = Tree::new();
        let relative = vec!["d".repeat(100); 8].join("\\");
        let deep = open(&tree.directory(&relative));
        let parent = open(&tree.directory(&vec!["d".repeat(100); 7].join("\\")));
        let name = "d".repeat(100);

        let opened = parent.open_entry(&name, listed(&parent, &name), Hold::Shared);

        assert!(deep.path().unwrap().as_os_str().len() > NAME_WORDS * 2);
        assert!(opened.is_ok());
    }

    #[test]
    fn renamed_file_that_got_its_old_name_as_a_short_name_is_absent_under_the_old_name() {
        let tree = Tree::new();
        let old = tree.file(r"Cache\junk.tmp", 1);
        let new = tree.path(r"Cache\kept settings.db");
        let cache = tree.open("Cache");
        let id = listed(&cache, "junk.tmp");

        fs::rename(&old, &new).unwrap();
        set_short_name(&new, "JUNK.TMP");
        let still_opens = cache.contains("junk.tmp").unwrap();
        let by_old_name = cache.claim_file("junk.tmp", id).map(drop);
        let by_new_name = cache.claim_file("kept settings.db", id).map(drop);

        assert!(still_opens);
        assert!(matches!(by_old_name, Err(OpenError::Absent)));
        assert!(by_new_name.is_ok());
        assert_eq!(names(&cache), ["kept settings.db"]);
    }

    #[test]
    fn renamed_directory_that_got_its_old_name_as_a_short_name_is_absent_under_the_old_name() {
        let tree = Tree::new();
        tree.file(r"Cache\Ordinary\vault.ldb", 1);
        let new = tree.path(r"Cache\Local Extension Settings");
        let cache = tree.open("Cache");
        let id = listed(&cache, "Ordinary");

        fs::rename(tree.path(r"Cache\Ordinary"), &new).unwrap();
        set_short_name(&new, "ORDINARY");
        let still_opens = cache.contains("Ordinary").unwrap();
        let holds = [Hold::Shared, Hold::Pinned];
        let entered = holds.map(|hold| cache.open_entry("Ordinary", id, hold));
        let removed = cache.remove_empty_directory("Ordinary", id);
        let by_new_name = cache.open_entry("Local Extension Settings", id, Hold::Pinned);

        assert!(still_opens);
        for entered in entered {
            assert!(matches!(entered, Err(OpenError::Absent)));
        }
        assert!(matches!(removed, Err(OpenError::Absent)));
        assert_eq!(names(&by_new_name.unwrap()), ["vault.ldb"]);
    }
    #[test]
    fn only_an_empty_directory_can_become_case_sensitive_and_a_pin_does_not_stop_it() {
        let tree = Tree::new();
        tree.file(r"Populated\a.tmp", 1);
        tree.directory("Empty");
        let root = open(&tree.root);
        let populated = root.open_child("Populated", Hold::Pinned).unwrap();
        let empty = root.open_child("Empty", Hold::Pinned).unwrap();

        let populated_switched = tree.try_make_case_sensitive("Populated");
        let empty_switched = tree.try_make_case_sensitive("Empty");

        assert!(!populated_switched);
        assert!(!populated.is_case_sensitive());
        assert!(empty_switched);
        assert!(empty.is_case_sensitive());
    }

    #[test]
    fn path_longer_than_the_first_buffer_is_returned_whole() {
        let tree = Tree::new();
        let relative = vec!["d".repeat(100); 6].join("\\");
        let deep = tree.directory(&relative);

        let path = open(&deep).path().unwrap();

        assert!(path.as_os_str().len() > 512);
        assert_eq!(path, fs::canonicalize(deep).unwrap());
    }

    #[test]
    fn listing_that_is_told_to_end_ends_before_its_next_part_as_interrupted() {
        let tree = Tree::new();
        tree.file(r"Cache\a.tmp", 1);
        tree.file(r"Cache\b.tmp", 1);
        let cache = tree.open("Cache");
        let seen = std::cell::RefCell::new(Vec::new());
        let note = |entry: Entry<'_>| seen.borrow_mut().push(entry.name.to_owned());
        let asked = std::cell::Cell::new(0);
        let only_once = || asked.replace(asked.get() + 1) == 0;

        let ended_at_once = cache.each_entry_while(&mut Buffer::default(), &|| false, note);
        let seen_at_once = seen.borrow().len();
        let ended_after_a_part = cache.each_entry_while(&mut Buffer::default(), &only_once, note);

        let whole = cache.each_entry_while(&mut Buffer::default(), &|| true, |_| {});
        let is_whole = [ended_at_once, ended_after_a_part, whole].map(Result::unwrap);
        assert_eq!(is_whole, [false, false, true]);
        assert_eq!(seen_at_once, 0);
        assert_eq!(seen.into_inner(), ["a.tmp", "b.tmp"]);
        assert_eq!(
            cache.identity().unwrap().volume(),
            tree.open("").identity().unwrap().volume()
        );
    }

    #[test]
    fn claim_tells_the_size_the_file_has_under_it() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\junk.tmp", 5);
        let cache = tree.open("Cache");
        let claim = cache
            .claim_file("junk.tmp", listed(&cache, "junk.tmp"))
            .unwrap();

        let size = claim.metadata().unwrap().len();
        let written_under_it = fs::write(&junk, "more than five bytes");
        claim.remove().unwrap();

        assert_eq!(size, 5);
        assert_eq!(written_under_it.unwrap_err().raw_os_error(), Some(32));
        assert!(!junk.exists());
    }
}
