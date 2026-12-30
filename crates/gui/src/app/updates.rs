//! Asking whether a newer edition of a rule base is out, and taking one when the user says so.

use std::collections::BTreeMap;
use std::fs;
use std::mem;
use std::path::PathBuf;
use std::sync::Arc;

use desilt_core::base::Base;
use desilt_update::{Candidate, Edition};
use eframe::egui;

use super::{App, Dialog};
use crate::job::{Job, Poll};
use crate::locale::diagnostics::{CheckFailure, UNPUBLISHED};
use crate::locale::{diagnostics, message, tr};
use crate::prefs::Told;
use crate::settings::Updates;
use crate::source::{Held, LoadError, Standing};
use crate::update::{Answer, Remote, Shown};

/// What the window knows of a rule base as it is published.
#[derive(Debug)]
pub(super) enum News {
    Asking(Job<Result<Edition, CheckFailure>>),
    /// What is published is no newer than what is at hand.
    Current,
    Newer(Edition),
    /// With why nobody could be asked.
    Unknown(CheckFailure),
}

impl News {
    fn told(&self) -> Told<'_> {
        match self {
            Self::Asking(_) => Told::Asking,
            Self::Current => Told::Current,
            Self::Newer(edition) => Told::Newer(*edition),
            Self::Unknown(why) => Told::Unknown(why),
        }
    }
}

/// How far the taking of a rule base has come.
#[derive(Debug)]
pub(super) enum Taking {
    /// With the edition that is to come, when the window was told of it.
    Fetching(Base, Option<Edition>, Job<Result<Candidate, String>>),
    Review(Candidate),
    Failed(String),
}

impl Taking {
    pub(super) fn shown(&self) -> Shown<'_> {
        match self {
            Self::Fetching(base, edition, _) => Shown::Fetching(*base, *edition),
            Self::Review(candidate) => Shown::Review(candidate),
            Self::Failed(why) => Shown::Failed(why),
        }
    }
}

/// What the settings say of the base as it is published.
pub(super) fn told(news: &BTreeMap<Base, News>, base: Base) -> Told<'_> {
    news.get(&base).map_or(Told::Nothing, News::told)
}

impl App {
    pub fn with_program(mut self, program: Option<crate::program::Program>) -> Self {
        self.program = program;
        self
    }

    /// What asks where the rule bases are published, and the folder a download is kept in.
    pub fn with_updates(mut self, remote: Remote, kept_in: Option<PathBuf>) -> Self {
        (self.remote, self.shelf) = (Some(Arc::new(remote)), kept_in);
        self
    }

    /// Asks once, in the first frame, about every rule base in use, when the user wants it asked
    /// at the start. A window that measures itself asks nobody.
    pub(super) fn ask_at_start(&mut self, context: &egui::Context) {
        if !mem::take(&mut self.is_starting) || self.smoke.is_some() {
            return;
        }
        if self.settings.auto_update
            && let Some(program) = &mut self.program
        {
            program.start_auto(context);
        }
        if self.settings.updates == Updates::AtStart {
            let in_use = |held: &Held| matches!(held.standing, Standing::On { .. });
            self.ask_about(in_use, context);
        }
    }

    /// Asks about each rule base that is published and that `is_asked_about`.
    pub(super) fn ask_about(
        &mut self,
        is_asked_about: impl Fn(&Held) -> bool,
        context: &egui::Context,
    ) {
        let asked = self
            .bases
            .iter()
            .filter(|held| is_asked_about(held) && desilt_update::Source::can_update(held.base));
        let asked: Vec<Base> = asked.map(|held| held.base).collect();
        for base in asked {
            self.ask_for_news(base, context);
        }
    }

    pub(super) fn ask_for_news(&mut self, base: Base, context: &egui::Context) {
        if let Some(remote) = self.remote.clone() {
            let asked = move || {
                let source = (remote.source)(base).ok_or(CheckFailure::Unpublished)?;
                let published = (remote.published)(&source);
                published.map_err(CheckFailure::Remote)
            };
            let asking = News::Asking(Job::start(context.clone(), asked));
            self.news.insert(base, asking);
        }
    }

    pub(super) fn poll_news(&mut self) {
        let bases = &self.bases;
        let at_hand = |base: Base| {
            let held = bases.iter().find(|held| held.base == base);
            held.and_then(|held| held.edition)
        };
        for (base, news) in &mut self.news {
            let News::Asking(job) = news else {
                continue;
            };
            *news = match job.poll() {
                Poll::Running => continue,
                Poll::Done(Ok(published)) if Some(published) > at_hand(*base) => {
                    News::Newer(published)
                }
                Poll::Done(Ok(_)) => News::Current,
                Poll::Done(Err(why)) => News::Unknown(why),
                Poll::Died => News::Unknown(CheckFailure::NoAnswer),
            };
        }
        if let Some(Dialog::Update { taking, .. }) = &mut self.dialog
            && let Taking::Fetching(_, _, job) = taking
        {
            let fetched = match job.poll() {
                Poll::Running => return,
                Poll::Done(fetched) => fetched,
                Poll::Died => Err(tr("the download ended with no answer").to_owned()),
            };
            *taking = fetched.map_or_else(Taking::Failed, Taking::Review);
        }
    }

    /// The edition of the base that is out and newer than what is at hand, when the window
    /// knows of one.
    pub(super) fn newer(&self, base: Base) -> Option<Edition> {
        match self.news.get(&base) {
            Some(News::Newer(edition)) => Some(*edition),
            _ => None,
        }
    }

    /// What the idle screen says of newer editions that are out.
    pub(super) fn news_line(&self) -> Option<String> {
        let newer = Base::ALL.into_iter().filter_map(|base| {
            let edition = self.newer(base)?;
            Some(crate::locale::message(
                "{} of {}",
                &[&base.name(), &crate::text::edition_day(edition)],
            ))
        });
        let newer: Vec<String> = newer.collect();
        let template = if newer.len() > 1 {
            "{} are available in Settings"
        } else {
            "{} is available in Settings"
        };
        (!newer.is_empty()).then(|| {
            let separator = format!(" {} ", crate::locale::tr("and"));
            crate::locale::message(template, &[&newer.join(&separator)])
        })
    }

    /// Downloads the rule base off the thread that draws and judges it against the file of it
    /// at hand, read anew for its rules and for the edition it says now. A file that cannot be
    /// read is nothing to judge against, so nothing is taken. A base no file of which is at
    /// hand is held against nothing.
    pub(super) fn start_update(&mut self, base: Base, context: &egui::Context) {
        if let Some(remote) = self.remote.clone() {
            let file = self.held(base).and_then(|held| held.file.clone());
            let fetch = move || {
                let current = file.map_or(Ok(String::new()), |file| {
                    let read = fs::read_to_string(&file);
                    read.map_err(|error| LoadError::unread(file, &error).to_string())
                })?;
                let at_hand = Edition::of(&current).unwrap_or(Edition::EARLIEST);
                let current = base.parse(&current).rules;
                let source = (remote.source)(base).ok_or(tr(UNPUBLISHED))?;
                let taken = (remote.download)(&source, at_hand, &current);
                taken.map_err(|failure| diagnostics::update(&failure))
            };
            let fetching = Job::start(context.clone(), fetch);
            let taking = Taking::Fetching(base, self.newer(base), fetching);
            let is_new = true;
            self.dialog = Some(Dialog::Update { is_new, taking });
        }
    }

    /// Keeps the rule base that was looked at, turns it on and takes its rules, or leaves all as
    /// it was.
    pub(super) fn answer_update(&mut self, answer: Answer) {
        let taken = self.dialog.take();
        if let (Answer::Use, Some(Dialog::Update { taking, .. })) = (answer, taken)
            && let Taking::Review(candidate) = taking
        {
            let folder = self
                .shelf
                .clone()
                .ok_or(tr("there is no folder to keep it in"));
            let kept = folder.map_err(str::to_owned).and_then(|folder| {
                let kept = desilt_update::keep(&folder, &candidate);
                kept.map_err(|error| message("cannot keep it: {}", &[&error]))
            });
            match kept {
                Ok(file) => {
                    self.take(candidate.base(), &file);
                    self.news.insert(candidate.base(), News::Current);
                    self.open_settings();
                }
                Err(why) => {
                    let (is_new, taking) = (false, Taking::Failed(why));
                    self.dialog = Some(Dialog::Update { is_new, taking });
                }
            }
        }
    }
}

#[cfg(test)]
mod checks;
