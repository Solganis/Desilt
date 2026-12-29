use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;

use super::{INSTALL, days_old, developer, installation, project_artifacts};
use crate::base::Base;
use crate::environment::Environment;
use crate::registry::SystemRegistry;
use crate::rule::DeveloperFilter;
use crate::scan::developer::{Filter, cutoff};
use crate::scan::{Mode, Pass, RuleScan, ScanProblem, Scanner, Search};

pub(super) struct Tree {
    _guard: TempDir,
    pub(super) root: PathBuf,
}

impl Tree {
    pub(super) fn new() -> Self {
        let guard = TempDir::new().unwrap();
        let root = guard.path().canonicalize().unwrap();
        Self {
            _guard: guard,
            root,
        }
    }

    pub(super) fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative.replace('\\', "/"))
    }

    pub(super) fn directory(&self, relative: &str) {
        let path = self.path(relative);
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&path)
            .unwrap();
    }

    pub(super) fn file(&self, relative: &str, size: usize) -> PathBuf {
        let path = self.path(relative);
        if let Some((parent, _)) = relative.rsplit_once(['\\', '/']) {
            self.directory(parent);
        }
        fs::write(&path, vec![b'x'; size]).unwrap();
        path
    }
}

// Unix ctime cannot be backdated. Advance only the cutoff for this read-only pass.
fn after_ninety_days(tree: &Tree, kind: DeveloperFilter) -> RuleScan {
    let (scanner, rules) = developer(tree);
    let stop = AtomicBool::new(false);
    let mut pass = Pass::new(Mode::List, &stop);
    pass.filter = Some(Filter {
        kind,
        before: Some(cutoff(0) + 86_400 * 10_000_000),
    });
    let mut search = Search::default();
    for rule in rules
        .iter()
        .filter(|rule| rule.developer_filter == Some(kind))
    {
        for target in &rule.file_targets {
            scanner.search(target, &[], pass, false, &mut search);
        }
    }
    RuleScan::new(search.found, search.problems)
}

#[test]
fn recent_metadata_keeps_backdated_project_files_and_old_environments_still_need_markers() {
    let tree = Tree::new();
    let artifacts = project_artifacts(&tree);
    let manifest = tree.file("Project/pyproject.toml", 1);
    days_old(&manifest, 95);
    assert!(!Filter::new(DeveloperFilter::Project).still_old(&manifest.metadata().unwrap()));
    let (scanner, rules) = developer(&tree);
    assert!(
        scanner
            .scan_all(&rules)
            .iter()
            .all(|(_, scan)| scan.is_empty())
    );
    let scan = || {
        let listed = after_ninety_days(&tree, DeveloperFilter::Project);
        let paths = listed
            .files()
            .map(|file| file.path())
            .collect::<BTreeSet<_>>();
        assert_eq!(listed.len(), paths.len());
        paths
    };
    let mut expected: BTreeSet<_> = artifacts.iter().cloned().collect();
    let rust = tree.path("Project/target/.rustc_info.json");
    let node = tree.path("Project/node_modules/.package-lock.json");
    assert!(expected.remove(&rust) && expected.remove(&node));
    assert_eq!(scan(), expected);
    tree.file("Project/Cargo.toml", 1);
    tree.file("Project/package.json", 1);
    expected.extend([rust, node]);
    assert_eq!(scan(), expected);
    tree.file("Project/.venv/.ENV", 1);
    assert!(expected.remove(&tree.path("Project/.venv/pyvenv.cfg")));
    assert_eq!(scan(), expected);
    assert!(artifacts.iter().all(|path| path.is_file()));
}

#[test]
fn an_old_npx_install_with_a_symlink_or_incomplete_listing_is_not_a_partial_candidate() {
    let tree = Tree::new();
    let files = installation(&tree);
    let scan = || after_ninety_days(&tree, DeveloperFilter::Npx);
    let listed = scan();
    assert_eq!(listed.len(), files.len());
    assert_eq!(
        listed
            .files()
            .map(|file| file.path())
            .collect::<BTreeSet<_>>(),
        files.iter().cloned().collect()
    );
    let lock = tree.file(&format!("{INSTALL}/concurrency.lock"), 1);
    assert!(scan().is_empty());
    fs::remove_file(lock).unwrap();
    let nested = files[2].parent().unwrap();
    let link = nested.join("linked");
    symlink(&tree.root, &link).unwrap();
    assert!(scan().is_empty());
    fs::remove_file(link).unwrap();
    fs::write(nested.join("invalid\nname"), b"bad").unwrap();
    let unread = scan();
    assert!(unread.is_empty());
    assert_eq!(
        unread.problems,
        [ScanProblem::Unreadable(tree.path(INSTALL))]
    );
}

#[test]
fn native_ide_log_location_requires_a_known_product_and_an_inactive_ide() {
    let tree = Tree::new();
    let root = tree.root.to_str().unwrap();
    let environment = Environment::default()
        .with("Home", [root])
        .with("LocalAppData", [root]);
    let scanner = Scanner::new(environment, SystemRegistry);
    let source = crate::native::bundled(Base::Developer).unwrap();
    let rules = Base::Developer.parse(&source).rules;
    let logs = rules
        .iter()
        .find(|rule| rule.developer_filter == Some(DeveloperFilter::IdeLog))
        .unwrap();
    #[cfg(target_os = "macos")]
    let (base, subfolder) = ("Library/Logs/JetBrains", "");
    #[cfg(target_os = "linux")]
    let (base, subfolder) = ("JetBrains", "log/");
    tree.file("idea.log.1", 1);
    let product = format!("{base}/PyCharm2026.3");
    let rotated = tree.file(&format!("{product}/{subfolder}idea.log.1"), 1);
    tree.file(&format!("{base}/Backup2026.3/{subfolder}idea.log.1"), 1);
    let listed = scanner.scan(logs);
    assert_eq!(
        listed.files().map(|file| file.path()).collect::<Vec<_>>(),
        [rotated]
    );
    tree.file(&format!("{product}/.lock"), 1);
    assert!(scanner.scan(logs).is_empty());
}

#[test]
fn partial_project_or_cache_listings_never_authorize_build_artifact_cleanup() {
    let tree = Tree::new();
    tree.file("Project/Cargo.toml", 1);
    let artifact = tree.file("Project/target/.rustc_info.json", 1);
    let scan = || after_ninety_days(&tree, DeveloperFilter::Project);
    assert_eq!(scan().len(), 1);
    for bad_name in ["Project/bad\nname", "Project/target/bad\nname"] {
        let invalid = tree.file(bad_name, 1);
        let result = scan();
        assert!(result.is_empty());
        assert_eq!(
            result.problems,
            [ScanProblem::Unreadable(tree.path("Project/target"))]
        );
        fs::remove_file(invalid).unwrap();
    }
    assert_eq!(scan().files().next().unwrap().path(), artifact);
}
