//! Lets only one `start` at a time work on a destination.
//!
//! A start clears its destination, and clears it again if it fails. Without the
//! reservation, one of two starts for the same place could remove the workspace
//! that the other has just handed to its caller.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

use crate::{IsoError, IsoResult};

/// An open and locked file beside the destination. It is removed when this is
/// dropped. The operating system gives up the lock of a process that dies, so a
/// file that is left behind reserves nothing.
pub struct Reservation {
    #[cfg_attr(windows, allow(dead_code, reason = "closing the file ends it"))]
    file: File,
    #[cfg_attr(windows, allow(dead_code, reason = "Windows removes the file"))]
    path: PathBuf,
}

impl Reservation {
    /// Reserve `merged` and create the directories above it. Refused while
    /// another start has it. The file is found through the directory it is in,
    /// so another path to the same place meets the same reservation.
    pub fn take(merged: &Path) -> IsoResult<Self> {
        let (Some(parent), Some(name)) = (merged.parent(), merged.file_name()) else {
            return Err(IsoError::other(format!(
                "refusing to create a workspace at {}: the path doesn't end in a name",
                merged.display()
            )));
        };
        fs::create_dir_all(parent).map_err(|err| {
            IsoError::other(format!("create parent of {}: {err}", merged.display()))
        })?;
        let mut lock_name = std::ffi::OsString::from(".");
        lock_name.push(name);
        lock_name.push(".cortexkit-cow-start");
        let path = parent.join(lock_name);
        match lock(&path) {
            Ok(Some(file)) => Ok(Self { file, path }),
            Ok(None) => Err(IsoError::other(format!(
                "another start is creating a workspace at {}",
                merged.display()
            ))),
            Err(err) => Err(IsoError::other(format!(
                "reserve {} with {}: {err}",
                merged.display(),
                path.display()
            ))),
        }
    }
}

#[cfg(unix)]
impl Drop for Reservation {
    fn drop(&mut self) {
        // Removed while it is still locked: afterwards it could be the file of
        // the next start.
        let _ = fs::remove_file(&self.path);
        // Closing isn't enough. A child process that another thread is just
        // launching holds a copy of the descriptor for a moment.
        let _ = flock(&self.file, libc::LOCK_UN);
    }
}

/// Create or open the file and lock it. `None` if somebody else has the lock.
#[cfg(unix)]
fn lock(path: &Path) -> io::Result<Option<File>> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    loop {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            answer => answer?,
        }
        // Between opening and locking, the previous owner can have removed this
        // file. A lock on it would then keep nobody away.
        let ours = file.metadata()?;
        match fs::symlink_metadata(path) {
            Ok(meta) if (meta.dev(), meta.ino()) == (ours.dev(), ours.ino()) => {
                return Ok(Some(file));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code, reason = "flock is confined to this helper")]
fn flock(file: &File, operation: libc::c_int) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor belongs to `file`, which outlives the call.
    if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Open the file so that nobody else can, and so that Windows removes it when it
/// is closed, also when the process dies. `None` if somebody else has it open.
#[cfg(windows)]
fn lock(path: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::{
        Foundation::ERROR_SHARING_VIOLATION, Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE,
    };
    let opened = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path);
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(not(any(unix, windows)))]
fn lock(_path: &Path) -> io::Result<Option<File>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
