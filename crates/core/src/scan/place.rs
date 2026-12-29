//! Where a pattern leads: the bases no recursive target may reach, and what exclusions cover.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::handle::Directory;
use crate::resolve::{Found, Frontier, Refusal};
use crate::wildcard::{Folding, Wildcard};

/// A directory as a pattern names it: the real path the pattern was followed to and the names
/// it has below that.
#[derive(Debug, Clone)]
pub(super) struct Place {
    /// In the `\\?\` form.
    base: PathBuf,
    rest: Vec<Wildcard>,
    /// Pinned unless it serves a read-only scan, so that `base` stays where it is.
    anchor: Arc<Directory>,
}

impl Place {
    pub(super) fn of(frontier: Frontier) -> Self {
        Self {
            base: frontier.path,
            rest: broad(&frontier.rest),
            anchor: frontier.directory,
        }
    }

    pub(super) fn at(found: Found) -> Self {
        Self {
            base: found.path,
            rest: Vec::new(),
            anchor: found.directory,
        }
    }

    /// Whether the pattern has names that led nowhere yet, so that it is worth following again.
    pub(super) fn has_names_left(&self) -> bool {
        !self.rest.is_empty()
    }

    /// Whether the place is `path` or something below it.
    pub(super) fn lies_at_or_below(&self, path: &Path) -> bool {
        let mut rest = self.rest.iter();
        let fits = |name: &OsStr| {
            let wildcard = rest.next();
            wildcard.is_some_and(|wildcard| wildcard.matches(&name.to_string_lossy()))
        };
        let on_the_way = path.strip_prefix(&self.base);
        self.base.starts_with(path) || on_the_way.is_ok_and(|names| names.iter().all(fits))
    }
}

#[derive(Debug, Clone)]
pub(super) struct Base {
    pub(super) named: PathBuf,
    pub(super) place: Place,
}

impl Base {
    /// A miss at a pinned base can rule a detection out. All matches still go through the resolver.
    pub(super) fn missing_child(&self, pattern: &Path) -> bool {
        use crate::protect::{is_protected, lies_in_protected, name_of};

        let Some(child) = pattern
            .strip_prefix(&self.named)
            .ok()
            .and_then(|rest| rest.iter().next())
            .and_then(OsStr::to_str)
        else {
            return false;
        };
        !self.place.has_names_left()
            && !Wildcard::is_pattern(child)
            && !lies_in_protected(&self.place.base)
            && !is_protected(name_of(&self.place.base), child)
            && matches!(self.place.anchor.contains(child), Ok(false))
    }
}

/// A base as far as it can be vouched for: `None` for one on a missing volume, behind a link,
/// past a directory that cannot be held, or missing below a case-sensitive directory.
pub(super) fn examined(frontier: Result<Option<Frontier>, Refusal>) -> Option<Frontier> {
    let is_certain = |frontier: &Frontier| {
        cfg!(unix) || frontier.rest.is_empty() || !frontier.directory.is_case_sensitive()
    };
    frontier.ok().flatten().filter(is_certain)
}

pub(super) struct Shield {
    pub(super) place: Place,
    pub(super) masks: Vec<Wildcard>,
}

/// What one exclusion has yet to see below a target root before it covers a directory.
pub(super) struct Trail<'rule> {
    literal: Vec<Wildcard>,
    rest: &'rule [Wildcard],
    masks: &'rule [Wildcard],
}

impl<'rule> Trail<'rule> {
    /// `None` when the exclusion can cover nothing at the root or below it.
    pub(super) fn below(shield: &'rule Shield, root: &Path) -> Option<Self> {
        let literal = |name: &OsStr| Wildcard::new(&name.to_string_lossy(), Folding::Broad);
        let place = &shield.place;
        if let Ok(down) = place.base.strip_prefix(root) {
            return Some(Self {
                literal: down.iter().map(literal).collect(),
                rest: &place.rest,
                masks: &shield.masks,
            });
        }
        let up = root.strip_prefix(&place.base).ok()?;
        let mut rest = place.rest.iter();
        let fits = |name: &OsStr| {
            let wildcard = rest.next();
            wildcard.is_none_or(|wildcard| wildcard.matches(&name.to_string_lossy()))
        };
        let leads_here = up.iter().all(fits);
        leads_here.then_some(Self {
            literal: Vec::new(),
            rest: rest.as_slice(),
            masks: &shield.masks,
        })
    }

    fn len(&self) -> usize {
        self.literal.len() + self.rest.len()
    }

    fn fits(&self, taken: usize, name: &str) -> bool {
        let rest = || self.rest.get(taken - self.literal.len());
        let wildcard = self.literal.get(taken).or_else(rest);
        wildcard.is_some_and(|wildcard| wildcard.matches(name))
    }
}

/// How many names of a trail the path to a directory has matched.
#[derive(Clone, Copy)]
pub(super) struct Step {
    pub(super) trail: usize,
    pub(super) taken: usize,
}

/// The steps of the directory `name` inside a directory that has `steps`.
pub(super) fn below(trails: &[Trail], steps: &Arc<[Step]>, name: &str) -> Arc<[Step]> {
    let covers = |step: &Step| step.taken == trails[step.trail].len();
    if steps.iter().all(covers) {
        return Arc::clone(steps);
    }
    let onward = |step: &Step| {
        let advances = !covers(step) && trails[step.trail].fits(step.taken, name);
        let taken = step.taken + usize::from(advances);
        (covers(step) || advances).then_some(Step { taken, ..*step })
    };
    steps.iter().filter_map(onward).collect()
}

pub(super) fn is_shielded(trails: &[Trail], steps: &[Step], name: &str) -> bool {
    steps.iter().any(|step| {
        let trail = &trails[step.trail];
        step.taken == trail.len() && trail.masks.iter().any(|mask| mask.matches(name))
    })
}

fn broad(names: &[String]) -> Vec<Wildcard> {
    let names = names.iter();
    names
        .map(|name| Wildcard::new(name, Folding::Broad))
        .collect()
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use rstest::rstest;

    use super::*;
    use crate::environment::{Environment, ExpandError};
    use crate::handle::{Buffer, Hold};
    use crate::scan::fixture::{
        FakeRegistry, cleaned, file, files, found, rule, rules, scanner, snapshot, with_base,
    };
    use crate::scan::{Mode, Pass, RuleScan, ScanProblem, Scanner, Search};
    use crate::testing::{Tree, deleter, missing_drive, set_short_name, short_name};

    #[test]
    fn clean_keeps_what_an_exclusion_covers() {
        let tree = Tree::new();
        let removable = tree.file(r"Cache\old.db", 1);
        let kept = tree.file(r"Cache\Kept\state.db", 2);
        let named = tree.file(r"Cache\Deep\keep.db", 3);

        let removed = cleaned(
            &tree,
            "FileKey1=%Root%\\Cache|*.db|REMOVESELF\nExcludeKey1=PATH|%Root%\\Cache\\Kept\\|*\nExcludeKey2=FILE|%Root%\\Cache\\|keep.db",
        );

        assert_eq!(removed, [removable]);
        assert_eq!(fs::read(kept).unwrap(), vec![b'x'; 2]);
        assert_eq!(fs::read(named).unwrap(), vec![b'x'; 3]);
    }

    #[test]
    fn native_scanner_protects_a_recursive_profile_root() {
        let tree = Tree::new();
        let file = tree.file(r"Profile\settings.tmp", 12);
        let root = tree.root.to_str().unwrap();
        let scanner = Scanner::new(
            Environment::default().with("Root", [root]),
            crate::registry::SystemRegistry,
        );
        let target = rule("FileKey1=%Root%|*.tmp|RECURSE");
        let expected = RuleScan::new(vec![], vec![ScanProblem::Protected(tree.root.clone())]);
        assert_eq!(scanner.scan(&target), expected);
        assert_eq!(scanner.clean(&target), expected);
        assert_eq!(fs::read(file).unwrap(), vec![b'x'; 12]);
    }

    #[test]
    fn recursive_target_on_a_base_directory_or_above_one_is_refused() {
        let tree = Tree::new();
        tree.file("top.tmp", 1);
        tree.file(r"First\Vendor\a.tmp", 1);
        tree.file(r"First\b.tmp", 1);
        tree.directory("Second");
        let before = snapshot(&tree.root);
        let scanner = scanner(&tree);
        let cases = [
            (r"FileKey1=%Root%|*.tmp|RECURSE", tree.root.clone()),
            (r"FileKey1=%Root%\First|*|REMOVESELF", tree.path("First")),
            (r"FileKey1=%Root%\Fir*|*.tmp|RECURSE", tree.path("First")),
        ];

        for (lines, base) in cases {
            let expected = RuleScan::new(vec![], vec![ScanProblem::Protected(base)]);
            assert_eq!(scanner.scan(&rule(lines)), expected, "{lines}");
            assert_eq!(scanner.clean(&rule(lines)), expected, "{lines}");
        }
        assert_eq!(snapshot(&tree.root), before);
    }

    #[test]
    fn target_on_a_base_directory_is_allowed_without_recursion_and_below_it_with_recursion() {
        let tree = Tree::new();
        let top = tree.file("top.tmp", 1);
        let direct = tree.file(r"First\b.tmp", 1);
        let nested = tree.file(r"First\Vendor\Deep\a.tmp", 1);
        tree.directory("Second");

        assert_eq!(found(&tree, r"FileKey1=%Root%|*.tmp"), [top]);
        assert_eq!(found(&tree, r"FileKey1=%Root%\First|*.tmp"), [direct]);
        assert_eq!(
            found(&tree, r"FileKey1=%Root%\First\Vendor|*.tmp|RECURSE"),
            [nested]
        );
    }

    #[test]
    fn recursive_target_on_a_volume_root_is_refused_whatever_the_variables_are() {
        let tree = Tree::new();
        let drive = tree.root.ancestors().last().unwrap().to_str().unwrap();
        let scanner = Scanner::new(Environment::default(), FakeRegistry(vec![]));
        let [rule] = rules(&format!(
            "[Rule *]\nDetectFile={drive}\nFileKey1={drive}|no-such-file-7f3a9c.tmp|RECURSE"
        ))
        .try_into()
        .unwrap();

        let expected = RuleScan::new(vec![], vec![ScanProblem::Protected(PathBuf::from(drive))]);
        assert_eq!(scanner.scan(&rule), expected);
        assert_eq!(scanner.clean(&rule), expected);
    }

    fn assert_recursion_is_refused(scanner: &Scanner<FakeRegistry>, tree: &Tree, base: &Path) {
        let log = tree.file(r"Cache\Deep\app.log", 1);
        let before = snapshot(&tree.root);
        let recursive = rule(r"FileKey1=%Root%\Cache\Deep|*.log|REMOVESELF");
        let flat = rule(r"FileKey1=%Root%\Cache\Deep|*.log");
        let expected = RuleScan::new(
            vec![],
            vec![ScanProblem::Protected(tree.path(r"Cache\Deep"))],
        );

        assert_eq!(scanner.unexamined(), [base.to_owned()]);
        assert_eq!(scanner.scan(&recursive), expected);
        assert_eq!(scanner.clean(&recursive), expected);
        assert_eq!(snapshot(&tree.root), before);
        assert_eq!(files(&scanner.scan(&flat)), [file(log, 1)]);
    }

    #[test]
    fn recursive_targets_are_refused_when_a_base_directory_cannot_be_pinned() {
        let tree = Tree::new();
        let base = tree.directory("Base");
        let holder = deleter(&base);

        let scanner = with_base(&tree, &base);
        drop(holder);

        assert_recursion_is_refused(&scanner, &tree, &base);
    }

    #[test]
    fn recursive_targets_are_refused_when_a_base_directory_lies_behind_a_junction() {
        let tree = Tree::new();
        tree.directory(r"Real\Base");
        tree.junction("Link", &tree.path("Real"));
        let base = tree.path(r"Link\Base");

        let scanner = with_base(&tree, &base);

        assert_recursion_is_refused(&scanner, &tree, &base);
    }

    #[test]
    fn recursive_targets_are_refused_when_a_base_directory_is_on_a_missing_drive() {
        let tree = Tree::new();
        let base = missing_drive().join("Base");

        let scanner = with_base(&tree, &base);

        assert_recursion_is_refused(&scanner, &tree, &base);
    }

    #[test]
    fn recursive_targets_are_refused_when_a_base_directory_lies_in_a_case_sensitive_one() {
        let tree = Tree::new();
        tree.directory("Sensitive");
        tree.make_case_sensitive("Sensitive");
        let base = tree.directory(r"Sensitive\Base");

        let scanner = with_base(&tree, &base);

        assert_recursion_is_refused(&scanner, &tree, &base);
    }

    #[test]
    fn base_directory_that_is_missing_is_protected_also_after_it_appears() {
        let tree = Tree::new();
        tree.directory("Above");
        let scanner = with_base(&tree, &tree.path(r"Above\Base"));
        let clean = |directory: &str| {
            let lines = format!(r"FileKey1=%Root%\{directory}|*.tmp|REMOVESELF");
            scanner.clean(&rule(&lines))
        };
        let refused =
            |path: &str| RuleScan::new(vec![], vec![ScanProblem::Protected(tree.path(path))]);

        let while_missing = clean("Above");
        let junk = tree.file(r"Above\Base\Deep\a.tmp", 1);
        let before = snapshot(&tree.root);

        assert_eq!(scanner.unexamined(), Vec::<PathBuf>::new());
        assert_eq!(while_missing, refused("Above"));
        assert_eq!(clean("Above"), refused("Above"));
        assert_eq!(clean(r"Above\BASE"), refused(r"Above\Base"));
        assert_eq!(snapshot(&tree.root), before);
        assert_eq!(files(&clean(r"Above\Base\Deep")), [file(junk, 1)]);
    }

    #[rstest]
    #[case::target_above(r"%Root%\Cache")]
    #[case::target_inside(r"%Root%\Cache\Vendor\Kept Database")]
    fn exclusion_spelled_through_a_short_name_below_a_wildcard_is_honoured(#[case] target: &str) {
        let tree = Tree::new();
        let kept = tree.file(r"Cache\Vendor\Kept Database\state.db", 2);
        let old = tree.file(r"Cache\Vendor\old.db", 1);
        let alias = short_name(&tree.path(r"Cache\Vendor\Kept Database"));
        assert_ne!(alias, "Kept Database");
        let exclusion = format!(r"%Root%\Cache\*\{alias}\");
        let lines = format!("FileKey1={target}|*.db|RECURSE\nExcludeKey1=PATH|{exclusion}|*.db");

        let scan = scanner(&tree).clean(&rule(&lines));

        assert_eq!(scan.problems, []);
        assert_eq!(fs::read(kept).unwrap(), vec![b'x'; 2]);
        assert_eq!(old.exists(), target != r"%Root%\Cache");
    }

    #[test]
    fn link_that_appears_on_an_exclusion_path_after_the_rule_started_does_not_refuse_it() {
        let tree = Tree::new();
        let junk = tree.file(r"Cache\a.tmp", 1);
        let precious = tree.file(r"Documents\b.tmp", 1);
        let scanner = scanner(&tree);
        let rule =
            rule("FileKey1=%Root%\\Cache|*.tmp|RECURSE\nExcludeKey1=PATH|%Root%\\Cache\\K*\\|*");
        let mut search = Search::default();
        let never = AtomicBool::new(false);

        let shields = scanner.shields(&rule, Hold::Pinned, &mut search.buffer);
        let shields = shields.unwrap();
        tree.junction(r"Cache\Kept", &tree.path("Documents"));
        let target = &rule.file_targets[0];
        scanner.search(
            target,
            &shields,
            Pass::new(Mode::Remove, &never),
            false,
            &mut search,
        );
        let started_later = scanner.clean(&rule);

        assert_eq!(search.problems, []);
        assert!(!junk.exists());
        assert_eq!(fs::read(precious).unwrap(), vec![b'x'; 1]);
        assert_eq!(
            started_later.problems,
            [ScanProblem::Unreadable(tree.path(r"Cache\Kept"))]
        );
    }

    #[test]
    fn base_that_appears_under_a_long_name_with_the_alias_its_variable_spells_is_protected() {
        let tree = Tree::new();
        tree.directory("Above");
        let scanner = with_base(&tree, &tree.path(r"Above\BASE~1"));
        let appeared = tree.directory(r"Above\Long Base Name");
        tree.file(r"Above\Long Base Name\Deep\a.tmp", 1);
        set_short_name(&appeared, "BASE~1");
        let before = snapshot(&tree.root);

        for directory in [r"Above\Long Base Name", r"Above\BASE~1", "Above"] {
            let lines = format!(r"FileKey1=%Root%\{directory}|*.tmp|REMOVESELF");
            let scan = scanner.clean(&rule(&lines));

            assert_eq!(files(&scan), [], "{directory}");
            assert!(
                matches!(scan.problems.as_slice(), [ScanProblem::Protected(_)]),
                "{directory}"
            );
        }
        assert_eq!(snapshot(&tree.root), before);
        let below = scanner.clean(&rule(r"FileKey1=%Root%\Above\Long Base Name\Deep|*.tmp"));
        assert_eq!(below.len(), 1);
    }

    #[test]
    fn recursive_targets_are_refused_once_a_missing_base_falls_below_a_case_sensitive_directory() {
        let tree = Tree::new();
        tree.directory("Above");
        let scanner = with_base(&tree, &tree.path(r"Above\Missing"));
        let junk = tree.file(r"Cache\Deep\a.tmp", 1);
        let rule = rule(r"FileKey1=%Root%\Cache\Deep|*.tmp|REMOVESELF");

        let before_the_switch = scanner.scan(&rule);
        tree.make_case_sensitive("Above");
        let after_the_switch = scanner.clean(&rule);

        assert_eq!(files(&before_the_switch), [file(junk.clone(), 1)]);
        assert_eq!(files(&after_the_switch), []);
        assert_eq!(
            after_the_switch.problems,
            [ScanProblem::Protected(tree.path(r"Cache\Deep"))]
        );
        assert!(junk.is_file());
    }

    #[test]
    fn base_that_appeared_has_to_be_pinned_and_stays_pinned_while_a_target_is_cleaned() {
        let tree = Tree::new();
        tree.directory("Above");
        let base = tree.path(r"Above\Base");
        let scanner = with_base(&tree, &base);
        let junk = tree.file(r"Cache\Deep\a.tmp", 1);
        let rule = rule(r"FileKey1=%Root%\Cache\Deep|*.tmp|RECURSE");
        let refused = [ScanProblem::Protected(tree.path(r"Cache\Deep"))];
        fs::create_dir(&base).unwrap();
        let holder = deleter(&base);

        let listed = scanner.scan(&rule);
        let cleaned = scanner.clean(&rule);
        drop(holder);
        let directory = &rule.file_targets[0].directory;
        let roots = scanner.roots(directory, Hold::Pinned, &mut Buffer::default());
        let [root] = roots.unwrap().0.try_into().unwrap();
        let bases_held = scanner.clear_of_bases(&root, Hold::Pinned).unwrap();
        let renamed = fs::rename(&base, tree.path(r"Above\Moved"));
        drop((bases_held, root));

        assert_eq!(files(&listed), [file(junk.clone(), 1)]);
        assert_eq!(
            (files(&cleaned), cleaned.problems),
            (vec![], refused.to_vec())
        );
        assert_eq!(renamed.unwrap_err().raw_os_error(), Some(32));
        fs::rename(&base, tree.path(r"Above\Moved")).unwrap();
        assert_eq!(files(&scanner.clean(&rule)), [file(junk, 1)]);
    }

    #[test]
    fn base_directory_cannot_be_replaced_while_the_scanner_lives() {
        let tree = Tree::new();
        let base = tree.directory(r"Above\Base");
        let scanner = with_base(&tree, &base);

        let renamed = fs::rename(&base, tree.path(r"Above\OldBase"));
        let removed = fs::remove_dir(&base);
        let renamed_above = fs::rename(tree.path("Above"), tree.path("OldAbove"));

        assert_eq!(scanner.unexamined(), Vec::<PathBuf>::new());
        assert_eq!(renamed.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(removed.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(renamed_above.unwrap_err().raw_os_error(), Some(5));
        drop(scanner);
        fs::rename(tree.path("Above"), tree.path("OldAbove")).unwrap();
    }

    #[test]
    fn excluded_directory_cannot_be_replaced_while_its_rule_is_being_cleaned() {
        let tree = Tree::new();
        let kept = tree.directory(r"Cache\Kept");
        let moved = tree.path(r"Cache\OldKept");
        let scanner = scanner(&tree);
        let rule =
            rule("FileKey1=%Root%\\Cache|*|RECURSE\nExcludeKey1=PATH|%Root%\\Cache\\Kept\\|*");
        let shields = |hold| {
            scanner
                .shields(&rule, hold, &mut Buffer::default())
                .unwrap()
        };

        let listing = shields(Hold::Shared);
        fs::rename(&kept, &moved).unwrap();
        fs::rename(&moved, &kept).unwrap();
        drop(listing);
        let removing = shields(Hold::Pinned);
        let renamed = fs::rename(&kept, &moved);
        let removed = fs::remove_dir(&kept);

        assert_eq!(renamed.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(removed.unwrap_err().raw_os_error(), Some(32));
        drop(removing);
        fs::rename(&kept, &moved).unwrap();
        fs::remove_dir(&moved).unwrap();
    }

    #[rstest]
    #[case::above_the_exclusion(r"%Root%\Cache", r"%Root%\Cache\Kept\Inner\")]
    #[case::the_excluded_directory(r"%Root%\Cache\Kept\Inner", r"%Root%\Cache\Kept\Inner\")]
    #[case::below_the_exclusion(r"%Root%\Cache\Kept\Inner\Deeper", r"%Root%\Cache\K*\INNER\")]
    #[case::through_wildcards(r"%Root%\Cache", r"%Root%\Cache\K?pt\Inn*\")]
    fn exclusion_that_appears_after_the_rule_started_is_honoured(
        #[case] target: &str,
        #[case] exclusion: &str,
    ) {
        let tree = Tree::new();
        let old = tree.file(r"Cache\old.db", 1);
        let scanner = scanner(&tree);
        let lines = format!("FileKey1={target}|*.db|RECURSE\nExcludeKey1=PATH|{exclusion}|*.db");
        let rule = rule(&lines);
        let mut search = Search::default();
        let never = AtomicBool::new(false);

        let shields = scanner.shields(&rule, Hold::Pinned, &mut search.buffer);
        let shields = shields.unwrap();
        let kept = tree.file(r"Cache\Kept\Inner\state.db", 2);
        let deeper = tree.file(r"Cache\Kept\Inner\Deeper\state.db", 2);
        let beside = tree.file(r"Cache\Kept\beside.db", 1);
        let target = &rule.file_targets[0];
        scanner.search(
            target,
            &shields,
            Pass::new(Mode::Remove, &never),
            false,
            &mut search,
        );

        let reaches_the_rest = target.directory.as_str() == r"%Root%\Cache";
        assert_eq!(search.problems, []);
        assert_eq!(fs::read(kept).unwrap(), vec![b'x'; 2]);
        assert_eq!(fs::read(deeper).unwrap(), vec![b'x'; 2]);
        assert_eq!(old.exists(), !reaches_the_rest);
        assert_eq!(beside.exists(), !reaches_the_rest);
    }

    #[test]
    fn exclusion_that_appears_beside_the_target_does_not_cover_it() {
        let tree = Tree::new();
        tree.directory("Cache");
        let scanner = scanner(&tree);
        let rule = rule(
            "FileKey1=%Root%\\Cache\\Other|*.db|RECURSE\nExcludeKey1=PATH|%Root%\\Cache\\Kept\\|*.db",
        );
        let mut search = Search::default();
        let never = AtomicBool::new(false);

        let shields = scanner.shields(&rule, Hold::Pinned, &mut search.buffer);
        let shields = shields.unwrap();
        let junk = tree.file(r"Cache\Other\Deep\junk.db", 1);
        let kept = tree.file(r"Cache\Kept\state.db", 1);
        let target = &rule.file_targets[0];
        scanner.search(
            target,
            &shields,
            Pass::new(Mode::Remove, &never),
            false,
            &mut search,
        );

        assert_eq!(search.problems, []);
        assert!(!junk.exists());
        assert!(kept.exists());
    }

    #[test]
    fn target_ignores_ascii_letter_case_only_and_exclusion_ignores_every_letter_case() {
        let tree = Tree::new();
        let ascii = tree.file(r"Cache\OLD.LOG", 1);
        tree.file(r"Cache\ОТЧЁТ.ЖУРНАЛ", 1);
        tree.file(r"Профиль 1\КЛЮЧ.DB", 1);
        let removable = tree.file(r"Профиль 1\old.db", 1);

        assert_eq!(
            found(&tree, r"FileKey1=%Root%\cache|*.log;*.журнал"),
            [ascii]
        );
        assert_eq!(
            found(
                &tree,
                "FileKey1=%Root%\\Профиль 1|*.db\nExcludeKey1=FILE|%Root%\\ПРОФИЛЬ*\\|ключ.db"
            ),
            [removable]
        );
    }

    #[test]
    fn file_exclusion_protects_the_named_file_in_the_whole_tree() {
        let tree = Tree::new();
        let removable = tree.file(r"Cache\old.log", 1);
        tree.file(r"Cache\keep.log", 1);
        tree.file(r"Cache\Deep\KEEP.LOG", 1);
        let deep = tree.file(r"Cache\Deep\old.log", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Cache|*.log|RECURSE\nExcludeKey1=FILE|%Root%\\Cache\\|keep.log",
        );

        assert_eq!(files, [removable, deep]);
    }

    #[test]
    fn path_exclusion_protects_fitting_files_in_the_whole_tree() {
        let tree = Tree::new();
        tree.file(r"Cache\Kept\state.db", 1);
        tree.file(r"Cache\Kept\Deep\Deeper\state.ini", 1);
        let unprotected_name = tree.file(r"Cache\Kept\trace.log", 1);
        let outside = tree.file(r"Cache\state.db", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Cache|*|REMOVESELF\nExcludeKey1=PATH|%Root%\\Cache\\Kept\\|*.db;*.ini",
        );

        assert_eq!(files, [outside, unprotected_name]);
    }

    #[test]
    fn exclusion_above_the_target_protects_what_the_target_reaches() {
        let tree = Tree::new();
        tree.file(r"Vendor\Cache\keep.db", 1);
        tree.file(r"Vendor\Cache\Deep\keep.db", 1);
        let removable = tree.file(r"Vendor\Cache\old.db", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Vendor\\Cache|*.db|RECURSE\nExcludeKey1=PATH|%Root%\\Vendor\\|keep.db",
        );

        assert_eq!(files, [removable]);
    }

    #[test]
    fn exclusion_does_not_reach_a_sibling_whose_name_starts_the_same() {
        let tree = Tree::new();
        tree.file(r"Top\Cache\keep.log", 1);
        let sibling = tree.file(r"Top\CacheExtra\keep.log", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Top|*.log|RECURSE\nExcludeKey1=PATH|%Root%\\Top\\Cache|*",
        );

        assert_eq!(files, [sibling]);
    }

    #[test]
    fn exclusion_holds_across_letter_case_wildcards_and_long_paths() {
        let tree = Tree::new();
        let deep = vec!["d".repeat(60); 5].join("\\");
        tree.file(&format!(r"Moved\Profile 1\{deep}\keep.db"), 1);
        tree.file(r"Moved\Profile 2\keep.db", 1);
        let removable = tree.file(r"Moved\Profile 2\old.db", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Moved|*.db|RECURSE\nExcludeKey1=FILE|%ROOT%\\moved\\PROFILE*\\|KEEP.db",
        );

        assert_eq!(files, [removable]);
    }

    #[test]
    fn registry_exclusion_does_not_affect_files() {
        let tree = Tree::new();
        let log = tree.file(r"Cache\app.log", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Cache|*.log\nExcludeKey1=REG|HKCU\\Software\\Kept",
        );

        assert_eq!(files, [log]);
    }

    #[test]
    fn exclusion_that_cannot_be_worked_out_empties_the_whole_rule() {
        let tree = Tree::new();
        tree.file(r"Cache\app.log", 1);

        let scan = scanner(&tree).scan(&rule(
            "FileKey1=%Root%\\Cache|*.log\nExcludeKey1=FILE|%Nope%\\Cache\\|keep.log",
        ));

        let expected = ScanProblem::Unresolved {
            template: r"%Nope%\Cache\".parse().unwrap(),
            error: ExpandError::UnknownVariable("Nope".to_owned()),
        };
        assert_eq!(files(&scan), []);
        assert_eq!(scan.problems, [expected]);
    }

    #[test]
    fn exclusion_that_meets_a_junction_empties_the_whole_rule() {
        let tree = Tree::new();
        tree.file(r"Cache\app.log", 1);
        tree.directory(r"Real\Sub");
        let alias = tree.junction("Alias", &tree.path("Real"));
        let gone = tree.directory("Gone");
        let dangling = tree.junction("Dangling", &gone);
        fs::remove_dir(&gone).unwrap();
        let cases = [
            (r"%Root%\Alias\", &alias),
            (r"%Root%\Alias\Sub\", &alias),
            (r"%Root%\Ali*\Sub\", &alias),
            (r"%Root%\Dangling\", &dangling),
            (r"%Root%\Dangling\Sub\", &dangling),
        ];

        for (exclusion, link) in cases {
            let scan = scanner(&tree).scan(&rule(&format!(
                "FileKey1=%Root%\\Cache|*.log\nExcludeKey1=PATH|{exclusion}|*"
            )));

            assert_eq!(files(&scan), [], "{exclusion}");
            assert_eq!(
                scan.problems,
                [ScanProblem::Unreadable(link.clone())],
                "{exclusion}"
            );
        }
    }

    #[test]
    fn exclusion_under_a_directory_that_cannot_be_listed_empties_the_whole_rule() {
        let tree = Tree::new();
        tree.file(r"Cache\Kept\keep.tmp", 1);
        let _denied = tree.deny_listing("Cache");

        let scan = scanner(&tree).scan(&rule(
            "FileKey1=%Root%\\Cache\\Kept|*\nExcludeKey1=PATH|%Root%\\Cache\\*|keep.tmp",
        ));

        assert_eq!(files(&scan), []);
        assert_eq!(scan.problems, [ScanProblem::Unreadable(tree.path("Cache"))]);
    }

    #[test]
    fn exclusion_in_a_case_sensitive_directory_protects_every_spelling_of_its_name() {
        let tree = Tree::new();
        tree.directory("Sensitive");
        tree.make_case_sensitive("Sensitive");
        tree.file(r"Sensitive\cache\keep.db", 1);
        tree.file(r"Sensitive\CACHE\keep.db", 1);
        let removable = tree.file(r"Sensitive\cache\old.db", 1);

        let files = found(
            &tree,
            "FileKey1=%Root%\\Sensitive|*.db|RECURSE\nExcludeKey1=FILE|%Root%\\Sensitive\\Cache\\|keep.db",
        );

        assert_eq!(files, [removable]);
    }
}
