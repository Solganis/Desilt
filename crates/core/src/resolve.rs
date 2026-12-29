//! Turns an expanded path pattern into open directories without crossing any junction or symlink.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::handle::{Buffer, Directory, FileId, Hold, Kind, OpenError};
use crate::protect::{is_protected, lies_in_protected, name_of};
use crate::wildcard::{Folding, Syntax, Wildcard};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Unreadable(PathBuf),
    /// The pattern names a directory no rule may clean.
    Protected(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// For what may be removed. A link on the way ends that path quietly, names match narrowly,
    /// and protected storage is refused before anything inside it is read.
    Target(Syntax),
    /// For what must be kept. A link on the way is an error, names match broadly.
    Exclusion,
}

#[derive(Debug)]
pub struct Found {
    pub directory: Arc<Directory>,
    /// The directory this one was opened from and the name used. `None` for a volume root.
    pub parent: Option<(Arc<Directory>, String)>,
    /// As the file system spells it, in the `\\?\` form.
    pub path: PathBuf,
}

/// How far the literal names of a pattern lead, and the names that are left below that.
#[derive(Debug)]
pub struct Frontier {
    pub directory: Arc<Directory>,
    /// As the file system spells it, in the `\\?\` form.
    pub path: PathBuf,
    pub rest: Vec<String>,
}

/// `hold` is for every directory opened, those on the way included.
pub fn directories(
    pattern: &Path,
    purpose: Purpose,
    hold: Hold,
    buffer: &mut Buffer,
) -> Result<Vec<Found>, Refusal> {
    let Some((root, names)) = split(pattern) else {
        return Ok(Vec::new());
    };
    descend(&root, &names, purpose, hold, buffer)
}

/// Follows the names of a pattern while they are literal, exist and can be spelled one way only.
/// A link on the way is an error. `None` when the volume is not there.
pub fn frontier(pattern: &Path, hold: Hold) -> Result<Option<Frontier>, Refusal> {
    let (root, names) = split(pattern).unwrap_or_default();
    follow(open_root(&root)?, &names, hold)
}

fn follow(
    opened: Option<(Directory, PathBuf)>,
    names: &[&str],
    hold: Hold,
) -> Result<Option<Frontier>, Refusal> {
    let Some((mut directory, mut path)) = opened else {
        return Ok(None);
    };
    let mut followed = 0;
    for name in names {
        if Wildcard::is_pattern(name) || (cfg!(windows) && directory.is_case_sensitive()) {
            break;
        }
        let spelled = path.join(name);
        match directory.open_child(name, hold) {
            Ok(child) => {
                path = child.path().or(Err(Refusal::Unreadable(spelled)))?;
                directory = child;
                followed += 1;
            }
            Err(OpenError::Absent) => break,
            Err(OpenError::Link | OpenError::Failed(_)) => {
                return Err(Refusal::Unreadable(spelled));
            }
        }
    }
    let rest = names.iter().skip(followed);
    Ok(Some(Frontier {
        directory: Arc::new(directory),
        path,
        rest: rest.map(|name| (*name).to_owned()).collect(),
    }))
}

/// The last component may be a file or a link. Everything before it has to be a real directory.
pub fn exists(pattern: &Path, syntax: Syntax, buffer: &mut Buffer) -> Result<bool, Refusal> {
    let Some((root, names)) = split(pattern) else {
        return Ok(false);
    };
    let (purpose, hold) = (Purpose::Target(syntax), Hold::Shared);
    let Some((last, parents)) = names.split_last() else {
        let found = descend(&root, &[], purpose, hold, buffer);
        return found.map(|found| !found.is_empty());
    };
    for parent in descend(&root, parents, purpose, hold, buffer)? {
        let unreadable = Refusal::Unreadable(parent.path.clone());
        let present = if Wildcard::is_pattern(last) {
            let wildcard = Wildcard::compile(last, folding(purpose, &parent.directory), syntax);
            let mut is_present = false;
            let directory = &parent.directory;
            let listed = directory.each_entry(buffer, |entry| {
                is_present |= wildcard.matches(entry.name);
            });
            listed.or(Err(unreadable))?;
            is_present
        } else {
            parent.directory.contains(last).or(Err(unreadable))?
        };
        if present {
            return Ok(true);
        }
    }
    Ok(false)
}

fn split(pattern: &Path) -> Option<(PathBuf, Vec<&str>)> {
    let mut root = PathBuf::new();
    let mut names = Vec::new();
    for component in pattern.components() {
        match component {
            Component::Normal(name) => names.push(name.to_str()?),
            other => root.push(other),
        }
    }
    Some((root, names))
}

/// `None` when the volume is not there.
fn open_root(root: &Path) -> Result<Option<(Directory, PathBuf)>, Refusal> {
    root_result(root, Directory::open_root(root))
}

fn root_result(
    root: &Path,
    opened: std::io::Result<Directory>,
) -> Result<Option<(Directory, PathBuf)>, Refusal> {
    match opened.map_err(OpenError::from) {
        Ok(directory) => {
            let path = directory.path();
            let path = path.or(Err(Refusal::Unreadable(root.to_owned())))?;
            Ok(Some((directory, path)))
        }
        Err(OpenError::Absent) => Ok(None),
        Err(OpenError::Link | OpenError::Failed(_)) => Err(Refusal::Unreadable(root.to_owned())),
    }
}

fn descend(
    root: &Path,
    names: &[&str],
    purpose: Purpose,
    hold: Hold,
    buffer: &mut Buffer,
) -> Result<Vec<Found>, Refusal> {
    let mut found: Vec<_> = open_root(root)?
        .into_iter()
        .map(|(directory, path)| Found {
            directory: Arc::new(directory),
            parent: None,
            path,
        })
        .collect();
    for name in names {
        let is_literal = !Wildcard::is_pattern(name);
        let mut next = Vec::new();
        for parent in &found {
            for (child, listed) in children(parent, name, purpose, buffer)? {
                let spelled = parent.path.join(&child);
                let is_storage = is_protected(name_of(&parent.path), &child);
                if matches!(purpose, Purpose::Target(_)) && is_storage {
                    if is_literal {
                        return Err(Refusal::Protected(spelled));
                    }
                    continue;
                }
                let directory = match open_named(parent, &child, listed, purpose, hold) {
                    Ok(directory) => directory,
                    Err(OpenError::Absent) => continue,
                    Err(OpenError::Link) if matches!(purpose, Purpose::Target(_)) => continue,
                    Err(OpenError::Link | OpenError::Failed(_)) => {
                        return Err(Refusal::Unreadable(spelled));
                    }
                };
                let path = directory.path().or(Err(Refusal::Unreadable(spelled)))?;
                let path = checked_path(path, purpose)?;
                next.push(Found {
                    directory: Arc::new(directory),
                    parent: Some((Arc::clone(&parent.directory), child)),
                    path,
                });
            }
        }
        found = next;
    }
    Ok(found)
}

fn checked_path(path: PathBuf, purpose: Purpose) -> Result<PathBuf, Refusal> {
    if matches!(purpose, Purpose::Target(_)) && lies_in_protected(&path) {
        return Err(Refusal::Protected(path));
    }
    Ok(path)
}

/// What a listing said of a name: the object, and how the directory told names apart then.
#[derive(Debug, Clone, Copy)]
struct Listed {
    id: FileId,
    folding: Folding,
}

/// Opens what `children` named. A listed name is absent when it leads to another object now,
/// or when its directory changed its letter-case rule since the listing.
fn open_named(
    parent: &Found,
    child: &str,
    listed: Option<Listed>,
    purpose: Purpose,
    hold: Hold,
) -> Result<Directory, OpenError> {
    let Some(listed) = listed else {
        return parent.directory.open_child(child, hold);
    };
    let directory = parent.directory.open_entry(child, listed.id, hold)?;
    let is_as_listed = match purpose {
        Purpose::Exclusion => true,
        Purpose::Target(_) => {
            let is_sensitive = parent.directory.case_sensitivity();
            Folding::of_targets(is_sensitive.map_err(OpenError::Failed)?) == listed.folding
        }
    };
    is_as_listed.then_some(directory).ok_or(OpenError::Absent)
}

/// The names to open in `parent`, each with what its listing said when it came from one.
fn children(
    parent: &Found,
    name: &str,
    purpose: Purpose,
    buffer: &mut Buffer,
) -> Result<Vec<(String, Option<Listed>)>, Refusal> {
    let spelled_many_ways = purpose == Purpose::Exclusion && parent.directory.is_case_sensitive();
    if !Wildcard::is_pattern(name) && !spelled_many_ways {
        return Ok(vec![(name.to_owned(), None)]);
    }
    let folding = folding(purpose, &parent.directory);
    let syntax = match purpose {
        Purpose::Target(syntax) => syntax,
        Purpose::Exclusion => Syntax::Winapp2,
    };
    let wildcard = Wildcard::compile(name, folding, syntax);
    let mut names: Vec<(String, Option<Listed>)> = Vec::new();
    let listed = parent.directory.each_entry(buffer, |entry| {
        let is_wanted = match entry.kind {
            Kind::Directory => true,
            Kind::Link => purpose == Purpose::Exclusion,
            Kind::File => false,
        };
        if is_wanted && wildcard.matches(entry.name) {
            let listed = Listed {
                id: entry.id,
                folding,
            };
            names.push((entry.name.to_owned(), Some(listed)));
        }
    });
    listed.or(Err(Refusal::Unreadable(parent.path.clone())))?;
    names.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(names)
}
fn folding(purpose: Purpose, directory: &Directory) -> Folding {
    match purpose {
        Purpose::Exclusion => Folding::Broad,
        Purpose::Target(_) => Folding::of_targets(directory.is_case_sensitive()),
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::windows::ffi::OsStringExt;

    use rstest::rstest;

    use super::*;
    use crate::testing::{Tree, deleter, missing_drive, short_name};

    fn plain(path: &Path) -> PathBuf {
        dunce::simplified(path).to_path_buf()
    }

    fn plainly(refusal: Refusal) -> Refusal {
        match refusal {
            Refusal::Unreadable(path) => Refusal::Unreadable(plain(&path)),
            Refusal::Protected(path) => Refusal::Protected(plain(&path)),
        }
    }

    fn held(pattern: &Path, hold: Hold) -> Result<Vec<Found>, Refusal> {
        directories(
            pattern,
            Purpose::Target(Syntax::Winapp2),
            hold,
            &mut Buffer::default(),
        )
        .map_err(plainly)
    }

    fn resolved(pattern: &Path, purpose: Purpose) -> Result<Vec<PathBuf>, Refusal> {
        let found = directories(pattern, purpose, Hold::Shared, &mut Buffer::default());
        let found = found.map_err(plainly)?;
        Ok(found
            .iter()
            .map(|found| dunce::simplified(&found.directory.path().unwrap()).to_path_buf())
            .collect())
    }

    fn targets(pattern: &Path) -> Vec<PathBuf> {
        resolved(pattern, Purpose::Target(Syntax::Winapp2)).unwrap()
    }

    fn present(pattern: &Path) -> bool {
        exists(pattern, Syntax::Winapp2, &mut Buffer::default()).unwrap()
    }

    #[test]
    fn literal_directory_is_found_in_its_real_spelling() {
        let tree = Tree::new();
        let directory = tree.directory(r"Vendor\Cache");
        tree.file(r"Vendor\settings.ini", 1);

        assert_eq!(targets(&tree.path(r"VENDOR\cache")), [directory]);
        assert_eq!(
            targets(&tree.path(r"Vendor\Missing")),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            targets(&tree.path(r"Vendor\settings.ini")),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            targets(&tree.path(r"Vendor\settings.ini\Below")),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn found_directory_carries_the_path_the_file_system_spells() {
        let tree = Tree::new();
        let cache = tree.directory(r"Vendor Name\Cache");
        let alias = short_name(&tree.path("Vendor Name"));
        assert_ne!(alias, "Vendor Name");

        for pattern in [r"VENDOR NAME\Cach*".to_owned(), format!(r"{alias}\cache")] {
            let found = held(&tree.path(&pattern), Hold::Shared).unwrap();

            let paths: Vec<PathBuf> = found.iter().map(|found| plain(&found.path)).collect();
            assert_eq!(paths, std::slice::from_ref(&cache), "{pattern}");
            assert!(found[0].path.to_str().unwrap().starts_with(r"\\?\"));
        }
    }

    #[test]
    fn pinned_directories_cannot_be_renamed_and_shared_ones_can() {
        let tree = Tree::new();
        let cache = tree.directory(r"Vendor\Cache");
        let moved = tree.path(r"Vendor\Moved");
        let pattern = tree.path(r"Vendor\Cach*");

        let pinned = held(&pattern, Hold::Pinned).unwrap();
        let while_pinned = fs::rename(&cache, &moved);
        drop(pinned);
        let shared = held(&pattern, Hold::Shared).unwrap();
        let while_shared = fs::rename(&cache, &moved);

        assert_eq!(while_pinned.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(shared.len(), 1);
        while_shared.unwrap();
    }

    #[rstest]
    #[case::on_the_way("Vendor")]
    #[case::found(r"Vendor\Cache")]
    fn directory_another_handle_could_rename_stops_a_pinned_resolution(#[case] held_name: &str) {
        let tree = Tree::new();
        let cache = tree.directory(r"Vendor\Cache");
        let holder = deleter(&tree.path(held_name));

        let pinned = held(&cache, Hold::Pinned);
        let shared = held(&cache, Hold::Shared);

        assert_eq!(
            pinned.unwrap_err(),
            Refusal::Unreadable(tree.path(held_name))
        );
        assert_eq!(shared.unwrap().len(), 1);
        drop(holder);
    }

    #[test]
    fn found_directory_keeps_its_parent_pinned_too() {
        let tree = Tree::new();
        let cache = tree.directory(r"Vendor\Cache");

        let found = held(&cache, Hold::Pinned).unwrap();
        let [found] = found.try_into().unwrap();
        drop(found.directory);
        let parent_renamed = fs::rename(tree.path("Vendor"), tree.path("Moved"));

        assert_eq!(parent_renamed.unwrap_err().raw_os_error(), Some(32));
        drop(found.parent);
        fs::rename(tree.path("Vendor"), tree.path("Moved")).unwrap();
    }

    #[test]
    fn wildcard_does_not_take_another_directory_that_got_the_listed_name() {
        let tree = Tree::new();
        let listed = tree.directory(r"Vendor\Cache");
        let (purpose, hold) = (Purpose::Target(Syntax::Winapp2), Hold::Shared);
        let vendor = held(&tree.path("Vendor"), hold).unwrap();
        let [vendor] = vendor.try_into().unwrap();

        let matched = children(&vendor, "Cach*", purpose, &mut Buffer::default()).unwrap();
        fs::rename(&listed, tree.path(r"Vendor\Moved")).unwrap();
        fs::create_dir(&listed).unwrap();
        let [(name, entry)] = matched.try_into().unwrap();
        let opened = open_named(&vendor, &name, entry, purpose, hold);

        assert_eq!(name, "Cache");
        assert!(matches!(opened, Err(OpenError::Absent)));
        assert_eq!(targets(&tree.path(r"Vendor\Cach*")), [listed]);
    }

    #[test]
    fn wildcard_does_not_take_a_directory_whose_parent_became_case_sensitive_since_the_listing() {
        let tree = Tree::new();
        let matched_path = tree.directory(r"Parent\CACHE Data");
        let aside = tree.path("CACHE Data");
        let (purpose, hold) = (Purpose::Target(Syntax::Winapp2), Hold::Pinned);
        let parent = held(&tree.path("Parent"), hold).unwrap();
        let [parent] = parent.try_into().unwrap();

        let matched = children(&parent, "cache*", purpose, &mut Buffer::default()).unwrap();
        fs::rename(&matched_path, &aside).unwrap();
        tree.make_case_sensitive("Parent");
        fs::rename(&aside, &matched_path).unwrap();
        let [(name, listed)] = matched.try_into().unwrap();
        let opened = open_named(&parent, &name, listed, purpose, hold);

        assert_eq!(name, "CACHE Data");
        assert!(matches!(opened, Err(OpenError::Absent)));
        drop(parent);
        assert_eq!(targets(&tree.path(r"Parent\cache*")), Vec::<PathBuf>::new());
        assert_eq!(targets(&tree.path(r"Parent\CACHE*")), [matched_path]);
    }

    #[test]
    fn frontier_follows_literal_names_as_far_as_they_exist() {
        let tree = Tree::new();
        let cache = tree.directory(r"Vendor Name\Cache");
        let alias = short_name(&tree.path("Vendor Name"));
        let reach = |pattern: &str| {
            let frontier = frontier(&tree.path(pattern), Hold::Shared)
                .unwrap()
                .unwrap();
            (plain(&frontier.path), frontier.rest)
        };
        let rest = |names: &[&str]| {
            names
                .iter()
                .map(|&name| name.to_owned())
                .collect::<Vec<_>>()
        };

        assert_eq!(reach(r"VENDOR NAME\cache"), (cache.clone(), rest(&[])));
        assert_eq!(
            reach(&format!(r"{alias}\Cache")),
            (cache.clone(), rest(&[]))
        );
        assert_eq!(
            reach(r"Vendor Name\Cache\Missing\Deeper"),
            (cache.clone(), rest(&["Missing", "Deeper"]))
        );
        assert_eq!(
            reach(r"Vendor*\Cache"),
            (tree.root.clone(), rest(&["Vendor*", "Cache"]))
        );
        tree.file(r"Vendor Name\Cache\settings.ini", 1);
        assert_eq!(
            reach(r"Vendor Name\Cache\settings.ini\Below"),
            (cache, rest(&["settings.ini", "Below"]))
        );
    }

    #[test]
    fn frontier_stops_where_a_name_can_be_spelled_many_ways() {
        let tree = Tree::new();
        tree.directory("Sensitive");
        tree.make_case_sensitive("Sensitive");
        tree.directory(r"Sensitive\Keep");

        let frontier = frontier(&tree.path(r"Sensitive\Keep\Deeper"), Hold::Shared);

        let frontier = frontier.unwrap().unwrap();
        assert_eq!(plain(&frontier.path), tree.path("Sensitive"));
        assert_eq!(frontier.rest, ["Keep", "Deeper"]);
    }

    #[test]
    fn frontier_fails_on_a_link_and_on_a_directory_it_cannot_hold() {
        let tree = Tree::new();
        tree.directory(r"Real\Kept");
        let link = tree.junction("Link", &tree.path("Real"));
        let kept = tree.path(r"Real\Kept");
        let holder = deleter(&kept);
        let failure = |pattern: &Path, hold| frontier(pattern, hold).unwrap_err();

        let behind_a_link = failure(&link.join("Kept"), Hold::Shared);
        let unpinnable = failure(&kept, Hold::Pinned);
        let shared = frontier(&kept, Hold::Shared).unwrap().unwrap();

        assert_eq!(plainly(behind_a_link), Refusal::Unreadable(link));
        assert_eq!(plainly(unpinnable), Refusal::Unreadable(kept.clone()));
        assert_eq!(plain(&shared.path), kept);
        drop(holder);
    }

    #[test]
    fn frontier_of_a_missing_drive_is_nothing_and_of_a_name_that_is_not_unicode_an_error() {
        let tree = Tree::new();
        let not_unicode = tree.root.join(OsString::from_wide(&[0xD800]));

        let missing = frontier(&missing_drive().join("Kept"), Hold::Shared);
        let unspellable = frontier(&not_unicode, Hold::Shared);

        assert!(missing.unwrap().is_none());
        assert_eq!(
            unspellable.unwrap_err(),
            Refusal::Unreadable(PathBuf::new())
        );
    }
    #[test]
    fn target_is_refused_at_protected_storage_however_it_is_spelled() {
        let tree = Tree::new();
        let storage = tree.directory(r"Profile\Local Extension Settings\wallet");
        let storage = storage.parent().unwrap().to_owned();
        let extension = tree.directory(r"Profile\IndexedDB\chrome-extension_abc");
        let database = tree.directory(r"Profile\Local Storage\leveldb");
        let alias = short_name(&storage);
        let indexed = short_name(&tree.path(r"Profile\IndexedDB"));
        assert_ne!(alias, "Local Extension Settings");
        assert_ne!(indexed, "IndexedDB");
        let refused = |pattern: &str, at: &Path| {
            let found = resolved(&tree.path(pattern), Purpose::Target(Syntax::Winapp2));
            assert_eq!(found, Err(Refusal::Protected(at.to_owned())), "{pattern}");
        };

        for tail in ["", r"\wallet", r"\*", r"\*\Deeper"] {
            refused(
                &format!(r"Profile\Local Extension Settings{tail}"),
                &storage,
            );
            refused(&format!(r"Profile\{alias}{tail}"), &storage);
        }
        refused(r"Profile\IndexedDB\chrome-extension_abc", &extension);
        refused(
            &format!(r"Profile\{indexed}\chrome-extension_abc"),
            &extension,
        );
        refused(r"Profile\Local Storage\leveldb", &database);
        let through_wildcards = [
            format!(r"Profile\{indexed}\chrome-ext*"),
            r"Profile\Local*\leveld?".to_owned(),
            r"Profile\*\wallet".to_owned(),
        ];
        for pattern in through_wildcards {
            assert_eq!(
                targets(&tree.path(&pattern)),
                Vec::<PathBuf>::new(),
                "{pattern}"
            );
        }
        let kept = resolved(&storage.join("wallet"), Purpose::Exclusion).unwrap();
        assert_eq!(kept, [storage.join("wallet")]);
    }

    #[test]
    fn wildcard_stands_for_every_fitting_directory_in_name_order() {
        let tree = Tree::new();
        let stable = tree.directory(r"Chrome\User Data\Default\Cache");
        let beta = tree.directory(r"Chrome Beta\User Data\Profile 1\Cache");
        tree.directory(r"Chrome Beta\User Data\Profile 2");
        tree.directory(r"Chromium\Other\Default\Cache");
        tree.directory(r"Edge\User Data\Default\Cache");
        tree.file("Chrome Dev", 1);

        assert_eq!(
            targets(&tree.path(r"Chrome*\User Data\*\Cache")),
            [stable, beta]
        );
    }

    #[test]
    fn question_mark_stands_for_one_character() {
        let tree = Tree::new();
        let first = tree.directory("Profile 1");
        let second = tree.directory("Profile 2");
        tree.directory("Profile 10");
        tree.directory("Profile");

        assert_eq!(targets(&tree.path("Profile ?")), [first, second]);
    }

    #[test]
    fn last_wildcard_stands_for_directories_only() {
        let tree = Tree::new();
        let directory = tree.directory("Vendor App");
        tree.file("Vendor.ini", 1);

        assert_eq!(targets(&tree.path("Vendor*")), [directory]);
    }

    #[test]
    fn non_ascii_letter_case_is_ignored_for_exclusions_only() {
        let tree = Tree::new();
        let directory = tree.directory("ПРОФИЛЬ 1");
        let ascii = tree.directory("CACHE Data");
        let pattern = tree.path("профиль*");

        assert_eq!(targets(&tree.path("cache*")), [ascii]);
        assert_eq!(targets(&pattern), Vec::<PathBuf>::new());
        assert_eq!(resolved(&pattern, Purpose::Exclusion), Ok(vec![directory]));
    }

    #[test]
    fn wildcard_in_a_case_sensitive_directory_matches_exactly_for_targets() {
        let tree = Tree::new();
        tree.directory("Sensitive");
        tree.make_case_sensitive("Sensitive");
        let lower = tree.directory(r"Sensitive\cache one");
        let upper = tree.directory(r"Sensitive\CACHE two");

        assert_eq!(targets(&tree.path(r"Sensitive\cache*")), [lower.as_path()]);
        assert_eq!(
            resolved(&tree.path(r"Sensitive\cache*"), Purpose::Exclusion),
            Ok(vec![upper, lower])
        );
    }

    #[test]
    fn literal_exclusion_component_in_a_case_sensitive_directory_stands_for_every_spelling() {
        let tree = Tree::new();
        tree.directory("Sensitive");
        tree.make_case_sensitive("Sensitive");
        let lower = tree.directory(r"Sensitive\cache");
        let upper = tree.directory(r"Sensitive\CACHE");
        tree.directory(r"Sensitive\CacheExtra");
        let pattern = tree.path(r"Sensitive\Cache");

        assert_eq!(targets(&pattern), Vec::<PathBuf>::new());
        assert_eq!(targets(&tree.path(r"Sensitive\cache")), [lower.as_path()]);
        assert_eq!(
            resolved(&pattern, Purpose::Exclusion),
            Ok(vec![upper, lower])
        );
    }

    #[rstest]
    #[case::literal_in_the_middle(r"Linked\Cache")]
    #[case::literal_at_the_end("Linked")]
    #[case::wildcard_in_the_middle(r"Link*\Cache")]
    #[case::wildcard_at_the_end("Link*")]
    fn junction_ends_a_target_quietly_and_fails_an_exclusion(#[case] pattern: &str) {
        let tree = Tree::new();
        tree.directory(r"Real\Cache");
        let link = tree.junction("Linked", &tree.path("Real"));
        let pattern = tree.path(pattern);

        assert!(tree.path(r"Linked\Cache").is_dir());
        assert_eq!(targets(&pattern), Vec::<PathBuf>::new());
        assert_eq!(
            resolved(&pattern, Purpose::Exclusion),
            Err(Refusal::Unreadable(link))
        );
    }

    #[test]
    fn wildcard_skips_a_junction_and_keeps_the_real_directories() {
        let tree = Tree::new();
        let real = tree.directory(r"Real\Cache");
        tree.junction("Linked", &tree.path("Real"));

        assert_eq!(targets(&tree.path(r"*\Cache")), [real]);
    }

    #[test]
    fn name_that_is_not_valid_unicode_fits_no_wildcard_and_no_pattern() {
        let tree = Tree::new();
        let ordinary = tree.directory("Ordinary");
        let broken = tree.root.join(OsString::from_wide(&[0xD800]));
        fs::create_dir(&broken).unwrap();

        assert_eq!(targets(&tree.path("*")), [ordinary]);
        assert_eq!(targets(&tree.path("?")), Vec::<PathBuf>::new());
        assert_eq!(targets(&broken), Vec::<PathBuf>::new());
        assert!(!present(&broken));
    }

    #[test]
    fn directory_that_cannot_be_listed_is_an_error_for_a_wildcard_and_passable_for_a_literal() {
        let tree = Tree::new();
        let locked = tree.directory("Locked");
        let inside = tree.directory(r"Locked\Inside");
        let _denied = tree.deny_listing("Locked");
        let wildcard = tree.path(r"Locked\*");

        assert_eq!(
            resolved(&wildcard, Purpose::Target(Syntax::Winapp2)),
            Err(Refusal::Unreadable(locked.clone()))
        );
        assert_eq!(
            resolved(&wildcard, Purpose::Exclusion),
            Err(Refusal::Unreadable(locked.clone()))
        );
        assert_eq!(
            exists(&wildcard, Syntax::Winapp2, &mut Buffer::default()).map_err(plainly),
            Err(Refusal::Unreadable(locked))
        );
        assert_eq!(targets(&tree.path(r"Locked\Inside")), [inside]);
        assert!(present(&tree.path(r"Locked\Inside")));
    }

    #[rstest]
    #[case::no_root_at_all(r"Vendor\Cache", Err(Refusal::Unreadable(PathBuf::new())))]
    #[case::parent_component(
        r"C:\Windows\..\Users",
        Err(Refusal::Unreadable(PathBuf::from(r"C:\..")))
    )]
    fn pattern_without_a_usable_root_finds_nothing_or_fails(
        #[case] pattern: &str,
        #[case] expected: Result<Vec<PathBuf>, Refusal>,
    ) {
        assert_eq!(
            resolved(Path::new(pattern), Purpose::Target(Syntax::Winapp2)),
            expected
        );
    }

    #[test]
    fn drive_that_does_not_exist_holds_nothing() {
        let drive = missing_drive();

        assert_eq!(targets(&drive.join("Cache")), Vec::<PathBuf>::new());
        assert!(!present(&drive));
        assert!(!present(&drive.join("Cache")));
    }

    #[test]
    fn exists_accepts_a_file_a_directory_or_a_link_as_the_last_component() {
        let tree = Tree::new();
        tree.file(r"Vendor\marker.ini", 1);
        tree.directory(r"Vendor\Cache");
        tree.junction(r"Vendor\Link", &tree.path(r"Vendor\Cache"));
        let root = tree.root.ancestors().last().unwrap();

        assert!(present(&tree.path(r"Vendor\marker.ini")));
        assert!(present(&tree.path(r"Vendor\CACHE")));
        assert!(present(&tree.path(r"Vendor\Link")));
        assert!(present(&tree.path(r"Vendor\mark*")));
        assert!(present(&tree.path(r"Vend*\Li?k")));
        assert!(present(root));
        assert!(!present(&tree.path(r"Vendor\Missing")));
        assert!(!present(&tree.path(r"Vendor\Missing*")));
        assert!(!present(&tree.path(r"Missing\marker.ini")));
        assert!(!present(&tree.path(r"Vendor\Link\Below")));
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    const TARGET: Purpose = Purpose::Target(Syntax::Winapp2);

    #[test]
    fn an_absent_volume_differs_from_an_invalid_or_unreadable_root() {
        let root = Path::new("/");
        let missing = root_result(root, Err(std::io::ErrorKind::NotFound.into())).unwrap();
        assert!(follow(missing, &["cache"], Hold::Pinned).unwrap().is_none());
        assert!(matches!(
            frontier(Path::new("relative"), Hold::Pinned),
            Err(Refusal::Unreadable(_))
        ));
        let mut buffer = Buffer::default();
        assert!(exists(root, Syntax::Winapp2, &mut buffer).unwrap());
        let invalid = root.join(OsStr::from_bytes(b"\xff"));
        assert!(!exists(&invalid, Syntax::Winapp2, &mut buffer).unwrap());
        assert!(
            directories(&invalid, TARGET, Hold::Pinned, &mut buffer)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn links_and_protected_storage_never_become_cleaning_targets() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path().canonicalize().unwrap();
        let wildcard = frontier(&root.join("*/cache"), Hold::Shared)
            .unwrap()
            .unwrap();
        assert_eq!(wildcard.path, root);
        assert_eq!(wildcard.rest, ["*", "cache"]);
        let protected = root.join(".ssh");
        std::fs::create_dir(&protected).unwrap();
        let link = root.join("alias");
        symlink(&protected, &link).unwrap();
        let list =
            |path: &Path, purpose| directories(path, purpose, Hold::Shared, &mut Buffer::default());
        assert!(list(&link, TARGET).unwrap().is_empty());
        assert!(list(&root.join("*"), TARGET).unwrap().is_empty());
        assert!(
            matches!(list(&root.join("ali*"),Purpose::Exclusion),Err(Refusal::Unreadable(path)) if path==link)
        );
        assert!(
            matches!(frontier(&link,Hold::Shared),Err(Refusal::Unreadable(path)) if path==link)
        );
        assert!(matches!(list(&protected,TARGET),Err(Refusal::Protected(path)) if path==protected));
        let key = protected.join("private");
        assert_eq!(
            checked_path(key.clone(), TARGET),
            Err(Refusal::Protected(key))
        );
        assert!(exists(&root.join("ali*"), Syntax::Winapp2, &mut Buffer::default()).unwrap());
    }
}
