//! The Win32 and NT calls of the crate, each behind a safe function.

#![expect(
    unsafe_code,
    reason = "a directory held by handle and the token of the process need Win32 and NT calls"
)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_DISPOSITION,
    NTCREATEFILE_CREATE_OPTIONS, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    HANDLE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_TAG_INFO, FILE_CASE_SENSITIVE_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_NAME_NORMALIZED,
    FileAttributeTagInfo, FileCaseSensitiveInfo, FileDispositionInfoEx, FileIdExtdDirectoryInfo,
    FileIdExtdDirectoryRestartInfo, FileIdInfo, FileNormalizedNameInfo,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, OPEN_EXISTING,
    SetFileInformationByHandle, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub(super) fn rename(
    handle: &OwnedHandle,
    parent: &OwnedHandle,
    destination: &[u16],
) -> io::Result<()> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
    };
    let offset = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
    let length = size_of_val(destination);
    let mut storage = vec![0_u64; (size_of::<FILE_RENAME_INFORMATION>() + length).div_ceil(8)];
    let size = u32::try_from(size_of_val(storage.as_slice())).map_err(io::Error::other)?;
    let bytes = u32::try_from(length).map_err(io::Error::other)?;
    let start = storage.as_mut_ptr().cast::<u8>();
    let info = start.cast::<FILE_RENAME_INFORMATION>();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: storage holds the aligned header and UTF-16 tail. Both handles live through this synchronous call.
    let status = unsafe {
        (*info).RootDirectory = parent.as_raw_handle();
        (*info).FileNameLength = bytes;
        ptr::copy_nonoverlapping(destination.as_ptr().cast::<u8>(), start.add(offset), length);
        NtSetInformationFile(
            handle.as_raw_handle(),
            &raw mut status_block,
            info.cast(),
            size,
            FileRenameInformation,
        )
    };
    check_status(status)
}

fn check_status(status: i32) -> io::Result<()> {
    if status < 0 {
        // SAFETY: the function only converts one number into another.
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(io::Error::from_raw_os_error(code.cast_signed()));
    }
    Ok(())
}

pub(crate) fn processes() -> io::Result<Vec<String>> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: a process snapshot takes no pointers and ignores the process id.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    (raw != INVALID_HANDLE_VALUE)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)?;
    // SAFETY: the successful call returned an owned snapshot.
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or_default(),
        ..PROCESSENTRY32W::default()
    };
    let mut names = Vec::new();
    // SAFETY: the snapshot is live and the output has the size in dwSize.
    let mut more = unsafe { Process32FirstW(raw, &raw mut entry) };
    while more != 0 {
        let units = entry
            .szExeFile
            .split(|unit| *unit == 0)
            .next()
            .unwrap_or_default();
        names.push(String::from_utf16_lossy(units).to_lowercase());
        // SAFETY: same valid snapshot and writable entry as on the first call.
        more = unsafe { Process32NextW(raw, &raw mut entry) };
    }
    let error = io::Error::last_os_error();
    (error.raw_os_error()
        == Some(windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES.cast_signed()))
    .then_some(names)
    .ok_or(error)
}

/// Fills `storage` with the `TOKEN_USER` of the process: a pointer to the id that follows it.
pub(crate) fn user_of_the_process(storage: &mut [u64]) -> io::Result<()> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: the handle of the own process is always valid, and `token` takes one handle.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) };
    (opened != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)?;
    // SAFETY: the call succeeded, so `token` is valid and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let (raw, class) = (token.as_raw_handle(), TokenUser);
    let size = u32::try_from(size_of_val(storage)).unwrap_or(0);
    let mut needed = 0;
    // SAFETY: `storage` is writable for `size` bytes and aligned for a pointer, the token is open.
    let filled = unsafe {
        GetTokenInformation(
            raw,
            class,
            storage.as_mut_ptr().cast(),
            size,
            &raw mut needed,
        )
    };
    (filled != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

/// Opens what `path` names without following a link at its end. The terminator is added here.
pub(super) fn open_path(
    mut path: Vec<u16>,
    access: FILE_ACCESS_RIGHTS,
    share: u32,
) -> io::Result<OwnedHandle> {
    path.push(0);
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            share,
            ptr::null(),
            OPEN_EXISTING,
            flags,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so `handle` is valid and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Opens what `name` names inside `root` without following a link. The caller sees to it that
/// `name` is one name.
pub(super) fn open_in(
    root: &OwnedHandle,
    name: &str,
    access: FILE_ACCESS_RIGHTS,
    share: u32,
    options: NTCREATEFILE_CREATE_OPTIONS,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
) -> io::Result<OwnedHandle> {
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    let too_long = |_| io::Error::from(io::ErrorKind::InvalidInput);
    let length = u16::try_from(wide.len() * 2).map_err(too_long)?;
    let unicode = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: u32::try_from(size_of::<OBJECT_ATTRIBUTES>()).unwrap_or(0),
        RootDirectory: root.as_raw_handle(),
        ObjectName: &raw const unicode,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: ptr::null(),
        SecurityQualityOfService: ptr::null(),
    };
    // Relative opens must respect the ACL even if the process has backup privileges.
    let options = options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT;
    let mut handle: HANDLE = ptr::null_mut();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: every pointer is to a live local, `unicode` describes `wide`, the root is open.
    let status = unsafe {
        NtCreateFile(
            &raw mut handle,
            access,
            &raw const attributes,
            &raw mut status_block,
            ptr::null(),
            0,
            share,
            disposition,
            options,
            ptr::null(),
            0,
        )
    };
    check_status(status)?;
    // SAFETY: the call succeeded, so `handle` is valid and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Part {
    First,
    Next,
}

/// Fills `bytes`, which must start at a multiple of eight, with a part of the listing of `handle`.
pub(super) fn list(handle: &OwnedHandle, part: Part, bytes: &mut [u8]) -> io::Result<()> {
    if bytes.as_ptr().align_offset(8) != 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    let class = match part {
        Part::First => FileIdExtdDirectoryRestartInfo,
        Part::Next => FileIdExtdDirectoryInfo,
    };
    let size = u32::try_from(bytes.len()).unwrap_or(0);
    let raw = handle.as_raw_handle();
    // SAFETY: `bytes` is writable for `size` bytes, 8-aligned, and the handle is open.
    let filled =
        unsafe { GetFileInformationByHandleEx(raw, class, bytes.as_mut_ptr().cast(), size) };
    (filled != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

/// Fills `words` with the length in bytes of the normalized name of `handle`, then the name.
pub(super) fn name(handle: &OwnedHandle, words: &mut [u32]) -> io::Result<()> {
    let class = FileNormalizedNameInfo;
    let size = u32::try_from(size_of_val(words)).unwrap_or(0);
    let raw = handle.as_raw_handle();
    // SAFETY: `words` is writable for `size` bytes, 4-aligned, and the handle is open.
    let filled =
        unsafe { GetFileInformationByHandleEx(raw, class, words.as_mut_ptr().cast(), size) };
    (filled != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

/// How many UTF-16 units the path of `handle` has. More than `buffer` holds means none were
/// written.
pub(super) fn final_path(handle: &OwnedHandle, buffer: &mut [u16]) -> io::Result<usize> {
    let capacity = u32::try_from(buffer.len()).unwrap_or(0);
    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
    let raw = handle.as_raw_handle();
    // SAFETY: `buffer` is writable for `capacity` UTF-16 units and the handle is open.
    let length = unsafe { GetFinalPathNameByHandleW(raw, buffer.as_mut_ptr(), capacity, flags) };
    let length = usize::try_from(length).ok().filter(|&length| length != 0);
    length.ok_or_else(io::Error::last_os_error)
}

pub(super) fn dispose(handle: &OwnedHandle) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    let size = u32::try_from(size_of::<FILE_DISPOSITION_INFO_EX>()).unwrap_or(0);
    let raw = handle.as_raw_handle();
    // SAFETY: `info` is readable for `size` bytes, the class matches it, the handle is open.
    let done = unsafe {
        SetFileInformationByHandle(
            raw,
            FileDispositionInfoEx,
            ptr::from_ref(&info).cast(),
            size,
        )
    };
    (done != 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

pub(super) fn attributes(handle: &OwnedHandle) -> io::Result<u32> {
    // SAFETY: the class fills a `FILE_ATTRIBUTE_TAG_INFO`, which is two integers.
    let info = unsafe { query::<FILE_ATTRIBUTE_TAG_INFO>(handle, FileAttributeTagInfo) }?;
    Ok(info.FileAttributes)
}

pub(super) fn case_flags(handle: &OwnedHandle) -> io::Result<u32> {
    // SAFETY: the class fills a `FILE_CASE_SENSITIVE_INFO`, which is one integer.
    let info = unsafe { query::<FILE_CASE_SENSITIVE_INFO>(handle, FileCaseSensitiveInfo) }?;
    Ok(info.Flags)
}

/// The serial number of the volume and the id of the file or directory on it.
pub(super) fn id(handle: &OwnedHandle) -> io::Result<(u64, [u8; 16])> {
    // SAFETY: the class fills a `FILE_ID_INFO`, which is integers and a byte array.
    let info = unsafe { query::<FILE_ID_INFO>(handle, FileIdInfo) }?;
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

/// # Safety
///
/// `T` must be the C struct `class` fills, and every bit pattern must be a valid `T`.
unsafe fn query<T: Copy + Default>(
    handle: &OwnedHandle,
    class: FILE_INFO_BY_HANDLE_CLASS,
) -> io::Result<T> {
    let mut value = T::default();
    let size = u32::try_from(size_of::<T>()).unwrap_or(0);
    let raw = handle.as_raw_handle();
    // SAFETY: `value` is writable for `size` bytes and the handle is open.
    let filled =
        unsafe { GetFileInformationByHandleEx(raw, class, ptr::from_mut(&mut value).cast(), size) };
    let value = (filled != 0).then_some(value);
    value.ok_or_else(io::Error::last_os_error)
}

#[cfg(test)]
pub(super) mod testing {
    use std::mem::offset_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::{fs, io, ptr};

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfoEx, SetFileInformationByHandle,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    /// How many handles the process holds open.
    pub fn handles() -> u32 {
        let mut count = 0;
        // SAFETY: the handle of the own process is always valid, and `count` takes one number.
        let counted = unsafe { GetProcessHandleCount(GetCurrentProcess(), &raw mut count) };
        assert_ne!(counted, 0);
        count
    }

    /// Renames by handle, as another program would while a scan holds its own handles.
    pub fn rename(file: &fs::File, target: &Path, flags: u32) -> io::Result<()> {
        let name: Vec<u16> = target.as_os_str().encode_wide().collect();
        let size = offset_of!(FILE_RENAME_INFO, FileName) + name.len() * 2 + 2;
        let mut storage = vec![0_u64; size.div_ceil(8)];
        let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        // SAFETY: `storage` is zeroed, 8-aligned and holds the header, the name and a terminator.
        let done = unsafe {
            (*info).Anonymous.Flags = flags;
            (*info).FileNameLength = u32::try_from(name.len() * 2).unwrap();
            let first = (&raw mut (*info).FileName).cast::<u16>();
            ptr::copy_nonoverlapping(name.as_ptr(), first, name.len());
            let size = u32::try_from(size).unwrap();
            SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfoEx, info.cast(), size)
        };
        (done != 0)
            .then_some(())
            .ok_or_else(io::Error::last_os_error)
    }
}
