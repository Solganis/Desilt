//! What a scan found: the rules with a tick each, which of them are shown and in what order.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use crate::text::format_size;
use desilt_core::base::Trust;
use desilt_core::class::Class;
use desilt_core::reviewed::{self, Scope};
use desilt_core::rule::{Origin, Rule};
use desilt_core::scan::{RuleScan, ScanProblem, Totals};
use eframe::egui;

use crate::files::Chosen;
use crate::locale::{message, tr};
use crate::settings::{Preferences, Profile};
use crate::text::counted;
use crate::widgets::Ticked;
use selection::SelectionSource;

mod protected;
mod selection;
mod table;
#[cfg(test)]
pub mod testing;
mod view;

pub use protected::Protected;
pub use view::Asked;

/// What the table of rules is ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// The largest first.
    Size,
    /// From A to Z.
    Name,
    /// The one with the most files first.
    Files,
}

/// Which rules the table shows, the search aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Of(Class),
    Developer,
    /// The rules that had a tick when the table was last arranged, so an untick keeps its row.
    Ticked,
}

/// What a note on a rule is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    /// The warning the rule itself gives.
    Caution,
    /// Of the rule base the rule comes from, or something the scan could not do.
    Info,
    /// Something the rule asks for and the program keeps.
    Shield,
}

#[derive(Debug)]
pub struct Scanned {
    /// Where the rule stands among the rules the scan ran over.
    place: usize,
    name: String,
    class: Class,
    origin: Origin,
    scope: Scope,
    warning: Option<String>,
    developer: bool,
    scan: Arc<RuleScan>,
    picked: Option<Arc<RuleScan>>,
    skipped: usize,
    pub(super) application: String,
    is_ticked: bool,
    selection_source: SelectionSource,
    /// A junk rule of a rule base that is not as it was looked through, so it lost its tick.
    is_held_back: bool,
    notes: Vec<(Sign, String)>,
    protected: usize,
}

impl Scanned {
    /// Only a rule whose name calls it junk and whose rule base was looked through starts with
    /// its tick. An own rule can stand in for such a one with other targets, so it waits for
    /// the user's tick.
    pub fn of(place: usize, rule: &Rule, mut scan: RuleScan) -> Self {
        let class = Class::of(rule);
        let scope = reviewed::scope(rule);
        if scope == Scope::BrowserCache {
            scan.keep_directories();
        }
        Self {
            place,
            name: rule.name.clone(),
            class,
            origin: rule.origin,
            scope,
            warning: rule.warning.clone(),
            developer: rule.is_developer(),
            notes: notes_on(rule.origin, scope, crate::application::warning(rule), &scan),
            protected: protected::paths(&scan).len(),
            picked: None,
            skipped: 0,
            application: crate::application::name(&rule.name).to_owned(),
            scan: Arc::new(scan),
            is_ticked: class == Class::Junk
                && !rule.is_developer()
                && is_looked_through(rule.origin),
            selection_source: SelectionSource::Profile(Profile::default()),
            is_held_back: false,
        }
    }

    /// A rule that would start with its tick loses it when it is not `as_reviewed`.
    pub fn looked_through(mut self, as_reviewed: bool) -> Self {
        self.is_held_back = self.is_ticked && !as_reviewed;
        self.is_ticked &= as_reviewed;
        self
    }

    pub fn with_profile(mut self, profile: Profile) -> Self {
        self.selection_source = SelectionSource::Profile(profile);
        self.is_ticked &= match profile {
            Profile::Reviewed => true,
            Profile::Manual => false,
            Profile::Caches => self.has_cache_name(),
        };
        if self.is_ticked {
            match self.scope {
                Scope::Ordinary => {}
                Scope::Explicit => self.is_ticked = false,
                Scope::BrowserCache => {
                    let directories = self.scan.directories();
                    let caches: Vec<_> = directories
                        .iter()
                        .filter(|dir| reviewed::browser_cache(dir.path()))
                        .collect();
                    self.is_ticked = !caches.is_empty();
                    if self.is_ticked && caches.len() != directories.len() {
                        self.picked = Some(Arc::new(RuleScan::new(
                            caches.into_iter().cloned().collect(),
                            Vec::new(),
                        )));
                    }
                }
            }
        }
        self
    }

    fn warning(&self) -> Option<&str> {
        crate::application::translated_warning(self.origin, self.warning.as_deref())
    }

    fn consent_label(&self) -> String {
        self.warning().map_or_else(
            || self.name.clone(),
            |warning| format!("{} · {warning}", self.name),
        )
    }

    fn needs_review(&self, selected: &RuleScan) -> bool {
        if self.class == Class::Personal || self.developer {
            return false;
        }
        self.is_held_back
            || match self.scope {
                Scope::Ordinary => false,
                Scope::Explicit => true,
                Scope::BrowserCache => selected
                    .directories()
                    .iter()
                    .any(|dir| !reviewed::browser_cache(dir.path())),
            }
    }

    fn selection(&self) -> &Arc<RuleScan> {
        self.picked.as_ref().unwrap_or(&self.scan)
    }

    pub fn bytes(&self) -> u64 {
        self.scan.bytes()
    }

    fn has(&self, sign: Sign) -> bool {
        match sign {
            Sign::Shield => self.protected != 0,
            _ => self.notes.iter().any(|(of_note, _)| *of_note == sign),
        }
    }
}

fn is_looked_through(origin: Origin) -> bool {
    matches!(origin, Origin::Base(base) if base.trust() == Trust::Reviewed)
}

/// What every rule of a base its authors call dangerous is told with.
fn unreviewed(origin: Origin) -> Option<(Sign, String)> {
    let Origin::Base(base) = origin else {
        return None;
    };
    let what = "The authors of {} call these rules dangerous, so check what this rule deletes \
                before selecting it";
    (base.trust() == Trust::Dangerous).then(|| (Sign::Info, message(what, &[&base.name()])))
}

/// Rule warnings and scan errors remain visible alongside the protected item count.
fn notes_on(
    origin: Origin,
    scope: Scope,
    warning: Option<&str>,
    scan: &RuleScan,
) -> Vec<(Sign, String)> {
    let from = match origin {
        Origin::Base(base) => tr(base.name()),
        Origin::Own | Origin::OwnOverBase => tr("your own rules"),
        Origin::BuiltIn => "Desilt",
    };
    let warning = warning
        .into_iter()
        .map(|warning| (Sign::Caution, message("From {}: {}", &[&from, &warning])));
    let (mut unread, mut problems_of_the_scan) = (Vec::new(), Vec::new());
    for problem in &scan.problems {
        match problem {
            ScanProblem::Unreadable(path) => unread.push(path.display().to_string()),
            ScanProblem::Protected(_) => {}
            other => {
                problems_of_the_scan.push((Sign::Info, crate::locale::diagnostics::scan(other)));
            }
        }
    }
    let unread = (!unread.is_empty()).then(|| {
        let folders = counted(unread.len(), "folder");
        let text = message("{} could not be read: {}", &[&folders, &unread.join(", ")]);
        (Sign::Info, text)
    });
    let mixed = (scope == Scope::BrowserCache).then(|| {
        (
            Sign::Caution,
            tr("Only ordinary caches are eligible for automatic selection").to_owned(),
        )
    });
    let notes = warning.chain(mixed).chain(unreviewed(origin)).chain(unread);
    notes.chain(problems_of_the_scan).collect()
}

pub fn label_of(class: Class) -> &'static str {
    crate::locale::tr(match class {
        Class::Junk => "Junk",
        Class::Personal => "Personal",
        Class::Unsorted => "Unsorted",
    })
}

/// What a clean run would delete, as the dialog that asks before it tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Where the ticked rules stand among the rules the scan ran over.
    pub places: Vec<usize>,
    /// What the scan listed for each ticked rule, in the order of `places`.
    pub listed: Vec<Arc<RuleScan>>,
    /// A file that several rules list counts once, here and in each class.
    pub files: usize,
    /// The classes with a ticked rule, each with the number of its ticked rules.
    pub classes: Vec<(Class, usize, Totals)>,
    /// Each ticked rule with the size of what it lists, largest first.
    pub rules: Vec<(String, u64)>,
    /// Personal rule names and their individual warnings, in selection order.
    pub personal: Vec<(String, Option<String>)>,
    /// The ticked rules of a rule base nobody looked through.
    pub unreviewed: Vec<String>,
    pub restricted: Vec<String>,
    pub developer: Vec<String>,
}

#[derive(Debug)]
pub struct Found {
    scanned: Vec<Scanned>,
    pub action: Option<crate::files::Action>,
    grouped: bool,
    omitted: BTreeMap<PathBuf, BTreeSet<String>>,
    unexamined: String,
    filter: Filter,
    sort: Sort,
    query: String,
    /// The rules the table shows, in its order, by their places in `scanned`.
    visible: Vec<usize>,
    /// How many rules of the class and the search found nothing, shown or not.
    empty: usize,
    is_showing_empty: bool,
    /// How many rules each class has, in the order of `Class::ALL`.
    counts: [usize; 3],
    /// An enabled base with no matches still has a filter.
    developer_count: Option<usize>,
    /// A file that several rules list counts once, in both.
    whole: Totals,
    ticked: Totals,
    ticked_rules: usize,
    chosen: Option<Chosen>,
    /// In a narrow window the files of the chosen rule stand in place of the rules.
    is_showing_files: bool,
    /// The row under the pointer in the frame before.
    hovered: Option<usize>,
}

impl Found {
    pub fn new(scanned: Vec<Scanned>, unexamined: &[PathBuf]) -> Self {
        let whole = Totals::of(scanned.iter().map(|rule| &*rule.scan));
        let mut found = Self {
            action: None,
            grouped: false,
            omitted: BTreeMap::new(),
            unexamined: unexamined
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", "),
            filter: Filter::All,
            sort: Sort::Size,
            query: String::new(),
            visible: Vec::new(),
            empty: 0,
            is_showing_empty: false,
            counts: [0; 3],
            developer_count: None,
            whole,
            ticked: Totals::default(),
            ticked_rules: 0,
            chosen: None,
            is_showing_files: false,
            hovered: None,
            scanned,
        };
        found.count_rules();
        found.arrange();
        found.count_ticked();
        found
    }

    pub fn configure(&mut self, grouped: bool, rules: &[Rule]) {
        if rules.iter().any(Rule::is_developer) {
            self.developer_count.get_or_insert(0);
        }
        self.group(grouped);
    }

    pub fn group(&mut self, grouped: bool) {
        if self.grouped != grouped {
            self.grouped = grouped;
            self.arrange();
        }
    }

    pub fn rules(&self) -> usize {
        self.scanned.len()
    }

    pub fn files(&self) -> usize {
        self.whole.files
    }

    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    pub fn note(&self) -> Option<String> {
        (!self.unexamined.is_empty()).then(|| {
            message(
                "{} could not be examined, so every recursive target was skipped",
                &[&self.unexamined],
            )
        })
    }

    pub fn translate_notes(&mut self) {
        for row in &mut self.scanned {
            row.notes = notes_on(row.origin, row.scope, row.warning(), &row.scan);
        }
    }

    pub fn is_showing_files(&self) -> bool {
        self.is_showing_files
    }

    /// A wide window shows the files beside the rules, so a narrower one opens on the rules.
    pub fn show_files_beside_rules(&mut self) {
        self.is_showing_files = false;
    }

    pub fn ticked_label(&self) -> String {
        message("{} selected", &[&format_size(self.ticked.bytes)])
    }

    pub fn clean_label(&self) -> String {
        message("Clean {}", &[&format_size(self.ticked.bytes)])
    }

    /// Selects all visible rules or deselects them if all are already selected.
    pub fn tick_all_shown(&mut self) {
        self.tick(true, &[]);
    }

    pub fn has_files_to_clean(&self) -> bool {
        self.ticked.files > 0
    }

    pub fn plan(&self) -> Plan {
        let ticked = || self.scanned.iter().filter(|rule| rule.is_ticked);
        let listed: Vec<_> =
            ticked()
                .map(|rule| {
                    let selection = rule.selection();
                    if rule.skipped == 0 {
                        Arc::clone(selection)
                    } else {
                        Arc::new(selection.subset(|file| {
                            !Self::skipped(&self.omitted, file.directory, file.name)
                        }))
                    }
                })
                .collect();
        let by_class = ticked()
            .zip(&listed)
            .map(|(rule, scan)| (rule.class, scan.as_ref()));
        let (whole, of_classes) = Totals::by_class(by_class);
        let classes = Class::ALL.into_iter().zip(of_classes);
        let classes = classes.filter_map(|(class, totals)| {
            let rules = ticked().filter(|rule| rule.class == class).count();
            (rules > 0).then_some((class, rules, totals))
        });
        let personal = ticked().filter(|rule| rule.class == Class::Personal);
        let unreviewed = ticked().filter(|rule| unreviewed(rule.origin).is_some());
        let restricted = ticked()
            .zip(&listed)
            .filter(|(rule, selected)| rule.needs_review(selected))
            .map(|(rule, _)| rule.consent_label())
            .collect();
        let developer = ticked()
            .filter(|rule| rule.developer)
            .map(Scanned::consent_label);
        let mut rules: Vec<(String, u64)> = ticked()
            .zip(&listed)
            .map(|(rule, scan)| (rule.name.clone(), scan.bytes()))
            .collect();
        rules.sort_by_key(|(_, bytes)| Reverse(*bytes));
        Plan {
            places: ticked().map(|rule| rule.place).collect(),
            listed,
            files: whole.files,
            classes: classes.collect(),
            rules,
            personal: personal
                .map(|rule| (rule.name.clone(), rule.warning().map(str::to_owned)))
                .collect(),
            unreviewed: unreviewed.map(|rule| rule.name.clone()).collect(),
            restricted,
            developer: developer.collect(),
        }
    }

    pub fn summary(&self) -> String {
        message(
            "{} in {} · Found {}, {} in {}",
            &[
                &counted(self.ticked.files, "file"),
                &counted(self.ticked_rules, "rule"),
                &counted(self.whole.files, "file"),
                &format_size(self.whole.bytes),
                &counted(self.scanned.len(), "rule"),
            ],
        )
    }

    pub fn poll(&mut self) {
        if let Some(chosen) = &mut self.chosen {
            chosen.poll();
        }
    }

    pub fn choose(&mut self, rule: usize, context: &egui::Context) {
        let scan = self.scanned.get(rule).map(|rule| Arc::clone(&rule.scan));
        self.chosen = scan.map(|scan| Chosen::new(rule, scan, context.clone()));
        self.is_showing_files = self.chosen.is_some();
    }

    pub fn choose_the_one_with_most_files(&mut self, context: &egui::Context) {
        let rules = self.scanned.iter().enumerate();
        let largest = rules.max_by_key(|(_, rule)| rule.scan.len());
        if let Some((rule, _)) = largest {
            self.choose(rule, context);
        }
    }

    /// Chooses a rule whose files stay unordered until the sender is used or dropped.
    #[cfg(test)]
    pub fn choose_and_hold(
        &mut self,
        rule: usize,
        context: egui::Context,
    ) -> std::sync::mpsc::Sender<()> {
        let (release, released) = std::sync::mpsc::channel();
        let scan = Arc::clone(&self.scanned[rule].scan);
        let sorted = Arc::clone(&scan);
        let order = move || {
            released.recv().ok();
            sorted.largest_first()
        };
        self.chosen = Some(Chosen::ordered_by(rule, scan, context, order));
        release
    }

    /// Chooses a rule whose ordering worker dies.
    #[cfg(test)]
    pub fn choose_and_die(&mut self, rule: usize) {
        let scan = Arc::clone(&self.scanned[rule].scan);
        let dying = || panic!("the worker of this test dies on purpose");
        let context = egui::Context::default();
        self.chosen = Some(Chosen::ordered_by(rule, scan, context, dying));
    }

    /// Finds anew which rules the table shows. Rules that sort alike stand largest first, rules
    /// that found nothing last.
    fn arrange(&mut self) {
        let query = self.query.to_lowercase();
        let scanned = &self.scanned;
        let is_shown = |rule: &Scanned| {
            let is_chosen = match self.filter {
                Filter::All => true,
                Filter::Of(class) => rule.class == class,
                Filter::Developer => rule.developer,
                Filter::Ticked => rule.is_ticked,
            };
            is_chosen && (query.is_empty() || rule.name.to_lowercase().contains(&query))
        };
        let places = 0..scanned.len();
        let mut visible: Vec<usize> = places.filter(|&rule| is_shown(&scanned[rule])).collect();
        match self.sort {
            Sort::Size => visible.sort_by_key(|&rule| Reverse(scanned[rule].bytes())),
            Sort::Name => visible.sort_by_cached_key(|&rule| {
                let rule = &scanned[rule];
                (rule.name.to_lowercase(), Reverse(rule.bytes()))
            }),
            Sort::Files => visible.sort_by_key(|&rule| {
                let rule = &scanned[rule];
                (Reverse(rule.scan.len()), Reverse(rule.bytes()))
            }),
        }
        if self.grouped {
            visible.sort_by_key(|&rule| &scanned[rule].application);
        }
        visible.sort_by_key(|&rule| scanned[rule].scan.is_empty());
        self.empty = visible
            .iter()
            .filter(|&&rule| scanned[rule].scan.is_empty())
            .count();
        if !self.is_showing_empty {
            visible.truncate(visible.len() - self.empty);
        }
        self.visible = visible;
    }

    fn show_or_hide_empty(&mut self) {
        self.is_showing_empty = !self.is_showing_empty;
        self.arrange();
    }

    fn skipped(
        omitted: &BTreeMap<PathBuf, BTreeSet<String>>,
        directory: &Path,
        name: &str,
    ) -> bool {
        omitted
            .get(directory)
            .is_some_and(|names| names.contains(name))
    }

    fn selected(
        omitted: &BTreeMap<PathBuf, BTreeSet<String>>,
        rule: &Scanned,
        file: desilt_core::scan::FoundFile<'_>,
    ) -> bool {
        rule.is_ticked
            && !Self::skipped(omitted, file.directory, file.name)
            && rule
                .picked
                .as_ref()
                .is_none_or(|scan| scan.size_of(file.directory, file.name).is_some())
    }

    fn count_ticked(&mut self) {
        let mut deductions = BTreeMap::new();
        for rule in &mut self.scanned {
            rule.skipped = 0;
            if !rule.is_ticked {
                continue;
            }
            for (directory, names) in &self.omitted {
                for name in names {
                    if rule.selection().size_of(directory, name).is_some() {
                        rule.skipped += 1;
                    }
                }
            }
            if rule.skipped > 0 {
                rule.selection_source = SelectionSource::User;
            }
            if rule.skipped > 0 && rule.skipped == rule.selection().len() {
                rule.is_ticked = false;
                rule.picked = None;
                continue;
            }
            if rule.skipped > 0 {
                for (directory, names) in &self.omitted {
                    for name in names {
                        if let Some(size) = rule.selection().size_of(directory, name) {
                            deductions.entry((directory, name)).or_insert(size);
                        }
                    }
                }
            }
        }
        let ticked = || self.scanned.iter().filter(|rule| rule.is_ticked);
        self.ticked_rules = ticked().count();
        self.ticked = Totals::of(ticked().map(|rule| rule.selection().as_ref()));
        self.ticked.files -= deductions.len();
        for size in deductions.values() {
            self.ticked.bytes = self.ticked.bytes.saturating_sub(*size);
        }
    }

    fn toggle_file(&mut self, place: usize, path: &std::path::Path) {
        let Some((parent, name)) = path
            .parent()
            .zip(path.file_name().and_then(|name| name.to_str()))
        else {
            return;
        };
        let target = desilt_core::scan::FoundFile {
            directory: parent,
            name,
            size: 0,
        };
        let current = &self.scanned[place];
        let removing = Self::selected(&self.omitted, current, target);
        if removing {
            self.omitted
                .entry(parent.to_owned())
                .or_default()
                .insert(name.to_owned());
        } else {
            if let Some(omitted) = self.omitted.get_mut(parent) {
                omitted.remove(name);
            }
            let rule = &mut self.scanned[place];
            if (!rule.is_ticked || rule.picked.is_some())
                && let Some(selected) = rule.scan.include(rule.picked.as_deref(), parent, name)
            {
                rule.selection_source = SelectionSource::User;
                rule.picked = (selected.len() < rule.scan.len()).then(|| Arc::new(selected));
                rule.is_ticked = true;
            }
        }
        self.count_ticked();
    }

    pub fn apply(
        &mut self,
        action: crate::files::Action,
        preferences: &mut Preferences,
        open: &mut dyn FnMut(PathBuf),
    ) -> bool {
        use crate::files::Action;
        match action {
            Action::Open(folder) => {
                open(folder);
                false
            }
            Action::Toggle(path) => {
                if let Some(chosen) = &self.chosen {
                    self.toggle_file(chosen.rule(), &path);
                }
                false
            }
            Action::Exclude(path) => {
                self.exclude(Some(&path), None);
                preferences.paths.push(path);
                true
            }
            Action::IgnoreRule(name) => {
                self.exclude(None, Some(&name));
                preferences.rules.push(name);
                true
            }
        }
    }

    fn exclude(&mut self, path: Option<&Path>, name: Option<&str>) {
        self.scanned.retain_mut(|rule| {
            if name.is_some_and(|name| name.eq_ignore_ascii_case(&rule.name)) {
                return false;
            }
            if let Some(path) = path {
                let allowed = |file: desilt_core::scan::FoundFile<'_>| {
                    !(file.directory.starts_with(path)
                        || (path.parent() == Some(file.directory)
                            && path.file_name() == Some(file.name.as_ref())))
                };
                rule.scan = Arc::new(rule.scan.subset(allowed));
                if let Some(picked) = &rule.picked {
                    let remaining = picked.subset(allowed);
                    if remaining.len() != picked.len() {
                        rule.selection_source = SelectionSource::User;
                    }
                    rule.is_ticked = !remaining.is_empty();
                    rule.picked = rule.is_ticked.then(|| Arc::new(remaining));
                }
            }
            !rule.scan.is_empty() || !rule.scan.problems.is_empty()
        });
        self.chosen = None;
        self.is_showing_files = false;
        self.hovered = None;
        self.whole = Totals::of(self.scanned.iter().map(|rule| &*rule.scan));
        self.count_rules();
        self.arrange();
        self.count_ticked();
    }

    fn count_rules(&mut self) {
        let scanned = &self.scanned;
        self.counts =
            Class::ALL.map(|class| scanned.iter().filter(|rule| rule.class == class).count());
        let developers = scanned.iter().filter(|rule| rule.developer).count();
        if developers > 0 || self.developer_count.is_some() {
            self.developer_count = Some(developers);
        }
    }

    fn set_rule(&mut self, index: usize, checked: bool) {
        let rule = &mut self.scanned[index];
        if rule.is_ticked != checked || rule.picked.is_some() {
            rule.selection_source = SelectionSource::User;
        }
        rule.is_ticked = checked;
        rule.picked = None;
    }

    fn ticked_of_shown(&self) -> Ticked {
        let shown = self.visible.iter();
        let selectable = shown.filter(|&&index| {
            let rule = &self.scanned[index];
            self.omitted.is_empty()
                || rule.scan.is_empty()
                || rule.scan.files().any(|file| {
                    !self
                        .omitted
                        .get(file.directory)
                        .is_some_and(|names| names.contains(file.name))
                })
        });
        let ticked = selectable
            .clone()
            .filter(|&&index| self.scanned[index].is_ticked)
            .count();
        match ticked {
            0 => Ticked::No,
            all if all == selectable.count() => Ticked::Yes,
            _ => Ticked::Partly,
        }
    }

    /// Answers the presses of one frame, each as the frame showed things: the box over the ticks
    /// ticks every rule shown, or unticks them when all had a tick, and each of `rules` gets the
    /// opposite of the tick it showed, whatever the box over the ticks did.
    fn tick(&mut self, all_shown: bool, rules: &[usize]) {
        let flipped = rules
            .iter()
            .map(|&rule| (rule, !self.scanned[rule].is_ticked));
        let flipped: Vec<(usize, bool)> = flipped.collect();
        if all_shown {
            let tick = self.ticked_of_shown() != Ticked::Yes;
            for index in 0..self.visible.len() {
                self.set_rule(self.visible[index], tick);
            }
        }
        for (rule, is_ticked) in flipped {
            self.set_rule(rule, is_ticked);
        }
        self.count_ticked();
    }
}

#[cfg(test)]
mod tests {
    use desilt_core::rule::PathTemplate;
    use desilt_core::winapp2;

    use super::testing::{found, scan, with_nothing_found};
    use super::*;

    fn names(found: &Found) -> Vec<&str> {
        let shown = found.visible.iter();
        shown
            .map(|&rule| found.scanned[rule].name.as_str())
            .collect()
    }

    #[test]
    fn cleanerml_overrides_still_need_explicit_review_for_every_profile() {
        let source = r#"<cleaner id="Editor"><option id="Caches">
            <action command="delete" search="walk.files" path="~/Editor/Cache"/>
        </option></cleaner>"#;
        let mut rules = vec![Rule::new("Editor Caches")];
        desilt_core::layer::lay_over(&mut rules, desilt_core::cleanerml::parse(source).rules);
        let rule = &rules[0];
        assert_eq!(rule.origin, Origin::OwnOverBase);
        for profile in [Profile::Reviewed, Profile::Caches, Profile::Manual] {
            let listed = scan("Editor/Cache", &[("file", 19)], vec![]);
            let scanned = Scanned::of(0, rule, listed)
                .looked_through(reviewed::holds(rule))
                .with_profile(profile);
            let mut results = Found::new(vec![scanned], &[]);
            assert_eq!(results.plan().files, 0);
            results.tick_all_shown();
            assert_eq!(results.plan().restricted, ["Editor Caches"]);
        }
    }

    #[test]
    fn browser_defaults_and_confirmation_follow_the_files_actually_selected() {
        use desilt_core::scan::FoundDirectory;
        let rules = winapp2::parse(include_str!("../../../rules/Winapp2.ini")).rules;
        for (name, ordinary, protected) in [
            (
                "Google Chrome Caches",
                "User Data/Default/Cache/Cache_Data",
                "User Data/Default/Network",
            ),
            (
                "Microsoft Edge Caches",
                "User Data/Profile 1/Code Cache/js",
                "User Data/Profile 1/IndexedDB/site/Cache",
            ),
            (
                "Mozilla Firefox Caches",
                "Profiles/x.default/cache2/entries",
                "Profiles/x.default/storage/default/https+++example/idb",
            ),
        ] {
            let rule = rules.iter().find(|rule| rule.name == name).unwrap();
            let dirs = [ordinary, protected]
                .map(|path| FoundDirectory::new(Path::new(path), [("file", 19)]).unwrap());
            let scanned = |profile| {
                Scanned::of(0, rule, RuleScan::new(dirs.to_vec(), vec![]))
                    .looked_through(reviewed::holds(rule))
                    .with_profile(profile)
            };
            assert!(!scanned(Profile::Manual).is_ticked);
            let sites = Scanned::of(0, rule, RuleScan::new(vec![dirs[1].clone()], Vec::new()))
                .looked_through(reviewed::holds(rule))
                .with_profile(Profile::Reviewed);
            assert_eq!(
                sites.selection_hint(sites.tick_state()),
                "No ordinary browser caches found"
            );
            for profile in [Profile::Reviewed, Profile::Caches] {
                let mut results = Found::new(vec![scanned(profile)], &[]);
                let plan = results.plan();
                let hint = |results: &Found| {
                    let row = &results.scanned[0];
                    row.selection_hint(row.tick_state())
                };
                assert_eq!(hint(&results), "Partially selected · Only ordinary caches");
                assert_eq!(plan.files, 1, "{name}");
                assert!(plan.listed[0].size_of(dirs[0].path(), "file").is_some());
                assert_eq!(plan.restricted, Vec::<String>::new());
                let target = dirs[1].path().join("file");
                results.toggle_file(0, &target);
                assert_eq!(results.plan().restricted, [name]);
                assert_eq!(hint(&results), "Selected manually");
                results.toggle_file(0, &target);
                assert_eq!(results.plan().restricted, Vec::<String>::new());
                assert_eq!(hint(&results), "Partially selected · Manual changes");
                let mut all = Found::new(vec![scanned(Profile::Manual)], &[]);
                all.tick_all_shown();
                assert_eq!(all.plan().restricted, [name]);
            }
        }
    }

    #[test]
    fn only_junk_starts_ticked_and_a_file_two_rules_list_counts_once() {
        let found = found(&[]);

        assert_eq!(found.ticked_label(), "3.0 KiB selected");
        assert_eq!(
            found.summary(),
            "2 files in 2 rules · Found 9 files, 7.9 KiB in 4 rules"
        );
        assert_eq!((found.rules(), found.files()), (4, 9));
        assert_eq!(found.counts, [2, 1, 1]);
        assert_eq!(found.note(), None);
        assert!(found.chosen().is_none() && !found.is_showing_files());
    }

    #[test]
    fn one_rule_and_one_file_are_not_spoken_of_as_many() {
        let rules = winapp2::parse("[Only Cache *]\nDetectFile=C:\\\nFileKey1=C:\\Cache|*\n").rules;
        let one = scan(r"C:\Cache", &[("a.tmp", 5)], Vec::new());

        let found = Found::new(vec![Scanned::of(0, &rules[0], one)], &[]);

        assert_eq!(
            found.summary(),
            "1 file in 1 rule · Found 1 file, 5 B in 1 rule"
        );
    }

    #[test]
    fn tick_of_a_rule_changes_what_is_counted_as_ticked() {
        let mut found = found(&[]);

        found.tick(false, &[0]);
        found.tick(false, &[1]);

        assert_eq!(found.ticked_label(), "5.8 KiB selected");
        assert!(found.summary().starts_with("2 files in 2 rules · "));
    }

    #[test]
    fn rules_are_ordered_by_size_by_name_or_by_their_number_of_files() {
        let mut found = found(&[]);
        let by_size = names(&found).join(", ");

        found.sort = Sort::Name;
        found.arrange();
        let by_name = names(&found).join(", ");
        found.sort = Sort::Files;
        found.arrange();

        assert_eq!(by_size, "App Cookies, App Caches, App Logs, Tool");
        assert_eq!(by_name, "App Caches, App Cookies, App Logs, Tool");
        assert_eq!(
            names(&found).join(", "),
            "Tool, App Caches, App Cookies, App Logs"
        );
    }

    #[test]
    fn order_by_name_does_not_mind_the_case() {
        let rules = winapp2::parse(
            "[Zeta Cache *]\nDetectFile=C:\\\nFileKey1=C:\\Z|*\n\n\
             [alpha Cache *]\nDetectFile=C:\\\nFileKey1=C:\\A|*\n\n\
             [ALPHA Cache *]\nDetectFile=C:\\\nFileKey1=C:\\B|*\n",
        )
        .rules;
        let scans = [
            scan(r"C:\Z", &[("z.tmp", 9)], Vec::new()),
            scan(r"C:\A", &[("a.tmp", 1)], Vec::new()),
            scan(r"C:\B", &[("b.tmp", 5)], Vec::new()),
        ];
        let scanned = rules.iter().zip(scans).enumerate();
        let scanned = scanned.map(|(place, (rule, scan))| Scanned::of(place, rule, scan));
        let mut found = Found::new(scanned.collect(), &[]);

        found.sort = Sort::Name;
        found.arrange();
        let by_name = names(&found).join(", ");
        found.sort = Sort::Files;
        found.arrange();

        assert_eq!(by_name, "ALPHA Cache, alpha Cache, Zeta Cache");
        assert_eq!(names(&found), ["Zeta Cache", "ALPHA Cache", "alpha Cache"]);
    }

    #[test]
    fn presses_of_one_frame_are_each_answered_as_the_frame_showed_things() {
        let ticked = |found: &Found| {
            let rules = found.scanned.iter();
            rules
                .map(|rule| u8::from(rule.is_ticked))
                .collect::<Vec<u8>>()
        };
        let mut found = found(&[]);
        let at_first = ticked(&found);

        found.tick(true, &[1]);
        let all_and_an_unticked_one = ticked(&found);
        found.tick(true, &[0]);
        let none_and_a_ticked_one = ticked(&found);
        found.tick(false, &[0, 2]);
        let two_boxes = ticked(&found);
        found.tick(true, &[0]);

        assert_eq!(at_first, [1, 0, 1, 0]);
        assert_eq!(all_and_an_unticked_one, [1, 1, 1, 1]);
        assert_eq!(none_and_a_ticked_one, [0, 0, 0, 0]);
        assert_eq!(two_boxes, [1, 0, 1, 0]);
        assert_eq!(ticked(&found), [0, 1, 1, 1]);
        assert_eq!(found.ticked_rules, 3);
    }

    #[test]
    fn only_the_rules_of_the_class_and_with_the_typed_text_in_their_name_are_shown() {
        let mut found = found(&[]);

        found.filter = Filter::Of(Class::Junk);
        found.arrange();
        let junk = names(&found).join(", ");
        found.query = "LOG".to_owned();
        found.arrange();
        let junk_logs = names(&found).join(", ");
        found.filter = Filter::All;
        found.query = "o".to_owned();
        found.arrange();

        assert_eq!(
            (junk.as_str(), junk_logs.as_str()),
            ("App Caches, App Logs", "App Logs")
        );
        assert_eq!(names(&found).join(", "), "App Cookies, App Logs, Tool");
    }

    #[test]
    fn ticked_rules_are_those_ticked_when_the_table_was_last_arranged() {
        let mut found = found(&[]);

        found.filter = Filter::Ticked;
        found.arrange();
        let at_first = names(&found).join(", ");
        found.tick(false, &[0, 3]);
        let after_ticks = names(&found).join(", ");
        found.arrange();
        let arranged = names(&found).join(", ");
        found.tick(false, &[2]);
        found.tick_all_shown();
        let places = found.plan().places;

        assert_eq!([at_first, after_ticks], ["App Caches, App Logs"; 2]);
        assert_eq!(arranged, "App Logs, Tool");
        assert_eq!(places, [2, 3]);
    }

    #[test]
    fn box_over_the_ticks_ticks_the_rules_shown_and_unticks_them_when_all_are_ticked() {
        let mut found = found(&[]);
        let at_first = found.ticked_of_shown();
        found.filter = Filter::Of(Class::Personal);
        found.arrange();
        let of_personal = found.ticked_of_shown();

        found.tick(true, &[]);
        let ticked = (found.ticked_of_shown(), found.ticked_rules);
        found.filter = Filter::All;
        found.arrange();
        found.tick(true, &[]);
        let all = (found.ticked_of_shown(), found.ticked_rules);
        found.tick(true, &[]);

        assert_eq!((at_first, of_personal), (Ticked::Partly, Ticked::No));
        assert_eq!((ticked, all), ((Ticked::Yes, 3), (Ticked::Yes, 4)));
        assert_eq!(
            (found.ticked_of_shown(), found.ticked_rules),
            (Ticked::No, 0)
        );
        assert_eq!(found.ticked_label(), "0 B selected");
    }

    #[test]
    fn rules_that_found_nothing_are_hidden_until_shown_and_then_stand_after_the_others() {
        let mut found = with_nothing_found();
        let hidden = (names(&found).join(", "), found.empty);
        let ticks = |found: &Found| {
            let rules = found.scanned.iter();
            rules
                .map(|rule| u8::from(rule.is_ticked))
                .collect::<Vec<u8>>()
        };
        found.tick(true, &[]);
        let ticked = ticks(&found);
        found.tick(true, &[]);
        let unticked = ticks(&found);
        found.filter = Filter::Of(Class::Personal);
        found.arrange();
        let personal = (names(&found).join(", "), found.empty);

        found.filter = Filter::All;
        found.sort = Sort::Name;
        found.show_or_hide_empty();

        assert_eq!(
            hidden,
            ("App Cookies, App Caches, App Logs, Tool".to_owned(), 2)
        );
        assert_eq!(
            (ticked, unticked),
            (vec![1, 1, 1, 1, 1, 0], vec![0, 0, 0, 0, 1, 0])
        );
        assert_eq!(personal, ("App Cookies".to_owned(), 1));
        assert_eq!(
            names(&found).join(", "),
            "App Caches, App Cookies, App Logs, Tool, Aaa Caches, Old Cookies"
        );
        found.show_or_hide_empty();
        assert_eq!((found.visible.len(), found.empty), (4, 2));
        let rules = winapp2::parse("[Lock Logs *]\nDetectFile=C:\\\nFileKey1=C:\\Lock|*\n").rules;
        let of_no_size = scan(r"C:\Lock", &[("LOCK", 0)], Vec::new());
        let locks = Found::new(vec![Scanned::of(0, &rules[0], of_no_size)], &[]);
        let plan = locks.plan();
        assert_eq!((names(&locks), locks.empty), (vec!["Lock Logs"], 0));
        assert_eq!((plan.places, plan.files), (vec![0], 1));
    }

    #[test]
    fn notes_on_a_rule_tell_its_warning_what_was_not_read_and_what_is_kept() {
        let rules = winapp2::parse(
            "[App Cookies *]\nDetectFile=C:\\\nWarning=Signs you out.\nFileKey1=%Nowhere%\\C|*\n",
        )
        .rules;
        let template = rules[0].file_targets[0].directory.clone();
        let unresolved = found_unresolved(template);
        let problems = vec![
            ScanProblem::Unreadable(PathBuf::from(r"C:\A")),
            ScanProblem::Protected(PathBuf::from(r"C:\Login Data")),
            unresolved.clone(),
            ScanProblem::Unreadable(PathBuf::from(r"C:\B")),
        ];

        let noted = Scanned::of(0, &rules[0], scan(r"C:\C", &[("c.db", 1)], problems));
        let plain = Scanned::of(0, &rules[0], scan(r"C:\C", &[("c.db", 1)], Vec::new()));

        let texts: Vec<&str> = noted.notes.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "From Winapp2: Signs you out.",
                r"2 folders could not be read: C:\A, C:\B",
                unresolved.to_string().as_str(),
            ]
        );
        let signs: Vec<Sign> = noted.notes.iter().map(|(sign, _)| *sign).collect();
        assert_eq!(noted.protected, 1);
        let only_the_warning_cautions = [Sign::Caution, Sign::Info, Sign::Info];
        assert_eq!(signs, only_the_warning_cautions);
        assert!(noted.has(Sign::Caution) && noted.has(Sign::Shield));
        let two_kept = vec![
            ScanProblem::Protected(PathBuf::from(r"C:\Login Data")),
            ScanProblem::Protected(PathBuf::from(r"C:\key4.db")),
        ];
        let keeping = Scanned::of(0, &rules[0], scan(r"C:\C", &[("c.db", 1)], two_kept));
        assert_eq!(keeping.protected, 2);
        assert_eq!(keeping.notes.len(), 1);
        assert!(plain.has(Sign::Caution) && !plain.has(Sign::Shield));
        assert_eq!(plain.notes.len(), 1);
        let mut further = rules[0].clone();
        further.origin = Origin::Base(desilt_core::base::Base::Winapp3);
        let further = Scanned::of(0, &further, scan(r"C:\C", &[("c.db", 1)], Vec::new()));
        let told = "The authors of Winapp3 call these rules dangerous, so check what this rule \
                    deletes before selecting it";
        let said: Vec<&str> = further
            .notes
            .iter()
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(said, ["From Winapp3: Signs you out.", told]);
        assert_eq!(
            [further.notes[0].0, further.notes[1].0],
            [Sign::Caution, Sign::Info]
        );
        let own = Rule {
            origin: Origin::Own,
            ..rules[0].clone()
        };
        assert_eq!(unreviewed(own.origin), None);
        let mut for_tools = rules[0].clone();
        for_tools.origin = Origin::Base(desilt_core::base::Base::Developer);
        let found = scan(r"C:\C", &[("c.db", 1)], Vec::new());
        let for_tools = Scanned::of(0, &for_tools, found).looked_through(true);
        let said: Vec<&str> = for_tools
            .notes
            .iter()
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(said, ["From Developer: Signs you out."]);

        let mut shown = Found::new(vec![noted], &[]);
        crate::locale::set(crate::locale::Language::Russian);
        drop(rules);
        shown.translate_notes();
        assert_eq!(
            shown.scanned[0].notes[0].1,
            "Источник Winapp2 · Signs you out."
        );
        crate::locale::set(crate::locale::Language::English);
    }

    /// The problem a scan tells of a target whose variable the environment does not have.
    fn found_unresolved(template: PathTemplate) -> ScanProblem {
        let error = desilt_core::environment::Environment::default()
            .expand(&template)
            .unwrap_err();
        ScanProblem::Unresolved { template, error }
    }

    #[test]
    fn base_that_could_not_be_examined_is_told_in_the_note() {
        let bases = [PathBuf::from(r"D:\Base"), PathBuf::from(r"E:\Other")];

        let found = found(&bases);

        assert_eq!(
            found.note().as_deref(),
            Some(r"D:\Base, E:\Other could not be examined, so every recursive target was skipped")
        );
    }

    #[test]
    fn rule_with_the_most_files_is_chosen_when_there_is_one() {
        let (mut some, mut none) = (found(&[]), Found::new(Vec::new(), &[]));
        let context = egui::Context::default();

        some.choose_the_one_with_most_files(&context);
        none.choose_the_one_with_most_files(&context);
        let most = some.chosen().map(Chosen::rule);
        some.choose(7, &context);

        assert!(none.chosen().is_none());
        assert_eq!(most, Some(3));
        assert!(some.chosen().is_none() && !some.is_showing_files());
        some.choose(0, &context);
        assert!(some.is_showing_files());
        assert_eq!(some.scanned[0].bytes(), 3072);
        assert_eq!(Class::ALL.map(label_of), ["Junk", "Personal", "Unsorted"]);
    }

    #[test]
    fn plan_names_the_ticked_rules_of_a_base_nobody_looked_through() {
        let source = "[Further Caches *]\nDetectFile=C:\\\nFileKey1=C:\\F|*\n\n\
                      [Further Logs *]\nDetectFile=C:\\\nFileKey1=C:\\L|*\n";
        let rules = desilt_core::base::Base::Winapp3.parse(source).rules;
        let scanned = rules.iter().enumerate().map(|(place, rule)| {
            let found = scan(r"C:\F", &[("a.dat", 1)], Vec::new());
            Scanned::of(place, rule, found).looked_through(true)
        });
        let mut found = Found::new(scanned.collect(), &[]);

        let at_first = found.plan();
        found.tick(false, &[1]);
        let one = found.plan();
        found.tick(true, &[]);

        assert_eq!(
            (at_first.places, at_first.unreviewed),
            (vec![], Vec::<String>::new())
        );
        let mut for_tools = desilt_core::base::Base::Developer.parse(source).rules;
        for_tools[0].warning = Some("Close the tool first.".to_owned());
        let listed = scan(r"C:\F", &[("a.dat", 1)], Vec::new());
        let scanned = Scanned::of(0, &for_tools[0], listed).looked_through(true);
        let is_ticked_at_first = scanned.is_ticked || scanned.is_held_back;
        let logs = scan(r"C:\L", &[("a.log", 1)], Vec::new());
        let second = Scanned::of(1, &for_tools[1], logs);
        let mut own = Found::new(vec![scanned, second], &[]);
        own.tick(true, &[]);
        assert!(!is_ticked_at_first);
        let plan = own.plan();
        assert_eq!(
            (plan.places, plan.unreviewed),
            (vec![0, 1], Vec::<String>::new())
        );
        assert_eq!(
            plan.developer,
            ["Further Caches · Close the tool first.", "Further Logs"]
        );
        assert_eq!(one.unreviewed, ["Further Logs"]);
        assert_eq!(found.plan().unreviewed, ["Further Caches", "Further Logs"]);
    }

    #[test]
    fn developer_confirmation_follows_the_language_after_scanning() {
        let rules = desilt_core::base::Base::Developer
            .parse(include_str!("../../../rules/Developer.ini"))
            .rules;
        let (index, rule) = rules
            .iter()
            .enumerate()
            .find(|(_, rule)| rule.name.contains(".venv"))
            .unwrap();
        let listed = scan(r"C:\F", &[("sample", 1)], Vec::new());
        let mut found = Found::new(vec![Scanned::of(index, rule, listed)], &[]);
        found.tick(true, &[]);
        assert!(found.plan().developer[0].contains("Locally installed packages"));
        crate::locale::set(crate::locale::Language::Russian);
        drop(rules);
        found.translate_notes();
        assert!(found.plan().developer[0].contains("Локально установленные пакеты"));
        crate::locale::set(crate::locale::Language::English);
    }

    #[test]
    fn plan_counts_a_shared_file_once_and_names_the_rules_of_personal_data() {
        let mut found = found(&[]);
        let of_junk = found.plan();
        found.tick(false, &[1]);
        let with_cookies = found.plan();
        let label = found.clean_label();
        found.tick(true, &[]);
        found.tick(true, &[]);

        let junk = (
            Class::Junk,
            2,
            Totals {
                files: 2,
                bytes: 3072,
            },
        );
        let personal = (
            Class::Personal,
            1,
            Totals {
                files: 1,
                bytes: 5000,
            },
        );
        let expected = Plan {
            places: vec![0, 2],
            listed: of_junk.listed.clone(),
            files: 2,
            classes: vec![junk],
            rules: vec![
                ("App Caches".to_owned(), 3072),
                ("App Logs".to_owned(), 1024),
            ],
            personal: Vec::new(),
            unreviewed: Vec::new(),
            restricted: Vec::new(),
            developer: Vec::new(),
        };
        assert_eq!(of_junk, expected);
        let by_size = with_cookies.rules.iter().map(|(name, _)| name.as_str());
        assert_eq!(
            by_size.collect::<Vec<_>>(),
            ["App Cookies", "App Caches", "App Logs"]
        );
        assert_eq!(with_cookies.classes, [junk, personal]);
        assert_eq!(
            (with_cookies.places, with_cookies.files),
            (vec![0, 1, 2], 3)
        );
        assert_eq!(
            with_cookies.personal,
            [("App Cookies".to_owned(), Some("Signs you out.".to_owned()))]
        );
        let listed = with_cookies.listed.iter().map(|scan| scan.len());
        assert_eq!(listed.collect::<Vec<_>>(), [2, 1, 1]);
        assert_eq!(label, "Clean 7.8 KiB");
        assert_eq!(
            (found.clean_label().as_str(), found.has_files_to_clean()),
            ("Clean 0 B", false)
        );
    }
}

#[cfg(test)]
mod selection_checks {
    use super::*;
    use std::path::Path;

    #[test]
    fn individual_selection_in_a_million_files() {
        let rule = Rule::new("Build Caches");
        let directory = Path::new(r"C:\Build");
        let files = (0..1_000_000).map(|index| (format!("{index:07}.cache"), 1));
        let found = desilt_core::scan::FoundDirectory::new(directory, files).unwrap();
        let scan = RuleScan::new(vec![found], Vec::new());
        let mut results = Found::new(vec![Scanned::of(0, &rule, scan)], &[]);
        let start = std::time::Instant::now();
        results.toggle_file(0, &directory.join("0500000.cache"));
        let tick = start.elapsed();
        let plan = results.plan();
        eprintln!(
            "Million entries, one click {tick:?}, with plan {:?}",
            start.elapsed()
        );
        assert_eq!(results.ticked.files, 999_999);
        assert_eq!(plan.files, 999_999);
        assert_eq!(plan.listed[0].file(500_000).unwrap().name, "0500001.cache");
    }

    #[test]
    fn excluding_an_unselected_sibling_keeps_only_the_picked_file() {
        let mut results = testing::found(&[]);
        let directory = Path::new(r"C:\Tool");
        results.toggle_file(3, &directory.join("t2.dat"));
        let before = results.plan();
        results.exclude(Some(&directory.join("t3.dat")), None);
        let tool = &results.scanned[3];
        assert_eq!(tool.scan.len(), 5);
        let selected = tool.picked.as_ref().unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected.file(0).unwrap().name, "t2.dat");
        let after = results.plan();
        assert_eq!((after.rules, after.files), (before.rules, before.files));
    }

    #[test]
    fn untick_removes_overlaps_and_ticking_a_single_file_never_adds_its_siblings() {
        let mut results = testing::found(&[]);
        let mut preferences = Preferences::default();
        results.apply(
            crate::files::Action::Toggle("missing".into()),
            &mut preferences,
            &mut drop,
        );
        results.apply(
            crate::files::Action::Open("missing".into()),
            &mut preferences,
            &mut drop,
        );
        results.toggle_file(0, Path::new(""));
        let log = &Path::new(r"C:\Cache").join("app.log");
        results.toggle_file(0, log);
        results.tick(false, &[2]);
        results.tick_all_shown();
        assert_eq!(results.ticked_of_shown(), Ticked::Yes);
        results.tick_all_shown();
        assert!(!results.has_files_to_clean());
        results.tick(false, &[0]);
        let plan = results.plan();
        assert_eq!(plan.files, 1);
        assert_eq!(plan.rules, [("App Caches".to_owned(), 2048)]);
        assert_eq!(plan.listed[0].file(0).unwrap().name, "data.bin");
        results.toggle_file(3, &Path::new(r"C:\Tool").join("t2.dat"));
        assert_eq!(results.plan().files, 2);
        results.toggle_file(0, log);
        assert_eq!(results.plan().files, 3);
        assert!(results.scanned[0].picked.is_none());
        assert_eq!(results.scanned[3].selection().bytes(), 2);
        results.toggle_file(3, &Path::new(r"C:\Tool").join("t3.dat"));
        assert_eq!(results.scanned[3].selection().bytes(), 5);
        results.toggle_file(3, &Path::new(r"C:\Tool").join("t2.dat"));
        results.toggle_file(0, log);
        assert_eq!(results.ticked.files, 2);
        results.exclude(Some(&Path::new(r"C:\Tool").join("t2.dat")), None);
        assert_eq!(results.plan().files, 2);
        assert_eq!(results.scanned[3].selection().bytes(), 3);
    }
}
