//! What the operating system says about a database file. Nothing here takes a
//! lock or keeps another program from opening the file.

use std::{fs::File, io, path::Path};

/// Whether another process has a SQLite connection to the database that has
/// read or written in WAL mode, or is reading or writing now. An idle connection
/// in rollback-journal mode holds no lock and isn't seen.
#[cfg(unix)]
pub(super) fn open_elsewhere(database: &Path) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    let file = File::open(database)?;
    // SAFETY: an all-zero `flock` is valid: it covers the whole file from its start.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    // F_GETLK only describes a lock that would refuse this one.
    // SAFETY: the descriptor and the writable structure live through the call.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let unlocked: libc::c_short = libc::F_UNLCK as _;
    Ok(lock.l_type != unlocked)
}

/// Whether another process keeps the database open.
///
/// SQLite's shared locks can't be seen on Windows without trying to lock, so
/// this asks which processes have the file open.
#[cfg(windows)]
pub(super) fn open_elsewhere(database: &Path) -> io::Result<bool> {
    let file = attributes_only(database)?;
    // Virus scanners and the search index open a file for a moment after it was
    // written. A program that uses the store has it open every time.
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !processes_using(&file)?
            .iter()
            .any(|&process| process != std::process::id() as usize)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(windows)]
fn processes_using(file: &File) -> io::Result<Vec<usize>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::{
        Wdk::Storage::FileSystem::{FileProcessIdsUsingFileInformation, NtQueryInformationFile},
        Win32::{
            Foundation::{RtlNtStatusToDosError, STATUS_INFO_LENGTH_MISMATCH},
            System::IO::IO_STATUS_BLOCK,
        },
    };

    // The answer is a 32-bit count, padding, and that many process ids, each as
    // wide as a pointer.
    let mut buffer = vec![0usize; 64];
    loop {
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: the handle is open, and the status block and the aligned buffer
        // of the given length are writable through this synchronous call.
        let result = unsafe {
            NtQueryInformationFile(
                file.as_raw_handle(),
                &mut status,
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&buffer[..]) as u32,
                FileProcessIdsUsingFileInformation,
            )
        };
        if result == STATUS_INFO_LENGTH_MISMATCH && buffer.len() < 1 << 16 {
            buffer = vec![0; buffer.len() * 2];
            continue;
        }
        if result < 0 {
            // SAFETY: this only translates a number.
            let code = unsafe { RtlNtStatusToDosError(result) };
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let count = buffer[0] as u32 as usize;
        return Ok(buffer.into_iter().skip(1).take(count).collect());
    }
}

/// Opens a file for questions about it. Such a handle never conflicts with
/// another program's.
#[cfg(windows)]
fn attributes_only(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)
}

/// Whether another computer can have the file open too. Locks taken there can't
/// be seen here.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn on_network(database: &Path) -> io::Result<bool> {
    // From linux/magic.h and the filesystems' own sources. FUSE and 9p are here
    // because sshfs and folders shared with a virtual machine use them.
    const NETWORK: [u32; 13] = [
        0x0000_6969, // NFS
        0x0000_517B, // SMB
        0xFF53_4D42, // CIFS
        0xFE53_4D42, // SMB 2
        0x6573_5546, // FUSE, virtiofs
        0x0102_1997, // 9p
        0x00C3_6400, // Ceph
        0x5346_414F, // AFS
        0x6B41_4653, // kAFS
        0x7375_7245, // Coda
        0x0116_1970, // GFS2
        0x7461_636F, // OCFS2
        0x0BD0_0BD0, // Lustre
    ];
    Ok(NETWORK.contains(&(statfs(database)?.f_type as u32)))
}

/// Whether another computer can have the file open too. Locks taken there can't
/// be seen here.
#[cfg(target_vendor = "apple")]
pub(super) fn on_network(database: &Path) -> io::Result<bool> {
    Ok(statfs(database)?.f_flags & libc::MNT_LOCAL as u32 == 0)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn statfs(path: &Path) -> io::Result<libc::statfs> {
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: an all-zero `statfs` is valid, and the call writes no more than one.
    let mut answer: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the path is NUL-terminated and both live through the call.
    if unsafe { libc::statfs(path.as_ptr(), &mut answer) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(answer)
}

/// Whether another computer can have the file open too. Locks taken there can't
/// be seen here.
#[cfg(windows)]
pub(super) fn on_network(database: &Path) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{
        FileRemoteProtocolInfo, GetFileInformationByHandleEx, FILE_REMOTE_PROTOCOL_INFO,
    };

    // The path is canonical, so it names the server even if the store was given
    // with the drive letter of a network drive.
    if let Some(Component::Prefix(prefix)) = database.components().next() {
        if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)) {
            return Ok(true);
        }
    }
    let file = attributes_only(database)?;
    let mut answer = FILE_REMOTE_PROTOCOL_INFO::default();
    // Windows answers this question only for a file it reaches over a network,
    // but not every version answers it for each of them.
    // SAFETY: the handle is open and the buffer of the given size is writable.
    Ok(unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileRemoteProtocolInfo,
            (&mut answer as *mut FILE_REMOTE_PROTOCOL_INFO).cast(),
            std::mem::size_of_val(&answer) as u32,
        )
    } != 0)
}

/// `cortexkit-lease` can't ask about its lease on these systems either, so no
/// store is read there.
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
pub(super) fn on_network(_: &Path) -> io::Result<bool> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    use super::*;

    /// Every Mac mounts its automatic home folders on a filesystem that isn't
    /// local, which stands in for a network one here.
    #[test]
    fn a_filesystem_that_is_not_local_counts_as_a_network_one() {
        assert!(on_network(Path::new("/System/Volumes/Data/home")).unwrap());
        assert!(!on_network(&std::env::temp_dir()).unwrap());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_names_a_server_is_on_a_network() {
        assert!(on_network(Path::new(r"\\?\UNC\server.example\share\store.db")).unwrap());
        assert!(!on_network(&std::env::current_exe().unwrap().canonicalize().unwrap()).unwrap());
    }
}
