use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
    Mac,
}

#[cfg(windows)]
pub const HOST: Platform = Platform::Windows;
#[cfg(target_os = "linux")]
pub const HOST: Platform = Platform::Linux;
#[cfg(target_os = "macos")]
pub const HOST: Platform = Platform::Mac;

impl Platform {
    #[must_use]
    pub fn cache(self, home: &Path, override_path: Option<&Path>) -> PathBuf {
        let absolute = override_path.filter(|path| path.is_absolute());
        match self {
            Self::Windows => {
                absolute.map_or_else(|| home.join("AppData").join("Local"), Path::to_path_buf)
            }
            Self::Linux => absolute.map_or_else(|| home.join(".cache"), Path::to_path_buf),
            Self::Mac => home.join("Library").join("Caches"),
        }
    }

    pub(crate) fn uv(self, home: &Path, cache_override: Option<&Path>) -> PathBuf {
        match self {
            Self::Mac => home.join(".cache/uv"),
            Self::Windows => self.cache(home, cache_override).join("uv/cache"),
            Self::Linux => self.cache(home, cache_override).join("uv"),
        }
    }

    /// Probe common locations only. Tools can override these paths in their own configuration.
    #[must_use]
    pub fn stores(
        self,
        home: &Path,
        cache_override: Option<&Path>,
    ) -> Vec<(&'static str, PathBuf)> {
        let cache = self.cache(home, cache_override);
        let candidates = [
            ("uv", self.uv(home, cache_override)),
            (
                "Poetry",
                cache.join(if self == Self::Windows {
                    "pypoetry/Cache"
                } else {
                    "pypoetry"
                }),
            ),
            ("Conda", home.join(".conda/pkgs")),
            ("pnpm", cache.join("pnpm/store")),
            ("Bun", home.join(".bun/install/cache")),
            ("Maven", home.join(".m2/repository")),
            ("NuGet", home.join(".nuget/packages")),
            ("Playwright", cache.join("ms-playwright")),
            ("Cypress", cache.join("Cypress/Cache")),
            ("Selenium", home.join(".cache/selenium")),
            ("Ollama", home.join(".ollama/models")),
            ("Hugging Face", home.join(".cache/huggingface/hub")),
        ];
        candidates
            .into_iter()
            .filter(|(_, path)| path.is_absolute() && present(path))
            .collect()
    }
}

#[cfg(windows)]
pub(crate) fn present(path: &Path) -> bool {
    use crate::handle::Hold;
    use crate::resolve;
    let path = dunce::simplified(path);
    matches!(path.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),std::path::Prefix::Disk(_)))
        && resolve::frontier(path, Hold::Shared)
            .is_ok_and(|root| root.is_some_and(|folder| folder.rest.is_empty()))
}

#[cfg(unix)]
pub(crate) fn present(path: &Path) -> bool {
    let mut current = PathBuf::new();
    path.components().all(|part| {
        current.push(part);
        !matches!(part, std::path::Component::ParentDir)
            && std::fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.is_dir())
    })
}

/// Read-only inspection commands or locations. These are never passed to a shell.
pub const MANAGED: &[(&str, &str)] = &[
    ("uv", "uv cache dir"),
    ("Poetry", "poetry cache list"),
    ("Conda", "conda clean --tarballs --dry-run"),
    ("pnpm", "pnpm store path"),
    ("Bun", "bun pm cache"),
    ("Maven", "~/.m2/repository"),
    ("NuGet", "dotnet nuget locals all --list"),
    ("MSBuild", "obj/ · bin/"),
    ("Docker", "docker system df"),
    ("Podman", "podman system df"),
    ("Playwright", "playwright install --list"),
    ("Cypress", "cypress cache list"),
    ("Selenium", "~/.cache/selenium"),
    ("Ollama", "ollama list"),
    ("Hugging Face", "hf cache ls"),
];

#[must_use]
pub fn project_marker(folder: &str, marker: &str) -> bool {
    match folder {
        "node_modules" => marker == "package.json",
        "target" => marker == "Cargo.toml",
        ".venv" | "__pycache__" | ".pytest_cache" | ".ruff_cache" | "build" | "dist" => matches!(
            marker,
            "pyproject.toml" | "setup.py" | "setup.cfg" | "requirements.txt"
        ),
        _ => false,
    }
}

#[cfg(unix)]
pub fn processes() -> std::io::Result<Vec<String>> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-A", "-o", "comm="])
        .output()?;
    process_names(&output)
}

#[cfg(unix)]
fn process_names(output: &std::process::Output) -> std::io::Result<Vec<String>> {
    if !output.status.success() {
        return Err(std::io::Error::other("ps failed"));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| Path::new(line.trim()).file_name())
        .map(|name| name.to_string_lossy().to_lowercase())
        .collect())
}

#[cfg(windows)]
pub fn processes() -> std::io::Result<Vec<String>> {
    crate::handle::processes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn failed_snapshot_does_not_return_a_partial_process_list() {
        use std::os::unix::process::ExitStatusExt;
        let mut output = std::process::Output {
            status: std::process::ExitStatus::from_raw(1 << 8),
            stdout: b"  /usr/bin/Editor\n\nHelper  \n".to_vec(),
            stderr: Vec::new(),
        };
        assert!(process_names(&output).is_err());
        output.status = std::process::ExitStatus::from_raw(0);
        assert_eq!(process_names(&output).unwrap(), ["editor", "helper"]);
        assert!(!project_marker("unknown", "Cargo.toml"));
    }

    #[test]
    fn cache_overrides_are_absolute_and_platform_specific() {
        let home = std::env::temp_dir();
        let base = home.join("alt");
        assert_eq!(
            Platform::Linux.cache(&home, Some(Path::new("relative"))),
            home.join(".cache")
        );
        assert_eq!(
            Platform::Mac.cache(&home, Some(&base)),
            home.join("Library").join("Caches")
        );
        assert_eq!(
            Platform::Windows.cache(&home, None),
            home.join("AppData").join("Local")
        );
        for os in [Platform::Linux, Platform::Windows] {
            assert_eq!(os.cache(&home, Some(&base)), base);
        }
    }

    #[test]
    fn python_store_locations_follow_the_platform_layout() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        for (platform, uv, poetry) in [
            (Platform::Windows, "uv/cache", "pypoetry/Cache"),
            (Platform::Linux, "uv", "pypoetry"),
            (Platform::Mac, "uv", "pypoetry"),
        ] {
            let cache = platform.cache(home, None);
            let uv = if platform == Platform::Mac {
                home.join(".cache/uv")
            } else {
                cache.join(uv)
            };
            let poetry = cache.join(poetry);
            std::fs::create_dir_all(&uv).unwrap();
            std::fs::create_dir_all(&poetry).unwrap();
            assert_eq!(
                platform.stores(home, None),
                [("uv", uv), ("Poetry", poetry)]
            );
        }
    }

    #[test]
    fn managed_store_preview_detects_directories_and_rejects_linked_parents() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let cache = HOST.cache(home, Some(&home.join("local")));
        let browsers = cache.join("ms-playwright");
        std::fs::create_dir_all(&browsers).unwrap();
        let packages = home.join(".m2/repository");
        std::fs::create_dir_all(&packages).unwrap();
        let models = home.join("other/models");
        std::fs::create_dir_all(&models).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(home.join("other"), home.join(".ollama")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(home.join("other"), home.join(".ollama")).unwrap();
        assert_eq!(
            HOST.stores(home, Some(&cache)),
            [("Maven", packages), ("Playwright", browsers)]
        );
        assert!(models.is_dir());
    }

    #[cfg(windows)]
    #[test]
    fn snapshot_includes_our_process() {
        let program = std::env::current_exe().unwrap();
        let name = program
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_lowercase();
        assert!(processes().unwrap().contains(&name));
    }
}
