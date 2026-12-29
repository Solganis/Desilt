//! Run with `cargo bench --locked -p desilt-core --bench scanner`.
//! Data generation and correctness checks happen before timing.

#![expect(
    clippy::expect_used,
    reason = "an incomplete fixture must fail the benchmark"
)]

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::fs;
use std::hint::black_box;
use std::path::Path;

use desilt_core::base::Base;
use desilt_core::environment::Environment;
use desilt_core::registry::SystemRegistry;
use desilt_core::scan::{FoundDirectory, RuleScan, Scanner};
use desilt_core::wildcard::{Folding, Wildcard};
use divan::Bencher;
use divan::counter::BytesCount;

fn main() {
    divan::main();
}

#[divan::bench]
fn parse_winapp2(bencher: Bencher) {
    let source = include_str!("../../../rules/Winapp2.ini").replace("\r\n", "\n");
    let parse = || Base::Winapp2.parse(black_box(&source));
    let parsed = parse();
    let sections = source.lines().filter(|line| line.starts_with('[')).count();
    assert!(parsed.rules.len() > 4_000);
    assert_eq!(parsed.entry_count, sections);
    drop(parsed);
    bencher
        .counter(BytesCount::of_str(&source))
        .bench_local(parse);
}

#[divan::bench]
fn match_file_names(bencher: Bencher) {
    let mask = Wildcard::new("cache-????.tmp", Folding::Narrow);
    let names: Vec<_> = (0..1_024)
        .map(|index| {
            let extension = if index % 2 == 0 { "TMP" } else { "log" };
            format!("cache-{index:04}.{extension}")
        })
        .collect();
    let matches = || {
        black_box(&names)
            .iter()
            .filter(|name| mask.matches(name))
            .count()
    };
    for (index, name) in names.iter().enumerate() {
        assert_eq!(mask.matches(name), index % 2 == 0);
    }
    assert_eq!(matches(), 512);
    bencher.counter(names.len()).bench_local(matches);
}

#[divan::bench]
fn scan_warm_cache(bencher: Bencher) {
    let tree = tempfile::tempdir().expect("temporary directory");
    #[cfg(windows)]
    let root = dunce::canonicalize(tree.path()).expect("physical root");
    #[cfg(unix)]
    let root = tree.path().canonicalize().expect("physical root");
    let mut expected = BTreeSet::new();
    for folder in 0..16 {
        let directory = root.join("cache").join(format!("bucket-{folder}"));
        fs::create_dir_all(&directory).expect("cache directory");
        for index in 0..64 {
            let extension = if index % 4 == 0 { "log" } else { "tmp" };
            let path = directory.join(format!("{index}.{extension}"));
            fs::write(&path, b"data").expect("file");
            if extension == "tmp" {
                expected.insert(path);
            }
        }
    }
    let environment = Environment::default().with("Root", [root.to_str().expect("UTF-8 path")]);
    let scanner = Scanner::new(environment, SystemRegistry).identifying();
    let parsed = Base::Winapp2
        .parse("[Cache *]\nDetectFile=%Root%\\cache\nFileKey1=%Root%\\cache|*.tmp|RECURSE\n");
    assert_eq!(parsed.diagnostics, []);
    let [rule] = parsed.rules.try_into().expect("one cache rule");
    let scan = || scanner.scan(black_box(&rule));
    let listed = scan();
    assert!(listed.problems.is_empty(), "{:?}", listed.problems);
    assert_eq!((listed.len(), listed.bytes()), (768, 3_072));
    assert_eq!(
        listed
            .files()
            .map(|file| file.path())
            .collect::<BTreeSet<_>>(),
        expected
    );
    drop((listed, expected));
    bencher.counter(1_024_usize).bench_local(scan);
}

fn results() -> RuleScan {
    let directories = (0..100_u64)
        .map(|folder| {
            let path = format!("cache/bucket-{folder:02}");
            let files = (0..1_000_u64).map(|index| {
                let extension = if index % 10 == 0 { "log" } else { "tmp" };
                let size = (folder * 1_000 + index) * 65_537 % 100_003;
                (format!("entry-{index:04}.{extension}"), size)
            });
            FoundDirectory::new(Path::new(&path), files).expect("valid file names")
        })
        .collect();
    let scan = RuleScan::new(directories, Vec::new());
    assert_eq!(scan.len(), 100_000);
    scan
}

fn check_order(scan: &RuleScan, order: &[usize], suffix: &str) {
    let files: Vec<_> = scan.files().collect();
    let mut expected: Vec<_> = (0..files.len())
        .filter(|&index| files[index].name.ends_with(suffix))
        .collect();
    expected.sort_by_key(|&index| Reverse(files[index].size));
    assert_eq!(order, expected);
}

#[divan::bench]
fn sort_100k_by_size(bencher: Bencher) {
    let scan = results();
    let sort = || black_box(&scan).largest_first();
    check_order(&scan, &sort(), "");
    bencher.counter(scan.len()).bench_local(sort);
}

#[divan::bench]
fn search_100k_by_name(bencher: Bencher) {
    let scan = results();
    let search = || scan.matching(black_box(".LoG"));
    check_order(&scan, &search(), ".log");
    bencher.counter(scan.len()).bench_local(search);
}
