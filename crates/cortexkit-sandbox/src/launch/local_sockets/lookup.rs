//! Finds the socket that a path names, and what the lists say about it.

use super::kernel::{check, number};
use super::moved_sockets::MovedSockets;
use super::session_sockets::SessionSockets;
use crate::profile::SocketPlaces;
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Where a path leads that the command may use.
#[derive(Debug)]
pub(super) enum Place {
    /// The very file that was compared with the list.
    Listed(File),
    /// Its index in the caller's list.
    Announced(usize),
}

/// How often a lookup starts anew if a file appears while it looks.
const TRIES: usize = 8;

/// Look the path up. The error is the one that the command gets: the kernel's own
/// only for a path in the lists, so that it learns nothing about others.
pub(super) fn find(
    places: &SocketPlaces,
    session: &SessionSockets,
    moved: &MovedSockets,
    path: &Path,
) -> Result<Place, i32> {
    for _ in 0..TRIES {
        match open(libc::AT_FDCWD, path.as_os_str().as_bytes(), 0) {
            Ok(file) => return judge(places, session, moved, file),
            Err(_) => {
                if let Some(errno) = missing(places, path) {
                    return Err(errno);
                }
            }
        }
    }
    Err(libc::EPERM)
}

fn judge(
    places: &SocketPlaces,
    session: &SessionSockets,
    moved: &MovedSockets,
    file: File,
) -> Result<Place, i32> {
    let path = lies_at(&file).ok_or(libc::EPERM)?;
    if let Some(index) = places.announced(&path) {
        return Ok(Place::Announced(index));
    }
    if !places.covers(&path) {
        return Err(libc::EPERM);
    }
    let status = file.metadata().map_err(|_| libc::EPERM)?;
    if session.contains(&status) || moved.contains(places, &file, &status) {
        return Err(libc::EPERM);
    }
    Ok(Place::Listed(file))
}

/// Why a path can't be opened. `None` if it can be by now.
///
/// The error is made anew from the last folder on the way that exists, and only
/// if that folder is in the lists. The first attempt's error doesn't do: a link in
/// a listed folder could have led it elsewhere.
fn missing(places: &SocketPlaces, path: &Path) -> Option<i32> {
    let bytes = path.as_os_str().as_bytes();
    let slashes = (0..bytes.len()).rev().filter(|at| bytes[*at] == b'/');
    for at in slashes {
        let head = if at == 0 { &b"/"[..] } else { &bytes[..at] };
        let Ok(folder) = open(libc::AT_FDCWD, head, 0) else {
            continue;
        };
        let rest = &bytes[at + 1..];
        let Some(lies_at) = lies_at(&folder) else {
            return Some(libc::EPERM);
        };
        // A path that starts with a slash would replace the folder.
        let slashes = rest.iter().take_while(|byte| **byte == b'/').count();
        let whole = lies_at.join(OsStr::from_bytes(&rest[slashes..]));
        if !places.covers(&lies_at) && places.announced(&whole).is_none() {
            return Some(libc::EPERM);
        }
        let name = match rest.split(|byte| *byte == b'/').next() {
            None | Some(b"") => b".",
            Some(name) => name,
        };
        return match open(folder.as_raw_fd(), name, libc::O_NOFOLLOW) {
            Err(errno) => Some(errno),
            Ok(file) if file.metadata().is_ok_and(|status| !status.is_symlink()) => None,
            Ok(_) => Some(libc::EPERM),
        };
    }
    Some(libc::EPERM)
}

/// Open a name without any right to its contents.
fn open(folder: RawFd, name: &[u8], flags: libc::c_int) -> Result<File, i32> {
    let name = CString::new(name).map_err(|_| libc::EPERM)?;
    let flags = flags | libc::O_PATH | libc::O_CLOEXEC;
    // SAFETY: `name` ends with a zero byte and outlives the call.
    let file = check(unsafe { libc::openat(folder, name.as_ptr(), flags) })
        .map_err(|error| number(&error))?;
    // SAFETY: `openat` returned a new descriptor.
    Ok(unsafe { File::from_raw_fd(file) })
}

/// The path by which this process opens the very file behind a descriptor.
pub(super) fn path_to(file: &File) -> PathBuf {
    format!("/proc/self/fd/{}", file.as_raw_fd()).into()
}

/// Where the file lies, with all links resolved. `None` if it lies nowhere, or
/// not in this process's view of the folders.
fn lies_at(file: &File) -> Option<PathBuf> {
    let path = std::fs::read_link(path_to(file)).ok()?;
    // The kernel's text alone doesn't say enough: a removed file has a path with
    // an addition, and one from a tree that a program has detached has a path
    // that starts at that tree. So the path must lead to this file.
    let (file, there) = (
        file.metadata().ok()?,
        std::fs::symlink_metadata(&path).ok()?,
    );
    ((file.dev(), file.ino()) == (there.dev(), there.ino())).then_some(path)
}

#[cfg(test)]
#[test]
fn a_removed_file_lies_nowhere_even_if_its_text_is_a_name() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    let path = folder.join("socket");
    std::fs::write(&path, "").unwrap();
    let file = File::open(&path).unwrap();
    assert_eq!(lies_at(&file), Some(path.clone()));

    std::fs::remove_file(&path).unwrap();
    std::fs::write(folder.join("socket (deleted)"), "").unwrap();
    assert_eq!(lies_at(&file), None);
}
