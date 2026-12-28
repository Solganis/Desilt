//! How many files several scans found and how much they weigh, a file that two rules list once.

use rayon::prelude::*;

use super::found::{FoundDirectory, RuleScan};
use crate::class::Class;

/// A file listed under two hard-link names counts twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: usize,
    pub bytes: u64,
}

impl Totals {
    #[must_use]
    pub fn of<'scan>(scans: impl IntoIterator<Item = &'scan RuleScan>) -> Self {
        let scans = scans.into_iter().map(|scan| (Class::Unsorted, scan));
        Self::by_class(scans).0
    }

    /// The whole, then each class in the order of `Class::ALL`: a file counts once in each.
    #[must_use]
    pub fn by_class<'scan>(
        scans: impl IntoIterator<Item = (Class, &'scan RuleScan)>,
    ) -> (Self, [Self; 3]) {
        let mut listed: Vec<(&FoundDirectory, Class)> = Vec::new();
        for (class, scan) in scans {
            let directories = scan.directories().iter();
            listed.extend(directories.map(|directory| (directory, class)));
        }
        listed.par_sort_by_key(|(directory, _)| directory.spelling());
        let (mut whole, mut of_classes) = (Self::default(), [Self::default(); 3]);
        for sharing in listed.chunk_by(|left, right| left.0.spelling() == right.0.spelling()) {
            if let [(directory, class)] = sharing {
                whole.add(directory.len(), directory.bytes());
                of_classes[*class as usize].add(directory.len(), directory.bytes());
                continue;
            }
            let listings = sharing.iter();
            let mut listings: Vec<_> = listings
                .map(|(directory, class)| (directory.files().peekable(), *class))
                .collect();
            loop {
                let heads = listings.iter_mut();
                let names = heads.filter_map(|(files, _)| Some(files.peek()?.name));
                let Some(name) = names.min() else {
                    break;
                };
                let mut classes_seen = 0_u8;
                for (files, class) in &mut listings {
                    let Some(file) = files.next_if(|file| file.name == name) else {
                        continue;
                    };
                    let bit = 1_u8 << *class as u8;
                    if classes_seen == 0 {
                        whole.add(1, file.size);
                    }
                    if classes_seen & bit == 0 {
                        of_classes[*class as usize].add(1, file.size);
                    }
                    classes_seen |= bit;
                }
            }
        }
        (whole, of_classes)
    }

    fn add(&mut self, files: usize, bytes: u64) {
        self.files += files;
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;

    use proptest::prelude::*;

    use super::*;
    use crate::scan::fixture::{rule, scanner};
    use crate::testing::Tree;

    const PATHS: [&str; 3] = [r"C:\Cache", r"C:\Cache\Deep", r"C:\Logs"];

    fn scan(directories: &[(usize, &[(&str, u64)])]) -> RuleScan {
        let directories = directories.iter().map(|&(path, files)| {
            FoundDirectory::new(Path::new(PATHS[path]), files.iter().copied()).unwrap()
        });
        RuleScan::new(directories.collect(), Vec::new())
    }

    fn totals(files: usize, bytes: u64) -> Totals {
        Totals { files, bytes }
    }

    #[test]
    fn totals_by_class_count_a_shared_file_once_in_the_whole_and_once_in_each_class() {
        let caches = scan(&[(0, &[("shared", 10), ("cache", 1)]), (1, &[("deep", 100)])]);
        let logs = scan(&[(0, &[("shared", 10), ("log", 2)])]);
        let cookies = scan(&[(0, &[("shared", 10), ("cookie", 4)])]);
        let scans = [
            (Class::Junk, &caches),
            (Class::Junk, &logs),
            (Class::Personal, &cookies),
        ];

        let (whole, of_classes) = Totals::by_class(scans);

        assert_eq!(whole, totals(5, 117));
        assert_eq!(of_classes, [totals(4, 113), totals(2, 14), totals(0, 0)]);
        assert_eq!(Class::ALL.map(|class| class as usize), [0, 1, 2]);
        assert_eq!(whole, Totals::of([&caches, &logs, &cookies]));
    }

    #[test]
    fn file_that_scans_saw_at_different_sizes_counts_at_the_size_each_class_saw_first() {
        let caches = scan(&[(0, &[("grows", 10)])]);
        let logs = scan(&[(0, &[("grows", 20)])]);
        let cookies = scan(&[(0, &[("grows", 30)])]);
        let scans = [
            (Class::Junk, &caches),
            (Class::Junk, &logs),
            (Class::Personal, &cookies),
        ];

        let (whole, of_classes) = Totals::by_class(scans);

        assert_eq!(whole, totals(1, 10));
        assert_eq!(of_classes, [totals(1, 10), totals(1, 30), totals(0, 0)]);
    }

    #[test]
    fn first_of_many_scans_gives_a_shared_file_its_size() {
        let listings = (0..PATHS.len()).cycle().zip(1..=60);
        let scans: Vec<RuleScan> = listings
            .map(|(path, size)| scan(&[(path, &[("same", size)])]))
            .collect();

        let (whole, of_classes) = Totals::by_class(scans.iter().map(|scan| (Class::Junk, scan)));

        assert_eq!((whole, of_classes[0]), (totals(3, 6), totals(3, 6)));
    }

    #[test]
    fn totals_count_a_file_found_by_several_scans_once() {
        let tree = Tree::new();
        tree.file(r"Cache\a.tmp", 10);
        tree.file(r"Cache\b.log", 5);
        let scanner = scanner(&tree);
        let temporary = scanner.scan(&rule(r"FileKey1=%Root%\Cache|*.tmp"));
        let everything = scanner.scan(&rule(r"FileKey1=%Root%\CACHE|*"));

        assert_eq!(Totals::of([&temporary, &everything]), totals(2, 15));
        assert_eq!(Totals::of([]), Totals::default());
    }

    #[test]
    fn total_size_stops_at_the_largest_number() {
        let huge = scan(&[(0, &[("a", u64::MAX)]), (2, &[("b", u64::MAX)])]);

        assert_eq!(Totals::of([&huge]), totals(2, u64::MAX));
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn totals_are_those_of_counting_every_file_by_its_whole_path(
            found in prop::collection::vec(
                (
                    0..12_usize,
                    0..PATHS.len(),
                    "[a-d]{1,2}",
                    prop_oneof![0..1000_u64, any::<u64>()],
                ),
                0..240,
            ),
        ) {
            let classes: Vec<Class> = Class::ALL.into_iter().cycle().take(12).collect();
            let scans: Vec<RuleScan> = (0..classes.len()).map(|scan| {
                let directories = (0..PATHS.len()).map(|path| {
                    let files = found.iter().filter(|file| (file.0, file.1) == (scan, path));
                    let files = files.map(|file| (file.2.as_str(), file.3));
                    FoundDirectory::new(Path::new(PATHS[path]), files).unwrap()
                });
                RuleScan::new(directories.collect(), Vec::new())
            }).collect();
            let mut classes_seen: HashMap<_, u8> = HashMap::new();
            let (mut whole, mut of_classes) = ((0_usize, 0_u128), [(0_usize, 0_u128); 3]);
            for (class, scan) in classes.iter().zip(&scans) {
                for file in scan.files() {
                    let seen = classes_seen.entry(file.path()).or_default();
                    let bit = 1_u8 << *class as u8;
                    let slot = &mut of_classes[*class as usize];
                    if *seen == 0 {
                        whole = (whole.0 + 1, whole.1 + u128::from(file.size));
                    }
                    if *seen & bit == 0 {
                        *slot = (slot.0 + 1, slot.1 + u128::from(file.size));
                    }
                    *seen |= bit;
                }
            }
            let capped = |(files, bytes): (usize, u128)| Totals {
                files,
                bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
            };

            let counted = Totals::by_class(classes.into_iter().zip(&scans));

            prop_assert_eq!(counted, (capped(whole), of_classes.map(capped)));
        }
    }
}
