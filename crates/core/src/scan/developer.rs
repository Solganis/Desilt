//! Additional checks on the resolved directories and files of Developer.ini.

#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::SystemTime;

use super::{Pass, ScanProblem, Search, plain};
use crate::handle::{Buffer, Directory, Entry, Kind, OpenError};
use crate::protect::{is_protected, name_of};
use crate::resolve::Found;
use crate::rule::DeveloperFilter as KindOfCache;

#[derive(Clone, Copy)]
pub(super) struct Filter {
    kind: KindOfCache,
    before: Option<u64>,
}

// Directory listings and file handles both use Windows ticks since 1601.
fn cutoff(days: u64) -> u64 {
    const EPOCH: u64 = 11_644_473_600;
    let now = SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs();
    (EPOCH + now.saturating_sub(days * 86_400)) * 10_000_000
}

impl Filter {
    pub fn new(kind: KindOfCache) -> Self {
        let before = match kind {
            KindOfCache::GradleLog => Some(cutoff(14)),
            KindOfCache::IdeTemp => Some(cutoff(7)),
            KindOfCache::Npx | KindOfCache::Project => Some(cutoff(90)),
            KindOfCache::CodeLog | KindOfCache::Nuget | KindOfCache::Rustup => Some(cutoff(30)),
            _ => None,
        };
        Self { kind, before }
    }

    pub fn admits(self, root: &Found, pass: Pass<'_>, search: &mut Search) -> bool {
        let allowed = self.check(root, pass, &mut search.buffer);
        if matches!(allowed, Err(OpenError::Failed(_))) {
            search
                .problems
                .push(ScanProblem::Unreadable(plain(&root.path)));
        }
        search.was_cut |= pass.is_stopped();
        if !search.was_cut
            && matches!(allowed, Ok(false))
            && let Some(listed) = pass.listed
        {
            let path = plain(&root.path);
            for directory in listed
                .directories()
                .iter()
                .filter(|dir| dir.path().starts_with(&path))
            {
                search.unlisted += directory.len();
            }
        }
        matches!(allowed, Ok(true)) && !search.was_cut
    }

    fn check(self, root: &Found, pass: Pass<'_>, buffer: &mut Buffer) -> Result<bool, OpenError> {
        let folder = name_of(&root.path);
        Ok(match self.kind {
            #[cfg(target_os = "macos")]
            KindOfCache::IdeLog if parent_name(&root.path) == "JetBrains" => {
                ide(folder)
                    && !root.directory.contains(".port")?
                    && !root.directory.contains("port")?
                    && !root.directory.contains(".lock")?
            }
            KindOfCache::IdeCache | KindOfCache::IdeLog | KindOfCache::IdeTemp => {
                let (parent, _) = root.parent.as_ref().ok_or(OpenError::Absent)?;
                ide(parent_name(&root.path))
                    && !parent.contains(".port")?
                    && !parent.contains("port")?
                    && !parent.contains(".lock")?
            }
            KindOfCache::CargoArchive => folder.rsplit_once('-').is_some_and(|(_, id)| hex(id, 16)),
            KindOfCache::GoBuild | KindOfCache::Vcpkg => hex(folder, 2),
            KindOfCache::GradleLog => folder.split('.').all(decimal),
            KindOfCache::YarnClassic => {
                let package = parent_name(&root.path);
                let archive = package.strip_suffix("-integrity").unwrap_or(package);
                archive.rsplit_once('-').is_some_and(|(_, id)| hex(id, 40))
            }
            KindOfCache::CodeLog => folder.split_once('T').is_some_and(|(day, time)| {
                day.len() == 8 && time.len() == 6 && decimal(day) && decimal(time)
            }),
            KindOfCache::Nuget => {
                folder.get(..40).is_some_and(|id| hex(id, 40))
                    && folder.as_bytes().get(40) == Some(&b'$')
            }
            KindOfCache::Project => self.project(root, folder, pass, buffer)?,
            KindOfCache::Npx => {
                hex(folder, 16) && self.stale_install(&root.directory, folder, pass, buffer, 0)?
            }
            _ => true,
        })
    }

    pub fn checks_age(self) -> bool {
        self.before.is_some()
    }

    fn old_enough(self, time: u64) -> bool {
        self.before.is_none_or(|limit| time > 0 && time <= limit)
    }

    pub fn still_old(self, metadata: &std::fs::Metadata) -> bool {
        #[cfg(unix)]
        let (write, activity) = crate::handle::metadata_times(metadata);
        #[cfg(windows)]
        let write = metadata.last_write_time();
        #[cfg(windows)]
        let activity = crate::handle::last_activity(
            write,
            metadata.creation_time(),
            metadata.last_access_time(),
        );
        let time = if matches!(self.kind, KindOfCache::Npx | KindOfCache::Project) {
            activity
        } else {
            write
        };
        self.old_enough(time)
    }

    pub fn allows(self, directory: &Path, entry: &Entry<'_>) -> bool {
        let time = if matches!(self.kind, KindOfCache::Npx | KindOfCache::Project) {
            entry.last_activity
        } else {
            entry.last_write
        };
        if !self.old_enough(time) {
            return false;
        }
        let name = entry.name;
        match self.kind {
            KindOfCache::Rustup => name.strip_suffix(".partial").is_some_and(|id| hex(id, 64)),
            KindOfCache::Nuget => {
                [
                    "list_",
                    "nupkg_",
                    "repository_signatures",
                    "service_index",
                    "vuln_",
                ]
                .iter()
                .any(|prefix| name.starts_with(prefix))
                    && name.strip_suffix(".dat").is_some()
            }
            KindOfCache::GoBuild => name
                .strip_suffix("-a")
                .or_else(|| name.strip_suffix("-d"))
                .is_some_and(|id| bucket(directory, id, 64, 1, 2)),
            KindOfCache::Vcpkg => name
                .strip_suffix(".zip")
                .is_some_and(|id| bucket(directory, id, 64, 1, 2)),
            KindOfCache::Sccache => bucket(directory, name, 64, 2, 1),
            KindOfCache::PipHttp => bucket(
                directory,
                name.strip_suffix(".body").unwrap_or(name),
                56,
                5,
                1,
            ),
            KindOfCache::NpmCache => {
                let store = directory.ancestors().nth(2).map(name_of);
                let valid = (store == Some("sha512") && hex(name, 124))
                    || (store == Some("index-v5") && hex(name, 60));
                valid && hex(name_of(directory), 2) && hex(parent_name(directory), 2)
            }
            KindOfCache::IdeLog => {
                let stem = name.strip_suffix(".gz").unwrap_or(name);
                let number = stem
                    .strip_prefix("idea.log.")
                    .or_else(|| stem.strip_prefix("idea.")?.strip_suffix(".log"));
                number.is_some_and(decimal)
            }
            KindOfCache::GradleLog => name
                .strip_prefix("daemon-")
                .and_then(|rest| rest.strip_suffix(".out.log"))
                .is_some_and(decimal),
            KindOfCache::NpmLog => name
                .strip_suffix(".log")
                .and_then(|stem| stem.rsplit_once("-debug-"))
                .is_some_and(|(date, number)| {
                    date.starts_with("20") && date.ends_with('Z') && decimal(number)
                }),
            _ => true,
        }
    }

    fn project(
        self,
        root: &Found,
        folder: &str,
        pass: Pass<'_>,
        buffer: &mut Buffer,
    ) -> Result<bool, OpenError> {
        let (parent, _) = root.parent.as_ref().ok_or(OpenError::Absent)?;
        let mut marker = false;
        let mut old = false;
        let mut active = false;
        let complete = parent.each_entry_while(buffer, &|| !pass.is_stopped(), |entry| {
            if entry.name == folder && entry.kind == Kind::Directory {
                old = self.old_enough(entry.last_write);
            }
            if entry.kind == Kind::File {
                marker |= crate::platform::project_marker(folder, entry.name);
                active |= !self.old_enough(entry.last_activity);
            }
        })?;
        if !complete || !old || active || !marker {
            return Ok(false);
        }
        let mut recognized = false;
        let complete =
            root.directory
                .each_entry_while(buffer, &|| !pass.is_stopped(), |entry| {
                    recognized |= match folder {
                        "target" => entry.name == ".rustc_info.json" && entry.kind == Kind::File,
                        ".venv" => entry.name == "pyvenv.cfg" && entry.kind == Kind::File,
                        "node_modules" => {
                            matches!(
                                entry.name,
                                ".package-lock.json" | ".modules.yaml" | ".yarn-integrity"
                            ) && entry.kind == Kind::File
                        }
                        ".pytest_cache" | ".ruff_cache" => {
                            entry.name == "CACHEDIR.TAG" && entry.kind == Kind::File
                        }
                        _ => true,
                    };
                })?;
        Ok(complete
            && recognized
            && self.stale_install(&root.directory, folder, pass, buffer, 0)?)
    }

    // A recent file or an unexpected entry disqualifies the entire npx installation.
    fn stale_install(
        self,
        dir: &Directory,
        name: &str,
        pass: Pass<'_>,
        buffer: &mut Buffer,
        depth: usize,
    ) -> Result<bool, OpenError> {
        let mut children = Vec::new();
        let mut eligible = true;
        let mut manifest = false;
        let mut lockfile = false;
        let complete = dir.each_entry_while(buffer, &|| !pass.is_stopped(), |entry| {
            let time = if entry.kind == Kind::Directory {
                entry.last_write
            } else {
                entry.last_activity
            };
            eligible &= self.old_enough(time)
                && entry.kind != Kind::Link
                && !is_protected(name, entry.name);
            if self.kind == KindOfCache::Project {
                eligible &= ![
                    ".git",
                    ".hg",
                    ".svn",
                    ".env",
                    ".gitmodules",
                    ".cargo-lock-active",
                ]
                .iter()
                .any(|guarded| entry.name.eq_ignore_ascii_case(guarded));
            } else if depth == 0 {
                match (entry.name, entry.kind) {
                    ("package.json", Kind::File) => manifest = true,
                    ("package-lock.json", Kind::File) => lockfile = true,
                    ("node_modules", Kind::Directory) => {}
                    _ => eligible = false,
                }
            }
            if eligible && entry.kind == Kind::Directory {
                children.push((entry.name.to_owned(), entry.id));
            }
        })?;
        if !complete
            || !eligible
            || depth >= 128
            || (self.kind == KindOfCache::Npx
                && depth == 0
                && !(manifest && lockfile && children.len() == 1))
        {
            return Ok(false);
        }
        for (name, id) in children {
            let child = dir.open_entry(&name, id, pass.mode.hold())?;
            if !self.stale_install(&child, &name, pass, buffer, depth + 1)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn decimal(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|digit| digit.is_ascii_digit())
}

fn hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|digit| digit.is_ascii_hexdigit())
}

fn parent_name(path: &Path) -> &str {
    path.parent().map_or("", name_of)
}

fn bucket(directory: &Path, id: &str, length: usize, levels: usize, width: usize) -> bool {
    hex(id, length)
        && (0..levels).all(|level| {
            let offset = (levels - level - 1) * width;
            directory.ancestors().nth(level).map(name_of) == Some(&id[offset..offset + width])
        })
}

fn ide(folder: &str) -> bool {
    let (product, version) = folder.split_once("20").unwrap_or_default();
    let (year, minor) = version.split_once('.').unwrap_or_default();
    matches!(
        product,
        "IntelliJIdea"
            | "IdeaIC"
            | "PyCharm"
            | "PyCharmCE"
            | "CLion"
            | "WebStorm"
            | "PhpStorm"
            | "GoLand"
            | "Rider"
            | "RustRover"
            | "RubyMine"
            | "DataGrip"
            | "DataSpell"
            | "Aqua"
    ) && year.len() == 2
        && decimal(year)
        && minor.split('.').all(decimal)
}

#[cfg(windows)]
#[cfg(test)]
mod checks;
