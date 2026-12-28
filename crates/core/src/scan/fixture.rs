//! What the tests of the scanner and of its parts share.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::{RuleScan, Scanner};
use crate::environment::Environment;
use crate::registry::Registry;
use crate::rule::{RegistryKey, Rule};
use crate::testing::Tree;
use crate::winapp2;

pub(crate) struct FakeRegistry(pub(super) Vec<RegistryKey>);

impl Registry for FakeRegistry {
    fn key_exists(&self, key: &RegistryKey) -> bool {
        self.0.contains(key)
    }
}

pub(crate) fn scanner(tree: &Tree) -> Scanner<FakeRegistry> {
    let root = tree.root.to_str().unwrap();
    let environment = Environment::default().with("Root", [root]).with(
        "Both",
        [format!(r"{root}\First"), format!(r"{root}\Second")],
    );
    let installed = vec![r"HKCU\Software\Installed".parse().unwrap()];
    Scanner::new(environment, FakeRegistry(installed))
}

pub(super) fn with_base(tree: &Tree, base: &Path) -> Scanner<FakeRegistry> {
    let root = tree.root.to_str().unwrap();
    let environment = Environment::default()
        .with("Root", [root])
        .with("Base", [base.to_str().unwrap()]);
    Scanner::new(environment, FakeRegistry(vec![]))
}

pub(super) fn rules(source: &str) -> Vec<Rule> {
    let outcome = winapp2::parse(source);
    assert_eq!(outcome.diagnostics, []);
    outcome.rules
}

pub(crate) fn rule(lines: &str) -> Rule {
    let [rule] = rules(&format!("[Rule *]\nDetectFile=%Root%\n{lines}"))
        .try_into()
        .unwrap();
    rule
}

pub(super) fn found(tree: &Tree, lines: &str) -> Vec<PathBuf> {
    let scan = scanner(tree).scan(&rule(lines));
    assert_eq!(scan.problems, []);
    scan.files().map(|file| file.path()).collect()
}

pub(super) fn file(path: PathBuf, size: u64) -> (PathBuf, u64) {
    (path, size)
}

pub(super) fn files(scan: &RuleScan) -> Vec<(PathBuf, u64)> {
    let files = scan.files();
    files.map(|file| (file.path(), file.size)).collect()
}

pub(super) fn cleaned(tree: &Tree, lines: &str) -> Vec<PathBuf> {
    let scan = scanner(tree).clean(&rule(lines));
    assert_eq!(scan.problems, []);
    scan.files().map(|file| file.path()).collect()
}

pub(super) fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut seen = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            let content = kind.is_file().then(|| fs::read(entry.path()).unwrap());
            if kind.is_dir() {
                pending.push(entry.path());
            }
            seen.insert(entry.path(), content);
        }
    }
    seen
}
