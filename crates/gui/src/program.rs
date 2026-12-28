//! The installed program has its own opt-in update channel, separate from the rule bases.

use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use eframe::egui::Context;
#[cfg(windows)]
use velopack::locator::{self, LocationContext};
use velopack::sources::GithubSource;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager, UpdateOptions, VelopackAsset};

use crate::job::{Job, Poll};

#[cfg(test)]
pub(crate) mod checks;
mod package;
#[cfg(unix)]
mod unix;

const REPOSITORY: &str = "https://github.com/Solganis/Desilt";
const ID: &str = "Solganis.Desilt";

#[cfg(windows)]
const CHANNEL: &str = "win";
#[cfg(unix)]
use unix::CHANNEL;

#[derive(Debug)]
pub enum Phase {
    Idle,
    Checking(Job<Result<Option<Box<UpdateInfo>>, Failure>>),
    Current,
    Available(Box<UpdateInfo>),
    Downloading {
        job: Job<Result<Box<VelopackAsset>, Failure>>,
        progress: Receiver<i16>,
        percent: i16,
    },
    Ready(Box<VelopackAsset>),
    Scheduled,
    Failed(Failure),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Check,
    Empty,
    Invalid,
    Download,
    Install,
}

impl Failure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Check => "Could not reach GitHub",
            Self::Empty => "No published package found",
            Self::Invalid => "Package verification failed",
            Self::Download => "Download failed",
            Self::Install => "Could not start the installer",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Check,
    Download,
    Restart,
}

pub struct Program {
    manager: UpdateManager,
    packages: PathBuf,
    phase: Phase,
    launch: fn(&UpdateManager, &VelopackAsset, bool) -> bool,
}

impl fmt::Debug for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Program")
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl Program {
    pub fn installed() -> Option<Self> {
        #[cfg(unix)]
        let (config, packages) = {
            let installation = unix::installation()?;
            let packages = installation.PackagesDir.clone();
            (Some(installation), packages)
        };
        #[cfg(windows)]
        let config = None;
        let source = GithubSource::new(REPOSITORY, None, false);
        let options = UpdateOptions {
            MaximumDeltasBeforeFallback: -1,
            ..UpdateOptions::default()
        };
        let manager = UpdateManager::new(source, Some(options), config).ok()?;
        #[cfg(windows)]
        let packages = locator::auto_locate_app_manifest(LocationContext::FromCurrentExe)
            .ok()?
            .get_packages_dir();
        Self::new(manager, packages)
    }

    fn new(manager: UpdateManager, packages: PathBuf) -> Option<Self> {
        (manager.get_app_id() == ID).then_some(Self {
            manager,
            packages,
            phase: Phase::Idle,
            launch,
        })
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn start_auto(&mut self, context: &Context) {
        match self.phase {
            Phase::Idle | Phase::Failed(_) => self.check(context),
            Phase::Available(_) => self.download(context),
            _ => {}
        }
    }

    pub fn check(&mut self, context: &Context) {
        if matches!(self.phase, Phase::Idle | Phase::Current | Phase::Failed(_)) {
            let manager = self.manager.clone();
            self.phase = Phase::Checking(Job::start(context.clone(), move || check(&manager)));
        }
    }

    pub fn download(&mut self, context: &Context) {
        let previous = std::mem::replace(&mut self.phase, Phase::Idle);
        let Phase::Available(update) = previous else {
            self.phase = previous;
            return;
        };
        let manager = self.manager.clone();
        let packages = self.packages.clone();
        let (sender, progress) = mpsc::channel();
        let job = Job::start(context.clone(), move || {
            manager
                .download_updates(&update, Some(sender))
                .map_err(|_| Failure::Download)?;
            let asset = Box::new(update.TargetFullRelease);
            package::verify(&packages, &asset, CHANNEL)?;
            Ok(asset)
        });
        self.phase = Phase::Downloading {
            job,
            progress,
            percent: 0,
        };
        context.request_repaint();
    }

    pub fn poll(&mut self, context: &Context, automatic: bool) {
        self.phase = match &mut self.phase {
            Phase::Checking(job) => match job.poll() {
                Poll::Running => return,
                Poll::Done(Ok(None)) => Phase::Current,
                Poll::Done(Ok(Some(update))) => Phase::Available(update),
                Poll::Done(Err(reason)) => Phase::Failed(reason),
                Poll::Died => Phase::Failed(Failure::Check),
            },
            Phase::Downloading {
                job,
                progress,
                percent,
            } => {
                *percent = progress.try_iter().last().unwrap_or(*percent).clamp(0, 100);
                match job.poll() {
                    Poll::Running => {
                        context.request_repaint_after(Duration::from_millis(200));
                        return;
                    }
                    Poll::Done(Ok(asset)) => Phase::Ready(asset),
                    Poll::Done(Err(reason)) => Phase::Failed(reason),
                    Poll::Died => Phase::Failed(Failure::Download),
                }
            }
            _ => return,
        };
        if automatic && matches!(self.phase, Phase::Available(_)) {
            self.download(context);
        }
    }

    pub fn install(&mut self, restart: bool) -> bool {
        let Phase::Ready(asset) = &self.phase else {
            return false;
        };
        self.phase = if let Err(reason) = package::verify(&self.packages, asset, CHANNEL) {
            Phase::Failed(reason)
        } else if (self.launch)(&self.manager, asset, restart) {
            Phase::Scheduled
        } else {
            Phase::Failed(Failure::Install)
        };
        matches!(self.phase, Phase::Scheduled)
    }
}

fn check(manager: &UpdateManager) -> Result<Option<Box<UpdateInfo>>, Failure> {
    match manager.check_for_updates().map_err(|_| Failure::Check)? {
        UpdateCheck::RemoteIsEmpty => Err(Failure::Empty),
        UpdateCheck::NoUpdateAvailable => Ok(None),
        UpdateCheck::UpdateAvailable(mut update) => {
            update.BaseRelease = None;
            update.DeltasToTarget.clear();
            let asset = &update.TargetFullRelease;
            let version = &asset.Version;
            let stable = version.split('.').all(|part| part.parse::<u64>().is_ok());
            let expected = package::name(version, CHANNEL);
            if !stable
                || update.IsDowngrade
                || asset.PackageId != ID
                || asset.FileName != expected
                || asset.Size == 0
                || asset.SHA256.len() != 64
                || !asset.SHA256.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(Failure::Invalid);
            }
            Ok(Some(update))
        }
    }
}

fn launch(manager: &UpdateManager, asset: &VelopackAsset, restart: bool) -> bool {
    manager
        .wait_exit_then_apply_updates(asset, true, restart, std::env::args_os().skip(1))
        .is_ok()
}
