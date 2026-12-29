use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(windows)]
use known_folders::{KnownFolder, get_known_folder_path};
use serde_json::Value;

use super::{Error, Inventory, LIMIT, TIMEOUT, Tool};
use crate::platform;

#[cfg(windows)]
const SOCKET: &str = "npipe:////./pipe/docker_engine";
#[cfg(unix)]
const SOCKET: &str = "unix:///var/run/docker.sock";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Program {
    tool: Tool,
    file: PathBuf,
    modified: SystemTime,
    pub(super) cache: Option<PathBuf>,
}

impl Program {
    pub(super) fn find(tool: Tool, home: &Path, cache: Option<&Path>) -> Result<Self, Error> {
        #[cfg(windows)]
        if get_known_folder_path(KnownFolder::Profile).as_deref() != Some(home)
            || (tool == Tool::Uv
                && get_known_folder_path(KnownFolder::LocalAppData).as_deref() != cache)
        {
            return Err(Error::Missing);
        }
        Self::in_home(tool, home, cache)
    }

    fn in_home(tool: Tool, home: &Path, cache: Option<&Path>) -> Result<Self, Error> {
        if !trusted(home, true) {
            return Err(Error::Missing);
        }
        let (file, cache) = locate(tool, home, cache, &docker).ok_or(Error::Missing)?;
        let modified = stamp(&file)?;
        Ok(Self {
            tool,
            file,
            modified,
            cache,
        })
    }

    pub(super) fn inspect(&self, stop: &AtomicBool) -> Result<Inventory, Error> {
        let output = self.run(false, stop)?;
        self.inventory(&output)
    }

    fn inventory(&self, output: &str) -> Result<Inventory, Error> {
        match self.tool {
            Tool::Uv => output
                .trim()
                .parse()
                .map(Inventory::Cache)
                .map_err(|_| Error::Invalid),
            Tool::Conda => archives(output, self.cache.as_deref().ok_or(Error::Invalid)?)
                .map(Inventory::Archives),
            Tool::Docker => build_cache(output).map(Inventory::BuildCache),
            Tool::Ollama => Err(Error::Invalid),
        }
    }

    pub(super) fn remove(&self, stop: &AtomicBool) -> Result<(), Error> {
        let output = self.run(true, stop)?;
        if self.tool == Tool::Conda {
            archives(&output, self.cache.as_deref().ok_or(Error::Invalid)?)?;
        }
        Ok(())
    }

    fn run(&self, remove: bool, stop: &AtomicBool) -> Result<String, Error> {
        if stamp(&self.file)? != self.modified
            || self
                .cache
                .as_deref()
                .is_some_and(|path| !trusted(path, true))
        {
            return Err(Error::Changed);
        }
        if self.tool == Tool::Uv {
            check_uv_cache(self.cache.as_deref().ok_or(Error::Invalid)?)?;
        }
        #[cfg(windows)]
        let base = get_known_folder_path(KnownFolder::LocalAppData)
            .filter(|path| trusted(path, true))
            .ok_or(Error::Missing)?;
        #[cfg(unix)]
        let base = "/tmp";
        let work = tempfile::tempdir_in(base).map_err(|_| Error::Invalid)?;
        let mut command = self.command(work.path(), remove)?;
        super::active(stop)?;
        output(&mut command, (!remove).then_some(stop), TIMEOUT)
    }

    fn command(&self, work: &Path, remove: bool) -> Result<Command, Error> {
        let mut command = Command::new(&self.file);
        command
            .env_clear()
            .current_dir(work)
            .env("HOME", work)
            .env("USERPROFILE", work)
            .env("TMPDIR", work)
            .env("TEMP", work)
            .env("TMP", work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            command.env(
                "SystemRoot",
                get_known_folder_path(KnownFolder::Windows).ok_or(Error::Missing)?,
            );
        }
        match (self.tool, self.cache.as_ref()) {
            (Tool::Uv, Some(cache)) => {
                command
                    .args(["--offline", "--no-config", "--cache-dir"])
                    .arg(cache)
                    .arg("cache");
                if remove {
                    command.arg("prune");
                } else {
                    command.args(["size", "--output-format", "machine"]);
                }
            }
            (Tool::Conda, Some(cache)) => {
                let paths = std::env::join_paths([cache])
                    .ok()
                    .filter(|paths| paths == cache.as_os_str())
                    .ok_or(Error::Invalid)?;
                command
                    .env("CONDA_PKGS_DIRS", paths)
                    .env("CONDA_OFFLINE", "true")
                    .env("PYTHONNOUSERSITE", "1")
                    .env("PYTHONUTF8", "1")
                    .args(["--no-plugins", "clean", "--tarballs", "--json"])
                    .arg(if remove { "--yes" } else { "--dry-run" });
            }
            (Tool::Docker, None) => {
                command
                    .env("DOCKER_CONFIG", work)
                    .env("DOCKER_BUILDKIT", "0")
                    .args(["--host", SOCKET]);
                if remove {
                    command.args(["builder", "prune", "--force"]);
                } else {
                    command.args([
                        "system",
                        "df",
                        "--format",
                        "{{.Type}}\t{{.Size}}\t{{.Reclaimable}}",
                    ]);
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(command)
    }
}

// uv cache prune also removes centralized environments, including those still used by a project.
fn check_uv_cache(root: &Path) -> Result<(), Error> {
    let entries = root.read_dir().map_err(|_| Error::Invalid)?;
    for entry in entries {
        let entry = entry.map_err(|_| Error::Invalid)?;
        let name = entry.file_name();
        if name
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("environments-")
        {
            let path = entry.path();
            if !platform::present(&path) || !empty_directory(&path)? {
                return Err(Error::Environments);
            }
        }
    }
    Ok(())
}

fn empty_directory(path: &Path) -> Result<bool, Error> {
    Ok(path
        .read_dir()
        .map_err(|_| Error::Invalid)?
        .next()
        .is_none())
}

#[cfg(windows)]
fn trusted(path: &Path, _user_only: bool) -> bool {
    let path = dunce::simplified(path);
    path.is_absolute()
        && crate::machine::fixed_drives()
            .iter()
            .any(|drive| path.starts_with(drive))
        && platform::present(path)
}

#[cfg(unix)]
fn trusted(path: &Path, user_only: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    let user = rustix::process::geteuid().as_raw();
    path.is_absolute()
        && platform::present(path)
        && path.ancestors().all(|parent| {
            parent.symlink_metadata().is_ok_and(|meta| {
                (meta.uid() == user || (meta.uid() == 0 && (!user_only || parent != path)))
                    && meta.mode() & 0o022 == 0
            })
        })
}

fn stamp(file: &Path) -> Result<SystemTime, Error> {
    if !file.is_absolute() || !file.parent().is_some_and(|dir| trusted(dir, false)) {
        return Err(Error::Missing);
    }
    let meta = file.symlink_metadata().map_err(|_| Error::Missing)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return Err(Error::Missing);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o111 == 0
            || meta.mode() & 0o6022 != 0
            || (meta.uid() != 0 && meta.uid() != rustix::process::geteuid().as_raw())
        {
            return Err(Error::Missing);
        }
    }
    if !meta.is_file() {
        return Err(Error::Missing);
    }
    meta.modified().map_err(|_| Error::Missing)
}

#[cfg(windows)]
fn pip_uv(local: &Path) -> Option<PathBuf> {
    let python = local.join("Programs/Python");
    if !trusted(&python, true) {
        return None;
    }
    let mut versions = python
        .read_dir()
        .ok()?
        .take(64)
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name.to_str()?.strip_prefix("Python3")?;
            let minor = version.strip_suffix('t').unwrap_or(version);
            (minor.len() <= 2 && minor.bytes().all(|byte| byte.is_ascii_digit())).then_some((
                minor.parse::<u8>().ok()?,
                entry.path().join("Scripts/uv.exe"),
            ))
        })
        .collect::<Vec<_>>();
    versions.sort_unstable();
    versions
        .into_iter()
        .rev()
        .map(|(_, path)| path)
        .find(|path| stamp(path).is_ok())
}

fn locate(
    tool: Tool,
    home: &Path,
    cache: Option<&Path>,
    docker_candidates: &dyn Fn() -> Vec<PathBuf>,
) -> Option<(PathBuf, Option<PathBuf>)> {
    let suffix = std::env::consts::EXE_SUFFIX;
    match tool {
        Tool::Uv => {
            let dirs = [
                home.join(".local/bin"),
                home.join(".cargo/bin"),
                #[cfg(unix)]
                PathBuf::from("/usr/bin"),
                #[cfg(unix)]
                PathBuf::from("/usr/local/bin"),
                #[cfg(unix)]
                PathBuf::from("/opt/homebrew/bin"),
            ];
            let binary = dirs
                .iter()
                .map(|dir| dir.join(format!("uv{suffix}")))
                .find(|path| stamp(path).is_ok());
            #[cfg(windows)]
            let binary = binary.or_else(|| cache.and_then(pip_uv));
            Some((binary?, Some(platform::HOST.uv(home, cache))))
        }
        Tool::Conda => {
            #[cfg(windows)]
            let binary = "Scripts/conda.exe";
            #[cfg(unix)]
            let binary = "bin/conda";
            ["miniconda3", "anaconda3", "miniforge3", "mambaforge"]
                .iter()
                .map(|name| home.join(name))
                .find(|dir| stamp(&dir.join(binary)).is_ok())
                .map(|dir| (dir.join(binary), Some(dir.join("pkgs"))))
        }
        Tool::Docker => docker_candidates()
            .into_iter()
            .find(|path| stamp(path).is_ok())
            .map(|file| (file, None)),
        Tool::Ollama => None,
    }
}

#[cfg(windows)]
fn docker() -> Vec<PathBuf> {
    get_known_folder_path(KnownFolder::ProgramFiles)
        .into_iter()
        .map(|root| root.join(r"Docker\Docker\resources\bin\docker.exe"))
        .collect()
}

#[cfg(unix)]
fn docker() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/bin/docker"),
        PathBuf::from("/usr/local/bin/docker"),
        PathBuf::from("/Applications/Docker.app/Contents/Resources/bin/docker"),
    ]
}

fn output(
    command: &mut Command,
    cancel: Option<&AtomicBool>,
    timeout: Duration,
) -> Result<String, Error> {
    let mut child = command.spawn().map_err(|_| Error::Missing)?;
    let result = collect(&mut child, cancel, timeout);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(unix)]
fn nonblocking(stream: &ChildStdout) -> bool {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

    fcntl_getfl(stream)
        .and_then(|flags| fcntl_setfl(stream, flags | OFlags::NONBLOCK))
        .is_ok()
}

#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "only read bytes already buffered on the anonymous pipe"
)]
fn read_ready(stream: &mut ChildStdout, buffer: &mut [u8]) -> std::io::Result<usize> {
    use std::os::windows::io::AsRawHandle;
    use std::ptr::null_mut;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    let mut available = 0;
    // SAFETY: the pipe is borrowed for the call and only the byte count is requested.
    let open = unsafe {
        PeekNamedPipe(
            stream.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &raw mut available,
            null_mut(),
        )
    };
    if open == 0 {
        let error = std::io::Error::last_os_error();
        return match error.kind() {
            std::io::ErrorKind::BrokenPipe => Ok(0),
            _ => Err(error),
        };
    }
    if available == 0 {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    let len = buffer.len().min(available as usize);
    stream.read(&mut buffer[..len])
}

// A descendant may still hold stdout after the direct child has exited.
fn collect(
    child: &mut Child,
    cancel: Option<&AtomicBool>,
    timeout: Duration,
) -> Result<String, Error> {
    let pipe = child.stdout.take();
    #[cfg(unix)]
    let pipe = pipe.filter(nonblocking);
    let mut pipe = pipe.ok_or(Error::Invalid)?;
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        if cancel.is_some_and(|stop| super::active(stop).is_err()) {
            return Err(Error::Changed);
        }
        if start.elapsed() >= timeout {
            return Err(Error::Timeout);
        }
        let finished = match child.try_wait() {
            Ok(Some(status)) if status.success() => true,
            Ok(None) => false,
            _ => return Err(Error::Invalid),
        };
        #[cfg(windows)]
        let read = read_ready(&mut pipe, &mut buffer);
        #[cfg(unix)]
        let read = pipe.read(&mut buffer);
        match read {
            Ok(0) if finished => return String::from_utf8(bytes).map_err(|_| Error::Invalid),
            Ok(0) => {}
            Ok(len) if (bytes.len() + len) as u64 <= LIMIT => {
                bytes.extend_from_slice(&buffer[..len]);
                continue;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            _ => return Err(Error::Invalid),
        }
        thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn archives(output: &str, cache: &Path) -> Result<u64, Error> {
    let result: Value = serde_json::from_str(output).map_err(|_| Error::Invalid)?;
    let tarballs = &result["tarballs"];
    if result["success"] != true || !tarballs["warnings"].as_array().is_some_and(Vec::is_empty) {
        return Err(Error::Invalid);
    }
    let dirs = tarballs["pkgs_dirs"].as_object().ok_or(Error::Invalid)?;
    let size = tarballs["total_size"].as_u64().ok_or(Error::Invalid)?;
    if (size > 0 && dirs.is_empty()) || dirs.keys().any(|path| Path::new(path) != cache) {
        return Err(Error::Invalid);
    }
    Ok(size)
}

pub(super) fn build_cache(output: &str) -> Result<String, Error> {
    let mut rows = output
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(kind, _)| kind.eq_ignore_ascii_case("Build Cache"));
    let (_, value) = rows.next().ok_or(Error::Invalid)?;
    let (size, reclaimable) = value.split_once('\t').ok_or(Error::Invalid)?;
    let reclaimable = reclaimable
        .split_whitespace()
        .next()
        .ok_or(Error::Invalid)?;
    if rows.next().is_some() {
        return Err(Error::Invalid);
    }
    if amount(size)? == 0.0 || amount(reclaimable)? == 0.0 {
        return Ok(String::new());
    }
    Ok(size.to_owned())
}

fn amount(size: &str) -> Result<f64, Error> {
    let number = size.trim_end_matches(|ch: char| ch.is_ascii_alphabetic());
    let unit = &size[number.len()..];
    let bytes = number.parse::<f64>().map_err(|_| Error::Invalid)?;
    if !bytes.is_finite()
        || bytes < 0.0
        || size.len() > 24
        || !matches!(unit, "B" | "kB" | "MB" | "GB" | "TB" | "PB" | "EB")
    {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

#[cfg(test)]
mod execution;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_environments_keep_uv_prune_out_of_the_cache() {
        let root = tempfile::tempdir().unwrap();
        let environments = root.path().join("environments-v2");
        std::fs::create_dir(root.path().join("wheels-v1")).unwrap();
        std::fs::create_dir(&environments).unwrap();
        assert_eq!(check_uv_cache(root.path()), Ok(()));
        std::fs::create_dir(environments.join("project")).unwrap();
        assert_eq!(check_uv_cache(root.path()), Err(Error::Environments));
        std::fs::write(root.path().join("Environments-v3"), b"not a directory").unwrap();
        std::fs::remove_dir(environments.join("project")).unwrap();
        assert_eq!(check_uv_cache(root.path()), Err(Error::Environments));
    }

    #[cfg(windows)]
    #[test]
    fn pip_installation_is_limited_to_python_version_directories() {
        let local = tempfile::tempdir().unwrap();
        let programs = local.path().join("Programs/Python");
        for folder in ["Python39", "Python314", "Python3-other"] {
            let scripts = programs.join(folder).join("Scripts");
            std::fs::create_dir_all(&scripts).unwrap();
            std::fs::write(scripts.join("uv.exe"), b"stub").unwrap();
        }
        assert_eq!(
            pip_uv(local.path()),
            Some(programs.join("Python314/Scripts/uv.exe"))
        );
    }

    #[test]
    fn only_local_commands_are_built_and_inspection_never_prunes() {
        let work = tempfile::tempdir().unwrap();
        let cache = work.path().join("cache");
        let mut invalid = Program {
            tool: Tool::Conda,
            file: work.path().join("stub"),
            modified: SystemTime::UNIX_EPOCH,
            cache: Some(cache.join(if cfg!(windows) { "one;two" } else { "one:two" })),
        };
        assert!(matches!(
            invalid.command(work.path(), true),
            Err(Error::Invalid)
        ));
        invalid.cache = None;
        assert!(matches!(
            invalid.command(work.path(), true),
            Err(Error::Invalid)
        ));
        let args = |tool, remove| {
            let program = Program {
                tool,
                file: work.path().join("stub"),
                modified: SystemTime::UNIX_EPOCH,
                cache: (tool != Tool::Docker).then(|| cache.clone()),
            };
            let command = program.command(work.path(), remove).unwrap();
            assert_eq!(command.get_current_dir(), Some(work.path()));
            assert!(
                !command
                    .get_envs()
                    .any(|(key, _)| key == "PATH" || key == "DOCKER_CONTEXT")
            );
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            args(Tool::Docker, false),
            [
                "--host",
                SOCKET,
                "system",
                "df",
                "--format",
                "{{.Type}}\t{{.Size}}\t{{.Reclaimable}}"
            ]
        );
        assert_eq!(
            args(Tool::Docker, true),
            ["--host", SOCKET, "builder", "prune", "--force"]
        );
        for (remove, mode) in [(false, "--dry-run"), (true, "--yes")] {
            assert_eq!(
                args(Tool::Conda, remove),
                ["--no-plugins", "clean", "--tarballs", "--json", mode]
            );
        }
        assert_eq!(
            args(Tool::Uv, true),
            [
                "--offline",
                "--no-config",
                "--cache-dir",
                &cache.to_string_lossy(),
                "cache",
                "prune"
            ]
        );
        assert_eq!(
            args(Tool::Uv, false)[4..],
            ["cache", "size", "--output-format", "machine"]
        );
    }
}
