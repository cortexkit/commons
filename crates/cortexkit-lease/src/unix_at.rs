use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
};

use crate::{verify_private_handle, NotPrivate};

pub(super) fn create_private_file_at(dir: &File, name: &OsStr) -> io::Result<File> {
    open_at(
        dir,
        &CString::new(name.as_bytes())?,
        libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
        0o600,
    )
}

pub(super) fn create_private_dir_at(dir: &File, name: &OsStr) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    // SAFETY: dir owns its descriptor, and name is a live NUL-terminated component.
    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // mkdirat supplies no fd or identity. Compare the first identity we can
    // observe with the opened directory's, and do not open a replacement link.
    let entry = stat_at(dir, &name)?;
    let file = open_at(dir, &name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
    let mut opened = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: file owns the fd, and opened is a correctly sized writable output.
    if unsafe { libc::fstat(file.as_raw_fd(), opened.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstat initialized opened on success.
    let opened = unsafe { opened.assume_init() };
    if (entry.st_dev, entry.st_ino) != (opened.st_dev, opened.st_ino) {
        return Err(io::Error::other("directory entry changed while opening it"));
    }
    verify_private_handle(&file).map_err(|error| match error {
        NotPrivate::Io(error) => error,
        error => io::Error::new(io::ErrorKind::PermissionDenied, error),
    })?;
    Ok(file)
}

pub(super) fn remove_at(dir: &File, name: &OsStr) -> io::Result<()> {
    let name = CString::new(name.as_bytes())?;
    let entry = stat_at(dir, &name)?;
    // On 32-bit Android st_mode is wider than mode_t. The file type fits both.
    let mode = entry.st_mode as libc::mode_t;
    let flags = if mode & libc::S_IFMT == libc::S_IFDIR {
        libc::AT_REMOVEDIR
    } else {
        0
    };
    // SAFETY: dir owns its descriptor. name is NUL-terminated and lives through
    // the call. unlinkat does not follow the final component, even for directories.
    if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), flags) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn open_at(dir: &File, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
    // SAFETY: dir owns its descriptor. name is NUL-terminated and lives through
    // the call. The variadic mode is passed with C integer promotion, as on
    // platforms where mode_t is narrower than int.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor, transferred exclusively to File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn stat_at(dir: &File, name: &CStr) -> io::Result<libc::stat> {
    let mut entry = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: dir owns its fd, name is NUL-terminated, and entry is a correctly
    // sized writable output. No-follow inspects the final entry itself.
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            entry.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == -1
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat initialized entry on success.
    Ok(unsafe { entry.assume_init() })
}
