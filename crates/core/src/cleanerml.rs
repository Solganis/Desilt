//! Rules written in `CleanerML`, the format of `BleachBit`: the part of it that deletes files.

use std::collections::HashSet;

use roxmltree::{Document, Node, ParsingOptions};

use crate::platform::{HOST, Platform};
use crate::rule::{
    Detection, FileMask, FileTarget, Origin, PathTemplate, Recursion, Rule, RuleFormat, ValueError,
};
use crate::wildcard::{Syntax, Wildcard};

mod paths;

/// More paths than this from one action, through variables of several values, are refused.
const MOST_PATHS: usize = 64;
/// More targets than this in one rule are refused, action by action.
const MOST_TARGETS: usize = 1024;
/// A cleaner is a few kilobytes. A file past this is not read as one.
const LARGEST: usize = 4 * 1024 * 1024;
const MOST_NODES: u32 = 100_000;

/// The rules of a `CleanerML` file and what of the file was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub rules: Vec<Rule>,
    pub left_out: Vec<LeftOut>,
}

/// A part of the file no rule was made of, with the line it begins at and what it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("line {line} [{part}]: {why}")]
pub struct LeftOut {
    pub line: u32,
    pub part: String,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Why {
    #[error("the file is larger than {LARGEST} bytes")]
    TooLarge,
    #[error("the file is not XML: {0}")]
    NotXml(String),
    #[error("the file does not open with a `cleaner`")]
    NotACleaner,
    #[error("the cleaner does not support this operating system")]
    WrongPlatform,
    #[error("more than one rule is named `{0}`")]
    Duplicate(String),
    #[error("the built-in variable `{0}` cannot be redefined")]
    Reserved(String),
    #[error("the glob variable `{0}` must occupy a whole path component")]
    GlobComponent(String),
    #[error("a Windows path component ends with whitespace")]
    WindowsWhitespace,
    #[error("the command `{0}` is not one this program carries out, only `delete` is")]
    Command(String),
    #[error("the search `{0}` is not one this program carries out")]
    Search(String),
    #[error("the action narrows what it deletes with `{0}`, which this program cannot follow")]
    Filter(String),
    #[error("unsupported CleanerML path `{0}` (use a specific folder under home or XDG)")]
    UnsupportedPath(String),
    #[error("the action has no path")]
    NoPath,
    #[error("a variable of the path `{0}` is not closed with `$$`")]
    Unclosed(String),
    #[error("the variable `{0}` is not defined for this operating system")]
    Variable(String),
    #[error("the variables of the path stand for more than {MOST_PATHS} paths")]
    TooManyPaths,
    #[error("the rule would have more than {MOST_TARGETS} targets")]
    TooManyTargets,
    #[error("the path `{0}` names no file in a directory")]
    NoDirectory(String),
    #[error("the path `{0}` ends as a directory does where a file is asked for")]
    NoFile(String),
    #[error("a single file is asked for by a name with a wildcard, `{0}`")]
    WildcardInAFile(String),
    #[error("the pattern `{0}` has a set of characters in brackets")]
    Brackets(String),
    #[error("the path `{path}` cannot be used: {problem}")]
    Path { path: String, problem: ValueError },
    #[error("none of its actions is one this program carries out")]
    NothingToDo,
}

impl Why {
    /// Whether it is the file as a whole that gave no rule, not a part of it.
    #[must_use]
    pub fn is_of_the_file(&self) -> bool {
        let of_the_file = [Self::TooLarge, Self::NotACleaner, Self::WrongPlatform];
        matches!(self, Self::NotXml(_) | Self::Duplicate(_)) || of_the_file.contains(self)
    }
}

/// Reject the entire variable if one of its applicable values cannot be resolved.
struct Variable<'a> {
    name: &'a str,
    values: Option<Vec<&'a str>>,
    glob: bool,
}

/// Reads one cleaner. An option becomes a rule named after the cleaner and the option, with
/// the actions of it that delete files. An action that cannot be followed whole is left out.
#[must_use]
pub fn parse(source: &str) -> Read {
    parse_for(source, HOST)
}

fn parse_for(source: &str, platform: Platform) -> Read {
    let mut read = Read {
        rules: Vec::new(),
        left_out: Vec::new(),
    };
    let of_the_file = |line: u32, why: Why| {
        let part = "file".to_owned();
        LeftOut { line, part, why }
    };
    if source.len() > LARGEST {
        read.left_out.push(of_the_file(1, Why::TooLarge));
        return read;
    }
    let bounded = ParsingOptions {
        nodes_limit: MOST_NODES,
        ..ParsingOptions::default()
    };
    let document = match Document::parse_with_options(source, bounded) {
        Ok(document) => document,
        Err(error) => {
            let why = Why::NotXml(error.to_string());
            read.left_out.push(of_the_file(error.pos().row, why));
            return read;
        }
    };
    let cleaner = document.root_element();
    let label = text_of(cleaner, "label", platform).or(cleaner.attribute("id"));
    let label = label.unwrap_or("cleaner").to_owned();
    let refusal = if cleaner.tag_name().name() != "cleaner" {
        Some(Why::NotACleaner)
    } else if !applies_to(cleaner, platform) {
        Some(Why::WrongPlatform)
    } else {
        None
    };
    if let Some(why) = refusal {
        read.left_out
            .push(left_out(&document, cleaner, &label, why));
        return read;
    }
    let variables: Vec<Variable<'_>> = children(cleaner, "var", platform)
        .map(|node| variable(node, platform))
        .collect();
    let running = running_notice(cleaner, &label, platform);
    let mut names = HashSet::new();
    for option in children(cleaner, "option", platform) {
        let of_option = text_of(option, "label", platform).or(option.attribute("id"));
        let name = format!("{label} {}", of_option.unwrap_or("option"));
        let mut rule = Rule::new(name.trim());
        let mut actions = children(option, "action", platform).peekable();
        if actions.peek().is_none() && option.children().any(|child| child.has_tag_name("action")) {
            continue;
        }
        if !names.insert(rule.name.to_ascii_lowercase()) {
            let why = Why::Duplicate(rule.name);
            return Read {
                rules: Vec::new(),
                left_out: vec![left_out(&document, option, &label, why)],
            };
        }
        for action in actions {
            let room = MOST_TARGETS - rule.file_targets.len();
            let found = targets(action, &variables, platform);
            let found = found.and_then(|found| {
                let fits = found.len() <= room;
                fits.then_some(found).ok_or(Why::TooManyTargets)
            });
            match found {
                Ok(mut found) => rule.file_targets.append(&mut found),
                Err(why) => read
                    .left_out
                    .push(left_out(&document, action, &rule.name, why)),
            }
        }
        if rule.file_targets.is_empty() {
            let why = Why::NothingToDo;
            read.left_out
                .push(left_out(&document, option, &rule.name, why));
            continue;
        }
        rule.origin = Origin::Own;
        rule.format = RuleFormat::CleanerMl;
        rule.warning = warning(option, running.as_deref(), platform);
        rule.detections = detections(&rule.file_targets);
        read.rules.push(rule);
    }
    if read.rules.is_empty() && read.left_out.is_empty() {
        read.left_out
            .push(left_out(&document, cleaner, &label, Why::NothingToDo));
    }
    read
}

fn left_out(document: &Document<'_>, node: Node<'_, '_>, part: &str, why: Why) -> LeftOut {
    let line = document.text_pos_at(node.range().start).row;
    let part = part.to_owned();
    LeftOut { line, part, why }
}

fn children<'a, 'input>(
    node: Node<'a, 'input>,
    name: &'static str,
    platform: Platform,
) -> impl Iterator<Item = Node<'a, 'input>> {
    let named = node
        .children()
        .filter(move |child| child.has_tag_name(name));
    named.filter(move |child| applies_to(*child, platform))
}

fn text_of<'a>(node: Node<'a, '_>, name: &'static str, platform: Platform) -> Option<&'a str> {
    let text = children(node, name, platform).next()?.text()?.trim();
    Some(text).filter(|text| !text.is_empty())
}

/// `os` names systems, each with or without a `!` before it. Without it everything is meant.
fn applies_to(node: Node<'_, '_>, platform: Platform) -> bool {
    let Some(systems) = node.attribute("os").filter(|value| !value.is_empty()) else {
        return true;
    };
    let matches = |system: &str| {
        let is = |name| system.trim().eq_ignore_ascii_case(name);
        match platform {
            Platform::Windows => is("windows"),
            Platform::Linux => is("linux") || is("unix"),
            Platform::Mac => is("darwin") || is("macos") || is("bsd") || is("unix"),
        }
    };
    let mut positive = None;
    for system in systems.split(',').map(str::trim) {
        if let Some(excluded) = system.strip_prefix('!') {
            if matches(excluded) {
                return false;
            }
        } else {
            positive = Some(positive.unwrap_or(false) || matches(system));
        }
    }
    positive.unwrap_or(true)
}

fn variable<'a>(node: Node<'a, '_>, platform: Platform) -> Variable<'a> {
    let name = node.attribute("name").unwrap_or_default();
    let mut glob = false;
    let values = children(node, "value", platform).map(|value| {
        let is_plain = value.attributes().all(|attribute| {
            attribute.namespace().is_none()
                && match attribute.name() {
                    "os" => true,
                    "search" => attribute.value() == "glob",
                    _ => false,
                }
        }) && value.children().count() == 1;
        let expands = value.attribute("search") == Some("glob");
        glob |= expands;
        value.text().filter(|text| {
            is_plain && !text.trim().is_empty() && (expands || !Wildcard::is_pattern(text))
        })
    });
    let values = values.collect();
    Variable { name, values, glob }
}

fn running_notice(cleaner: Node<'_, '_>, label: &str, platform: Platform) -> Option<String> {
    let mut programs = Vec::new();
    let mut other_guards = false;
    for guard in children(cleaner, "running", platform) {
        let executable = guard
            .text()
            .map(str::trim)
            .filter(|name| guard.attribute("type") == Some("exe") && !name.is_empty());
        if let Some(name) = executable {
            if !programs.contains(&name) {
                programs.push(name);
            }
        } else {
            other_guards = true;
        }
    }
    let subject = match (programs.is_empty(), other_guards) {
        (true, false) => return None,
        (true, true) => label.to_owned(),
        (false, false) => programs.join(", "),
        (false, true) => format!(
            "{label} and related processes including {}",
            programs.join(", ")
        ),
    };
    Some(format!(
        "Close {subject} before cleaning (running status not verified)"
    ))
}

fn warning(option: Node<'_, '_>, running: Option<&str>, platform: Platform) -> Option<String> {
    let said = text_of(option, "warning", platform);
    match (said, running) {
        (Some(note), Some(close)) => Some(format!("{note}\n{close}")),
        _ => said.or(running).map(str::to_owned),
    }
}

/// A rule applies where one of the directories it cleans is there.
fn detections(targets: &[FileTarget]) -> Vec<Detection> {
    let mut seen = HashSet::new();
    let directories = targets.iter().map(|target| &target.directory);
    let once = directories.filter(|directory| seen.insert(*directory));
    once.map(|directory| Detection::Path(directory.clone()))
        .collect()
}

fn targets(
    action: Node<'_, '_>,
    variables: &[Variable<'_>],
    platform: Platform,
) -> Result<Vec<FileTarget>, Why> {
    let command = action.attribute("command").unwrap_or_default();
    if command != "delete" {
        return Err(Why::Command(command.to_owned()));
    }
    if let Some(child) = action.children().find(Node::is_element) {
        return Err(Why::Filter(child.tag_name().name().into()));
    }
    for attribute in action.attributes() {
        if attribute.namespace().is_some()
            || !matches!(
                attribute.name(),
                "command" | "search" | "path" | "type" | "os"
            )
        {
            return Err(Why::Filter(attribute.name().to_owned()));
        }
    }
    let kind = action.attribute("type");
    if kind.is_some_and(|kind| kind != "f") {
        return Err(Why::Filter("type".into()));
    }
    let search = action.attribute("search").unwrap_or_default();
    let path = action.attribute("path").ok_or(Why::NoPath)?;
    // A glob variable can enumerate profiles, but a file action still needs a literal filename.
    if search == "file" && Wildcard::is_pattern(path) {
        return Err(Why::WildcardInAFile(path.to_owned()));
    }
    let paths = spelled_out(path, variables, platform)?;
    let only_files = kind.is_some();
    let targets = paths.iter().map(|path| {
        let spelled = paths::translate(path, platform)?;
        if platform == Platform::Windows {
            // All Windows variable spellings now use the same percent-delimited name.
            for name in spelled.split('%').skip(1).step_by(2) {
                if let Some(conflict) = variables.iter().find(|var| {
                    windows_builtin(var.name).is_some() && name.eq_ignore_ascii_case(var.name)
                }) {
                    return Err(Why::Reserved(conflict.name.into()));
                }
            }
        }
        target(search, &spelled, only_files, platform)
    });
    targets.collect()
}

/// `only_files` is what `type="f"` asks for: of a `walk.top` the directory itself then stays.
fn target(
    search: &str,
    path: &str,
    only_files: bool,
    platform: Platform,
) -> Result<FileTarget, Why> {
    let separator = if platform == Platform::Windows {
        '\\'
    } else {
        '/'
    };
    let unusable = |problem| Why::Path {
        path: path.to_owned(),
        problem,
    };
    let (directory, mask, recursion) = match search {
        "file" | "glob" => {
            if path.ends_with(separator) {
                return Err(Why::NoFile(path.to_owned()));
            }
            let named = path.rsplit_once(separator);
            let (directory, name) = named.ok_or_else(|| Why::NoDirectory(path.to_owned()))?;
            if search == "file" && Wildcard::is_pattern(name) {
                return Err(Why::WildcardInAFile(path.to_owned()));
            }
            (directory, name, Recursion::Flat)
        }
        "walk.top" if !only_files => (path, "*", Recursion::RemoveSelf),
        "walk.files" | "walk.all" | "walk.top" => (path, "*", Recursion::Recurse),
        other => return Err(Why::Search(other.to_owned())),
    };
    if path.contains(['[', ']']) {
        return Err(Why::Brackets(path.to_owned()));
    }
    let directory = directory.trim_end_matches(separator);
    // A drive without the separator after it would be the directory the drive is at.
    let is_a_drive =
        platform == Platform::Windows && directory.len() == 2 && directory.ends_with(':');
    let root = if is_a_drive { "\\" } else { "" };
    let mut directory: PathTemplate = format!("{directory}{root}").parse().map_err(unusable)?;
    directory.syntax = Syntax::Glob;
    let mut mask: FileMask = mask.parse().map_err(unusable)?;
    if search == "glob" {
        mask.syntax = Syntax::Glob;
    }
    Ok(FileTarget {
        directory,
        masks: vec![mask],
        recursion,
    })
}

/// The path with each `$$name$$` taken for each of its values, then in the spelling of the rules.
fn spelled_out(
    path: &str,
    variables: &[Variable<'_>],
    platform: Platform,
) -> Result<Vec<String>, Why> {
    let mut paths = vec![String::new()];
    let mut rest = path;
    while let Some((literal, reference)) = rest.split_once("$$") {
        let (name, tail) = reference
            .split_once("$$")
            .ok_or_else(|| Why::Unclosed(path.into()))?;
        let starts = (rest == path && literal.is_empty()) || literal.ends_with(['/', '\\']);
        let ends = tail.is_empty() || tail.starts_with(['/', '\\']);
        let values = values_of(name, variables, platform, starts && ends)?;
        if paths.len().saturating_mul(values.len()) > MOST_PATHS {
            return Err(Why::TooManyPaths);
        }
        paths = paths
            .iter()
            .flat_map(|prefix| {
                values
                    .iter()
                    .map(move |value| format!("{prefix}{literal}{value}"))
            })
            .collect();
        rest = tail;
    }
    for expanded in &mut paths {
        expanded.push_str(rest);
    }
    Ok(paths)
}

fn windows_builtin(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "ProgramFiles" => Some(&["%ProgramFiles%"]),
        "CommonProgramFiles" => Some(&["%CommonProgramFiles%"]),
        _ => None,
    }
}

fn values_of<'a>(
    name: &str,
    variables: &'a [Variable<'_>],
    platform: Platform,
    whole_component: bool,
) -> Result<&'a [&'a str], Why> {
    if platform == Platform::Windows
        && let Some(values) = windows_builtin(name)
    {
        return Ok(values);
    }
    let variable = variables
        .iter()
        .find(|var| var.name == name)
        .ok_or_else(|| Why::Variable(name.into()))?;
    // A wildcard denotes a set of paths. Joining it to a name would change that set.
    if variable.glob && !whole_component {
        return Err(Why::GlobComponent(name.into()));
    }
    variable
        .values
        .as_deref()
        .filter(|values| !values.is_empty())
        .ok_or_else(|| Why::Variable(name.into()))
}

#[cfg(test)]
mod checks;
