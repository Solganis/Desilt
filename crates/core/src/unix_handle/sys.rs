//! Unix operations outside rustix's descriptor API.

#![expect(unsafe_code, reason = "the native directory queries and effective uid")]

use std::io;
use std::path::PathBuf;

use rustix::fd::{AsRawFd, OwnedFd};
use rustix::fs::{OFlags, Stat};

#[cfg(target_os = "linux")]
pub(super) const INSPECT: OFlags = OFlags::PATH;

#[cfg(target_os = "macos")]
pub(super) const INSPECT: OFlags = OFlags::from_bits_retain(libc::O_EVTONLY.cast_unsigned());

pub(super) fn effective_user() -> libc::uid_t {
    // SAFETY: there are no arguments or borrowed resources.
    unsafe { libc::geteuid() }
}

#[cfg(target_os = "linux")]
pub(super) fn volume(stat: &Stat) -> u64 {
    stat.st_dev
}

#[cfg(target_os = "macos")]
pub(super) fn volume(stat: &Stat) -> u64 {
    u64::from(stat.st_dev.cast_unsigned())
}

#[cfg(target_os = "linux")]
pub(super) fn opened_path(fd: &OwnedFd) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd()))
}

#[cfg(target_os = "macos")]
pub(super) fn opened_path(fd: &OwnedFd) -> io::Result<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut name = [0_u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes a NUL-terminated path to a live PATH_MAX-byte buffer.
    let result = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETPATH, name.as_mut_ptr()) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    let end = name
        .iter()
        .position(|&byte| byte == 0)
        .ok_or(io::ErrorKind::InvalidData)?;
    Ok(PathBuf::from(OsStr::from_bytes(&name[..end])))
}

// Linux has no portable query across its case-folding filesystems. Match exactly when unknown.
#[cfg(target_os = "linux")]
pub(super) fn case_sensitivity(_fd: &OwnedFd) -> bool {
    true
}

#[cfg(target_os = "macos")]
pub(super) fn case_sensitivity(fd: &OwnedFd) -> bool {
    // SAFETY: the descriptor is held open and fpathconf takes no pointers.
    let flag = unsafe { libc::fpathconf(fd.as_raw_fd(), libc::_PC_CASE_SENSITIVE) };
    flag != 0
}
