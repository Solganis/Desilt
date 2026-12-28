use desilt_core::cleanerml::{LeftOut, Why};
use desilt_core::environment::ExpandError;
use desilt_core::journal::JournalError;
use desilt_core::rule::ValueError;
use desilt_core::scan::ScanProblem;
use desilt_core::winapp2::{Diagnostic, InvalidValue, Problem};
use desilt_update::{Failure, FetchError, Refusal};

use super::{message, tr};
use crate::text::edition_day;

pub(crate) const UNPUBLISHED: &str =
    "this rule base comes with the program and is published nowhere";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CheckFailure {
    Unpublished,
    NoAnswer,
    Remote(Failure),
}

impl std::fmt::Display for CheckFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unpublished => formatter.write_str(tr(UNPUBLISHED)),
            Self::NoAnswer => formatter.write_str(tr("the asking ended with no answer")),
            Self::Remote(error) => formatter.write_str(&update(error)),
        }
    }
}

pub(crate) fn winapp(diagnostic: &Diagnostic) -> String {
    location(
        diagnostic.line,
        diagnostic.entry.as_deref(),
        &winapp_problem(&diagnostic.problem),
    )
}

fn location(line: impl std::fmt::Display, entry: Option<&str>, problem: &str) -> String {
    match entry {
        Some(name) => message("line {} [{}]: {}", &[&line, &name, &problem]),
        None => message("line {}: {}", &[&line, &problem]),
    }
}

pub(crate) fn winapp_problem(problem: &Problem) -> String {
    match problem {
        Problem::UnrecognizedLine(text) => message(
            "`{}` is not a comment, an entry header or a `key=value` pair",
            &[text],
        ),
        Problem::MalformedHeader(header) => {
            message("`{}` is not a well formed `[name]` entry header", &[header])
        }
        Problem::KeyOutsideEntry(key) => {
            message("key `{}` comes before the first entry header", &[key])
        }
        Problem::UnknownKey(key) => message("key `{}` is not known", &[key]),
        Problem::UnsupportedKey(key) => message("key `{}` is not supported yet", &[key]),
        Problem::RepeatedKey(key) => message(
            "key `{}` sets something an earlier key of the entry already set",
            &[key],
        ),
        Problem::OutOfSequence(key) => message(
            "key `{}` breaks the numbering of its kind, which has to go 1, 2, 3 without gaps",
            &[key],
        ),
        Problem::InvalidValue { key, value, reason } => {
            message("`{}={}`: {}", &[key, value, &winapp_value(*reason)])
        }
        Problem::NoTargets => tr("the entry has no `FileKey` and no `RegKey`").to_owned(),
        Problem::NoDetections => tr("the entry has no `Detect` and no `DetectFile`").to_owned(),
    }
}

pub(crate) fn winapp_value(reason: InvalidValue) -> String {
    match reason {
        InvalidValue::FileKeyShape => message(
            "expected `{}`, optionally followed by `{}` or `{}`",
            &[&"directory|masks", &"|RECURSE", &"|REMOVESELF"],
        ),
        InvalidValue::RegKeyShape => message("expected `{}` or `{}`", &[&"key", &"key|value name"]),
        InvalidValue::ExcludeKeyShape => message(
            "expected `{}`, `{}` or `{}`",
            &[&"FILE|directory|name", &"PATH|directory|masks", &"REG|key"],
        ),
        InvalidValue::Value(ValueError::PipeInRegistryPath) => {
            message("the registry path contains `{}`", &[&"|"])
        }
        InvalidValue::Value(ValueError::ForbiddenPathCharacter) => {
            message("the path contains one of the characters {}", &[&"| < > \""])
        }
        other => tr(&other.to_string()).to_owned(),
    }
}

pub(crate) fn cleaner(diagnostic: &LeftOut) -> String {
    let problem = match &diagnostic.why {
        Why::Duplicate(name) => message("more than one rule is named `{}`", &[name]),
        Why::Reserved(name) => message("the built-in variable `{}` cannot be redefined", &[name]),
        Why::GlobComponent(name) => message(
            "the glob variable `{}` must occupy a whole path component",
            &[name],
        ),
        Why::NotXml(detail) => message("the file is not XML: {}", &[detail]),
        Why::Command(action) => message(
            "the command `{}` is not one this program carries out, only `delete` is",
            &[action],
        ),
        Why::Search(search) => message(
            "the search `{}` is not one this program carries out",
            &[search],
        ),
        Why::Filter(filter) => message(
            "the action narrows what it deletes with `{}`, which this program cannot follow",
            &[filter],
        ),
        Why::Unclosed(path) => message(
            "a variable of the path `{}` is not closed with `$$`",
            &[path],
        ),
        Why::Variable(name) => message(
            "the variable `{}` is not defined for this operating system",
            &[name],
        ),
        Why::UnsupportedPath(path) => message(
            "unsupported CleanerML path `{}` (use a specific folder under home or XDG)",
            &[path],
        ),
        Why::NoDirectory(path) => message("the path `{}` names no file in a directory", &[path]),
        Why::NoFile(path) => message(
            "the path `{}` ends as a directory does where a file is asked for",
            &[path],
        ),
        Why::WildcardInAFile(path) => message(
            "a single file is asked for by a name with a wildcard, `{}`",
            &[path],
        ),
        Why::Brackets(pattern) => message(
            "the pattern `{}` has a set of characters in brackets",
            &[pattern],
        ),
        Why::Path { path, problem } => message(
            "the path `{}` cannot be used: {}",
            &[path, &winapp_value((*problem).into())],
        ),
        other => tr(&other.to_string()).to_owned(),
    };
    location(diagnostic.line, Some(&diagnostic.part), &problem)
}

pub(crate) fn scan(problem: &ScanProblem) -> String {
    match problem {
        ScanProblem::Unresolved { template, error } => {
            let detail = match error {
                ExpandError::UnknownVariable(name) => {
                    message("variable `%{}%` has no value on this machine", &[name])
                }
                ExpandError::NotAbsolute(path) => message("`{}` is not an absolute path", &[path]),
                ExpandError::UnsafeComponent(path) => {
                    message("`{}` has an unsafe path component", &[path])
                }
            };
            message("`{}`: {}", &[&template.as_str(), &detail])
        }
        ScanProblem::Unreadable(path) => message("cannot read `{}`", &[&path.display()]),
        ScanProblem::Protected(path) => message(
            "`{}` is protected and no rule may clean it",
            &[&path.display()],
        ),
        ScanProblem::Undeletable(path) => message("cannot delete `{}`", &[&path.display()]),
        ScanProblem::Unpruned(path) => message("cannot remove folder `{}`", &[&path.display()]),
    }
}

pub(crate) fn journal(error: &JournalError) -> String {
    match error {
        JournalError::NoLocalData => tr(&error.to_string()).to_owned(),
        JournalError::Unwritable { path, source } => message(
            "cannot create the journal `{}`: {}",
            &[&path.display(), source],
        ),
    }
}

pub(crate) fn update(failure: &Failure) -> String {
    match failure {
        Failure::Fetch(error) => match error {
            FetchError::Timeout => tr("the rule server did not answer in time").to_owned(),
            FetchError::TooLarge(limit) => {
                message("the rule base is larger than {} bytes", &[limit])
            }
            FetchError::Refused(status) => {
                message("the server of the rule base answered {}", &[status])
            }
            FetchError::Unreachable(detail) => message("cannot reach the rule base: {}", &[detail]),
        },
        Failure::Refusal(reason) => match reason {
            Refusal::LateEdition(limit) => message(
                "the edition must appear in the first {} bytes of the rule base",
                &[limit],
            ),
            Refusal::Duplicate(name) => message("more than one rule is named `{}`", &[name]),
            Refusal::NotNewer { found, held } => message(
                "what came is the edition of {}, no newer than that of {}",
                &[&edition_day(*found), &edition_day(*held)],
            ),
            Refusal::TooFew { found, held } => message(
                "what came has {} rules where the rule base in use has {}",
                &[found, held],
            ),
            Refusal::AnotherBase { found, asked } => message(
                "what came says it is {}, not {}",
                &[&tr(found.name()), &tr(asked.name())],
            ),
            other => tr(&other.to_string()).to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use desilt_core::base::Base;
    use desilt_update::Edition;

    use super::*;
    use crate::locale::{Language, set};

    fn assert_translated(render: impl Fn() -> String) {
        let english = render();
        for language in Language::ALL.into_iter().skip(1) {
            set(language);
            let translated = render();
            set(Language::English);
            assert_ne!(translated, english, "{language:?}");
            assert!(!translated.contains("{}"), "{language:?}: {translated}");
        }
    }

    #[test]
    fn winapp_messages_translate_the_problem_and_keep_rule_syntax() {
        for problem in [
            Problem::UnrecognizedLine("x".into()),
            Problem::MalformedHeader("[x".into()),
            Problem::KeyOutsideEntry("Key".into()),
            Problem::UnknownKey("Key".into()),
            Problem::UnsupportedKey("Key".into()),
            Problem::RepeatedKey("Key".into()),
            Problem::OutOfSequence("Key3".into()),
            Problem::NoTargets,
            Problem::NoDetections,
        ] {
            assert_eq!(winapp_problem(&problem), problem.to_string());
            assert_translated(|| winapp_problem(&problem));
        }
        for reason in [
            InvalidValue::FileKeyShape,
            InvalidValue::RegKeyShape,
            InvalidValue::ExcludeKeyShape,
            InvalidValue::FlagWithoutMasks,
            InvalidValue::UnknownFlag,
            InvalidValue::EmptyValueName,
            InvalidValue::NotANumber,
            InvalidValue::NotABoolean,
            InvalidValue::UnknownFilter,
        ] {
            assert_eq!(winapp_value(reason), reason.to_string());
            assert_translated(|| winapp_value(reason));
        }
        for problem in [
            ValueError::ControlCharacter,
            ValueError::PipeInRegistryPath,
            ValueError::EmptyPath,
            ValueError::ForbiddenPathCharacter,
            ValueError::UnterminatedVariable,
            ValueError::EmptyMask,
            ValueError::MaskWithSeparator,
            ValueError::UnknownHive,
            ValueError::MissingSubkey,
        ] {
            assert_eq!(winapp_value(problem.into()), problem.to_string());
            assert_translated(|| winapp_value(problem.into()));
        }
        let diagnostic = Diagnostic {
            line: 9,
            entry: None,
            problem: Problem::InvalidValue {
                key: "Default".into(),
                value: "{}".into(),
                reason: InvalidValue::NotABoolean,
            },
        };
        set(Language::Russian);
        assert_eq!(
            winapp(&diagnostic),
            "Строка 9: `Default={}`: Ожидается `True` или `False`"
        );
        set(Language::English);
    }

    #[test]
    fn cleaner_diagnostics_translate_limits_and_nested_path_errors() {
        for why in [
            Why::TooLarge,
            Why::NotXml("XML".into()),
            Why::NotACleaner,
            Why::WrongPlatform,
            Why::Duplicate("Editor Cache".into()),
            Why::Reserved("ProgramFiles".into()),
            Why::GlobComponent("profile".into()),
            Why::WindowsWhitespace,
            Why::UnsupportedPath("/".into()),
            Why::Command("run".into()),
            Why::Search("find".into()),
            Why::Filter("regex".into()),
            Why::NoPath,
            Why::Unclosed("$$x".into()),
            Why::Variable("x".into()),
            Why::TooManyPaths,
            Why::TooManyTargets,
            Why::NoDirectory("file".into()),
            Why::NoFile("dir".into()),
            Why::WildcardInAFile("*".into()),
            Why::Brackets("[a]".into()),
            Why::Path {
                path: "x>".into(),
                problem: ValueError::ForbiddenPathCharacter,
            },
            Why::NothingToDo,
        ] {
            let diagnostic = LeftOut {
                line: 4,
                part: "App".into(),
                why,
            };
            assert_eq!(cleaner(&diagnostic), diagnostic.to_string());
            let english = diagnostic.why.to_string();
            assert_translated(|| {
                let text = cleaner(&diagnostic);
                if crate::locale::current() != Language::English {
                    assert!(!text.contains(&english), "{text}");
                }
                text
            });
        }
    }

    #[test]
    fn scan_and_journal_errors_preserve_paths_and_system_details() {
        for error in [
            ExpandError::UnknownVariable("APP".into()),
            ExpandError::NotAbsolute("cache".into()),
            ExpandError::UnsafeComponent("..".into()),
        ] {
            let problem = ScanProblem::Unresolved {
                template: "%APP%".parse().unwrap(),
                error,
            };
            assert_translated(|| scan(&problem));
        }
        for problem in [
            ScanProblem::Unreadable("cache".into()),
            ScanProblem::Protected("cache".into()),
            ScanProblem::Undeletable("cache".into()),
            ScanProblem::Unpruned("cache".into()),
        ] {
            assert_translated(|| scan(&problem));
        }
        assert_translated(|| journal(&JournalError::NoLocalData));
        let error = JournalError::Unwritable {
            path: "cache".into(),
            source: std::io::Error::other("E42"),
        };
        assert_translated(|| {
            let text = journal(&error);
            assert!(text.contains("cache") && text.contains("E42"));
            text
        });
    }

    #[test]
    fn update_errors_translate_at_display_time() {
        for error in [
            CheckFailure::Unpublished,
            CheckFailure::NoAnswer,
            CheckFailure::Remote(FetchError::Timeout.into()),
            CheckFailure::Remote(FetchError::TooLarge(99).into()),
            CheckFailure::Remote(FetchError::Refused(403).into()),
            CheckFailure::Remote(FetchError::Unreachable("E42".into()).into()),
        ] {
            assert_translated(|| error.to_string());
        }
        for refusal in [
            Refusal::NotText,
            Refusal::NoEdition,
            Refusal::LateEdition(128),
            Refusal::Duplicate("App".into()),
            Refusal::NotNewer {
                found: Edition::EARLIEST,
                held: "260101".parse().unwrap(),
            },
            Refusal::TooFew { found: 1, held: 3 },
            Refusal::NoRules,
            Refusal::AnotherBase {
                found: Base::Winapp2,
                asked: Base::Winapp3,
            },
        ] {
            let failure = Failure::from(refusal);
            assert_eq!(update(&failure), failure.to_string());
            assert_translated(|| update(&failure));
        }
    }
}
