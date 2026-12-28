//! The rule bases that were downloaded, each kept whole under its name and its edition.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

use desilt_core::base::Base;

use crate::fetch::OPENING;
use crate::{Candidate, Edition};

const FOLDER: &str = "rules";

fn place(home: &Path, base: Base, edition: Edition) -> PathBuf {
    let name = format!("{}-{edition}.ini", base.name());
    home.join(FOLDER).join(name)
}

/// The newest edition of the base kept in `home` and its file. A file that does not say the
/// edition its name does is not counted.
#[must_use]
pub fn newest(home: &Path, base: Base) -> Option<(Edition, PathBuf)> {
    let kept = fs::read_dir(home.join(FOLDER)).ok()?;
    let editions = kept.filter_map(|entry| {
        let file = entry.ok()?.path();
        let said = said_by(&file)?;
        (place(home, base, said) == file).then_some((said, file))
    });
    editions.max()
}

/// The edition a rule file says it is, read from its opening alone.
#[must_use]
pub fn said_by(file: &Path) -> Option<Edition> {
    let mut opening = Vec::new();
    let mut first = File::open(file).ok()?.take(OPENING as u64);
    first.read_to_end(&mut opening).ok()?;
    Edition::in_opening(&opening)
}

/// Writes the rule base into a file of its own beside its place and gives it its name whole. An
/// edition that is kept already is not written over: a hard link takes no name that is taken.
pub fn keep(home: &Path, candidate: &Candidate) -> io::Result<PathBuf> {
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let turn = WRITTEN.fetch_add(1, Ordering::Relaxed);
    keep_at(home, candidate, turn)
}

fn keep_at(home: &Path, candidate: &Candidate, turn: u64) -> io::Result<PathBuf> {
    let place = place(home, candidate.base(), candidate.edition());
    fs::create_dir_all(home.join(FOLDER))?;
    let beside = place.with_extension(format!("{}-{turn}.new", process::id()));
    // A name a dead process of this number left may be a link to a kept base. It is not written
    // into: it is taken away, and a file that is still there fails the creation.
    fs::remove_file(&beside).ok();
    let mut new = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&beside)?;
    let written = new.write_all(candidate.text().as_bytes());
    drop(new);
    let named = written.and_then(|()| fs::hard_link(&beside, &place));
    fs::remove_file(&beside).ok();
    named.map(|()| place)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    /// A rule base of that edition with one rule, then `more`.
    fn text(edition: &str, more: &str) -> String {
        format!("; Version: {edition}\n\n[A *]\nDetectFile=C:\\\nFileKey1=C:\\A|*\n\n; {more}\n")
    }

    fn candidate(edition: &str, more: &str) -> Candidate {
        of(Base::Winapp2, edition, more)
    }

    fn of(base: Base, edition: &str, more: &str) -> Candidate {
        let held = Edition::EARLIEST;
        Candidate::judge(text(edition, more).into_bytes(), base, held, &[]).unwrap()
    }

    fn newest(home: &Path) -> Option<(Edition, PathBuf)> {
        super::newest(home, Base::Winapp2)
    }

    #[test]
    fn the_edition_must_still_be_visible_when_the_saved_base_is_reopened() {
        let home = TempDir::new().unwrap();
        let version = "; Version: 261227";
        let padding = OPENING - version.len() - 2;
        let judge = |length| {
            let source = format!(
                ";{}\n{version}\n[A *]\nDetectFile=C:\\\nFileKey1=C:\\A|*\n",
                "x".repeat(length)
            );
            Candidate::judge(source.into(), Base::Winapp2, Edition::EARLIEST, &[])
        };

        let fits = judge(padding).unwrap();
        let saved = keep(home.path(), &fits).unwrap();
        assert_eq!(newest(home.path()), Some((fits.edition(), saved)));
        for too_late in [padding + 1, 300] {
            assert_eq!(judge(too_late), Err(crate::Refusal::LateEdition(OPENING)));
        }
    }

    #[test]
    fn rule_base_is_kept_under_its_edition_and_the_newest_one_is_found() {
        let home = TempDir::new().unwrap();
        let none = newest(home.path());
        let first = keep(home.path(), &candidate("261001", "")).unwrap();
        let second = keep(home.path(), &candidate("260915", "")).unwrap();
        let found = newest(home.path());

        assert_eq!(none, None);
        assert_eq!(first, home.path().join("rules/Winapp2-261001.ini"));
        assert_eq!(fs::read_to_string(&second).unwrap(), text("260915", ""));
        assert_eq!(found, Some(("261001".parse().unwrap(), first.clone())));
        assert_eq!(fs::read_dir(home.path().join("rules")).unwrap().count(), 2);
    }

    #[test]
    fn each_rule_base_is_kept_under_its_own_name_and_found_apart_from_the_other() {
        let home = TempDir::new().unwrap();
        let main = keep(home.path(), &candidate("260915", "")).unwrap();
        let none_yet = super::newest(home.path(), Base::Winapp3);
        let further = keep(home.path(), &of(Base::Winapp3, "260915", "")).unwrap();
        let older = keep(home.path(), &of(Base::Winapp3, "251007", "")).unwrap();

        let published = [Base::Winapp2, Base::Winapp3];
        let found = published.map(|base| super::newest(home.path(), base).unwrap().1);

        assert_eq!(none_yet, None);
        assert_eq!(further, home.path().join("rules/Winapp3-260915.ini"));
        assert_eq!(older, home.path().join("rules/Winapp3-251007.ini"));
        assert_eq!(found, [main, further]);
    }

    #[test]
    fn edition_that_is_kept_is_not_written_over_and_a_file_of_another_name_is_not_counted() {
        let home = TempDir::new().unwrap();
        let kept = keep(home.path(), &candidate("260915", "first")).unwrap();
        let rules = home.path().join("rules");
        let misnamed = rules.join("Winapp2-261001.ini");
        fs::write(&misnamed, "; Version: 260101\n").unwrap();
        fs::write(rules.join("Mine.ini"), "; Version: 261231\n").unwrap();
        fs::write(rules.join("Winapp2-261101.ini"), [0xFF, 0xFE]).unwrap();
        fs::create_dir(rules.join("Winapp2-261201.ini")).unwrap();
        let left_beside = format!("Winapp2-260915.{}-1.new", process::id());
        fs::hard_link(&kept, rules.join(left_beside)).unwrap();

        let again = keep_at(home.path(), &candidate("260915", "second"), 1);

        assert_eq!(again.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_dir(&rules).unwrap().count(), 5);
        assert_eq!(fs::read_to_string(&kept).unwrap(), text("260915", "first"));
        assert!(misnamed.is_file());
        assert_eq!(newest(home.path()), Some(("260915".parse().unwrap(), kept)));
    }

    #[test]
    fn rule_base_is_not_kept_where_no_folder_can_be_made_or_its_file_written() {
        let home = TempDir::new().unwrap();
        fs::write(home.path().join("blocked"), "a file").unwrap();
        let in_the_way = format!("rules/Winapp2-260915.{}-0.new", process::id());
        fs::create_dir_all(home.path().join(in_the_way)).unwrap();

        let no_folder = keep(&home.path().join("blocked"), &candidate("260915", "x"));
        let no_file = keep_at(home.path(), &candidate("260915", "x"), 0);

        assert!(no_folder.is_err() && no_file.is_err());
        assert_eq!(newest(home.path()), None);
    }

    #[test]
    fn edition_kept_by_two_at_once_is_one_of_the_two_whole() {
        let home = TempDir::new().unwrap();
        let texts = ["first ".repeat(20_000), "second ".repeat(20_000)];
        let candidates = texts.each_ref().map(|more| candidate("260915", more));
        let begin = std::sync::Barrier::new(2);

        let kept = std::thread::scope(|scope| {
            let keeping = candidates.each_ref().map(|candidate| {
                scope.spawn(|| {
                    begin.wait();
                    keep(home.path(), candidate)
                })
            });
            keeping.map(|thread| thread.join().unwrap())
        });

        let place = home.path().join("rules/Winapp2-260915.ini");
        let whole = fs::read_to_string(&place).unwrap();
        let winner = kept.iter().position(Result::is_ok).unwrap();
        assert_eq!(kept.iter().filter(|kept| kept.is_ok()).count(), 1);
        assert_eq!(whole, candidates[winner].text());
        assert_eq!(fs::read_dir(home.path().join("rules")).unwrap().count(), 1);
    }
}
