use super::super::*;
use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Component;

#[cfg(target_os = "macos")]
#[path = "readable/acl.rs"]
mod acl;

pub(super) fn variable(index: usize) -> String {
    format!("CORTEXKIT_CONFINED_READABLE_{index}")
}

pub(super) fn prepare(options: &ConfinedHelperOptions) -> Result<Vec<PathBuf>, ConfineStartError> {
    let mut paths = Vec::new();
    for path in &options.readable {
        options.check_cancelled()?;
        let opened = open_directory(path, || options.check_cancelled().map_err(|err| err.source));
        options.check_cancelled()?;
        let (resolved, _) = opened.map_err(|error| readable_error(path, error))?;
        #[cfg(test)]
        crate::confined_helper::start_tests::after_readable_directory();
        paths.push(resolved);
    }
    options.check_cancelled()?;
    Ok(paths)
}

pub(super) fn confine() -> Result<bool, ConfineStartError> {
    let mut descriptors = Vec::new();
    let mut paths = Vec::new();
    for index in 0..MAX_READABLE_DIRECTORIES {
        let Some(value) = std::env::var_os(variable(index)) else {
            break;
        };
        let path = PathBuf::from(value);
        let (resolved, descriptor) =
            open_directory(&path, || Ok(())).map_err(|error| readable_error(&path, error))?;
        descriptors.push(descriptor);
        paths.push(resolved);
    }
    if descriptors.is_empty() {
        crate::confine_self_to_open_files().map_err(|error| {
            ConfineStartError::new(ConfineWall::UnixSelfConfinement, io::Error::other(error))
        })?;
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    let result = crate::self_confine::confine_with_reads(&descriptors);
    #[cfg(target_os = "macos")]
    let result = crate::self_confine::confine_with_reads(&paths);
    result.map_err(|error| {
        ConfineStartError::new(ConfineWall::ReadableDirectories, io::Error::other(error))
    })?;
    Ok(true)
}

fn open_directory(
    path: &Path,
    cancel: impl Fn() -> io::Result<()>,
) -> io::Result<(PathBuf, OwnedFd)> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected an absolute directory without parent components",
        ));
    }
    let mut directory = open_at(libc::AT_FDCWD, c"/")?;
    // SAFETY: geteuid has no pointer arguments.
    let caller = unsafe { libc::geteuid() };
    let mut prefix = PathBuf::from("/");
    let mut parts = path.components().skip(1).peekable();
    loop {
        cancel()?;
        verify(&directory, caller, parts.peek().is_none()).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", prefix.display()))
        })?;
        let Some(component) = parts.next() else {
            break;
        };
        let name = component.as_os_str();
        prefix.push(name);
        let name = CString::new(name.as_bytes())?;
        directory = open_at(directory.as_raw_fd(), &name).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "{} must be an existing directory, not a symlink: {error}",
                    prefix.display()
                ),
            )
        })?;
    }
    #[cfg(target_os = "macos")]
    let prefix = acl::resolved_path(&directory)?;
    Ok((prefix, directory))
}

fn open_at(parent: libc::c_int, name: &CStr) -> io::Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    let access = libc::O_PATH;
    #[cfg(target_os = "macos")]
    let access = libc::O_RDONLY;
    // SAFETY: the name is live and terminated. Success transfers ownership.
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            access | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn verify(directory: &OwnedFd, caller: libc::uid_t, target: bool) -> io::Result<()> {
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the descriptor is live and fstat initializes metadata on success.
    if unsafe { libc::fstat(directory.as_raw_fd(), metadata.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let metadata = unsafe { metadata.assume_init() };
    if metadata.st_uid != 0 && metadata.st_uid != caller {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "directory is not owned by the caller or root",
        ));
    }
    // A sticky parent can be shared (for example /tmp), because the next
    // component must itself be trusted and strangers cannot replace it.
    if metadata.st_mode & (libc::S_IWGRP | libc::S_IWOTH) != 0
        && (target || metadata.st_mode & libc::S_ISVTX == 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "directory is writable by other users",
        ));
    }
    #[cfg(target_os = "macos")]
    acl::check(directory, caller)?;
    Ok(())
}
