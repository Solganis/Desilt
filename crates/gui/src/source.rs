//! Where the rules come from: the rule bases at hand, and the user's own rules laid over them.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use desilt_core::base::Base;
use desilt_core::cleanerml::{self, LeftOut};
use desilt_core::layer::{self, Laid};
use desilt_core::rule::Rule;
use desilt_core::winapp2::{self, Diagnostic, ParseOutcome};
use desilt_update::Edition;

use crate::locale::{diagnostics, message, tr};
use crate::text::counted;

mod catalog;

pub use catalog::Catalog;
use catalog::Sources;

const FOLDER: &str = "rules";

/// A rule base to read: the file of it that is at hand, and whether the user has it on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub base: Base,
    pub file: Option<PathBuf>,
    pub is_on: bool,
}

/// A rule base as the window has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub base: Base,
    /// The file it is read from, when one is at hand.
    pub file: Option<PathBuf>,
    /// The edition the file says it is.
    pub edition: Option<Edition>,
    pub standing: Standing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// No file of it is at hand.
    Absent,
    Off,
    /// Its rules are among the rules, but for those whose names a base before it has.
    On {
        rules: usize,
        left_out: usize,
        rejected: Option<Issues>,
    },
    /// It is on and its file could not be read, with why.
    Unread(LoadError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoadError {
    Read {
        path: PathBuf,
        detail: String,
    },
    AnotherBase {
        path: PathBuf,
        found: Base,
        expected: Base,
    },
    Duplicate(String),
}

impl LoadError {
    pub(crate) fn unread(path: PathBuf, error: &io::Error) -> Self {
        Self::Read {
            path,
            detail: error.to_string(),
        }
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let description = match self {
            Self::Read { path, detail } => {
                message("cannot read `{}`: {}", &[&path.display(), detail])
            }
            Self::AnotherBase {
                path,
                found,
                expected,
            } => message(
                "`{}` says it is {}, so it is not read as {}",
                &[&path.display(), &tr(found.name()), &tr(expected.name())],
            ),
            Self::Duplicate(name) => message("more than one rule is named `{}`", &[name]),
        };
        formatter.write_str(&description)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issues {
    pub skipped: usize,
    pub diagnostics: Vec<Diagnostic>,
}

impl Held {
    /// Adds the rules of a base that is on to `rules`.
    fn read(wanted: Wanted, rules: &mut Vec<Rule>, sources: &mut Sources) -> Self {
        let Wanted { base, file, is_on } = wanted;
        let (edition, standing) = match &file {
            #[cfg(unix)]
            None if Base::DESKTOP.contains(&base) => {
                let source = desilt_core::native::bundled(base).unwrap_or_default();
                let edition = Edition::of(&source);
                let state = if is_on {
                    let found = sources.native(base, source.into_owned());
                    let count = found.rules.len();
                    let left_out = layer::lay_beside(rules, found.rules);
                    Standing::On {
                        rules: count - left_out,
                        left_out,
                        rejected: None,
                    }
                } else {
                    Standing::Off
                };
                (edition, state)
            }
            None => (None, Standing::Absent),
            Some(file) if !is_on => (desilt_update::said_by(file), Standing::Off),
            Some(file) => match read_as(base, file, sources) {
                Ok((found, edition)) => {
                    let skipped = found.skipped_entries();
                    let rejected = (!found.diagnostics.is_empty()).then_some(Issues {
                        skipped,
                        diagnostics: found.diagnostics,
                    });
                    let offered = found.rules.len();
                    let left_out = layer::lay_beside(rules, found.rules);
                    let rules = offered - left_out;
                    (
                        edition,
                        Standing::On {
                            rules,
                            left_out,
                            rejected,
                        },
                    )
                }
                Err(why) => (None, Standing::Unread(why)),
            },
        };
        Self {
            base,
            file,
            edition,
            standing,
        }
    }

    pub fn issues(&self) -> Option<&Issues> {
        match &self.standing {
            Standing::On { rejected, .. } => rejected.as_ref(),
            _ => None,
        }
    }

    /// Why the base could not load or how many names another base already supplied.
    pub fn trouble(&self) -> Option<String> {
        let name = tr(self.base.name());
        match &self.standing {
            Standing::Unread(why) => Some(crate::locale::message(
                "{} was not loaded: {}",
                &[&name, why],
            )),
            Standing::On { left_out, .. } if *left_out > 0 => {
                let rules = counted(*left_out, "rule");
                Some(crate::locale::message(
                    "{} of {} left out: a rule base before it has rules of those names",
                    &[&rules, &name],
                ))
            }
            _ => None,
        }
    }
}

/// The rules of the file of a base and the edition it says. A file that says it is another base
/// is not read as this one.
fn read_as(
    base: Base,
    file: &Path,
    sources: &mut Sources,
) -> Result<(ParseOutcome, Option<Edition>), LoadError> {
    let source =
        fs::read_to_string(file).map_err(|error| LoadError::unread(file.to_owned(), &error))?;
    if let Some(said) = Base::said_by(&source).filter(|said| *said != base) {
        return Err(LoadError::AnotherBase {
            path: file.to_owned(),
            found: said,
            expected: base,
        });
    }
    let edition = Edition::of(&source);
    Ok((sources.read(base, source)?, edition))
}

/// The rules of the bases that are on with the own rules laid over them, and what came of
/// reading each.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub rules: Catalog,
    pub bases: Vec<Held>,
    /// The file of the user's own rules that was laid over them, when one was named.
    pub own: Option<Own>,
}

/// The file of the user's own rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Own {
    pub path: PathBuf,
    /// What laying it over the rule bases came to, or why it could not be read.
    pub laid: Result<Laid, LoadError>,
    /// What the parser left out of it, a line for each problem.
    pub problems: OwnProblems,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnProblems {
    Winapp2(Vec<Diagnostic>),
    CleanerMl(Vec<LeftOut>),
}

impl OwnProblems {
    fn len(&self) -> usize {
        match self {
            Self::Winapp2(problems) => problems.len(),
            Self::CleanerMl(problems) => problems.len(),
        }
    }

    fn first(&self) -> Option<String> {
        match self {
            Self::Winapp2(problems) => problems.first().map(diagnostics::winapp),
            Self::CleanerMl(problems) => problems.first().map(diagnostics::cleaner),
        }
    }
}

impl Own {
    fn laid_over(rules: &mut Vec<Rule>, sources: &mut Sources, file: &Path) -> Self {
        let path = file.to_owned();
        let (laid, problems) = match fs::read_to_string(file) {
            Ok(source) if layer::is_cleanerml(file) => {
                let parsed = cleanerml::parse(&source);
                (
                    Ok(sources.lay_over(rules, parsed.rules)),
                    OwnProblems::CleanerMl(parsed.left_out),
                )
            }
            Ok(source) => {
                let parsed = winapp2::parse(&source);
                (
                    Ok(sources.lay_over(rules, parsed.rules)),
                    OwnProblems::Winapp2(parsed.diagnostics),
                )
            }
            Err(error) => (
                Err(LoadError::unread(path.clone(), &error)),
                OwnProblems::Winapp2(Vec::new()),
            ),
        };
        Self {
            path,
            laid,
            problems,
        }
    }

    /// What the settings say under the path of the file.
    pub fn about(&self) -> String {
        match &self.laid {
            Ok(laid) => {
                let replacing = laid.replacing;
                let in_place = crate::locale::message(", {} in place of others", &[&replacing]);
                let in_place = (replacing > 0).then_some(in_place);
                let rules = counted(laid.own, "rule");
                format!("{rules}{}", in_place.unwrap_or_default())
            }
            Err(_) => "Not loaded".to_owned(),
        }
    }

    /// Why the file was not read, or what in it was left out.
    pub fn trouble(&self) -> Option<String> {
        if let Err(why) = &self.laid {
            return Some(crate::locale::message(
                "Your own rules were not loaded: {}",
                &[why],
            ));
        }
        let first = self.problems.first()?;
        let problems = counted(self.problems.len(), "problem");
        Some(crate::locale::message(
            "{} in your own rules, the first: {}",
            &[&problems, &first],
        ))
    }
}

/// Reads the bases in their order, each beside those before it, then lays `own` over them all.
/// A file that cannot be read is told of where it belongs and stops nothing else.
pub fn load_with_built_in(
    wanted: impl IntoIterator<Item = Wanted>,
    own: Option<&Path>,
    built_in: &[Rule],
) -> Loaded {
    let mut rules = Vec::new();
    let mut sources = Sources::default();
    let bases = wanted
        .into_iter()
        .map(|wanted| Held::read(wanted, &mut rules, &mut sources))
        .collect();
    let own = own.map(|file| Own::laid_over(&mut rules, &mut sources, file));
    let rules = sources.finish(rules, built_in);
    Loaded { rules, bases, own }
}

#[cfg(test)]
pub fn load(wanted: impl IntoIterator<Item = Wanted>, own: Option<&Path>) -> Loaded {
    load_with_built_in(wanted, own, &[])
}

/// Why a window with these rule bases has no rule to scan with.
pub fn why_none(bases: &[Held]) -> String {
    missing_rules(bases).to_string()
}

#[derive(Debug)]
pub(crate) enum MissingRules {
    Unread(LoadError),
    Empty(PathBuf),
    Missing { file: PathBuf, base: Base },
    Disabled,
}

impl fmt::Display for MissingRules {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unread(error) => fmt::Display::fmt(error, formatter),
            Self::Empty(file) => {
                formatter.write_str(&message("`{}` has no rule in it", &[&file.display()]))
            }
            Self::Missing { file, base } => formatter.write_str(&message(
                "Could not find `{}` (download {} in Settings or use --rules)",
                &[&file.display(), &tr(base.name())],
            )),
            Self::Disabled => formatter.write_str(tr("Enable a rule base to start scanning")),
        }
    }
}

pub(crate) fn missing_rules(bases: &[Held]) -> MissingRules {
    let unread = bases.iter().find_map(|held| match &held.standing {
        Standing::Unread(why) => Some(MissingRules::Unread(why.clone())),
        _ => None,
    });
    let empty = bases.iter().find_map(|held| {
        let is_empty = matches!(
            held.standing,
            Standing::On {
                rules: 0,
                left_out: 0,
                ..
            }
        );
        let file = held.file.as_ref().filter(|_| is_empty)?;
        Some(MissingRules::Empty(file.clone()))
    });
    let came_without = bases.iter().find_map(|held| {
        let is_missing = held.base == Base::Winapp2 && held.standing == Standing::Absent;
        is_missing.then(|| MissingRules::Missing {
            file: PathBuf::from(shipped_as(held.base)),
            base: held.base,
        })
    });
    let of_a_file = unread.or(empty);
    of_a_file.or(came_without).unwrap_or(MissingRules::Disabled)
}

/// The file of a base to read: of the one that came with the program and the newest that was
/// downloaded into `home`, the one of the later edition. A file that says no edition is older
/// than any, and of two of one edition the one that came with the program is read.
pub fn at_hand(base: Base, program: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let came_with = shipped(program, base);
    let said = came_with.as_deref().and_then(desilt_update::said_by);
    let downloaded = home.and_then(|home| desilt_update::newest(home, base));
    let newer = downloaded.filter(|(edition, _)| Some(*edition) > said);
    newer.map(|(_, file)| file).or(came_with)
}

fn shipped_as(base: Base) -> String {
    format!("{FOLDER}{}{}.ini", std::path::MAIN_SEPARATOR, base.name())
}

/// The file of the base that came with the program. What lies in its place and is no file that
/// can be read is not passed over for one farther away: only a place where nothing lies is.
fn shipped(program: &Path, base: Base) -> Option<PathBuf> {
    let mut files = places(program).map(|place| place.join(shipped_as(base)));
    files.find(|file| !is_nothing(file.symlink_metadata().map(drop)))
}

fn is_nothing(looked_at: io::Result<()>) -> bool {
    looked_at.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// The directory of the program, then the parent of a `target` directory one or two levels above
/// it. Neither the working directory nor any other directory above, which others may write to.
fn places(program: &Path) -> impl Iterator<Item = &Path> {
    let is_target = |name: &OsStr| name.eq_ignore_ascii_case("target");
    let mut above = program.ancestors().skip(2).take(2);
    let target = above.find(|directory| directory.file_name().is_some_and(is_target));
    let checkout = target.and_then(Path::parent);
    program.parent().into_iter().chain(checkout)
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// A base that is on, as a window has it that was given its rules and read no file.
    pub fn on(base: Base, rules: usize, edition: Option<&str>) -> Held {
        Held {
            base,
            file: None,
            edition: edition.map(|edition| edition.parse().unwrap()),
            standing: Standing::On {
                rules,
                left_out: 0,
                rejected: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use desilt_core::rule::Origin;
    use rstest::rstest;
    use tempfile::TempDir;

    use super::*;

    #[cfg(windows)]
    const RULES: &str = r"rules\Winapp2.ini";
    #[cfg(unix)]
    const RULES: &str = "rules/Winapp2.ini";

    /// A checkout in a temporary directory and the program cargo builds in it, below `built_in`.
    fn checkout(built_in: &str) -> (TempDir, PathBuf, PathBuf) {
        let directory = TempDir::new().unwrap();
        let checkout = directory.path().join("Checkout");
        let program = checkout.join(built_in).join("gui.exe");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        (directory, checkout, program)
    }

    fn entry(name: &str) -> String {
        format!("[{name} *]\nDetectFile=C:\\\nFileKey1=C:\\{name}|*\n\n")
    }

    /// Rules of one entry named `name`.
    fn put_rules(place: &Path, name: &str) {
        fs::create_dir_all(place.join("rules")).unwrap();
        fs::write(place.join(RULES), entry(name)).unwrap();
    }

    fn on(base: Base, file: &Path) -> Wanted {
        Wanted {
            base,
            file: Some(file.to_owned()),
            is_on: true,
        }
    }

    /// What the window of a program that lies there starts with, without a folder of downloads.
    fn found(program: &Path) -> Loaded {
        let file = at_hand(Base::Winapp2, program, None);
        let wanted = Wanted {
            base: Base::Winapp2,
            file,
            is_on: true,
        };
        load([wanted], None)
    }

    fn names(loaded: &Loaded) -> Vec<&str> {
        let names = loaded
            .rules
            .expanded()
            .iter()
            .map(|rule| rule.name.as_str());
        names.collect()
    }

    #[test]
    #[cfg(unix)]
    fn desktop_rules_load_from_the_bundle_only_for_enabled_bases() {
        let wanted = Base::DESKTOP.map(|base| Wanted {
            base,
            file: None,
            is_on: base == Base::System,
        });
        let loaded = load(wanted, None);
        let system = &loaded.bases[0];
        assert_eq!(system.base, Base::System);
        assert!(system.edition.is_some());
        assert_eq!(
            system.standing,
            Standing::On {
                rules: loaded.rules.len(),
                left_out: 0,
                rejected: None,
            }
        );
        assert!(
            loaded.bases[1..]
                .iter()
                .all(|base| base.standing == Standing::Off)
        );
        let rules = loaded.rules.expanded();
        assert!(!loaded.rules.is_empty());
        for rule in rules {
            assert_eq!(rule.origin, Origin::Base(Base::System));
            assert!(
                rule.file_targets[0]
                    .directory
                    .as_str()
                    .starts_with("%Cache%/")
            );
        }
    }

    #[test]
    fn deferred_bases_keep_their_diagnostics_order_and_overrides_after_eviction() {
        let folder = TempDir::new().unwrap();
        let first = folder.path().join("first.ini");
        let next = folder.path().join("next.ini");
        let own = folder.path().join("mine.ini");
        let entries = format!("{}{}[Broken *]\nBogus=1\n", entry("A"), entry("B"));
        fs::write(&first, &entries).unwrap();
        fs::write(&next, entry("b") + &entry("C")).unwrap();
        fs::write(&own, entry("a") + &entry("Mine")).unwrap();
        let mut built_in = winapp2::parse(&(entry("A") + &entry("C") + &entry("D"))).rules;
        for rule in &mut built_in {
            rule.origin = Origin::BuiltIn;
        }
        let wanted = [on(Base::Winapp2, &first), on(Base::Developer, &next)];
        let read = || load_with_built_in(wanted.clone(), Some(&own), &built_in);
        let mut eager = read();
        eager.rules.release();
        assert!(eager.rules.is_expanded());
        fs::write(&first, entries + ";" + &"x".repeat(128 * 1024)).unwrap();
        let mut deferred = read();
        assert_eq!(deferred.bases, eager.bases);
        assert_eq!(deferred.own, eager.own);
        assert_eq!(deferred.rules.len(), 5);
        assert!(!deferred.rules.is_expanded());
        assert_eq!(deferred.rules.expanded(), eager.rules.expanded());

        deferred.rules.release();
        assert!(!deferred.rules.is_expanded());
        fs::write(first, entry("Changed")).unwrap();
        fs::remove_file(next).unwrap();
        fs::write(own, entry("Changed")).unwrap();
        assert_eq!(deferred.rules.expanded(), eager.rules.expanded());
    }

    #[test]
    fn a_file_reports_skipped_entries_separately_from_name_conflicts() {
        let directory = TempDir::new().unwrap();
        let main = directory.path().join("main.ini");
        let extra = directory.path().join("extra.ini");
        let broken = "[Broken *]\nBogus=1\n";
        fs::write(&main, entry("A")).unwrap();
        fs::write(&extra, format!("{broken}{}{}", entry("a"), entry("B"))).unwrap();
        let both = load([on(Base::Winapp2, &main), on(Base::Winapp3, &extra)], None);
        assert_eq!(names(&both), ["A", "B"]);
        let extra_base = &both.bases[1];
        let issues = extra_base.issues().unwrap();
        assert_eq!(issues.skipped, 1);
        assert_eq!(issues.diagnostics[0].line, 2);
        assert_eq!(issues.diagnostics[0].entry.as_deref(), Some("Broken"));
        let conflict = extra_base.trouble().unwrap();
        assert!(conflict.contains("1 rule of Winapp3 left out"));
        assert!(!conflict.contains("Broken"));

        fs::write(&extra, format!("{}{}", entry("B"), entry("b"))).unwrap();
        let ambiguous = load([on(Base::Winapp3, &extra)], None);
        assert!(ambiguous.rules.is_empty());
        assert!(why_none(&ambiguous.bases).contains("more than one rule"));
    }

    #[rstest]
    #[case::plain("target/release")]
    #[case::with_a_triple("target/x86_64-pc-windows-msvc/release")]
    #[case::capital("Target/debug")]
    fn rules_are_taken_from_beside_the_program_or_from_the_root_of_its_checkout(
        #[case] built_in: &str,
    ) {
        let (directory, checkout, program) = checkout(built_in);
        for (place, name) in [
            (directory.path(), "Above"),
            (&checkout.join("target"), "Target"),
        ] {
            put_rules(place, name);
        }

        let nowhere = found(&program);
        put_rules(&checkout, "Checkout");
        let at_the_root = found(&program);
        put_rules(program.parent().unwrap(), "Beside");
        let beside = found(&program);

        let expected =
            format!("Could not find `{RULES}` (download Winapp2 in Settings or use --rules)");
        assert_eq!(why_none(&nowhere.bases), expected);
        assert_eq!(nowhere.bases[0].standing, Standing::Absent);
        assert_eq!(
            (names(&at_the_root), names(&beside)),
            (vec!["Checkout"], vec!["Beside"])
        );
        assert_eq!(beside.bases[0].file, Some(program.with_file_name(RULES)));
    }

    #[test]
    fn program_outside_a_checkout_takes_its_rules_only_from_beside_itself() {
        let directory = TempDir::new().unwrap();
        let program = directory.path().join("Installed/App/gui.exe");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        put_rules(&directory.path().join("Installed"), "Above");
        put_rules(directory.path(), "Farther Above");

        let from_above = found(&program);
        put_rules(program.parent().unwrap(), "Beside");

        assert_eq!(from_above.bases[0].file, None);
        assert_eq!(names(&found(&program)), ["Beside"]);
    }

    #[test]
    fn target_directory_three_levels_above_the_program_makes_no_checkout() {
        let (_directory, checkout, program) = checkout("target/a/b/release");
        put_rules(&checkout, "Checkout");

        assert_eq!(at_hand(Base::Winapp2, &program, None), None);
    }

    #[test]
    fn rule_file_beside_the_program_that_cannot_be_read_is_not_passed_over() {
        let (_directory, checkout, program) = checkout("target/release");
        put_rules(&checkout, "Checkout");
        let beside = program.parent().unwrap().join(RULES);
        fs::create_dir_all(&beside).unwrap();

        let a_directory = found(&program);
        fs::remove_dir(&beside).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(checkout.join("gone.ini"), &beside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(checkout.join("gone.ini"), &beside).unwrap();
        let a_link_to_nothing = found(&program);
        fs::remove_file(&beside).unwrap();

        let start = format!("cannot read `{}`: ", beside.display());
        let why = why_none(&a_directory.bases);
        assert!(why.starts_with(&start), "{why}");
        let reason = fs::read_to_string(checkout.join("gone.ini")).unwrap_err();
        let unread = Standing::Unread(LoadError::unread(beside, &reason));
        assert_eq!(a_link_to_nothing.bases[0].standing, unread);
        let trouble = a_link_to_nothing.bases[0].trouble().unwrap();
        assert_eq!(trouble, format!("Winapp2 was not loaded: {start}{reason}"));
        assert!(a_link_to_nothing.rules.is_empty());
        assert_eq!(names(&found(&program)), ["Checkout"]);
    }

    #[test]
    fn further_base_stands_beside_the_first_and_one_that_is_off_or_absent_gives_no_rule() {
        let directory = TempDir::new().unwrap();
        let (main, further) = (
            directory.path().join("Winapp2.ini"),
            directory.path().join("Winapp3.ini"),
        );
        let text = |edition: &str, names: &[&str]| {
            let entries: String = names.iter().map(|name| entry(name)).collect();
            format!("; Version: {edition}\n\n{entries}")
        };
        fs::write(&main, text("260915", &["Alpha", "Beta"])).unwrap();
        fs::write(&further, text("251007", &["beta", "Gamma"])).unwrap();
        let off = |base: Base, file: Option<&Path>| Wanted {
            base,
            file: file.map(Path::to_owned),
            is_on: false,
        };

        let both = load(
            [on(Base::Winapp2, &main), on(Base::Winapp3, &further)],
            None,
        );
        let one_off = load(
            [off(Base::Winapp2, Some(&main)), on(Base::Winapp3, &further)],
            None,
        );
        let none = load(
            [off(Base::Winapp2, Some(&main)), off(Base::Winapp3, None)],
            None,
        );

        assert_eq!(names(&both), ["Alpha", "Beta", "Gamma"]);
        assert_eq!(both.rules.expanded()[2].origin, Origin::Base(Base::Winapp3));
        let edition = |text: &str| Some(text.parse::<Edition>().unwrap());
        let expected = [
            Held {
                base: Base::Winapp2,
                file: Some(main.clone()),
                edition: edition("260915"),
                standing: Standing::On {
                    rules: 2,
                    left_out: 0,
                    rejected: None,
                },
            },
            Held {
                base: Base::Winapp3,
                file: Some(further),
                edition: edition("251007"),
                standing: Standing::On {
                    rules: 1,
                    left_out: 1,
                    rejected: None,
                },
            },
        ];
        assert_eq!(both.bases, expected);
        let told = "1 rule of Winapp3 left out: a rule base before it has rules of those names";
        assert_eq!(both.bases[1].trouble().as_deref(), Some(told));
        assert_eq!(both.bases[0].trouble(), None);
        assert_eq!(names(&one_off), ["beta", "Gamma"]);
        let standings = |loaded: &Loaded| {
            let standings = loaded.bases.iter().map(|held| held.standing.clone());
            standings.collect::<Vec<_>>()
        };
        assert_eq!(standings(&none), [Standing::Off, Standing::Absent]);
        let empty = directory.path().join("empty.ini");
        fs::write(&empty, "; Version: 260915\n[Broken *]\nBogus=1\n").unwrap();
        let gone = directory.path().join("gone.ini");
        let of_no_rule = load([on(Base::Winapp2, &empty), off(Base::Winapp3, None)], None);
        let unread = load([off(Base::Winapp2, None), on(Base::Winapp3, &gone)], None);
        let says = format!("`{}` has no rule in it", empty.display());
        assert_eq!(why_none(&of_no_rule.bases), says);
        let why = why_none(&unread.bases);
        assert!(why.starts_with("cannot read `"), "{why}");
        assert_eq!(none.bases[0].edition, edition("260915"));
        assert_eq!((none.bases[0].trouble(), none.rules.len()), (None, 0));
        assert_eq!(
            why_none(&none.bases),
            "Enable a rule base to start scanning"
        );
    }

    #[test]
    fn a_renamed_file_keeps_its_own_base_and_reports_the_mismatch() {
        let directory = TempDir::new().unwrap();
        let misnamed = directory.path().join("renamed.ini");
        let opening = "; Version: 251007\n; Winapp3.ini, the advanced Winapp2.ini\n\n";
        fs::write(&misnamed, format!("{opening}{}", entry("Aggressive"))).unwrap();
        let as_the_other = load(
            [on(Base::Winapp2, &misnamed), on(Base::Winapp3, &misnamed)],
            None,
        );
        assert_eq!(
            as_the_other.bases[0].standing,
            Standing::Unread(LoadError::AnotherBase {
                path: misnamed,
                found: Base::Winapp3,
                expected: Base::Winapp2,
            })
        );
        assert!(
            as_the_other.bases[0]
                .trouble()
                .unwrap()
                .contains("says it is Winapp3, so it is not read as Winapp2")
        );
        assert_eq!(names(&as_the_other), ["Aggressive"]);
        assert_eq!(
            as_the_other.rules.expanded()[0].origin,
            Origin::Base(Base::Winapp3)
        );
    }

    #[test]
    fn of_the_base_that_came_and_those_downloaded_the_later_edition_is_read() {
        let (directory, checkout, program) = checkout("target/release");
        let home = directory.path().join("home");
        let kept = |name: &str, edition: &str| {
            let file = home.join("rules").join(format!("{name}-{edition}.ini"));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, format!("; Version: {edition}\n")).unwrap();
            file
        };
        fs::create_dir(checkout.join("rules")).unwrap();
        let came_with = checkout.join(RULES);
        fs::write(&came_with, "; Version: 260915\n").unwrap();
        let at_hand = |base: Base| at_hand(base, &program, Some(&home));

        let only_shipped = at_hand(Base::Winapp2);
        kept("Winapp2", "260801");
        let with_an_older = at_hand(Base::Winapp2);
        let newer = kept("Winapp2", "261001");
        let with_a_newer = at_hand(Base::Winapp2);
        let none_of_the_other = at_hand(Base::Winapp3);
        let further = kept("Winapp3", "251007");

        assert_eq!(only_shipped.as_ref(), Some(&came_with));
        assert_eq!(with_an_older.as_ref(), Some(&came_with));
        assert_eq!(with_a_newer.as_ref(), Some(&newer));
        fs::write(&came_with, "; Version: 261001\n").unwrap();
        assert_eq!(at_hand(Base::Winapp2), Some(came_with.clone()));
        fs::write(&came_with, "[Mine *]\n").unwrap();
        assert_eq!(at_hand(Base::Winapp2), Some(newer));
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let gone = io::Error::from(io::ErrorKind::NotFound);
        let nothing = [Ok(()), Err(denied), Err(gone)].map(is_nothing);
        assert_eq!(nothing, [false, false, true]);
        assert_eq!(none_of_the_other, None);
        assert_eq!(at_hand(Base::Winapp3), Some(further));
        assert_eq!(super::at_hand(Base::Winapp3, &program, None), None);
        let for_tools = checkout.join("rules/Developer.ini");
        fs::write(&for_tools, "; Version: 261013\n").unwrap();
        assert_eq!(at_hand(Base::Developer), Some(for_tools));
    }

    #[test]
    fn own_rules_are_laid_over_the_rule_bases_and_a_file_that_cannot_be_read_says_why() {
        let directory = TempDir::new().unwrap();
        let base = directory.path().join("base.ini");
        fs::write(&base, [entry("Alpha"), entry("Beta")].concat()).unwrap();
        let mine = directory.path().join("mine.ini");
        let wrong = "[Delta *]\nDetectFile=C:\\\nBogus=1\n";
        fs::write(
            &mine,
            [entry("beta"), entry("Gamma"), wrong.to_owned()].concat(),
        )
        .unwrap();
        let gone = directory.path().join("gone.ini");
        let load = |own: Option<&Path>| load([on(Base::Winapp2, &base)], own);

        let laid = load(Some(&mine));
        let alone = load(None);
        let without = load(Some(&gone));

        assert_eq!(names(&laid), ["Alpha", "beta", "Gamma"]);
        let own = laid.own.clone().unwrap();
        let expected = Laid {
            own: 2,
            replacing: 1,
        };
        assert_eq!(
            (own.path.as_path(), &own.laid),
            (mine.as_path(), &Ok(expected))
        );
        assert_eq!(own.about(), "2 rules, 1 in place of others");
        let problem = "1 problem in your own rules, the first: line 11 [Delta]: key `Bogus` is \
                       not known";
        assert_eq!(own.trouble().as_deref(), Some(problem));
        assert_eq!(
            (names(&alone), alone.own.clone()),
            (vec!["Alpha", "Beta"], None)
        );
        assert_eq!(names(&without), ["Alpha", "Beta"]);
        let own = without.own.clone().unwrap();
        assert_eq!(
            (own.about(), own.problems.len()),
            ("Not loaded".to_owned(), 0)
        );
        let why = own.trouble().unwrap();
        let expected = format!(
            "Your own rules were not loaded: cannot read `{}`: ",
            gone.display()
        );
        assert!(why.starts_with(&expected), "{why}");
        let only_own = Own {
            laid: Ok(Laid {
                own: 1,
                replacing: 0,
            }),
            ..own
        };
        assert_eq!(
            (only_own.about(), only_own.trouble()),
            ("1 rule".to_owned(), None)
        );
    }

    #[test]
    fn own_rules_in_cleanerml_are_laid_over_the_rule_bases_with_what_was_left_out_of_them() {
        let directory = TempDir::new().unwrap();
        let base = directory.path().join("base.ini");
        let own = directory.path().join("cleaner.xml");
        fs::write(
            &base,
            "[App Cache *]\nDetectFile=C:\\\nFileKey1=C:\\Old|*\n",
        )
        .unwrap();
        let cleaner = r#"<cleaner id="app"><label>App</label><option id="cache"><label>Cache</label>
            <action command="delete" search="walk.files" path="~/App/Cache"/>
            <action command="delete" search="deep" path="~/App"/></option></cleaner>"#;
        fs::write(&own, cleaner).unwrap();

        let loaded = load([on(Base::Winapp2, &base)], Some(&own));
        let over_nothing = load([], Some(&own));

        let laid = loaded.own.unwrap();
        assert_eq!(laid.about(), "1 rule, 1 in place of others");
        let trouble = "1 problem in your own rules, the first: line 3 [App Cache]: the search \
                       `deep` is not one this program carries out";
        assert_eq!(laid.trouble().as_deref(), Some(trouble));
        assert_eq!(loaded.rules.len(), 1);
        #[cfg(windows)]
        let expected = r"%UserProfile%\App\Cache";
        #[cfg(unix)]
        let expected = "%Home%/App/Cache";
        assert_eq!(
            loaded.rules.expanded()[0].file_targets[0]
                .directory
                .as_str(),
            expected
        );
        assert_eq!(names(&over_nothing), ["App Cache"]);
        assert_eq!(over_nothing.own.unwrap().about(), "1 rule");
    }
}
