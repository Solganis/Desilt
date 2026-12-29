use std::error::Error;
use std::{env, fs};

use eframe::egui::Context;

use super::{Phase, Program};

pub(crate) fn run(installed: Option<Program>) -> Result<(), Box<dyn Error>> {
    let mut program = installed.ok_or("Velopack did not detect the installed Desilt")?;
    let version = env!("CARGO_PKG_VERSION");
    if program.manager.get_current_version().to_string() != version {
        return Err("The installed manifest does not match the running executable".into());
    }

    let context = Context::default();
    program.check(&context);
    if let Phase::Checking(job) = program.phase() {
        job.wait();
    }
    program.poll(&context, true);
    let target = env::var("DESILT_TARGET")?;
    if version == target {
        if !matches!(program.phase(), Phase::Current) {
            return Err(format!("Expected Current, got {:?}", program.phase()).into());
        }
    } else {
        if let Phase::Downloading { job, .. } = program.phase() {
            job.wait();
        }
        program.poll(&context, false);
        if !matches!(program.phase(), Phase::Ready(asset) if asset.Version == target)
            || !program.install(false)
        {
            return Err(format!("Could not schedule {target}: {:?}", program.phase()).into());
        }
    }
    fs::write(
        env::var_os("DESILT_RESULT").ok_or("Missing result path")?,
        version,
    )?;
    Ok(())
}
