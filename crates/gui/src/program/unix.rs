use std::env;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use desilt_core::{journal, native};
use velopack::VelopackApp;
use velopack::locator::{LocationContext, VelopackLocatorConfig, auto_locate_app_manifest};

use super::package::matches_manifest;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) const CHANNEL: &str = "linux-x64";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub(super) const CHANNEL: &str = "linux-arm64";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub(super) const CHANNEL: &str = "osx-x64";
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) const CHANNEL: &str = "osx-arm64";
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(super) const CHANNEL: &str = "";

fn executable(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub(super) fn installation() -> Option<VelopackLocatorConfig> {
    let locator = auto_locate_app_manifest(LocationContext::FromCurrentExe).ok()?;
    let binary = locator.get_current_bin_dir();
    let updater = locator.get_update_path();
    if !matches_manifest(&locator.get_manifest(), env!("CARGO_PKG_VERSION"), CHANNEL)
        || env::current_exe().ok()? != binary.join("desilt")
        || !executable(&updater)
    {
        return None;
    }
    #[cfg(target_os = "linux")]
    let (root, manifest) = {
        let image = locator.get_appimage_path();
        if !image.is_absolute()
            || !executable(&image)
            || Path::new(&env::var_os("APPDIR")?).join("usr/bin") != binary
        {
            return None;
        }
        (image, binary.join("sq.version"))
    };
    #[cfg(target_os = "macos")]
    let (root, manifest) = {
        let app = locator.get_root_dir();
        let manifest = app.join("Contents/Resources/sq.version");
        (app, manifest)
    };
    // Velopack's Linux default is shared across users. Its cleanup also interprets the path as a glob.
    let home = journal::home(native::local_data()).ok()?;
    if home.to_str()?.contains(['*', '?', '[']) || env::args_os().any(|arg| arg.to_str().is_none())
    {
        return None;
    }
    let config = VelopackLocatorConfig {
        RootAppDir: root,
        UpdateExePath: updater,
        PackagesDir: home.join("packages").join(CHANNEL),
        ManifestPath: manifest,
        CurrentBinaryDir: binary,
        IsPortable: true,
    };
    checked_manifest(&config)?;
    VelopackApp::build()
        .set_locator(config.clone())
        .set_auto_apply_on_startup(false)
        .run();
    Some(config)
}

pub(super) fn checked_manifest(config: &VelopackLocatorConfig) -> Option<()> {
    let current = config.load_manifest().ok()?;
    matches_manifest(&current, env!("CARGO_PKG_VERSION"), CHANNEL).then_some(())
}
