//! Goes through one target directory: lists or removes its files, then prunes what it emptied.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;

use super::found::{Collected, FoundDirectory};
use super::place::{Shield, Step, Trail, below, is_shielded};
use super::{Mode, Pass, ScanProblem, Search, Stop, plain, wildcards};
use crate::handle::{Buffer, Directory, Entry, FileId, Hold, Identity, Kind, OpenError};
use crate::pool::Buffers;
use crate::protect::{is_protected, name_of};
use crate::resolve::Found;
use crate::rule::{FileMask, Recursion};
use crate::wildcard::{Folding, Wildcard};

const PRUNE_DEPTH: usize = 256;

fn omitted_in<'a>(path: &Path, excluded: &'a [PathBuf]) -> Option<Vec<&'a OsStr>> {
    if excluded.is_empty() {
        return Some(Vec::new());
    }
    let key = super::exclusion_key(path.as_os_str());
    let dir = Path::new(&key);
    if excluded.iter().any(|item| dir.starts_with(item)) {
        return None;
    }
    Some(
        excluded
            .iter()
            .filter(|item| item.parent() == Some(dir))
            .filter_map(|item| item.file_name())
            .collect(),
    )
}

pub(super) struct Masks {
    narrow: Vec<Wildcard>,
    exact: Vec<Wildcard>,
}

impl Masks {
    pub(super) fn new(masks: &[FileMask]) -> Self {
        Self {
            narrow: wildcards(masks, Folding::Narrow),
            exact: wildcards(masks, Folding::Exact),
        }
    }

    fn folded(&self, folding: Folding) -> &[Wildcard] {
        match folding {
            Folding::Exact => &self.exact,
            Folding::Narrow | Folding::Broad => &self.narrow,
        }
    }
}

/// A directory a listing named. Its path is the path of the parent, kept once, and its name.
struct Pending {
    parent: Arc<Directory>,
    above: Arc<Path>,
    name: String,
    id: FileId,
    steps: Arc<[Step]>,
}

struct Opened {
    directory: Arc<Directory>,
    path: Arc<Path>,
    steps: Arc<[Step]>,
}

/// What a listing names, held until the listing is over.
#[derive(Default)]
struct Named {
    files: Collected,
    pending: Vec<Pending>,
    problems: Vec<ScanProblem>,
    /// Files that match and are not as the scan of a clean run listed them.
    unlisted: usize,
}

#[derive(Default)]
struct Listing {
    found: Option<FoundDirectory>,
    prunable: Option<(Arc<Path>, Identity)>,
    problems: Vec<ScanProblem>,
    pending: Vec<Pending>,
    unlisted: usize,
    /// A stop left a part of the directory, or all of it, as it was.
    was_cut: bool,
}

pub(super) struct Walk<'rule> {
    pub(super) masks: &'rule Masks,
    pub(super) recursion: Recursion,
    pub(super) shields: &'rule [Shield],
    pub(super) buffers: &'rule Buffers,
    pub(super) pass: Pass<'rule>,
    /// The volume of the root, when the ids of what is listed are kept.
    pub(super) volume: Option<u64>,
}

impl Walk<'_> {
    /// Handles one level of the tree at a time, the directories of a level in parallel.
    pub(super) fn run(&self, root: &Found, search: &mut Search) {
        let trails = self.shields.iter();
        let trails: Vec<Trail> = trails
            .filter_map(|shield| Trail::below(shield, &root.path))
            .collect();
        let steps = (0..trails.len()).map(|trail| Step { trail, taken: 0 });
        let root = Opened {
            path: plain(&root.path).into(),
            steps: steps.collect(),
            directory: Arc::clone(&root.directory),
        };
        let mut level = vec![self.list(root, &trails, &mut search.buffer)];
        while !level.is_empty() {
            let mut pending = Vec::new();
            for mut listing in level {
                search.found.extend(listing.found);
                search.prunable.extend(listing.prunable);
                search.problems.append(&mut listing.problems);
                search.unlisted += listing.unlisted;
                search.was_cut |= listing.was_cut;
                pending.append(&mut listing.pending);
            }
            // Once a stop cut the level above, no directory of this one is opened.
            let goes_on = !search.was_cut;
            let listed = pending.into_par_iter().filter(|_| goes_on);
            level = listed.map(|next| self.visit(next, &trails)).collect();
        }
    }

    fn visit(&self, next: Pending, trails: &[Trail]) -> Listing {
        let mut listing = Listing::default();
        if let Some(opened) = self.enter(next, &mut listing.problems) {
            let mut buffer = self.buffers.take();
            listing = self.list(opened, trails, &mut buffer);
            self.buffers.give(buffer);
        }
        listing
    }

    fn list(&self, opened: Opened, trails: &[Trail], buffer: &mut Buffer) -> Listing {
        let Opened {
            directory,
            path,
            steps,
        } = opened;
        let Some(omitted) = omitted_in(&path, self.pass.excluded) else {
            return Listing::default();
        };
        let folding = Folding::of_targets(directory.is_case_sensitive());
        let masks = self.masks.folded(folding);
        let own_name = name_of(&path);
        let allowed = self.pass.listed.map(|scan| {
            let is_on_the_volume =
                |listed: &&FoundDirectory| self.volume.is_some_and(|volume| listed.is_on(volume));
            scan.directory(&path).filter(is_on_the_volume)
        });
        #[cfg(windows)]
        let snapshot = |entry: &Entry<'_>| entry.id;
        #[cfg(unix)]
        let snapshot = |entry: &Entry<'_>| entry.snapshot;
        let is_allowed = |entry: &Entry<'_>| {
            let is_listed =
                |listed: &FoundDirectory| listed.lists(entry.name, entry.size, snapshot(entry));
            allowed.is_none_or(|listed| listed.is_some_and(is_listed))
        };
        let mut named = Named {
            files: Collected::on(self.volume),
            ..Named::default()
        };
        #[cfg(unix)]
        let journal = self.pass.sink.and_then(crate::journal::Sink::identity);
        let goes_on = || !self.pass.is_stopped();
        let listed = directory.each_entry_while(buffer, &goes_on, |entry| {
            if !omitted.is_empty()
                && omitted.contains(&super::exclusion_key(OsStr::new(entry.name)).as_ref())
            {
                return;
            }
            let is_guarded = is_protected(own_name, entry.name);
            #[cfg(unix)]
            let is_guarded = is_guarded || Some(entry.id) == journal;
            match entry.kind {
                Kind::Directory if self.recursion != Recursion::Flat && !is_guarded => {
                    named.pending.push(Pending {
                        parent: Arc::clone(&directory),
                        above: Arc::clone(&path),
                        steps: below(trails, &steps, entry.name),
                        id: entry.id,
                        name: entry.name.to_owned(),
                    });
                }
                Kind::File
                    if masks.iter().any(|mask| mask.matches(entry.name))
                        && !is_shielded(trails, &steps, entry.name) =>
                {
                    if self
                        .pass
                        .filter
                        .is_some_and(|filter| !filter.allows(&path, &entry))
                    {
                        if self
                            .pass
                            .listed
                            .is_some_and(|scan| scan.size_of(&path, entry.name).is_some())
                        {
                            named.unlisted += 1;
                        }
                        return;
                    }
                    if is_guarded {
                        let file = path.join(entry.name);
                        named.problems.push(ScanProblem::Protected(file));
                    } else if is_allowed(&entry) {
                        let id = self.pass.keeps_ids.then(|| match self.pass.mode {
                            Mode::List => snapshot(&entry),
                            Mode::Remove => entry.id,
                        });
                        named.files.push(entry.name, entry.size, id);
                    } else {
                        named.unlisted += 1;
                    }
                }
                Kind::Directory | Kind::File | Kind::Link => {}
            }
        });
        let mut listing = self.settle(&listed, named, &directory, &path, folding);
        if self.recursion == Recursion::RemoveSelf
            && self.pass.mode == Mode::List
            && self.pass.keeps_ids
            && matches!(listed, Ok(true))
        {
            listing.prunable = directory.identity().ok().map(|id| (path, id));
        }
        listing
    }

    /// Nothing a listing named is listed, removed or entered when the listing failed or a stop
    /// ended it.
    fn settle(
        &self,
        listed: &io::Result<bool>,
        named: Named,
        directory: &Directory,
        path: &Path,
        folding: Folding,
    ) -> Listing {
        if !matches!(listed, Ok(true)) {
            // `Ok(false)`: a stop ended the listing. An error: the directory cannot be read.
            let was_cut = listed.is_ok();
            let unreadable = ScanProblem::Unreadable(path.to_path_buf());
            return Listing {
                problems: Vec::from_iter((!was_cut).then_some(unreadable)),
                was_cut,
                ..Listing::default()
            };
        }
        let Named {
            mut files,
            pending,
            mut problems,
            mut unlisted,
        } = named;
        let mut was_cut = false;
        if self.pass.mode == Mode::Remove {
            let mut gone = self.remove_listed(&files, directory, path, folding);
            problems.append(&mut gone.problems);
            unlisted += gone.unlisted;
            was_cut = gone.was_cut;
            files = gone.removed;
        }
        Listing {
            found: (!files.is_empty()).then(|| files.into_directory(path)),
            prunable: None,
            problems,
            pending,
            unlisted,
            was_cut,
        }
    }

    fn remove_listed(
        &self,
        files: &Collected,
        directory: &Directory,
        path: &Path,
        folding: Folding,
    ) -> Gone {
        let mut gone = Gone::default();
        let mut listed = files.records().zip(files.ids().iter().copied());
        while !gone.was_cut
            && let Some(batch) = batch_of(&mut listed, self.pass.batch)
        {
            self.remove_batch(&batch, directory, path, folding, &mut gone);
        }
        gone
    }

    /// Tells the sink of the batch before a file of it goes and of what it left after. A sink that
    /// refuses either ends the removal: a batch another thread was told it may begin is finished.
    fn remove_batch(
        &self,
        batch: &[Listed<'_>],
        directory: &Directory,
        path: &Path,
        folding: Folding,
        gone: &mut Gone,
    ) {
        let sizes: Vec<(&str, u64)> = batch.iter().map(|(file, _)| *file).collect();
        let told = self.pass.sink.map(|sink| sink.intend(path, &sizes));
        let Ok(ticket) = told.transpose() else {
            gone.was_cut = true;
            return;
        };
        let only_of_its_size = self.pass.listed.is_some();
        let mut stayed = Vec::new();
        for &((name, size), id) in batch {
            if gone.was_cut || self.pass.is_stopped() {
                gone.was_cut = true;
                stayed.push(name);
                continue;
            }
            let age = self.pass.filter.filter(|filter| filter.checks_age());
            let result = remove(
                directory,
                ((name, size), id),
                folding,
                only_of_its_size,
                #[cfg(unix)]
                self.pass.listed.and_then(|scan| scan.directory(path)),
                age,
                self.pass
                    .sink
                    .and_then(crate::journal::Sink::vault)
                    .map(|vault| (vault, path)),
            );
            if let Some(on_file) = self.pass.on_file {
                on_file(matches!(result, Ok(true)).then_some(size));
            }
            match result {
                Ok(true) => gone.removed.push(name, size, None),
                Ok(false) => {
                    gone.unlisted += 1;
                    stayed.push(name);
                }
                Err(OpenError::Failed(error)) => {
                    #[cfg(windows)]
                    drop(error);
                    #[cfg(unix)]
                    if let Some(sink) = self.pass.sink {
                        gone.was_cut |= sink.failed(&path.join(name), &error).is_err();
                    }
                    gone.problems
                        .push(ScanProblem::Undeletable(path.join(name)));
                    stayed.push(name);
                }
                Err(OpenError::Absent | OpenError::Link) => stayed.push(name),
            }
        }
        if let Some((sink, ticket)) = self.pass.sink.zip(ticket) {
            let settled = sink.settle(ticket, path, batch.len() - stayed.len(), &stayed);
            gone.was_cut |= settled.is_err();
        }
    }

    /// Something else that took the listed name since the listing is passed over.
    fn enter(&self, next: Pending, problems: &mut Vec<ScanProblem>) -> Option<Opened> {
        let opened = next
            .parent
            .open_entry(&next.name, next.id, self.pass.mode.hold());
        let path = next.above.join(&next.name);
        match opened {
            Ok(directory) => Some(Opened {
                directory: Arc::new(directory),
                path: path.into(),
                steps: next.steps,
            }),
            Err(OpenError::Failed(_)) => {
                problems.push(ScanProblem::Unreadable(path));
                None
            }
            Err(OpenError::Absent | OpenError::Link) => None,
        }
    }
}

/// A file a listing named: its name and size, and its id.
type Listed<'listing> = ((&'listing str, u64), FileId);

/// What became of the files a listing named, as their removal goes.
#[derive(Default)]
struct Gone {
    removed: Collected,
    problems: Vec<ScanProblem>,
    unlisted: usize,
    was_cut: bool,
}

/// The next `size` files of a listing, or those that are left. `None` when there are no more.
fn batch_of<'listing>(
    listed: &mut impl Iterator<Item = Listed<'listing>>,
    size: usize,
) -> Option<Vec<Listed<'listing>>> {
    let batch: Vec<Listed<'listing>> = listed.take(size).collect();
    (!batch.is_empty()).then_some(batch)
}

/// Whether the file went. `false` leaves it: `only_of_its_size`, and under the hold it would be
/// removed by its size is not the listed one. A file that vanished, became a link, gave its name
/// to another or sits in a directory whose letter-case rule changed since the listing is `Absent`.
fn remove(
    directory: &Directory,
    ((name, size), id): Listed<'_>,
    listed_in: Folding,
    only_of_its_size: bool,
    #[cfg(unix)] snapshot: Option<&FoundDirectory>,
    age: Option<super::developer::Filter>,
    quarantine: Option<(&crate::quarantine::Vault, &Path)>,
) -> Result<bool, OpenError> {
    let claim = directory.claim_file(name, id)?;
    #[cfg(unix)]
    if only_of_its_size && !snapshot.is_some_and(|dir| dir.lists(name, size, claim.snapshot())) {
        return Ok(false);
    }
    let is_sensitive = directory.case_sensitivity().map_err(OpenError::Failed)?;
    let is_as_listed = Folding::of_targets(is_sensitive) == listed_in;
    let claim = is_as_listed.then_some(claim).ok_or(OpenError::Absent)?;
    if only_of_its_size || age.is_some() {
        let metadata = claim.metadata().map_err(OpenError::Failed)?;
        if (only_of_its_size && metadata.len() != size)
            || age.is_some_and(|filter| !filter.still_old(&metadata))
        {
            return Ok(false);
        }
    }
    if let Some((vault, path)) = quarantine {
        vault
            .store(claim, directory, &path.join(name), id, size)
            .map_err(OpenError::Failed)?;
    } else {
        claim.remove().map_err(OpenError::Failed)?;
    }
    Ok(true)
}

/// Removes the directories that are empty below the root, deepest first, then the root itself.
/// Once a stop is asked for no directory more is removed.
pub(super) fn prune(root: Found, pass: Pass<'_>, search: &mut Search) {
    let path = plain(&root.path);
    prune_children(&root.directory, &path, pass, search, 0);
    let parent = root.parent.as_ref().ok_or(OpenError::Absent);
    let removed = unless_stopped(pass.stop, search)
        .and(parent)
        .and_then(|(parent, name)| prune_one(root.directory, &path, parent, name, pass, search));
    report(&removed, &path, &mut search.problems);
}

fn prune_children(
    directory: &Directory,
    path: &Path,
    pass: Pass<'_>,
    search: &mut Search,
    depth: usize,
) {
    let mut children = Vec::new();
    let own_name = name_of(path);
    let goes_on = || !pass.is_stopped();
    if search.was_cut {
        return;
    }
    let listed = directory.each_entry_while(&mut search.buffer, &goes_on, |entry| {
        if entry.kind == Kind::Directory && !is_protected(own_name, entry.name) {
            children.push((entry.name.to_owned(), entry.id));
        }
    });
    if !matches!(listed, Ok(true)) {
        return;
    }
    let mut children = children.into_iter();
    while !search.was_cut
        && goes_on()
        && let Some((name, id)) = children.next()
    {
        let child_path = path.join(&name);
        let opened = directory.open_entry(&name, id, Hold::Pinned);
        let removed = opened.and_then(|child| {
            if depth < PRUNE_DEPTH {
                prune_children(&child, &child_path, pass, search, depth + 1);
            }
            unless_stopped(pass.stop, search)?;
            prune_one(child, &child_path, directory, &name, pass, search)
        });
        report(&removed, &child_path, &mut search.problems);
    }
}

fn prune_one(
    child: impl std::borrow::Borrow<Directory>,
    path: &Path,
    parent: &Directory,
    name: &str,
    pass: Pass<'_>,
    search: &mut Search,
) -> Result<bool, OpenError> {
    let identity = child.borrow().identity().map_err(OpenError::Failed)?;
    if let Some(listed) = pass.listed
        && listed.prunable.get(path) != Some(&identity)
    {
        return Ok(false);
    }
    if let Some(sink) = pass.sink {
        search.was_cut |= sink.intend_folder(path).is_err();
    }
    let allowed = unless_stopped(pass.stop, search);
    drop(child);
    let removed = allowed.and_then(|()| parent.remove_empty_directory(name, identity.file()));
    if let Some(sink) = pass.sink {
        search.was_cut |= sink
            .finish_folder(path, matches!(removed, Ok(true)))
            .is_err();
    }
    removed
}

/// `Err` once a stop was asked for, and then what is left out makes the result partial.
fn unless_stopped(stop: &dyn Stop, search: &mut Search) -> Result<(), OpenError> {
    search.was_cut |= stop.is_asked();
    (!search.was_cut).then_some(()).ok_or(OpenError::Absent)
}

fn report(removed: &Result<bool, OpenError>, path: &Path, problems: &mut Vec<ScanProblem>) {
    if matches!(removed, Err(OpenError::Failed(_))) {
        problems.push(ScanProblem::Unpruned(path.to_owned()));
    }
}

#[cfg(windows)]
#[cfg(test)]
mod listing_checks;
#[cfg(windows)]
#[cfg(test)]
mod removal_checks;
#[cfg(windows)]
#[cfg(test)]
mod stop_checks;

#[cfg(all(test, unix))]
mod unix_checks;
