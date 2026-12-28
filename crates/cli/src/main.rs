//! Command line front end for the junk file scanner.

mod report;
mod select;

#[cfg(windows)]
use std::env;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

use anyhow::{Context, Result, anyhow, bail};
use clap::{ArgGroup, Args, Parser, Subcommand};
use desilt_core::base::Base;
use desilt_core::class::Class;
use desilt_core::environment::Environment;
use desilt_core::journal::{self, Journal};
use desilt_core::layer;
use desilt_core::registry::SystemRegistry;
use desilt_core::rule::Rule;
use desilt_core::scan::{RuleScan, ScanProblem, Scanner};
use desilt_core::winapp2::ParseOutcome;

use report::{Detail, Outcome, ScanReport};
use select::Selection;

/// Finds junk files described by cleaning rules.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Work with cleaning rule files.
    #[command(subcommand)]
    Rules(RulesCommand),
    /// List the files the rules would remove. Nothing is deleted. Without --rule and --class
    /// every rule is scanned.
    Scan {
        #[command(flatten)]
        chosen: Chosen,
    },
    /// Delete the files of the chosen rules. Without --confirm it only shows what would go.
    /// Name each Developer or `CleanerML` rule with --rule to confirm it. Exit 3 means a partial clean.
    /// Also name browser, warned, high-risk and Winapp3 rules individually before deletion.
    #[command(group = ArgGroup::new("target").required(true).multiple(true).args(["names", "classes"]))]
    Clean {
        #[command(flatten)]
        chosen: Chosen,
        /// Permanently delete the listed files.
        #[arg(long)]
        confirm: bool,
        /// Where to write the list of what was deleted. The default is a new file in
        /// the journal directory under the current user’s Desilt data.
        #[arg(long, value_name = "FILE")]
        journal: Option<PathBuf>,
    },
}

#[derive(Debug, Args)]
struct Chosen {
    /// Path to a winapp2.ini file with the rules. Repeat it to lay several rule files beside
    /// each other: a rule whose name a file before it has is left out and told of.
    #[arg(long, required = cfg!(windows), value_name = "FILE")]
    rules: Vec<PathBuf>,
    /// Bundled rules to load instead of --rules. Defaults to system caches only.
    #[cfg(unix)]
    #[arg(long, conflicts_with = "rules", value_parser = ["system", "applications", "developer"])]
    base: Option<String>,
    /// Path to a file of rules of your own, in the same syntax or, when its name ends in .xml,
    /// in `CleanerML`. Overrides matching rule names. Use --rule for each XML option to clean.
    #[arg(long, value_name = "FILE")]
    own_rules: Option<PathBuf>,
    /// Name of a rule. Repeat it for several.
    #[arg(long = "rule", value_name = "NAME")]
    names: Vec<String>,
    /// Every rule of a class. The class is what the name of a rule says it removes: junk
    /// (caches, logs, temporary files, telemetry), personal (history, cookies, sessions,
    /// passwords and the like) or unsorted (named after a program). Repeat it for several.
    #[arg(long = "class", value_name = "CLASS")]
    classes: Vec<Class>,
    /// Name of a rule to leave out. Repeat it for several.
    #[arg(long, value_name = "NAME")]
    except: Vec<String>,
    /// Show every file under its rule, largest first.
    #[arg(long)]
    files: bool,
}

#[derive(Debug, Subcommand)]
enum RulesCommand {
    /// Check an INI or `CleanerML` XML file without scanning the filesystem.
    Check {
        /// Path to an .ini or .xml rule file.
        path: PathBuf,
    },
}

fn scanner(rules: &[Rule]) -> Scanner<SystemRegistry> {
    let environment = Environment::from_system();
    Scanner::new(environment.with_removed_accounts(rules), SystemRegistry)
}

fn main() -> Result<ExitCode> {
    let mut out = BufWriter::new(io::stdout().lock());
    let mut status = ExitCode::SUCCESS;
    match Cli::parse().command {
        Command::Rules(RulesCommand::Check { path }) if layer::is_cleanerml(&path) => {
            let parsed = desilt_core::cleanerml::parse(&read(&path)?);
            if parsed.rules.is_empty() {
                status = ExitCode::FAILURE;
            }
            report::write_cleaner(&mut out, &parsed)
        }
        Command::Rules(RulesCommand::Check { path }) => {
            report::write_rules(&mut out, &load_rules(&path)?)
        }
        Command::Scan { chosen } => {
            let (rules, detail) = chosen.rules(false)?;
            let scanner = scanner(&rules);
            let report = ScanReport {
                rules_chosen: rules.len(),
                scans: &scanner.scan_all(&rules),
                unexamined: scanner.unexamined(),
                detail,
                outcome: Outcome::Listed,
            };
            report.write(&mut out)
        }
        Command::Clean {
            chosen,
            confirm,
            journal,
        } => {
            let (rules, detail) = chosen.rules(confirm)?;
            let scanner = scanner(&rules);
            let applying = rules.iter().filter(|rule| scanner.applies(rule));
            let (scans, journal) = if confirm {
                let mut journal = open_journal(journal, SystemTime::now())?;
                let scans = clean(&scanner, applying, &mut journal)?;
                let failed = scans.iter().any(|(_, scan)| {
                    scan.problems
                        .iter()
                        .any(|problem| !matches!(problem, ScanProblem::Protected(_)))
                });
                if failed || !scanner.unexamined().is_empty() {
                    status = ExitCode::from(3);
                }
                (scans, Some(journal.path().to_owned()))
            } else {
                let scans = applying.map(|rule| (rule, scanner.scan(rule)));
                (scans.collect(), None)
            };
            let report = ScanReport {
                rules_chosen: rules.len(),
                scans: &scans,
                unexamined: scanner.unexamined(),
                detail,
                outcome: journal
                    .as_deref()
                    .map_or(Outcome::Preview, Outcome::Deleted),
            };
            report.write(&mut out)
        }
    }
    .and_then(|()| out.flush())
    .context("cannot write the report")?;
    Ok(status)
}

impl Chosen {
    fn rules(self, confirm: bool) -> Result<(Vec<Rule>, Detail)> {
        let selection = Selection {
            names: self.names,
            classes: self.classes,
            except: self.except,
        };
        let mut rules = beside(&self.rules)?;
        #[cfg(unix)]
        if self.rules.is_empty() {
            let base = match self.base.as_deref() {
                Some("developer") => Base::Developer,
                Some("applications") => Base::Applications,
                _ => Base::System,
            };
            let source = desilt_core::native::bundled(base).context("no such built-in base")?;
            rules = base.parse(&source).rules;
        }
        let own = self.own_rules.as_deref().map(own_rules).transpose()?;
        layer::lay_over(&mut rules, own.unwrap_or_default());
        let rules = selection.of(rules)?;
        if confirm
            && let Some(rule) = rules
                .iter()
                .find(|rule| rule.is_developer() && !selection.names(rule))
        {
            bail!(
                "name each Developer rule explicitly with --rule before cleaning, including `{}`",
                rule.name
            );
        }
        if confirm
            && let Some(rule) = rules.iter().find(|rule| {
                !selection.names(rule)
                    && (desilt_core::reviewed::scope(rule)
                        != desilt_core::reviewed::Scope::Ordinary
                        || rule.origin == desilt_core::rule::Origin::Base(Base::Winapp3))
            })
        {
            bail!(
                "review and name each sensitive rule explicitly with --rule before cleaning, including {}",
                rule.name
            );
        }
        Ok((rules, Detail::from(self.files)))
    }
}

/// The rules of the files, those of each beside those of the files before it.
fn beside(files: &[PathBuf]) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for file in files {
        let left_out = layer::lay_beside(&mut rules, load_rules(file)?.rules);
        if left_out > 0 {
            let file = file.display();
            eprintln!("left out of `{file}`: {left_out} with the name of a rule before them");
        }
    }
    Ok(rules)
}

/// Nothing goes once the journal cannot take a batch, and the rules after it are not begun.
fn clean<'rules>(
    scanner: &Scanner<SystemRegistry>,
    rules: impl Iterator<Item = &'rules Rule>,
    journal: &mut Journal<impl Write + Send>,
) -> Result<Vec<(&'rules Rule, RuleScan)>> {
    let matching_now: Vec<_> = rules.map(|rule| (rule, None)).collect();
    let never = AtomicBool::new(false);
    let mut cleaned = Vec::new();
    let each = |rule, scan| cleaned.push((rule, scan));
    let ended = scanner.clean_all(matching_now, journal, &never, each);
    let path = journal.path().display();
    let written = ended.written;
    written.with_context(|| format!("cannot write the journal `{path}`"))?;
    Ok(cleaned)
}

/// Without a name the journal is a new file in the local data of the user.
fn open_journal(named: Option<PathBuf>, now: SystemTime) -> Result<Journal<File>> {
    if let Some(path) = named {
        return Ok(Journal::create(path, now)?);
    }
    #[cfg(windows)]
    let directory = journal::directory(env::var_os("LOCALAPPDATA"));
    #[cfg(unix)]
    let directory = journal::directory(desilt_core::native::local_data());
    let directory = directory.map_err(|error| anyhow!("{error}, name a file with --journal"))?;
    Ok(Journal::create_in(&directory, now)?)
}

/// An entry that was left out fails the command: a rule the user wrote and that is not there
/// is not what they asked for. Of a `CleanerML` file, which others write and of which only a part
/// can be followed, what was left out is told and the rest is taken, unless it is no cleaner.
fn own_rules(path: &Path) -> Result<Vec<Rule>> {
    let own = layer::read(path, &read(path)?);
    if let Some(first) = &own.refusal {
        let (file, problems) = (path.display(), own.left_out.len());
        bail!("problems in the own rules of `{file}`: {problems}, the first: {first}");
    }
    for left_out in &own.left_out {
        eprintln!("left out of `{}`: {left_out}", path.display());
    }
    Ok(own.rules)
}

fn load_rules(path: &Path) -> Result<ParseOutcome> {
    let source = read(path)?;
    Ok(Base::said_by(&source)
        .unwrap_or(Base::Winapp2)
        .parse(&source))
}

fn read(path: &Path) -> Result<String> {
    let read = fs::read_to_string(path);
    read.with_context(|| format!("cannot read rule file {}", path.display()))
}

#[cfg(test)]
mod tests {
    use desilt_core::winapp2;
    use tempfile::TempDir;

    use super::*;
    use desilt_core::journal::testing::{flaky_journal, written};

    #[test]
    fn nothing_goes_once_the_journal_cannot_take_a_batch() {
        let directory = TempDir::new().unwrap();
        let root = directory.path();
        let (first, second) = (root.join("First/a.tmp"), root.join("Second/b.tmp"));
        for file in [&first, &second] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "junk").unwrap();
        }
        let source = format!(
            "[First *]\nDetectFile={0}\nFileKey1={0}\\First|*.tmp\n\n\
             [Second *]\nDetectFile={0}\nFileKey1={0}\\Second|*.tmp\n",
            root.display()
        );
        let rules = winapp2::parse(&source).rules;
        let scanner = Scanner::new(Environment::default(), SystemRegistry);
        let header = "deleted 19700101T000000Z\n";
        let mut journal = flaky_journal(header.len() + 10, usize::MAX).unwrap();

        let cleaned = clean(&scanner, rules.iter(), &mut journal);

        let failure = cleaned.unwrap_err().to_string();
        assert_eq!(failure, "cannot write the journal `journal.txt`");
        assert_eq!(fs::read(first).unwrap(), b"junk");
        assert_eq!(fs::read(second).unwrap(), b"junk");
        assert_eq!(written(&journal), format!("{header}[First]\n+ "));
    }

    #[test]
    fn own_rules_are_laid_over_the_rule_file_and_a_problem_in_them_fails_the_command() {
        use desilt_core::base::Base;
        use desilt_core::rule::Origin;
        let directory = TempDir::new().unwrap();
        let entry = |name: &str| format!("[{name} *]\nDetectFile=C:\\\nFileKey1=C:\\{name}|*\n");
        let write = |name: &str, source: String| {
            let file = directory.path().join(name);
            fs::write(&file, source).unwrap();
            file
        };
        let base = write("base.ini", [entry("Alpha"), entry("Beta")].join("\n"));
        let mine = write("mine.ini", [entry("beta"), entry("Gamma")].join("\n"));
        let wrong = write(
            "wrong.ini",
            "[Delta *]\nDetectFile=C:\\\nBogus=1\n".to_owned(),
        );
        let chosen = |own_rules: Option<&PathBuf>| Chosen {
            rules: vec![base.clone()],
            #[cfg(unix)]
            base: None,
            own_rules: own_rules.cloned(),
            names: Vec::new(),
            classes: Vec::new(),
            except: vec!["Alpha".to_owned()],
            files: false,
        };
        let told = |rules: Vec<Rule>| {
            let told = rules.into_iter().map(|rule| (rule.name, rule.origin));
            told.collect::<Vec<_>>()
        };

        let (laid, _) = chosen(Some(&mine)).rules(false).unwrap();
        let (alone, _) = chosen(None).rules(false).unwrap();
        let failed = chosen(Some(&wrong)).rules(false).unwrap_err().to_string();
        let gone = chosen(Some(&directory.path().join("gone.ini"))).rules(false);

        let own = |name: &str, origin| (name.to_owned(), origin);
        let expected = [own("beta", Origin::OwnOverBase), own("Gamma", Origin::Own)];
        assert_eq!(told(laid), expected);
        assert_eq!(told(alone), [own("Beta", Origin::Base(Base::Winapp2))]);
        let expected = format!(
            "problems in the own rules of `{}`: 1, the first: line 3 [Delta]: key `Bogus` is not \
             known",
            wrong.display()
        );
        assert_eq!(failed, expected);
        assert!(
            gone.unwrap_err()
                .to_string()
                .starts_with("cannot read rule file ")
        );
    }

    /// In the build of these tests too: llvm-cov counts the lines of `beside` per build.
    #[test]
    fn rule_files_are_laid_beside_each_other_and_a_name_that_is_taken_is_left_out() {
        let directory = TempDir::new().unwrap();
        let entry = |name: &str| format!("[{name} *]\nDetectFile=C:\\\nFileKey1=C:\\{name}|*\n");
        let write = |name: &str, source: String| {
            let file = directory.path().join(name);
            fs::write(&file, source).unwrap();
            file
        };
        let first = write("first.ini", [entry("Alpha"), entry("Beta")].join("\n"));
        let second = write("second.ini", [entry("beta"), entry("Gamma")].join("\n"));
        let gone = directory.path().join("gone.ini");

        let both = beside(&[first.clone(), second]).unwrap();
        let unread = beside(&[first, gone]);

        let names: Vec<&str> = both.iter().map(|rule| rule.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta", "Gamma"]);
        let why = unread.unwrap_err().to_string();
        assert!(why.starts_with("cannot read rule file "), "{why}");
    }

    /// In the build of these tests too: llvm-cov counts the lines of `own_rules` per build.
    #[test]
    fn own_rules_in_cleanerml_are_taken_and_what_was_left_out_of_them_is_only_told() {
        let directory = TempDir::new().unwrap();
        let file = directory.path().join("cleaner.xml");
        let cleaner = r#"<cleaner id="app"><option id="cache"><label>Cache</label>
            <action command="delete" search="walk.files" path="~/App/Cache"/>
            <action command="winreg" path="HKCU\Software\App"/></option></cleaner>"#;
        fs::write(&file, cleaner).unwrap();

        let rules = own_rules(&file).unwrap();
        fs::write(&file, "<cleaner id=\"app\"").unwrap();
        let no_cleaner = own_rules(&file).unwrap_err().to_string();

        let names: Vec<&str> = rules.iter().map(|rule| rule.name.as_str()).collect();
        assert_eq!(names, ["app Cache"]);
        let said = format!(
            "problems in the own rules of `{}`: 1, the first: ",
            file.display()
        );
        assert!(no_cleaner.starts_with(&said), "{no_cleaner}");
        assert!(no_cleaner.contains("the file is not XML"), "{no_cleaner}");
    }
}
