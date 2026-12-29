//! Checks shared by the cached download and the final installer handoff.
use std::path::Path;

use velopack::VelopackAsset;
use velopack::bundle::Manifest;

use super::{Failure, ID};

pub(super) fn name(version: &str, channel: &str) -> String {
    if channel == "win" {
        format!("{ID}-{version}-full.nupkg")
    } else {
        format!("{ID}-{version}-{channel}-full.nupkg")
    }
}

pub(super) fn matches_manifest(manifest: &Manifest, version: &str, channel: &str) -> bool {
    let (os, arch, main) = match channel {
        "win" => ("win", "x64", "desilt.exe"),
        "linux-x64" => ("linux", "x64", "desilt"),
        "linux-arm64" => ("linux", "arm64", "desilt"),
        "osx-x64" => ("osx", "x64", "Contents/MacOS/desilt"),
        "osx-arm64" => ("osx", "arm64", "Contents/MacOS/desilt"),
        _ => return false,
    };
    manifest.os == os
        && manifest.machine_architecture == arch
        && manifest.main_exe == main
        && manifest.id == ID
        && manifest.version.to_string() == version
        && manifest.channel == channel
}

// Velopack skips checksum verification for a package already in the cache.
pub(super) fn verify(packages: &Path, asset: &VelopackAsset, channel: &str) -> Result<(), Failure> {
    let path = packages.join(&asset.FileName);
    let meta = path.symlink_metadata().map_err(|_| Failure::Invalid)?;
    if !meta.is_file() || meta.len() != asset.Size {
        return Err(Failure::Invalid);
    }
    let (_, hash) = velopack::misc::calculate_sha1_sha256(&path).map_err(|_| Failure::Invalid)?;
    if !hash.eq_ignore_ascii_case(&asset.SHA256) {
        return Err(Failure::Invalid);
    }
    let mut bundle =
        velopack::bundle::load_bundle_from_file(&path).map_err(|_| Failure::Invalid)?;
    let manifest = bundle.read_manifest().map_err(|_| Failure::Invalid)?;
    if !matches_manifest(&manifest, &asset.Version, channel) {
        return Err(Failure::Invalid);
    }
    if manifest.os == "win" {
        return Ok(());
    }
    let files = bundle.get_file_names().map_err(|_| Failure::Invalid)?;
    valid_payload(&manifest.os, &files)
        .then_some(())
        .ok_or(Failure::Invalid)
}

pub(super) fn valid_payload(os: &str, files: &[String]) -> bool {
    match os {
        "linux" => files
            .iter()
            .filter(|name| name.ends_with(".AppImage"))
            .map(String::as_str)
            .eq(["lib/app/Solganis.Desilt.AppImage"]),
        "osx" => [
            "lib/app/Contents/MacOS/desilt",
            "lib/app/Contents/MacOS/UpdateMac",
            "lib/app/Contents/Resources/sq.version",
            "lib/app/Contents/Info.plist",
        ]
        .iter()
        .all(|expected| {
            files
                .iter()
                .filter(|name| name.as_str() == *expected)
                .count()
                == 1
        }),
        _ => false,
    }
}
