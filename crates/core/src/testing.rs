use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    SYNCHRONIZE,
};

use crate::handle::{Buffer, Directory, FileId, Hold, Kind};

pub(crate) struct Tree {
    _guard: TempDir,
    pub(crate) root: PathBuf,
}

impl Tree {
    pub(crate) fn new() -> Self {
        let guard = TempDir::new().unwrap();
        let root = dunce::canonicalize(guard.path()).unwrap();
        Self {
            _guard: guard,
            root,
        }
    }

    pub(crate) fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    pub(crate) fn directory(&self, relative: &str) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub(crate) fn file(&self, relative: &str, size: usize) -> PathBuf {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![b'x'; size]).unwrap();
        path
    }

    pub(crate) fn junction(&self, relative: &str, target: &Path) -> PathBuf {
        let link = self.path(relative);
        run("cmd", &["/C", "mklink", "/J"], &[&link, target]);
        link
    }

    pub(crate) fn open(&self, relative: &str) -> Directory {
        open(&self.path(relative))
    }

    pub(crate) fn deny_listing(&self, relative: &str) -> ListingDenied {
        let path = self.path(relative);
        run(
            "icacls",
            &[],
            &[&path, Path::new("/deny"), Path::new("*S-1-1-0:(RD)")],
        );
        ListingDenied(path)
    }

    pub(crate) fn map_drive(&self, relative: &str) -> MappedDrive {
        let free = ('A'..='Z').find(|letter| !Path::new(&format!("{letter}:\\")).exists());
        let letter = format!("{}:", free.unwrap());
        run("subst", &[&letter], &[&self.path(relative)]);
        MappedDrive {
            root: PathBuf::from(format!("{letter}\\")),
        }
    }

    /// Fails when the directory holds anything: the flag can be set on an empty one only.
    pub(crate) fn make_case_sensitive(&self, relative: &str) {
        assert!(self.try_make_case_sensitive(relative), "{relative}");
    }

    /// `fsutil` exits with 0 also when it refuses, so the flag itself is read back.
    pub(crate) fn try_make_case_sensitive(&self, relative: &str) -> bool {
        let path = self.path(relative);
        run(
            "fsutil",
            &["file", "setCaseSensitiveInfo"],
            &[&path, Path::new("enable")],
        );
        open(&path).case_sensitivity().unwrap()
    }
}

pub(crate) struct MappedDrive {
    pub(crate) root: PathBuf,
}

impl Drop for MappedDrive {
    fn drop(&mut self) {
        let letter = self
            .root
            .to_str()
            .unwrap()
            .trim_end_matches('\\')
            .to_owned();
        run("subst", &[&letter, "/D"], &[]);
    }
}

pub(crate) struct ListingDenied(PathBuf);

impl Drop for ListingDenied {
    fn drop(&mut self) {
        run(
            "icacls",
            &[],
            &[&self.0, Path::new("/remove:d"), Path::new("*S-1-1-0")],
        );
    }
}

pub(crate) fn open(path: &Path) -> Directory {
    let mut components = path.components();
    let root: PathBuf = components
        .by_ref()
        .take_while(|component| !matches!(component, Component::Normal(_)))
        .collect();
    let mut directory = Directory::open_root(&root).unwrap();
    for component in path.strip_prefix(&root).unwrap().components() {
        let name = component.as_os_str().to_str().unwrap();
        directory = directory.open_child(name, Hold::Shared).unwrap();
    }
    directory
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnedEntry {
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) kind: Kind,
    pub(crate) id: FileId,
}

pub(crate) fn entries(directory: &Directory) -> Vec<OwnedEntry> {
    let mut entries = Vec::new();
    let listed = directory.each_entry(&mut Buffer::default(), |entry| {
        entries.push(OwnedEntry {
            name: entry.name.to_owned(),
            size: entry.size,
            kind: entry.kind,
            id: entry.id,
        });
    });
    listed.unwrap();
    entries
}

/// A handle that could rename or delete what the path names, as another program might hold.
pub(crate) fn deleter(path: &Path) -> fs::File {
    fs::OpenOptions::new()
        .access_mode(DELETE | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
}

/// Needs the restore privilege, which the tests have when they run elevated.
pub(crate) fn set_short_name(path: &Path, short: &str) {
    run(
        "fsutil",
        &["file", "setshortname"],
        &[path, Path::new(short)],
    );
    assert_eq!(short_name(path), short, "the short name was not set");
}

pub(crate) fn short_name(path: &Path) -> String {
    let script = format!("/C for %I in (\"{}\") do @echo %~snxI", path.display());
    let output = Command::new("cmd").raw_arg(script).output().unwrap();
    assert!(
        output.status.success(),
        "short name lookup failed: {output:?}"
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub(crate) fn missing_drive() -> PathBuf {
    let letter = ('A'..='Z')
        .rev()
        .find(|letter| !Path::new(&format!("{letter}:\\")).exists());
    PathBuf::from(format!("{}:\\", letter.unwrap()))
}

fn run(program: &str, leading: &[&str], paths: &[&Path]) {
    let output = Command::new(program)
        .args(leading)
        .args(paths)
        .output()
        .unwrap();
    assert!(output.status.success(), "{program} failed: {output:?}");
}
