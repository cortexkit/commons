//! Asks whether an exclusive lease lock is held, without taking a lock.
//!
//! `fs2` locks with `flock` on Unix and `LockFileEx` on Windows. Taking the
//! lock to find out, even for a moment, would make a module that starts in that
//! moment refuse to start.

use std::{io, path::PathBuf};

/// Whether any of `leases` has an exclusive lock. A file that no longer exists
/// is skipped.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn any_locked(leases: &[PathBuf]) -> io::Result<bool> {
    // Linux has no call that asks about an `flock`: `F_GETLK` sees only the
    // `fcntl` kinds. The kernel's own list names every lock's file instead.
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
    let mut files = Vec::new();
    for path in leases {
        match linux::file_id(path, &mounts) {
            Ok(id) => files.push(id),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    if files.is_empty() {
        return Ok(false);
    }
    for pass in 0..linux::PASSES {
        if linux::lists_exclusive_flock(&linux::read_locks(pass)?, &files) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux {
    use std::{
        fs::{File, OpenOptions},
        io::{self, Read},
        os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
        path::Path,
    };

    /// A file as `/proc/locks` names it.
    pub(super) struct FileId {
        /// Major and minor number of the mounted filesystem's own device, which
        /// is not the device `stat` reports on btrfs. `None` if the mount isn't
        /// listed; then the inode number alone decides, so a lock on another
        /// filesystem can be mistaken for this one, but none is overlooked.
        device: Option<(u32, u32)>,
        inode: u64,
    }

    pub(super) fn file_id(path: &Path, mounts: &str) -> io::Result<FileId> {
        // O_PATH names the file without opening its contents.
        let file: File = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(path)?;
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
        let mount = info
            .lines()
            .find_map(|line| line.strip_prefix("mnt_id:"))
            .map(str::trim);
        Ok(FileId {
            device: mount.and_then(|mount| mount_device(mounts, mount)),
            inode: file.metadata()?.ino(),
        })
    }

    /// How often to read the list before a lock counts as not held.
    pub(super) const PASSES: usize = 8;

    /// The kernel's list of locks.
    ///
    /// One read call returns up to about a page of the list as it is at one
    /// moment, but no more entries than the buffer has room for. The next call
    /// finds its place by counting entries, so if an earlier lock goes away
    /// between two calls, the entry at that place is missed. Large buffers make
    /// such places rare, and each pass has them at other entries because its
    /// first call asks for another length.
    pub(super) fn read_locks(pass: usize) -> io::Result<String> {
        let mut file = File::open("/proc/locks")?;
        let mut buffer = vec![0; 1 << 16];
        let mut locks = Vec::new();
        let mut room = 512 * (pass + 1);
        loop {
            match file.read(&mut buffer[..room])? {
                0 => break,
                length => locks.extend_from_slice(&buffer[..length]),
            }
            room = buffer.len();
        }
        String::from_utf8(locks).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// The `major:minor` of a line `<mount> <parent> <major>:<minor> ...`.
    fn mount_device(mounts: &str, mount: &str) -> Option<(u32, u32)> {
        mounts.lines().find_map(|line| {
            let mut fields = line.split(' ');
            if fields.next() != Some(mount) {
                return None;
            }
            let (major, minor) = fields.nth(1)?.split_once(':')?;
            Some((major.parse().ok()?, minor.parse().ok()?))
        })
    }

    /// Lines look like `7: FLOCK  ADVISORY  WRITE 4242 08:01:131 0 EOF`, with the
    /// device in hexadecimal. A waiter has `->` after the number and is not a
    /// holder.
    pub(super) fn lists_exclusive_flock(locks: &str, files: &[FileId]) -> bool {
        locks.lines().any(|line| {
            let mut fields = line.split_ascii_whitespace().skip(1);
            if fields.next() != Some("FLOCK") || fields.nth(1) != Some("WRITE") {
                return false;
            }
            let Some(id) = fields.nth(1) else {
                return false;
            };
            let mut id = id.split(':');
            let mut device = || u32::from_str_radix(id.next()?, 16).ok();
            let (major, minor) = (device(), device());
            let inode = id.next().and_then(|inode| inode.parse::<u64>().ok());
            files.iter().any(|file| {
                inode == Some(file.inode)
                    && file
                        .device
                        .is_none_or(|(a, b)| (Some(a), Some(b)) == (major, minor))
            })
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const LOCKS: &str = "\
1: POSIX  ADVISORY  WRITE 1 fd:0a:11 0 EOF
2: FLOCK  ADVISORY  READ 1 fd:0a:12 0 EOF
3: FLOCK  ADVISORY  WRITE 1 fd:0a:13 0 EOF
3: -> FLOCK  ADVISORY  WRITE 1 fd:0a:14 0 EOF
";

        fn listed(device: Option<(u32, u32)>, inode: u64) -> bool {
            lists_exclusive_flock(LOCKS, &[FileId { device, inode }])
        }

        #[test]
        fn only_an_exclusive_flock_on_the_same_file_counts() {
            assert!(listed(Some((0xfd, 0x0a)), 13));
            assert!(listed(None, 13), "an unknown device can't rule a lock out");
            assert!(!listed(Some((0xfd, 0x0b)), 13), "another filesystem");
            for (inode, what) in [(11, "fcntl lock"), (12, "shared"), (14, "waiter")] {
                assert!(!listed(Some((0xfd, 0x0a)), inode), "{what}");
            }
        }

        #[test]
        fn the_mount_list_gives_a_mounts_own_device() {
            let mounts = "28 1 0:25 / / rw - btrfs /dev/x rw\n29 28 253:10 / /a rw - ext4 y rw\n";
            assert_eq!(mount_device(mounts, "29"), Some((253, 10)));
            assert_eq!(mount_device(mounts, "2"), None);
        }
    }
}

/// Whether any of `leases` has an exclusive lock. A file that no longer exists
/// is skipped.
#[cfg(target_vendor = "apple")]
pub(super) fn any_locked(leases: &[PathBuf]) -> io::Result<bool> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};

    for path in leases {
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        // Apple's kernels keep `flock` and `fcntl` locks in one list, so asking
        // what would block a shared `fcntl` lock also finds an exclusive `flock`.
        let mut lock = libc::flock {
            l_start: 0,
            l_len: 0,
            l_pid: 0,
            l_type: libc::F_RDLCK,
            l_whence: libc::SEEK_SET as libc::c_short,
        };
        // SAFETY: the descriptor and the writable structure live through the call.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) } == -1 {
            return Err(io::Error::last_os_error());
        }
        if lock.l_type != libc::F_UNLCK {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether any of `leases` has an exclusive lock. A file that no longer exists
/// is skipped.
#[cfg(windows)]
pub(super) fn any_locked(leases: &[PathBuf]) -> io::Result<bool> {
    use std::{io::Read, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;

    for path in leases {
        // Sharing everything keeps this handle from refusing a module's open or
        // the removal of the lease.
        let mut file = match std::fs::OpenOptions::new()
            .read(true)
            .share_mode(crate::windows::LEASE_FILE_SHARE)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        // Windows refuses to read a byte another handle has locked exclusively,
        // and checks that before it looks at the file's length, so this also
        // works for a lease that is still empty.
        match file.read(&mut [0]) {
            Ok(_) => {}
            Err(error) if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) => {
                return Ok(true)
            }
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
pub(super) fn any_locked(_: &[PathBuf]) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "asking about a lease without taking it is unsupported",
    ))
}
