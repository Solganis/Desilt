//! Lists the files a rule would remove, or removes them. No junction or symlink is ever crossed.
//! Listing is a snapshot. Removing holds every directory it works in so that none can be renamed.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::environment::{Environment, ExpandError};
use crate::handle::{Buffer, Directory, Hold, Identity};
use crate::journal::Sink;
use crate::pool::Buffers;
use crate::registry::Registry;
use crate::resolve::{self, Found, Purpose, Refusal};
use crate::rule::{Detection, Exclusion, FileMask, FileTarget, PathTemplate, Recursion, Rule};
use crate::wildcard::{Folding, Wildcard};

mod clean;
mod developer;
#[cfg(windows)]
#[cfg(test)]
pub(crate) mod fixture;
mod found;
mod place;
mod totals;
mod walk;
mod watch;

pub use clean::{Chosen, Ended};
pub use found::{FoundDirectory, FoundFile, NotAFileName, RuleScan};
use place::{Base, Place, Shield, examined};
pub use totals::Totals;
use walk::{Masks, Walk, prune};
pub use watch::{Progress, Seen};

#[derive(Debug)]
pub struct Scanner<R> {
    environment: Environment,
    registry: R,
    excluded: Vec<PathBuf>,
    /// Every base, pinned, so none of them or of the directories above can be replaced.
    bases: Vec<Base>,
    unexamined: Vec<PathBuf>,
    buffers: Buffers,
    /// Whether a scan keeps the id of each file it lists.
    keeps_ids: bool,
    /// Tells the serial number of the volume a directory is on. A test gives one that fails.
    volume_of: fn(&Directory) -> io::Result<u64>,
}

impl<R: Registry> Scanner<R> {
    pub fn new(environment: Environment, registry: R) -> Self {
        let mut bases = Vec::new();
        let mut unexamined = Vec::new();
        let directories = environment.values().map(Path::new);
        for directory in directories.filter(|directory| directory.is_absolute()) {
            match examined(resolve::frontier(directory, Hold::Pinned)) {
                Some(frontier) => bases.push(Base {
                    named: directory.to_owned(),
                    place: Place::of(frontier),
                }),
                None => unexamined.push(directory.to_owned()),
            }
        }
        Self {
            environment,
            registry,
            excluded: Vec::new(),
            bases,
            unexamined,
            buffers: Buffers::default(),
            keeps_ids: false,
            volume_of,
        }
    }

    #[cfg(windows)]
    #[cfg(test)]
    fn telling_volumes_by(mut self, volume_of: fn(&Directory) -> io::Result<u64>) -> Self {
        self.volume_of = volume_of;
        self
    }

    /// Exact file or subtree paths, in the spelling returned by a scan.
    #[must_use]
    pub fn excluding(mut self, paths: &[PathBuf]) -> Self {
        self.excluded = paths
            .iter()
            .flat_map(|path| {
                let simplified = plain(path);
                #[cfg(windows)]
                let resolved = dunce::canonicalize(path).ok();
                #[cfg(unix)]
                let resolved = std::fs::canonicalize(path).ok();
                [Some(simplified), resolved]
                    .into_iter()
                    .flatten()
                    .map(|name| PathBuf::from(exclusion_key(name.as_os_str()).into_owned()))
            })
            .collect();
        self.excluded.sort_unstable();
        self.excluded.dedup();
        self
    }

    /// A missing or linked project must not disable unrelated recursive scans.
    #[must_use]
    pub fn projects(mut self, paths: &[PathBuf]) -> Self {
        let roots = paths.iter().filter_map(|path| {
            let named = plain(path);
            let name = named.to_str()?;
            if !named.is_absolute() || name.contains(['*', '?', '%']) {
                return None;
            }
            let frontier = examined(resolve::frontier(&named, Hold::Pinned))?;
            if !frontier.rest.is_empty() {
                return None;
            }
            let root = plain(&frontier.path);
            let root = root.to_str()?.to_owned();
            self.bases.push(Base {
                named,
                place: Place::of(frontier),
            });
            Some(root)
        });
        self.environment = self.environment.with("DesiltProject", roots);
        self
    }

    /// From now on a scan keeps the id of each file, which `clean_listed` goes by. Measured on
    /// 2.75 million files: 25 MiB more at the peak of the window.
    #[must_use]
    pub fn identifying(mut self) -> Self {
        self.keeps_ids = true;
        self
    }

    /// Base directories that could not be examined. While there are any, every recursive
    /// target is refused.
    #[must_use]
    pub fn unexamined(&self) -> &[PathBuf] {
        &self.unexamined
    }

    pub fn applies(&self, rule: &Rule) -> bool {
        let mut buffer = self.buffers.take();
        let mut detections = rule.detections.iter();
        let applies = detections.any(|detection| self.detects(detection, &mut buffer));
        self.buffers.give(buffer);
        applies
    }

    /// Does not check `applies`. An exclusion that cannot be resolved empties the rule.
    pub fn scan(&self, rule: &Rule) -> RuleScan {
        self.run(rule, Pass::new(Mode::List, &AtomicBool::new(false)))
    }

    pub fn scan_all<'rules>(&self, rules: &'rules [Rule]) -> Vec<(&'rules Rule, RuleScan)>
    where
        R: Sync,
    {
        self.scan_all_until(rules, &AtomicBool::new(false))
    }

    /// Looks at `stop` before a rule and before each part of the listing of a directory. A rule
    /// that was cut short says so in `was_stopped`.
    pub fn scan_all_until<'rules>(
        &self,
        rules: &'rules [Rule],
        stop: &AtomicBool,
    ) -> Vec<(&'rules Rule, RuleScan)>
    where
        R: Sync,
    {
        self.scan_all_watched(rules, stop, &Progress::default())
    }

    /// As `scan_all_until`, and tells `progress` of each rule as it is begun and as it is done.
    /// It adds to what `progress` holds, so each scan is given a new one.
    pub fn scan_all_watched<'rules>(
        &self,
        rules: &'rules [Rule],
        stop: &AtomicBool,
        progress: &Progress,
    ) -> Vec<(&'rules Rule, RuleScan)>
    where
        R: Sync,
    {
        let looked_at = |rule: &'rules Rule| {
            let scan = self.applies(rule).then(|| {
                progress.begin(rule);
                self.run(rule, Pass::new(Mode::List, stop))
            });
            progress.end(scan.as_ref());
            scan.map(|scan| (rule, scan))
        };
        rules
            .par_iter()
            .filter(|_| !stop.load(Ordering::Relaxed))
            .filter_map(looked_at)
            .collect()
    }

    fn run(&self, rule: &Rule, pass: Pass<'_>) -> RuleScan {
        let (mode, mut pass) = (pass.mode, pass.identifying(self.keeps_ids));
        pass.excluded = &self.excluded;
        pass.filter = rule.developer_filter.map(developer::Filter::new);
        let mut search = Search {
            buffer: self.buffers.take(),
            ..Search::default()
        };
        let has_exclusions = rule
            .exclusions
            .iter()
            .any(|exclusion| !matches!(exclusion, Exclusion::Registry(_)));
        let prunes = mode == Mode::Remove
            && !has_exclusions
            && self.excluded.is_empty()
            && pass.sink.and_then(Sink::vault).is_none();
        match self.shields(rule, mode.hold(), &mut search.buffer) {
            Ok(shields) => {
                for target in &rule.file_targets {
                    self.search(target, &shields, pass, prunes, &mut search);
                }
            }
            Err(problem) => search.problems.push(problem),
        }
        self.buffers.give(search.buffer);
        let mut scan = RuleScan::new(search.found, search.problems);
        scan.prunable = search.prunable;
        (scan.was_stopped, scan.unlisted) = (search.was_cut, search.unlisted);
        scan
    }

    fn detects(&self, detection: &Detection, buffer: &mut Buffer) -> bool {
        match detection {
            Detection::RegistryKey(key) => self.registry.key_exists(key),
            Detection::Path(template) => self.environment.expand(template).is_ok_and(|patterns| {
                patterns.iter().any(|pattern| {
                    // On Unix open descriptors do not prevent a directory from being renamed.
                    !(cfg!(windows) && self.missing_at_base(pattern))
                        && resolve::exists(pattern, template.syntax, buffer) == Ok(true)
                })
            }),
        }
    }

    fn missing_at_base(&self, pattern: &Path) -> bool {
        self.bases
            .iter()
            .filter(|base| pattern.starts_with(&base.named))
            .max_by_key(|base| base.named.as_os_str().len())
            .is_some_and(|base| base.missing_child(pattern))
    }

    fn search(
        &self,
        target: &FileTarget,
        shields: &[Shield],
        pass: Pass<'_>,
        prunes: bool,
        search: &mut Search,
    ) {
        let mode = pass.mode;
        let (roots, refused) = match self.roots(&target.directory, mode.hold(), &mut search.buffer)
        {
            Ok(roots) => roots,
            Err(problem) => return search.problems.push(problem),
        };
        search.problems.extend(refused);
        let masks = Masks::new(&target.masks);
        let recursive = target.recursion != Recursion::Flat;
        let prunes = prunes && target.recursion == Recursion::RemoveSelf;
        // After a stop a target still resolves its roots, and goes to none of them.
        let mut roots = roots.into_iter();
        while !search.was_cut
            && let Some(root) = roots.next()
        {
            let bases_held = if recursive {
                self.clear_of_bases(&root, mode.hold())
            } else {
                Some(Vec::new())
            };
            let Some(_bases_held) = bases_held else {
                let refused = ScanProblem::Protected(plain(&root.path));
                search.problems.push(refused);
                continue;
            };
            if let Some(filter) = pass.filter
                && !filter.admits(&root, pass, search)
            {
                continue;
            }
            let volume = pass
                .needs_volume()
                .then(|| (self.volume_of)(&root.directory));
            // Without the volume no id can be gone by, and the rule says which root it is.
            let is_unknown = volume.as_ref().is_some_and(Result::is_err);
            let unreadable = ScanProblem::Unreadable(plain(&root.path));
            search.problems.extend(is_unknown.then_some(unreadable));
            let walk = Walk {
                masks: &masks,
                recursion: target.recursion,
                shields,
                buffers: &self.buffers,
                pass,
                volume: volume.and_then(Result::ok),
            };
            walk.run(&root, search);
            if prunes {
                // No directory goes before what came of the batches is written through.
                search.was_cut |= pass.sink.is_some_and(|sink| sink.sync().is_err());
                prune(root, pass, search);
            }
        }
    }

    /// `None` when the root is a volume root, a base, or leads to a base. Otherwise the bases
    /// that were missing, as they stand now, to be held for as long as the root is worked on.
    fn clear_of_bases(&self, root: &Found, hold: Hold) -> Option<Vec<Place>> {
        if !self.unexamined.is_empty() || root.parent.is_none() {
            return None;
        }
        let mut now_standing = Vec::new();
        for base in &self.bases {
            if base.place.lies_at_or_below(&root.path) {
                return None;
            }
            if base.place.has_names_left() {
                let now = examined(resolve::frontier(&base.named, hold))?;
                now_standing.push(Place::of(now));
            }
        }
        let mut places = now_standing.iter();
        let leads_to_one = places.any(|place| place.lies_at_or_below(&root.path));
        (!leads_to_one).then_some(now_standing)
    }

    /// A link where an exclusion leads, or a directory it needs listed and cannot list, fails the
    /// whole rule.
    fn shields(
        &self,
        rule: &Rule,
        hold: Hold,
        buffer: &mut Buffer,
    ) -> Result<Vec<Shield>, ScanProblem> {
        let mut shields = Vec::new();
        for exclusion in &rule.exclusions {
            let (template, masks) = match exclusion {
                Exclusion::File { directory, name } => (directory, slice::from_ref(name)),
                Exclusion::Path { directory, masks } => (directory, masks.as_slice()),
                Exclusion::Registry(_) => continue,
            };
            for pattern in self.expand(template)? {
                let resolved = resolve::directories(&pattern, Purpose::Exclusion, hold, buffer);
                let resolved = resolved.map_err(problem)?.into_iter().map(Place::at);
                let frontier = resolve::frontier(&pattern, hold).map_err(problem)?;
                for place in frontier.map(Place::of).into_iter().chain(resolved) {
                    let masks = wildcards(masks, Folding::Broad);
                    shields.push(Shield { place, masks });
                }
            }
        }
        Ok(shields)
    }

    /// The directories of every value of the template that resolves, and why the others do not.
    fn roots(
        &self,
        template: &PathTemplate,
        hold: Hold,
        buffer: &mut Buffer,
    ) -> Result<(Vec<Found>, Vec<ScanProblem>), ScanProblem> {
        let (mut found, mut refused) = (Vec::new(), Vec::new());
        for pattern in self.expand(template)? {
            match resolve::directories(&pattern, Purpose::Target(template.syntax), hold, buffer) {
                Ok(directories) => found.extend(directories),
                Err(refusal) => refused.push(problem(refusal)),
            }
        }
        Ok((found, refused))
    }

    fn expand(&self, template: &PathTemplate) -> Result<Vec<PathBuf>, ScanProblem> {
        let expanded = self.environment.expand(template);
        expanded.map_err(|error| ScanProblem::Unresolved {
            template: template.clone(),
            error,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScanProblem {
    #[error("`{}`: {error}", template.as_str())]
    Unresolved {
        template: PathTemplate,
        error: ExpandError,
    },
    #[error("cannot read `{}`", .0.display())]
    Unreadable(PathBuf),
    #[error("`{}` is protected and no rule may clean it", .0.display())]
    Protected(PathBuf),
    #[error("cannot delete `{}`", .0.display())]
    Undeletable(PathBuf),
    #[error("cannot remove folder `{}`", .0.display())]
    Unpruned(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    Remove,
}

impl Mode {
    fn hold(self) -> Hold {
        match self {
            Self::List => Hold::Shared,
            Self::Remove => Hold::Pinned,
        }
    }
}

/// One going through of a rule.
#[derive(Clone, Copy)]
struct Pass<'run> {
    mode: Mode,
    /// What a scan listed, when a clean run may remove nothing else.
    listed: Option<&'run RuleScan>,
    /// Whether the files that are listed keep their ids. A removal goes by them.
    keeps_ids: bool,
    stop: &'run dyn Stop,
    /// What is told of each batch before it goes, when the run is journaled.
    sink: Option<&'run dyn Sink>,
    on_file: Option<&'run (dyn Fn(Option<u64>) + Sync)>,
    excluded: &'run [PathBuf],
    filter: Option<developer::Filter>,
    /// How many files of a directory are told to the sink and then removed at a time.
    batch: usize,
}

const BATCH: usize = 1024;

/// What a run asks whether it is to stop. Once it says yes it says yes for good.
trait Stop: Sync {
    fn is_asked(&self) -> bool;
}

impl Stop for AtomicBool {
    fn is_asked(&self) -> bool {
        self.load(Ordering::Relaxed)
    }
}

impl<'run> Pass<'run> {
    fn new(mode: Mode, stop: &'run dyn Stop) -> Self {
        Self {
            mode,
            listed: None,
            keeps_ids: mode == Mode::Remove,
            stop,
            sink: None,
            on_file: None,
            excluded: &[],
            filter: None,
            batch: BATCH,
        }
    }

    fn only(self, listed: Option<&'run RuleScan>) -> Self {
        Self { listed, ..self }
    }

    fn identifying(self, keeps_ids: bool) -> Self {
        let keeps_ids = self.keeps_ids || keeps_ids;
        Self { keeps_ids, ..self }
    }

    fn telling(self, sink: &'run dyn Sink) -> Self {
        let sink = Some(sink);
        Self { sink, ..self }
    }

    #[cfg(windows)]
    #[cfg(test)]
    fn in_batches_of(self, batch: usize) -> Self {
        Self { batch, ..self }
    }

    fn is_stopped(&self) -> bool {
        self.stop.is_asked()
    }

    /// A scan that keeps ids keeps the volume with them, and a clean run by a scan compares it.
    fn needs_volume(&self) -> bool {
        self.listed.is_some() || (self.mode == Mode::List && self.keeps_ids)
    }
}

#[derive(Default)]
struct Search {
    buffer: Buffer,
    prunable: HashMap<Arc<Path>, Identity>,
    found: Vec<FoundDirectory>,
    problems: Vec<ScanProblem>,
    unlisted: usize,
    was_cut: bool,
}

fn volume_of(directory: &Directory) -> io::Result<u64> {
    Ok(directory.identity()?.volume())
}

fn problem(refusal: Refusal) -> ScanProblem {
    match refusal {
        Refusal::Unreadable(path) => ScanProblem::Unreadable(plain(&path)),
        Refusal::Protected(path) => ScanProblem::Protected(plain(&path)),
    }
}

fn exclusion_key(name: &std::ffi::OsStr) -> std::borrow::Cow<'_, std::ffi::OsStr> {
    #[cfg(target_os = "linux")]
    {
        std::borrow::Cow::Borrowed(name)
    }
    #[cfg(not(target_os = "linux"))]
    {
        #[cfg(target_os = "macos")]
        use unicode_normalization::UnicodeNormalization;

        if name.is_ascii() {
            return std::borrow::Cow::Owned(name.to_ascii_lowercase());
        }
        let name = name.to_string_lossy();
        // Whole-string lowercasing depends on adjacent letters, unlike filesystem lookups.
        let folded = name
            .chars()
            .flat_map(char::to_lowercase)
            .map(|ch| Folding::Broad.fold(ch));
        #[cfg(target_os = "macos")]
        let folded = folded.nfc();
        std::borrow::Cow::Owned(folded.collect::<String>().into())
    }
}

fn plain(path: &Path) -> PathBuf {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    path.to_path_buf()
}

fn wildcards(masks: &[FileMask], folding: Folding) -> Vec<Wildcard> {
    masks
        .iter()
        .map(|mask| Wildcard::compile(mask.as_str(), folding, mask.syntax))
        .collect()
}

#[cfg(test)]
#[rstest::rstest]
fn exclusions_protect_equivalent_names_even_when_the_path_did_not_exist_yet(
    #[values(false, true)] subtree: bool,
) {
    use std::fs;
    use std::path::MAIN_SEPARATOR;

    let tree = tempfile::tempdir().unwrap();
    let root = plain(&tree.path().canonicalize().unwrap());
    let cache = root.join("cache");
    fs::create_dir(&cache).unwrap();
    let pairs = [
        ("ΟΣ", "οσ"),
        ("résumé", "re\u{301}sume\u{301}"),
        ("Test", "test"),
        ("unique", "unique"),
    ];
    let excluded = pairs.map(|(_, alias)| cache.join(alias));
    let environment = Environment::default().with("Home", root.to_str());
    let unfiltered =
        Scanner::new(environment.clone(), crate::registry::SystemRegistry).identifying();
    let scanner = Scanner::new(environment, crate::registry::SystemRegistry).excluding(&excluded);
    let mut rule = Rule::new("Cache");
    rule.file_targets.push(FileTarget {
        directory: format!("%Home%{MAIN_SEPARATOR}cache").parse().unwrap(),
        masks: vec!["*".parse().unwrap()],
        recursion: Recursion::Recurse,
    });

    let mut protected = Vec::new();
    for ((stored, requested), alias) in pairs.into_iter().zip(excluded) {
        let mut file = cache.join(stored);
        if subtree {
            fs::create_dir(&file).unwrap();
            file = file.join("keep");
        }
        fs::write(&file, b"keep").unwrap();
        let same = if cfg!(target_os = "linux") {
            stored == requested
        } else {
            alias.try_exists().unwrap()
        };
        if same {
            protected.push(file);
        }
    }
    let ordinary = cache.join("test-more");
    fs::write(&ordinary, b"clean").unwrap();
    let stale = unfiltered.scan(&rule);
    assert_eq!(stale.len(), pairs.len() + 1);
    let listed = scanner.scan(&rule);
    let removed = scanner.clean_listed(&rule, &stale, &AtomicBool::new(false));
    for scan in [&listed, &removed] {
        assert!(scan.problems.is_empty(), "{scan:?}");
        let paths: Vec<_> = scan.files().map(|file| file.path()).collect();
        assert!(paths.contains(&ordinary));
        assert!(
            paths.iter().all(|path| !protected.contains(path)),
            "{paths:?}"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(paths.len(), pairs.len() + 1 - protected.len());
    }
    assert!(!ordinary.exists());
    for file in protected {
        assert_eq!(fs::read(file).unwrap(), b"keep");
    }
}

#[cfg(test)]
#[cfg(not(target_os = "linux"))]
#[test]
fn exclusion_keys_do_not_depend_on_a_letters_position_in_a_word() {
    use std::ffi::OsStr;

    for prefix in ["", "Ο", "cache/Ο"] {
        let key =
            |suffix: &str| exclusion_key(OsStr::new(&format!("{prefix}{suffix}"))).into_owned();
        assert_eq!(key("Σ"), key("σ"));
        #[cfg(target_os = "macos")]
        assert_eq!(key("é"), key("e\u{301}"));
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    use rstest::rstest;

    use super::fixture::{file, files, found, rule, rules, scanner};
    use super::*;
    use crate::rule::RegistryKey;
    use crate::testing::Tree;

    #[test]
    fn target_without_a_flag_takes_only_the_files_of_its_directory() {
        let tree = Tree::new();
        let log = tree.file(r"Cache\app.log", 3);
        tree.file(r"Cache\app.txt", 3);
        tree.file(r"Cache\Deep\nested.log", 3);
        tree.file("outside.log", 3);

        assert_eq!(found(&tree, r"FileKey1=%Root%\Cache|*.log"), [log]);
    }

    #[test]
    fn recursive_flags_take_the_files_of_every_directory_below() {
        let tree = Tree::new();
        let top = tree.file(r"Cache\app.log", 1);
        let deep = tree.file(r"Cache\Deep\Deeper\nested.log", 1);
        tree.file(r"Cache\Deep\nested.txt", 1);

        let expected = [top, deep];
        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Cache|*.log|RECURSE"),
            expected
        );
        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Cache|*.log|REMOVESELF"),
            expected
        );
    }

    #[test]
    fn file_is_taken_when_any_of_the_masks_fits() {
        let tree = Tree::new();
        let log = tree.file(r"Cache\app.log", 1);
        let exact = tree.file(r"Cache\Web Data", 1);
        tree.file(r"Cache\Web Data-journal", 1);

        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Cache|*.LOG;web data"),
            [exact, log]
        );
    }

    #[test]
    fn star_dot_star_takes_files_without_an_extension() {
        let tree = Tree::new();
        let dotted = tree.file(r"Cache\data.bin", 1);
        let plain = tree.file(r"Cache\f_000001", 1);

        assert_eq!(found(&tree, r"FileKey1=%Root%\Cache|*.*"), [dotted, plain]);
    }

    #[test]
    fn sizes_are_reported_and_added_up() {
        let tree = Tree::new();
        let small = tree.file(r"Cache\a.tmp", 10);
        let large = tree.file(r"Cache\b.tmp", 2500);
        let empty = tree.file(r"Cache\c.tmp", 0);

        let scan = scanner(&tree).scan(&rule(r"FileKey1=%Root%\Cache|*.tmp"));

        assert_eq!(
            files(&scan),
            [file(small, 10), file(large, 2500), file(empty, 0)]
        );
        assert_eq!(scan.bytes(), 2510);
    }

    #[test]
    fn file_that_several_targets_reach_is_listed_once() {
        let tree = Tree::new();
        let log = tree.file(r"Top\Cache\app.log", 7);

        let scan = scanner(&tree).scan(&rule(
            "FileKey1=%Root%\\Top\\Cache|*.log\nFileKey2=%Root%\\TOP\\CACHE|app.*\nFileKey3=%Root%\\Top|*.log|RECURSE",
        ));

        assert_eq!(files(&scan), [file(log, 7)]);
    }

    #[test]
    fn wildcard_directory_and_several_values_are_all_searched() {
        let tree = Tree::new();
        let stable = tree.file(r"Chrome\User Data\Default\Cache\data_0", 1);
        let beta = tree.file(r"Chrome Beta\User Data\Profile 1\Cache\data_1", 1);
        tree.file(r"Chrome\User Data\Default\History", 1);
        let first = tree.file(r"First\Vendor\a.log", 1);
        let second = tree.file(r"Second\Vendor\b.log", 1);

        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Chrome*\User Data\*\Cache|*"),
            [beta, stable]
        );
        assert_eq!(
            found(&tree, r"FileKey1=%Both%\Vendor|*.log"),
            [first, second]
        );
    }

    #[test]
    fn file_that_fits_a_wildcard_directory_is_passed_over_also_when_it_cannot_be_opened() {
        let tree = Tree::new();
        let log = tree.file(r"Top\Cache\app.log", 1);
        let locked = tree.file(r"Top\Cache.lock", 1);
        let mut options = fs::OpenOptions::new();
        let _held = options.read(true).share_mode(0).open(locked).unwrap();
        tree.file(r"Top\Cache.denied", 1);
        let _denied = tree.deny_listing(r"Top\Cache.denied");

        assert_eq!(found(&tree, r"FileKey1=%Root%\Top\Cach*|*.log"), [log]);
    }

    #[test]
    fn target_that_is_or_lies_behind_a_junction_is_not_searched() {
        let tree = Tree::new();
        tree.file(r"Documents\precious.tmp", 1);
        tree.file(r"Documents\Deep\precious.tmp", 1);
        tree.junction("Cache", &tree.path("Documents"));

        assert!(tree.path(r"Cache\Deep\precious.tmp").is_file());
        for target in [
            r"%Root%\Cache",
            r"%Root%\Cach*",
            r"%Root%\Cache\Deep",
            r"%Root%\Cach*\Deep",
        ] {
            let files = found(&tree, &format!("FileKey1={target}|*|RECURSE"));
            assert_eq!(files, Vec::<PathBuf>::new(), "{target}");
        }
    }

    #[test]
    fn missing_directory_yields_nothing_and_is_no_problem() {
        let tree = Tree::new();
        tree.file("Cache", 1);

        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Missing|*"),
            Vec::<PathBuf>::new()
        );
        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Cache|*"),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn target_below_a_directory_that_cannot_be_listed_is_still_searched_by_its_literal_path() {
        let tree = Tree::new();
        let log = tree.file(r"Locked\Profile\Cache\app.log", 1);
        let _denied = tree.deny_listing("Locked");

        assert_eq!(
            found(&tree, r"FileKey1=%Root%\Locked\Profile\Cache|*.log"),
            [log]
        );
    }

    #[test]
    fn target_under_a_directory_that_cannot_be_listed_is_reported() {
        let tree = Tree::new();
        tree.file(r"Locked\Profile\Cache\app.log", 1);
        let other = tree.file(r"Open\app.log", 1);
        let _denied = tree.deny_listing("Locked");

        let scan = scanner(&tree).scan(&rule(
            "FileKey1=%Root%\\Locked\\*\\Cache|*.log\nFileKey2=%Root%\\Open|*.log",
        ));

        assert_eq!(
            scan.problems,
            [ScanProblem::Unreadable(tree.path("Locked"))]
        );
        assert_eq!(files(&scan), [file(other, 1)]);
    }

    #[rstest]
    #[case::value_before_it_refuses(&["First"], "Second")]
    #[case::value_after_it_refuses(&["Second"], "First")]
    fn target_is_searched_in_every_value_that_can_be_read_and_tells_of_the_others(
        #[case] refusing: &[&str],
        #[case] read: &str,
    ) {
        let tree = Tree::new();
        let folder = |value: &str| format!(r"{value}\Vendor");
        let log = |value: &str| tree.file(&format!(r"{value}\Vendor\Deep\a.log"), 1);
        let (locked, open) = (log(refusing[0]), log(read));
        let _denied = tree.deny_listing(&folder(refusing[0]));
        let rule = rule(r"FileKey1=%Both%\Vendor\*|*.log");

        let listed = scanner(&tree).scan(&rule);
        let cleaned = scanner(&tree).clean(&rule);

        let unreadable = [ScanProblem::Unreadable(tree.path(&folder(refusing[0])))];
        assert_eq!(files(&listed), [file(open.clone(), 1)]);
        assert_eq!(
            (listed.problems, cleaned.problems),
            (unreadable.to_vec(), unreadable.to_vec())
        );
        assert!(locked.is_file() && !open.exists());
    }

    #[test]
    fn target_tells_of_every_value_that_cannot_be_read() {
        let tree = Tree::new();
        let kept =
            ["First", "Second"].map(|value| tree.file(&format!(r"{value}\Vendor\Deep\a.log"), 1));
        let _denied = [r"First\Vendor", r"Second\Vendor"].map(|folder| tree.deny_listing(folder));
        let rule = rule(r"FileKey1=%Both%\Vendor\*|*.log");

        let cleaned = scanner(&tree).clean(&rule);

        let unreadable = [r"First\Vendor", r"Second\Vendor"]
            .map(|folder| ScanProblem::Unreadable(tree.path(folder)));
        assert_eq!(
            (files(&cleaned), cleaned.problems),
            (vec![], unreadable.to_vec())
        );
        assert!(kept.iter().all(|log| log.is_file()));
    }

    #[test]
    fn target_that_cannot_be_worked_out_is_reported_and_the_others_still_run() {
        let tree = Tree::new();
        let log = tree.file(r"Cache\app.log", 1);

        let scan = scanner(&tree).scan(&rule(
            "FileKey1=%Nope%\\Cache|*.log\nFileKey2=%Root%\\Cache|*.log",
        ));

        let expected = ScanProblem::Unresolved {
            template: r"%Nope%\Cache".parse().unwrap(),
            error: ExpandError::UnknownVariable("Nope".to_owned()),
        };
        assert_eq!(files(&scan), [file(log, 1)]);
        assert_eq!(scan.problems, [expected]);
    }

    #[test]
    fn problem_text_names_the_path_and_the_reason() {
        let unresolved = ScanProblem::Unresolved {
            template: r"%Nope%\Cache".parse().unwrap(),
            error: ExpandError::UnknownVariable("Nope".to_owned()),
        };
        let unreadable = ScanProblem::Unreadable(PathBuf::from(r"C:\Locked"));
        let protected = ScanProblem::Protected(PathBuf::from(r"C:\Users"));
        let undeletable = ScanProblem::Undeletable(PathBuf::from(r"C:\Cache\busy.tmp"));

        assert_eq!(
            unresolved.to_string(),
            r"`%Nope%\Cache`: variable `%Nope%` has no value on this machine"
        );
        assert_eq!(unreadable.to_string(), r"cannot read `C:\Locked`");
        assert_eq!(
            protected.to_string(),
            r"`C:\Users` is protected and no rule may clean it"
        );
        assert_eq!(
            undeletable.to_string(),
            r"cannot delete `C:\Cache\busy.tmp`"
        );
    }

    fn applies(tree: &Tree, detections: &str) -> bool {
        let [rule] = rules(&format!("[Rule *]\n{detections}\nFileKey1=%Root%|*.tmp"))
            .try_into()
            .unwrap();
        scanner(tree).applies(&rule)
    }

    #[test]
    fn rule_applies_when_any_one_detection_holds() {
        let tree = Tree::new();
        tree.directory("Vendor App");
        tree.file("marker.ini", 1);

        assert!(applies(&tree, r"Detect=HKCU\Software\Installed"));
        assert!(applies(&tree, r"DetectFile=%Root%\Vendor App"));
        assert!(applies(&tree, r"DetectFile=%Root%\marker.ini"));
        assert!(applies(&tree, r"DetectFile=%Root%\Vendor*"));
        assert!(applies(&tree, r"DetectFile=%Root%\marker*"));
        assert!(applies(
            &tree,
            "Detect1=HKCU\\Software\\Absent\nDetect2=HKCU\\Software\\Installed"
        ));
        assert!(applies(
            &tree,
            "Detect=HKCU\\Software\\Absent\nDetectFile1=%Root%\\Absent\nDetectFile2=%Root%\\Vendor App"
        ));
    }

    #[test]
    fn rule_does_not_apply_when_no_detection_holds() {
        let tree = Tree::new();
        tree.directory("Vendor App");
        tree.directory(r"Locked\Inside");
        let _denied = tree.deny_listing("Locked");

        assert!(!applies(&tree, r"Detect=HKCU\Software\Absent"));
        assert!(!applies(&tree, r"Detect=HKLM\Software\Installed"));
        assert!(!applies(&tree, r"DetectFile=%Root%\Absent"));
        assert!(!applies(&tree, r"DetectFile=%Root%\Absent*"));
        assert!(!applies(&tree, r"DetectFile=%Nope%\Vendor App"));
        assert!(!applies(&tree, r"DetectFile=%Root%\Locked\*"));
        assert!(!applies(
            &tree,
            "Detect=HKCU\\Software\\Absent\nDetectFile=%Root%\\Absent"
        ));
    }

    #[test]
    fn detection_misses_do_not_survive_a_directory_appearing() {
        let tree = Tree::new();
        let scanner = scanner(&tree);
        let rules = rules("[App *]\nDetectFile=%Root%\\New\\marker\nFileKey1=%Root%|*.tmp");
        let pinned = scanner
            .bases
            .iter()
            .find(|base| base.named == tree.root)
            .unwrap();
        assert!(pinned.missing_child(&tree.path(r"New\marker")));
        assert!(!pinned.missing_child(&tree.path(r"New*\marker")));
        assert!(!pinned.missing_child(&tree.path(r".ssh\marker")));
        assert!(!scanner.applies(&rules[0]));

        tree.file(r"New\marker", 1);
        assert!(scanner.applies(&rules[0]));
    }

    #[test]
    fn literal_detection_with_a_trailing_dot_agrees_with_resolution() {
        let tree = Tree::new();
        tree.file("entry", 1);
        let expected = resolve::exists(
            &tree.path("entry."),
            crate::wildcard::Syntax::Winapp2,
            &mut Buffer::default(),
        );
        assert_eq!(
            applies(&tree, r"DetectFile=%Root%\entry."),
            expected.unwrap()
        );
    }

    #[test]
    fn listing_buffers_go_back_to_the_scanner_after_every_use() {
        let tree = Tree::new();
        tree.file(r"Cache\Deep\a.tmp", 1);
        let scanner = scanner(&tree);
        let kept_at_first = scanner.buffers.count();

        let applies = scanner.applies(&rule(r"FileKey1=%Root%\Cache|*.tmp"));
        let kept_after_detection = scanner.buffers.count();
        scanner.scan(&rule(r"FileKey1=%Root%\Cache|*.tmp"));
        let kept_after_a_flat_scan = scanner.buffers.count();
        scanner.scan(&rule(r"FileKey1=%Root%\Cache|*.tmp|RECURSE"));

        assert!(applies);
        assert_eq!((kept_at_first, kept_after_detection), (0, 1));
        assert_eq!(kept_after_a_flat_scan, 1);
        assert_eq!(scanner.buffers.count(), 2);
    }

    #[test]
    fn scan_that_was_told_to_stop_begins_no_rule() {
        let tree = Tree::new();
        tree.file(r"Cache\a.tmp", 1);
        let all = rules("[Caches *]\nDetectFile=%Root%\nFileKey1=%Root%\\Cache|*.tmp");
        let scanner = scanner(&tree);

        let stopped = scanner.scan_all_until(&all, &AtomicBool::new(true));
        let whole = scanner.scan_all_until(&all, &AtomicBool::new(false));

        assert_eq!(stopped.len(), 0);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].1, scanner.scan_all(&all)[0].1);
        assert_eq!(whole[0].1.len(), 1);
    }

    #[test]
    fn scan_tells_of_every_rule_it_looked_at_and_of_what_the_ones_that_apply_found() {
        let tree = Tree::new();
        tree.file(r"Cache\a.tmp", 3);
        tree.file(r"Cache\b.tmp", 4);
        tree.file(r"Logs\app.log", 5);
        let all = rules(
            "[Caches *]\nDetectFile=%Root%\nFileKey1=%Root%\\Cache|*.tmp\n\n\
             [Logs *]\nDetectFile=%Root%\nFileKey1=%Root%\\Logs|*.log\n\n\
             [Absent *]\nDetectFile=%Root%\\Nowhere\nFileKey1=%Root%\\Cache|*\n",
        );
        let scanner = scanner(&tree);
        let (watched, stopped) = (Progress::default(), Progress::default());

        let found = scanner.scan_all_watched(&all, &AtomicBool::new(false), &watched);
        scanner.scan_all_watched(&all, &AtomicBool::new(true), &stopped);

        let seen = watched.seen();
        assert_eq!(found.len(), 2);
        assert_eq!((seen.rules, seen.files, seen.bytes), (3, 3, 12));
        assert!(
            ["Caches", "Logs"].contains(&seen.latest.as_str()),
            "{seen:?}"
        );
        assert_eq!(stopped.seen(), Seen::default());
    }

    /// Says every key is there and sets the flag it holds when it is asked.
    struct StopsWhenAsked<'run>(&'run AtomicBool);

    impl Registry for StopsWhenAsked<'_> {
        fn key_exists(&self, _key: &RegistryKey) -> bool {
            self.0.store(true, Ordering::Relaxed);
            true
        }
    }

    #[test]
    fn scan_told_to_stop_while_a_rule_is_looked_at_walks_none_of_its_targets() {
        let tree = Tree::new();
        tree.file(r"Cache\a.tmp", 1);
        let root = tree.root.display();
        let source =
            format!("[Caches *]\nDetect=HKCU\\Software\\Any\nFileKey1={root}\\Cache|*.tmp");
        let all = rules(&source);
        let stop = AtomicBool::new(false);
        let scanner = Scanner::new(Environment::default(), StopsWhenAsked(&stop));

        let stopped = scanner.scan_all_until(&all, &stop);

        assert_eq!(stopped.len(), 1);
        assert_eq!((stopped[0].1.len(), stopped[0].1.was_stopped), (0, true));
        assert_eq!(stopped[0].1.problems, []);
        let whole = scanner.scan(&all[0]);
        assert_eq!((whole.len(), whole.was_stopped), (1, false));
    }

    #[test]
    fn rule_without_detections_never_applies() {
        let tree = Tree::new();

        assert!(!scanner(&tree).applies(&Rule::new("Bare")));
    }

    #[test]
    fn scan_all_scans_the_rules_that_apply_and_keeps_their_order() {
        let tree = Tree::new();
        let first = tree.file(r"A\a.tmp", 1);
        let third = tree.file(r"C\c.tmp", 4);
        tree.file(r"B\b.tmp", 2);
        let all = rules(
            r"[Zulu *]
DetectFile=%Root%\A
FileKey1=%Root%\A|*.tmp

[Skipped *]
DetectFile=%Root%\Absent
FileKey1=%Root%\B|*.tmp

[Alpha *]
Detect=HKCU\Software\Installed
FileKey1=%Root%\C|*.tmp
",
        );

        let scans = scanner(&tree).scan_all(&all);

        let summary: Vec<(&str, Vec<(PathBuf, u64)>)> = scans
            .iter()
            .map(|(rule, scan)| (rule.name.as_str(), files(scan)))
            .collect();
        let expected = [
            ("Zulu", vec![file(first, 1)]),
            ("Alpha", vec![file(third, 4)]),
        ];
        assert_eq!(summary, expected);
    }
}

#[cfg(unix)]
#[cfg(test)]
mod unix_tests {
    use super::*;
    use crate::journal::Journal;
    use crate::registry::SystemRegistry;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::UNIX_EPOCH;

    #[test]
    fn unix_detection_rechecks_the_path_after_a_pinned_project_moves() {
        let tree = tempfile::tempdir().unwrap();
        let root = tree.path().canonicalize().unwrap();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        let alias = root.join("alias");
        symlink(&project, &alias).unwrap();
        let scanner = Scanner::new(
            Environment::default().with("Home", root.to_str()),
            SystemRegistry,
        )
        .projects(&[
            project.clone(),
            alias,
            root.join("absent"),
            root.join("*"),
            PathBuf::from("relative"),
        ]);
        assert_eq!(scanner.bases.len(), 2);
        assert!(!scanner.missing_at_base(&project));
        assert!(!scanner.missing_at_base(&project.join("*")));
        let marker = project.join("marker");
        assert!(scanner.missing_at_base(&marker));
        let mut rule = Rule::new("project");
        rule.detections.push(Detection::RegistryKey(
            r"HKCU\Software\Example".parse().unwrap(),
        ));
        rule.detections
            .push(Detection::Path("%DesiltProject%/marker".parse().unwrap()));
        assert!(!scanner.applies(&rule));
        fs::rename(&project, root.join("old")).unwrap();
        fs::create_dir(&project).unwrap();
        fs::write(&marker, b"new").unwrap();
        assert!(scanner.missing_at_base(&marker));
        assert!(scanner.applies(&rule));
    }

    fn cache_rule(recursion: Recursion) -> Rule {
        let mut rule = Rule::new("cache");
        rule.file_targets.push(FileTarget {
            directory: "%Home%/cache".parse().unwrap(),
            masks: vec!["*".parse().unwrap()],
            recursion,
        });
        rule
    }

    #[test]
    fn recursive_cleanup_rechecks_missing_bases_and_refuses_a_new_link() {
        let tree = tempfile::tempdir().unwrap();
        let home = tree.path().canonicalize().unwrap();
        let cache = home.join("cache");
        let missing = home.join("future");
        fs::create_dir(&cache).unwrap();
        let file = cache.join("old");
        fs::write(&file, b"kept").unwrap();
        let environment = Environment::default()
            .with("Home", home.to_str())
            .with("Future", missing.to_str());
        let scanner = Scanner::new(environment.clone(), SystemRegistry);
        let mut rule = cache_rule(Recursion::Recurse);
        assert_eq!(scanner.scan(&rule).len(), 1);
        symlink(&cache, &missing).unwrap();
        assert_eq!(
            scanner.clean(&rule).problems,
            [ScanProblem::Protected(cache.clone())]
        );
        let unexamined = Scanner::new(environment, SystemRegistry);
        assert_eq!(
            unexamined.clean(&rule).problems,
            [ScanProblem::Protected(cache)]
        );
        rule.file_targets[0].directory = "%Home%".parse().unwrap();
        assert_eq!(
            scanner.clean(&rule).problems,
            [ScanProblem::Protected(home)]
        );
        rule.file_targets[0].directory = "%Unknown%/cache".parse().unwrap();
        assert!(matches!(
            scanner.clean(&rule).problems.as_slice(),
            [ScanProblem::Unresolved { .. }]
        ));
        assert_eq!(fs::read(file).unwrap(), b"kept");
    }

    #[test]
    fn a_resumed_clean_keeps_files_and_directories_added_after_the_scan() {
        let tree = tempfile::tempdir().unwrap();
        let home = tree.path().canonicalize().unwrap();
        let cache = home.join("cache");
        fs::create_dir(&cache).unwrap();
        let empty = cache.join("empty");
        fs::create_dir(&empty).unwrap();
        for name in ["one", "two"] {
            fs::write(cache.join(name), b"old").unwrap();
        }
        let scanner = Scanner::new(
            Environment::default().with("Home", home.to_str()),
            SystemRegistry,
        )
        .identifying();
        let rule = cache_rule(Recursion::RemoveSelf);
        let listed = scanner.scan(&rule);
        assert_eq!(listed.len(), 2);
        let later = cache.join("later");
        let new_file = cache.join("new");
        fs::create_dir(&later).unwrap();
        fs::write(&new_file, b"kept").unwrap();
        let mut journal = Journal::create_in(&home, UNIX_EPOCH).unwrap();
        let next = Rule::new("next");
        for interrupt in [true, false] {
            let stop = AtomicBool::new(false);
            let mut finished = Vec::new();
            let ended = scanner.clean_all_watched(
                [(&rule, Some(&listed)), (&next, None)],
                &mut journal,
                &stop,
                Some(&|size| {
                    assert_eq!(size, Some(3));
                    stop.store(interrupt, Ordering::Relaxed);
                }),
                |_, result| {
                    assert_eq!(result.problems, []);
                    finished.push(result.len());
                },
            );
            ended.written.unwrap();
            assert_eq!(ended.was_stopped, interrupt);
            assert_eq!(finished, if interrupt { vec![1] } else { vec![1, 0] });
            assert_eq!(fs::read(&new_file).unwrap(), b"kept");
            assert!(later.is_dir());
            assert_eq!(empty.exists(), interrupt);
        }
        assert_eq!(scanner.clean(&rule).len(), 1);
        assert!(!cache.exists());
    }

    #[test]
    fn journal_failure_prevents_even_an_attempt_and_shared_directories_refuse_removal() {
        let tree = tempfile::tempdir().unwrap();
        let home = tree.path().canonicalize().unwrap();
        let cache = home.join("cache");
        fs::create_dir(&cache).unwrap();
        let file = cache.join("old");
        let excluded = cache.join("excluded");
        let protected = cache.join("logins.json");
        for path in [&file, &excluded, &protected] {
            fs::write(path, b"kept").unwrap();
        }
        let scanner = Scanner::new(
            Environment::default().with("Home", home.to_str()),
            SystemRegistry,
        )
        .excluding(std::slice::from_ref(&excluded));
        let rule = cache_rule(Recursion::Flat);
        let stop = AtomicBool::new(false);
        let broken = crate::journal::testing::flaky_journal(usize::MAX, 1).unwrap();
        let attempted = AtomicBool::new(false);
        let report = |_| attempted.store(true, Ordering::Relaxed);
        let mut remove = Pass::new(Mode::Remove, &stop);
        remove.on_file = Some(&report);
        let failed = scanner.run(&rule, remove.telling(&broken));
        assert!(!attempted.load(Ordering::Relaxed));
        assert!(failed.was_stopped);
        assert_eq!(failed.problems, [ScanProblem::Protected(protected.clone())]);
        assert_eq!(fs::read(&file).unwrap(), b"kept");

        fs::set_permissions(&cache, fs::Permissions::from_mode(0o777)).unwrap();
        let journal = Journal::create_in(&home, UNIX_EPOCH).unwrap();
        for pass in [remove, remove.telling(&journal)] {
            let result = scanner.run(&rule, pass);
            assert!(attempted.swap(false, Ordering::Relaxed));
            assert_eq!(
                result.problems,
                [
                    ScanProblem::Protected(protected.clone()),
                    ScanProblem::Undeletable(file.clone())
                ]
            );
            assert!(result.is_empty());
        }
        journal.sync().unwrap();
        assert!(
            fs::read_to_string(journal.path())
                .unwrap()
                .contains("~ not deleted: ")
        );
        assert_eq!(fs::read(&excluded).unwrap(), b"kept");
        assert_eq!(fs::read(file).unwrap(), b"kept");
    }
}
