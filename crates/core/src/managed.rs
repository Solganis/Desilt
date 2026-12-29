mod command;
mod ollama;

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::journal::Journal;

const LIMIT: u64 = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

fn active(stop: &AtomicBool) -> Result<(), Error> {
    if stop.load(Ordering::Relaxed) {
        return Err(Error::Changed);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Uv,
    Conda,
    Docker,
    Ollama,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the cache includes project environments")]
    Environments,
    #[error("tool unavailable")]
    Missing,
    #[error("local service unavailable")]
    Offline,
    #[error("tool failed or returned invalid data")]
    Invalid,
    #[error("operation timed out")]
    Timeout,
    #[error("preview is no longer current")]
    Changed,
    #[error("could not write the journal")]
    Record,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub size: u64,
    pub loaded: bool,
    digest: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Inventory {
    Cache(u64),
    Archives(u64),
    BuildCache(String),
    Models(Vec<Model>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Preview {
    owner: Owner,
    inventory: Inventory,
}

#[derive(Debug, PartialEq, Eq)]
enum Owner {
    Command(command::Program),
    Ollama,
    #[cfg(feature = "testing")]
    Sample,
}

impl Tool {
    pub fn inspect(
        self,
        home: &Path,
        cache: Option<&Path>,
        stop: &AtomicBool,
    ) -> Result<Preview, Error> {
        active(stop)?;
        let owner = match self {
            Self::Ollama => Owner::Ollama,
            _ => Owner::Command(command::Program::find(self, home, cache)?),
        };
        let inventory = owner.inspect(stop)?;
        Ok(Preview { owner, inventory })
    }
}

impl Owner {
    fn inspect(&self, stop: &AtomicBool) -> Result<Inventory, Error> {
        active(stop)?;
        match self {
            Self::Ollama => ollama::list(stop).map(Inventory::Models),
            Self::Command(program) => program.inspect(stop),
            #[cfg(feature = "testing")]
            Self::Sample => Err(Error::Changed),
        }
    }
}

impl Preview {
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn sample(tool: Tool) -> Self {
        let inventory = match tool {
            Tool::Uv => Inventory::Cache(1_992_360_500),
            Tool::Conda => Inventory::Archives(524_580_096),
            Tool::Docker => Inventory::BuildCache("2.5GB".into()),
            Tool::Ollama => Inventory::Models(vec![
                Model {
                    name: "llama3.2:latest".into(),
                    digest: "a".repeat(64),
                    size: 2_019_397_902,
                    loaded: true,
                },
                Model {
                    name: "qwen3:8b".into(),
                    digest: "b".repeat(64),
                    size: 5_202_270_812,
                    loaded: false,
                },
            ]),
        };
        Self {
            inventory,
            owner: Owner::Sample,
        }
    }

    #[must_use]
    pub fn inventory(&self) -> &Inventory {
        &self.inventory
    }

    #[must_use]
    pub fn location(&self) -> Option<&Path> {
        if let Owner::Command(program) = &self.owner {
            program.cache.as_deref()
        } else {
            None
        }
    }

    /// Consumes one preview. A model index must refer to an idle model in that exact preview.
    pub fn remove(
        self,
        index: Option<usize>,
        journal: &Journal<impl Write>,
        stop: &AtomicBool,
    ) -> Result<(), Error> {
        let target = self.target(index)?;
        let refreshed = self.owner.inspect(stop)?;
        if refreshed != self.inventory {
            return Err(Error::Changed);
        }
        active(stop)?;
        recorded(journal, &target, || self.dispatch(index, stop))
    }

    fn dispatch(&self, index: Option<usize>, stop: &AtomicBool) -> Result<(), Error> {
        active(stop)?;
        match (&self.owner, &self.inventory, index) {
            (Owner::Ollama, Inventory::Models(models), Some(index)) => {
                ollama::delete(models.get(index).ok_or(Error::Changed)?)
            }
            (
                Owner::Command(program),
                Inventory::Cache(_) | Inventory::Archives(_) | Inventory::BuildCache(_),
                None,
            ) => program.remove(stop),
            _ => Err(Error::Changed),
        }
    }

    fn target(&self, index: Option<usize>) -> Result<String, Error> {
        match (&self.inventory, index) {
            (Inventory::Models(models), Some(index)) => models
                .get(index)
                .filter(|model| !model.loaded)
                .map(|model| format!("Ollama delete {}", model.digest))
                .ok_or(Error::Changed),
            (Inventory::Archives(1..), None) => Ok("conda clean --tarballs".into()),
            (Inventory::Cache(1..), None) => Ok("uv cache prune".into()),
            (Inventory::BuildCache(size), None) if !size.is_empty() => {
                Ok("docker builder prune".into())
            }
            _ => Err(Error::Changed),
        }
    }
}

fn recorded(
    journal: &Journal<impl Write>,
    target: &str,
    action: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    journal
        .managed(&format!("requested {target}"))
        .map_err(|_| Error::Record)?;
    let result = action();
    let status = if result.is_ok() {
        "completed"
    } else {
        "failed"
    };
    journal.managed(status).map_err(|_| Error::Record)?;
    result
}

#[cfg(test)]
mod checks;
