//! What a scan found, packed: a directory keeps its path once and the names of its files in a row.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;

use super::ScanProblem;
use crate::handle::{FileId, Identity};

const MARK_EVERY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundFile<'scan> {
    pub directory: &'scan Path,
    pub name: &'scan str,
    pub size: u64,
}

impl FoundFile<'_> {
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.directory.join(self.name)
    }
}

/// Where a file whose number is a multiple of `MARK_EVERY` starts in the names and the numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Mark {
    names: usize,
    numbers: usize,
}

/// The ids of the files of a directory, in the order of the files.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ids {
    /// Not every file came with an id, so none can be told by it.
    Unknown,
    /// NTFS fills only the lower half of an id: 8 bytes a file, not 16.
    Narrow(Box<[u64]>),
    Wide(Box<[u128]>),
}

impl Ids {
    /// `Unknown` without a volume: an id tells a file only from the others of its volume.
    fn of(volume: Option<u64>, ids: &[FileId], count: usize) -> Self {
        if volume.is_none() || ids.len() != count {
            return Self::Unknown;
        }
        let bits = ids.iter().map(|id| id.bits());
        let narrow: Result<Box<[u64]>, _> = bits.clone().map(u64::try_from).collect();
        narrow.map_or_else(|_| Self::Wide(bits.collect()), Self::Narrow)
    }

    fn get(&self, place: usize) -> Option<FileId> {
        let bits = match self {
            Self::Unknown => None,
            Self::Narrow(ids) => ids.get(place).copied().map(u128::from),
            Self::Wide(ids) => ids.get(place).copied(),
        };
        bits.map(FileId::from_bits)
    }
}

/// The files found in one directory, in the byte order of their names, each name once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundDirectory {
    path: Box<Path>,
    names: Box<str>,
    /// The size of each file and the length of its name, both as LEB128.
    numbers: Box<[u8]>,
    marks: Box<[Mark]>,
    ids: Ids,
    /// The serial number of the volume the directory is on. It counts only with the ids.
    volume: u64,
    count: usize,
    bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not the name of one file")]
pub struct NotAFileName(String);

impl FoundDirectory {
    /// Of files that share a name the first stays. Separators are evened out, letter case is not.
    /// No file gets an id, so a clean run that goes by this listing removes none of them.
    pub fn new<N: AsRef<str>>(
        path: &Path,
        files: impl IntoIterator<Item = (N, u64)>,
    ) -> Result<Self, NotAFileName> {
        let mut collected = Collected::default();
        for (name, size) in files {
            collected.push(file_name(name.as_ref())?, size, None);
        }
        let path: PathBuf = path.components().collect();
        Ok(collected.into_directory(&path))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.count
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn files(&self) -> impl Iterator<Item = FoundFile<'_>> {
        let records = self.records_from(Mark::default());
        records.map(|(name, size)| self.found(name, size))
    }

    #[must_use]
    pub fn file(&self, index: usize) -> Option<FoundFile<'_>> {
        let start = match (index / MARK_EVERY).checked_sub(1) {
            Some(mark) => *self.marks.get(mark)?,
            None => Mark::default(),
        };
        let (name, size) = self.records_from(start).nth(index % MARK_EVERY)?;
        Some(self.found(name, size))
    }

    /// Whether a listing gave this directory the ids of its files on that volume.
    pub(super) fn is_on(&self, volume: u64) -> bool {
        self.ids != Ids::Unknown && self.volume == volume
    }

    /// Whether the listing this was made by gave a file of that name that size and that id.
    pub(super) fn lists(&self, name: &str, size: u64, id: FileId) -> bool {
        self.position(name)
            .is_some_and(|(place, listed)| listed == size && self.ids.get(place) == Some(id))
    }

    fn position(&self, name: &str) -> Option<(usize, u64)> {
        let starts_at_or_before = |mark: &Mark| {
            let mut records = self.records_from(*mark);
            records.next().is_some_and(|(first, _)| first <= name)
        };
        let marks_before = self.marks.partition_point(starts_at_or_before);
        let start = marks_before.checked_sub(1);
        let start = start.and_then(|mark| self.marks.get(mark)).copied();
        let records = self.records_from(start.unwrap_or_default());
        let mut placed = (marks_before * MARK_EVERY..).zip(records.take(MARK_EVERY));
        let found = placed.find(|(_, (listed, _))| *listed == name);
        found.map(|(place, (_, listed))| (place, listed))
    }

    fn records_from(&self, start: Mark) -> Records<'_> {
        Records {
            names: self.names.get(start.names..).unwrap_or_default(),
            numbers: self.numbers.get(start.numbers..).unwrap_or_default(),
        }
    }

    pub(super) fn spelling(&self) -> &OsStr {
        self.path.as_os_str()
    }

    fn found<'scan>(&'scan self, name: &'scan str, size: u64) -> FoundFile<'scan> {
        FoundFile {
            directory: &self.path,
            name,
            size,
        }
    }

    fn joined_with(&self, other: &Self) -> Self {
        let is_one_volume = self.volume == other.volume;
        let mut collected = Collected::on(is_one_volume.then_some(self.volume));
        for listing in [self, other] {
            for (place, file) in listing.files().enumerate() {
                collected.push(file.name, file.size, listing.ids.get(place));
            }
        }
        collected.into_directory(&self.path)
    }
}

#[derive(Debug, Clone)]
struct Records<'scan> {
    names: &'scan str,
    numbers: &'scan [u8],
}

impl<'scan> Iterator for Records<'scan> {
    type Item = (&'scan str, u64);

    fn next(&mut self) -> Option<Self::Item> {
        let size = take_number(&mut self.numbers)?;
        let length = usize::try_from(take_number(&mut self.numbers)?).ok()?;
        let (name, rest) = self.names.split_at_checked(length)?;
        self.names = rest;
        Some((name, size))
    }
}

/// The files of one directory as a listing hands them over, in any order.
#[derive(Debug, Default)]
pub(super) struct Collected {
    names: String,
    numbers: Vec<u8>,
    marks: Vec<Mark>,
    ids: Vec<FileId>,
    volume: Option<u64>,
    count: usize,
    bytes: u64,
    last: usize,
    is_unordered: bool,
}

impl Collected {
    /// The files of a directory on that volume. Without one the ids of the files are not kept.
    pub(super) fn on(volume: Option<u64>) -> Self {
        Self {
            volume,
            ..Self::default()
        }
    }

    pub(super) fn push(&mut self, name: &str, size: u64, id: Option<FileId>) {
        let last = self.names.get(self.last..).filter(|_| self.count > 0);
        self.is_unordered |= last.is_some_and(|last| name <= last);
        if self.count > 0 && self.count.is_multiple_of(MARK_EVERY) {
            self.marks.push(Mark {
                names: self.names.len(),
                numbers: self.numbers.len(),
            });
        }
        self.last = self.names.len();
        self.names.push_str(name);
        put_number(&mut self.numbers, size);
        put_number(&mut self.numbers, name.len() as u64);
        self.ids.extend(id);
        self.count += 1;
        self.bytes = self.bytes.saturating_add(size);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub(super) fn records(&self) -> impl Iterator<Item = (&str, u64)> {
        Records {
            names: &self.names,
            numbers: &self.numbers,
        }
    }

    /// One for each file, in the order of `records`, when every file was given with its id.
    pub(super) fn ids(&self) -> &[FileId] {
        &self.ids
    }

    /// `path` has to be spelled the way every other listing of the directory spells it.
    pub(super) fn into_directory(mut self, path: &Path) -> FoundDirectory {
        if self.is_unordered {
            self = self.ordered();
        }
        FoundDirectory {
            path: path.into(),
            names: self.names.into_boxed_str(),
            numbers: self.numbers.into_boxed_slice(),
            marks: self.marks.into_boxed_slice(),
            ids: Ids::of(self.volume, &self.ids, self.count),
            volume: self.volume.unwrap_or_default(),
            count: self.count,
            bytes: self.bytes,
        }
    }

    fn ordered(&self) -> Self {
        let ids = Ids::of(self.volume, &self.ids, self.count);
        let placed = self.records().enumerate();
        let placed = placed.map(|(place, (name, size))| (name, size, place));
        let mut files: Vec<(&str, u64, usize)> = placed.collect();
        files.par_sort_by_key(|&(name, _, _)| name);
        files.dedup_by_key(|&mut (name, _, _)| name);
        let mut ordered = Self::on(self.volume);
        for (name, size, place) in files {
            ordered.push(name, size, ids.get(place));
        }
        ordered
    }
}

fn file_name(name: &str) -> Result<&str, NotAFileName> {
    let has_separator = b"\\/:"
        .iter()
        .any(|separator| name.as_bytes().contains(separator));
    let is_one_name = !has_separator && !matches!(name, "" | "." | "..");
    let refused = NotAFileName(name.to_owned());
    is_one_name.then_some(name).ok_or(refused)
}

fn put_number(numbers: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        let [low, ..] = number.to_le_bytes();
        numbers.push(low | 0x80);
        number >>= 7;
    }
    let [low, ..] = number.to_le_bytes();
    numbers.push(low);
}

fn take_number(numbers: &mut &[u8]) -> Option<u64> {
    let mut number = 0;
    for shift in (0..u64::BITS).step_by(7) {
        let (&byte, rest) = numbers.split_first()?;
        *numbers = rest;
        let bits = u64::from(byte & 0x7f);
        if bits > u64::MAX >> shift {
            return None;
        }
        number |= bits << shift;
        if byte < 0x80 {
            return Some(number);
        }
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleScan {
    directories: Vec<FoundDirectory>,
    /// Only an identifying scan of a REMOVESELF target keeps the folders it inspected.
    pub(super) prunable: HashMap<Arc<Path>, Identity>,
    /// The number of the first file of each directory among the files of the whole scan.
    starts: Vec<usize>,
    count: usize,
    bytes: u64,
    pub problems: Vec<ScanProblem>,
    /// A stop was asked for and something was left out for it.
    pub was_stopped: bool,
    /// New or changed matches and listed files no longer eligible under a Developer filter.
    pub unlisted: usize,
}

impl RuleScan {
    /// Orders the directories by path, joins those that share one and drops the empty ones.
    #[must_use]
    pub fn new(mut directories: Vec<FoundDirectory>, problems: Vec<ScanProblem>) -> Self {
        directories.retain(|directory| !directory.is_empty());
        directories.par_sort_by(|left, right| left.spelling().cmp(right.spelling()));
        directories.dedup_by(|next, kept| {
            let is_same = next.spelling() == kept.spelling();
            if is_same {
                *kept = kept.joined_with(next);
            }
            is_same
        });
        let mut count = 0;
        let starts = directories.iter().map(|directory| {
            count += directory.count;
            count - directory.count
        });
        let sizes = directories.iter().map(FoundDirectory::bytes);
        Self {
            starts: starts.collect(),
            count,
            bytes: sizes.fold(0, u64::saturating_add),
            directories,
            prunable: HashMap::new(),
            problems,
            was_stopped: false,
            unlisted: 0,
        }
    }

    /// The files this scan listed in the directory `path` spells.
    pub(super) fn directory(&self, path: &Path) -> Option<&FoundDirectory> {
        let spelling = path.as_os_str();
        let directories = &self.directories;
        let place = directories.binary_search_by(|listed| listed.spelling().cmp(spelling));
        place.ok().and_then(|place| directories.get(place))
    }

    /// Listed by `scan`, removed by `clean`.
    #[must_use]
    pub fn directories(&self) -> &[FoundDirectory] {
        &self.directories
    }

    /// Partial consent for a mixed rule never authorizes pruning empty profile directories.
    pub fn keep_directories(&mut self) {
        self.prunable.clear();
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.count
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn files(&self) -> impl Iterator<Item = FoundFile<'_>> {
        self.directories.iter().flat_map(FoundDirectory::files)
    }

    /// The file `files` gives at that place.
    #[must_use]
    pub fn file(&self, index: usize) -> Option<FoundFile<'_>> {
        let after = self.starts.partition_point(|&start| start <= index);
        let directory = after.checked_sub(1)?;
        let within = index - self.starts.get(directory)?;
        self.directories.get(directory)?.file(within)
    }

    /// A smaller snapshot keeps file identities but never grants permission to prune directories.
    #[must_use]
    pub fn subset(&self, keep: impl Fn(FoundFile<'_>) -> bool) -> Self {
        let directories = self.directories.iter().filter_map(|directory| {
            let mut retained = Collected::on(Some(directory.volume));
            for (place, file) in directory.files().enumerate() {
                if keep(file) {
                    retained.push(file.name, file.size, directory.ids.get(place));
                }
            }
            (!retained.is_empty()).then(|| retained.into_directory(directory.path()))
        });
        Self::new(directories.collect(), self.problems.clone())
    }

    #[must_use]
    pub fn size_of(&self, directory: &Path, name: &str) -> Option<u64> {
        self.directory(directory)?
            .position(name)
            .map(|(_, size)| size)
    }

    /// Only names present in the source snapshot may be added.
    #[must_use]
    pub fn include(&self, picked: Option<&Self>, path: &Path, name: &str) -> Option<Self> {
        let directory = self.directory(path)?;
        let (place, size) = directory.position(name)?;
        let mut retained = Collected::on(Some(directory.volume));
        retained.push(name, size, directory.ids.get(place));
        let mut selected = picked.map_or_else(Vec::new, |picked| picked.directories.clone());
        selected.push(retained.into_directory(path));
        Some(Self::new(selected, Vec::new()))
    }

    /// The places of the files in `files`, the largest file first.
    #[must_use]
    pub fn largest_first(&self) -> Box<[usize]> {
        self.matching("")
    }

    #[must_use]
    pub fn matching(&self, query: &str) -> Box<[usize]> {
        let query = query.to_lowercase();
        let mut scratch = String::new();
        let mut matches = |name: &str| {
            if !name.is_ascii() {
                return name.to_lowercase().contains(&query);
            }
            scratch.clear();
            scratch.push_str(name);
            scratch.make_ascii_lowercase();
            scratch.contains(&query)
        };
        let mut order = Vec::with_capacity(if query.is_empty() { self.count } else { 0 });
        let mut index = 0;
        for directory in &self.directories {
            let include = query.is_empty() || matches(&directory.path().to_string_lossy());
            for file in directory.files() {
                if include || matches(file.name) {
                    order.push((Reverse(file.size), index));
                }
                index += 1;
            }
        }
        order.par_sort_unstable();
        order.into_iter().map(|(_, index)| index).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use proptest::prelude::*;
    use rstest::rstest;

    use super::*;

    const PATHS: [&str; 3] = [r"C:\Cache", r"C:\Cache\Deep", r"C:\Logs"];
    const VOLUME: u64 = 0x1234_5678;

    fn listed(directory: &FoundDirectory) -> Vec<(&str, u64)> {
        let files = directory.files();
        files.map(|file| (file.name, file.size)).collect()
    }

    fn numbered(count: u64) -> FoundDirectory {
        let files = (0..count).map(|number| (format!("f{number:04}.tmp"), number));
        FoundDirectory::new(Path::new(PATHS[0]), files).unwrap()
    }

    #[rstest]
    #[case::listed_out_of_order([("b.tmp", 2), ("a.tmp", 1), ("b.tmp", 9)])]
    #[case::listed_in_order([("a.tmp", 1), ("b.tmp", 2), ("b.tmp", 9)])]
    fn directory_holds_its_files_in_name_order_and_the_first_of_those_that_share_a_name(
        #[case] files: [(&str, u64); 3],
    ) {
        let path = Path::new(PATHS[0]);

        let directory = FoundDirectory::new(path, files).unwrap();

        assert_eq!(listed(&directory), [("a.tmp", 1), ("b.tmp", 2)]);
        assert_eq!((directory.len(), directory.bytes()), (2, 3));
        assert_eq!(directory.path(), path);
        let paths: Vec<PathBuf> = directory.files().map(|file| file.path()).collect();
        assert_eq!(paths, [path.join("a.tmp"), path.join("b.tmp")]);
    }

    #[test]
    fn directory_without_files_is_empty() {
        let directory = FoundDirectory::new(Path::new(PATHS[0]), [("", 0); 0]).unwrap();

        assert!(directory.is_empty());
        assert_eq!(listed(&directory), []);
        assert_eq!(directory.file(0), None);
    }

    #[test]
    fn names_and_sizes_of_every_width_come_back_as_they_went_in() {
        let long = "n".repeat(300);
        let files = [
            ("a", 0),
            ("b", 127),
            ("c", 128),
            ("d", 16_383),
            ("e", 16_384),
            ("f", u64::MAX),
            ("\u{444}\u{430}\u{439}\u{43b}.tmp", 1),
            (long.as_str(), 2),
        ];

        let directory = FoundDirectory::new(Path::new(PATHS[0]), files).unwrap();

        let mut expected = files;
        expected.sort_unstable();
        assert_eq!(listed(&directory), expected);
        assert_eq!(directory.bytes(), u64::MAX);
    }

    #[rstest]
    #[case::first(0)]
    #[case::last_before_a_mark(63)]
    #[case::at_a_mark(64)]
    #[case::after_a_mark(65)]
    #[case::at_the_second_mark(128)]
    #[case::last(199)]
    fn file_is_found_by_its_place(#[case] place: usize) {
        let directory = numbered(200);

        let file = directory.file(place).unwrap();

        assert_eq!(Some(file), directory.files().nth(place));
        assert_eq!(file.name, format!("f{place:04}.tmp"));
    }

    #[rstest]
    #[case::just_past_the_end(200)]
    #[case::at_a_mark_that_is_not_there(256)]
    #[case::far_past_the_end(1_000_000)]
    fn place_past_the_end_holds_no_file(#[case] place: usize) {
        assert_eq!(numbered(200).file(place), None);
    }

    #[rstest]
    #[case::never_ends(&[0x80; 10])]
    #[case::cut_short(&[0x80])]
    #[case::nothing(&[])]
    #[case::larger_than_any_size(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02])]
    fn number_that_does_not_end_or_does_not_fit_is_none(#[case] mut numbers: &[u8]) {
        assert_eq!(take_number(&mut numbers), None);
    }

    #[test]
    fn largest_number_takes_ten_bytes_and_comes_back() {
        let mut numbers = Vec::new();

        put_number(&mut numbers, u64::MAX);

        assert_eq!(numbers.len(), 10);
        assert_eq!(take_number(&mut numbers.as_slice()), Some(u64::MAX));
    }

    #[rstest]
    #[case::nothing("")]
    #[case::two_names(r"Deep\a.tmp")]
    #[case::two_names_the_other_way("Deep/a.tmp")]
    #[case::a_drive("C:a.tmp")]
    #[case::the_directory_itself(".")]
    #[case::the_directory_above("..")]
    fn name_that_is_not_one_file_name_is_refused(#[case] name: &str) {
        let refused = FoundDirectory::new(Path::new(PATHS[0]), [("a.tmp", 1), (name, 2)]);

        let message = format!("`{name}` is not the name of one file");
        assert_eq!(refused.unwrap_err().to_string(), message);
    }

    #[test]
    fn directory_spelled_two_ways_is_one_directory() {
        let found = |path: &str, size| FoundDirectory::new(Path::new(path), [("a.tmp", size)]);
        #[cfg(windows)]
        let spellings = [r"C:\Cache", r"C:\Cache\", r"C:\.\Cache", r"C:/Cache"];
        #[cfg(unix)]
        let spellings = ["/Cache", "/Cache/", "/./Cache", "//Cache"];
        let found = spellings
            .into_iter()
            .zip(1..)
            .map(|(path, size)| found(path, size).unwrap());

        let scan = RuleScan::new(found.collect(), Vec::new());

        let files: Vec<(PathBuf, u64)> =
            scan.files().map(|file| (file.path(), file.size)).collect();
        assert_eq!(files, [(Path::new(spellings[0]).join("a.tmp"), 1)]);
        assert_eq!(scan.directories().len(), 1);
    }

    #[test]
    fn scan_orders_its_directories_joins_those_with_one_path_and_drops_the_empty() {
        let directory = |path: usize, files: &[(&str, u64)]| {
            FoundDirectory::new(Path::new(PATHS[path]), files.iter().copied()).unwrap()
        };
        let found = vec![
            directory(2, &[("z.log", 5)]),
            directory(0, &[("b.tmp", 2), ("c.tmp", 3)]),
            directory(1, &[]),
            directory(0, &[("a.tmp", 1), ("b.tmp", 9)]),
        ];

        let scan = RuleScan::new(found, Vec::new());

        let paths: Vec<&Path> = scan
            .directories()
            .iter()
            .map(FoundDirectory::path)
            .collect();
        assert_eq!(paths, [Path::new(PATHS[0]), Path::new(PATHS[2])]);
        let files = [("a.tmp", 1), ("b.tmp", 2), ("c.tmp", 3)];
        assert_eq!(listed(&scan.directories()[0]), files);
        assert_eq!((scan.len(), scan.bytes(), scan.is_empty()), (4, 11, false));
        assert_eq!(
            scan.file(3).unwrap().path(),
            Path::new(PATHS[2]).join("z.log")
        );
        assert_eq!(scan.file(4), None);
    }

    #[test]
    fn first_of_many_listings_of_a_directory_gives_a_file_its_size() {
        let listings = PATHS.iter().cycle().zip(1..=60).map(|(path, size)| {
            FoundDirectory::new(Path::new(path), [("same.tmp", size)]).unwrap()
        });

        let scan = RuleScan::new(listings.collect(), Vec::new());

        let sizes: Vec<u64> = scan.files().map(|file| file.size).collect();
        assert_eq!(sizes, [1, 2, 3]);
    }

    #[test]
    fn directories_that_differ_in_letter_case_stay_two() {
        let found = |path: &str| FoundDirectory::new(Path::new(path), [("a.tmp", 1)]).unwrap();

        let scan = RuleScan::new(vec![found(r"C:\Cache"), found(r"c:\cache")], Vec::new());

        assert_eq!((scan.directories().len(), scan.len()), (2, 2));
    }

    #[test]
    fn first_of_many_files_with_one_name_gives_it_its_size() {
        let names = ["c.tmp", "b.tmp", "a.tmp"].into_iter().cycle();

        let directory = FoundDirectory::new(Path::new(PATHS[0]), names.zip(1..=60)).unwrap();

        assert_eq!(
            listed(&directory),
            [("a.tmp", 3), ("b.tmp", 2), ("c.tmp", 1)]
        );
    }

    #[test]
    fn scan_of_nothing_is_empty() {
        let scan = RuleScan::default();

        assert_eq!((scan.len(), scan.bytes(), scan.is_empty()), (0, 0, true));
        assert_eq!(scan.file(0), None);
        assert!(scan.largest_first().is_empty());
        assert_eq!(scan, RuleScan::new(Vec::new(), Vec::new()));
    }

    #[test]
    fn total_size_of_a_scan_stops_at_the_largest_number() {
        let directory =
            |path: usize| FoundDirectory::new(Path::new(PATHS[path]), [("a", u64::MAX)]).unwrap();

        let scan = RuleScan::new(vec![directory(0), directory(1)], Vec::new());

        assert_eq!(scan.bytes(), u64::MAX);
    }

    #[test]
    fn filters_file_names_and_whole_directories_without_losing_unicode_case() {
        let files = [("Case.tmp", 1), ("КЕШ.bin", 9), ("a.tmp", 3)];
        let directory = FoundDirectory::new(Path::new(PATHS[0]), files).unwrap();
        let scan = RuleScan::new(vec![directory], Vec::new());
        assert_eq!(*scan.matching("TMP"), [1, 0]);
        assert_eq!(*scan.matching("кеш"), [2]);
        assert_eq!(*scan.matching("cache"), [2, 1, 0]);
        assert!(scan.matching("missing").is_empty());
    }

    #[test]
    fn largest_first_orders_by_size_and_keeps_the_place_order_of_equal_sizes() {
        let found = |path: usize, files: &[(&str, u64)]| {
            FoundDirectory::new(Path::new(PATHS[path]), files.iter().copied()).unwrap()
        };
        let cache = found(0, &[("a", 5), ("b", 9), ("c", 5)]);
        let logs = found(2, &[("d", 9), ("e", 1)]);

        let scan = RuleScan::new(vec![logs, cache], Vec::new());

        assert_eq!(*scan.largest_first(), [1, 3, 0, 2, 4]);
    }

    fn id(bits: u128) -> FileId {
        FileId::from_bits(bits)
    }

    /// Files the way a listing gives them, each with an id: its number added to `first_id`.
    fn with_ids(count: u64, first_id: u128) -> FoundDirectory {
        let mut collected = Collected::on(Some(VOLUME));
        for number in 0..count {
            let name = format!("f{number:04}.tmp");
            collected.push(&name, number, Some(id(first_id + u128::from(number))));
        }
        collected.into_directory(Path::new(PATHS[0]))
    }

    #[rstest]
    #[case::ids_of_ntfs(1)]
    #[case::ids_wider_than_64_bits(u128::from(u64::MAX))]
    fn directory_lists_a_file_only_by_its_name_size_and_id_together(#[case] first_id: u128) {
        let directory = with_ids(200, first_id);
        let lists = |number: u64, size: u64, bits: u128| {
            let name = format!("f{number:04}.tmp");
            directory.lists(&name, size, FileId::from_bits(bits))
        };
        let id_of = |number: u64| first_id + u128::from(number);

        let every = (0..200).all(|number| lists(number, number, id_of(number)));

        assert!(every);
        for number in [0, 63, 64, 65, 128, 199] {
            assert!(!lists(number, number + 1, id_of(number)), "{number}");
            assert!(!lists(number, number, id_of(number) + 1), "{number}");
        }
        for (name, number) in [("a.tmp", 0), ("f0064.tm", 64), ("z.tmp", 199)] {
            let id = FileId::from_bits(id_of(number));
            assert!(!directory.lists(name, number, id), "{name}");
        }
    }

    #[test]
    fn directory_without_a_volume_or_without_the_id_of_each_file_lists_none_of_them() {
        let by_hand = numbered(3);
        let mut mixed = Collected::on(Some(VOLUME));
        mixed.push("a.tmp", 1, Some(id(7)));
        mixed.push("b.tmp", 2, None);
        let mixed = mixed.into_directory(Path::new(PATHS[0]));
        let mut of_no_volume = Collected::default();
        of_no_volume.push("a.tmp", 1, Some(id(7)));
        let of_no_volume = of_no_volume.into_directory(Path::new(PATHS[0]));
        let whole = with_ids(3, 1);

        assert!(!by_hand.lists("f0000.tmp", 0, FileId::from_bits(0)));
        assert!(!mixed.lists("a.tmp", 1, id(7)));
        assert!(!of_no_volume.lists("a.tmp", 1, id(7)));
        let on_the_volume =
            [&by_hand, &mixed, &of_no_volume, &whole].map(|directory| directory.is_on(VOLUME));
        assert_eq!(on_the_volume, [false, false, false, true]);
        assert!(!whole.is_on(VOLUME + 1) && !by_hand.is_on(0));
    }

    #[test]
    fn ids_stay_with_their_files_when_a_listing_is_out_of_order_and_when_two_are_joined() {
        let path = Path::new(PATHS[0]);
        let mut unordered = Collected::on(Some(VOLUME));
        unordered.push("b.tmp", 2, Some(id(22)));
        unordered.push("a.tmp", 1, Some(id(11)));
        unordered.push("b.tmp", 9, Some(id(99)));
        let first = unordered.into_directory(path);
        let one_more = |volume: u64| {
            let mut second = Collected::on(Some(volume));
            second.push("c.tmp", 3, Some(id(33)));
            second.into_directory(path)
        };

        let joined = RuleScan::new(vec![one_more(VOLUME), first.clone()], Vec::new());
        let of_two_volumes = RuleScan::new(vec![one_more(VOLUME + 1), first.clone()], Vec::new());

        let directory = joined.directory(path).unwrap();
        for (name, size, bits) in [("a.tmp", 1, 11), ("b.tmp", 2, 22), ("c.tmp", 3, 33)] {
            assert!(directory.lists(name, size, id(bits)), "{name}");
        }
        assert!(directory.is_on(VOLUME));
        assert!(first.lists("b.tmp", 2, id(22)));
        assert!(!first.lists("b.tmp", 9, id(99)));
        assert_eq!(joined.directory(Path::new(PATHS[2])), None);
        let directory = of_two_volumes.directory(path).unwrap();
        assert_eq!(directory.len(), 3);
        assert!(!directory.lists("a.tmp", 1, id(11)) && !directory.is_on(VOLUME));
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn directory_lists_exactly_the_files_a_listing_gave_it_whatever_their_order(
            files in prop::collection::btree_map(
                "[a-h]{1,3}",
                (any::<u64>(), prop_oneof![1..1000_u128, any::<u128>()]),
                0..300,
            ),
            probe in "[a-h]{1,3}",
            is_reversed in any::<bool>(),
        ) {
            let mut order: Vec<_> = files.iter().collect();
            order.rotate_left(usize::from(is_reversed) * (files.len() / 2));
            let mut collected = Collected::on(Some(VOLUME));
            for (name, (size, bits)) in order {
                collected.push(name, *size, Some(id(*bits)));
            }

            let directory = collected.into_directory(Path::new(PATHS[0]));

            for (name, (size, bits)) in &files {
                let id = FileId::from_bits(*bits);
                prop_assert!(directory.lists(name, *size, id));
                prop_assert!(!directory.lists(name, size.wrapping_add(1), id));
                prop_assert!(!directory.lists(name, *size, FileId::from_bits(bits.wrapping_add(1))));
            }
            let (size, bits) = files.get(&probe).copied().unwrap_or_default();
            let is_listed = directory.lists(&probe, size, FileId::from_bits(bits));
            prop_assert_eq!(is_listed, files.contains_key(&probe));
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn scan_holds_each_file_once_in_order_and_finds_it_by_its_place(
            found in prop::collection::vec(
                (0..PATHS.len(), "[a-h]{1,3}", prop_oneof![0..300_u64, any::<u64>()]),
                0..300,
            ),
        ) {
            let mut expected: BTreeMap<(usize, &str), u64> = BTreeMap::new();
            for (path, name, size) in &found {
                expected.entry((*path, name.as_str())).or_insert(*size);
            }
            let listings = found.chunks(10).flat_map(|listing| {
                (0..PATHS.len()).map(move |path| {
                    let files = listing.iter().filter(move |file| file.0 == path);
                    let files = files.map(|file| (file.1.as_str(), file.2));
                    FoundDirectory::new(Path::new(PATHS[path]), files).unwrap()
                })
            });

            let scan = RuleScan::new(listings.collect(), Vec::new());

            let files: Vec<FoundFile<'_>> = scan.files().collect();
            let wanted = expected.iter().map(|(&(path, name), &size)| FoundFile {
                directory: Path::new(PATHS[path]),
                name,
                size,
            });
            prop_assert_eq!(&files, &wanted.collect::<Vec<_>>());
            let by_place: Vec<_> = (0..=files.len()).map(|place| scan.file(place)).collect();
            let in_turn = files.iter().copied().map(Some).chain([None]);
            prop_assert_eq!(by_place, in_turn.collect::<Vec<_>>());
            let sizes = files.iter().map(|file| u128::from(file.size));
            let total = u64::try_from(sizes.sum::<u128>()).unwrap_or(u64::MAX);
            prop_assert_eq!(scan.bytes(), total);
            prop_assert_eq!(scan.len(), files.len());
            let mut order: Vec<usize> = (0..files.len()).collect();
            order.sort_by_key(|&place| Reverse(files[place].size));
            prop_assert_eq!(scan.largest_first().into_vec(), order);
        }
    }
}
