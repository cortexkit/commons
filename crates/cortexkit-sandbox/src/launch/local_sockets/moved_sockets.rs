//! Sockets that lie in a listed folder but were bound outside the list.
//!
//! The list compares where a socket lies when the command connects. A command that
//! may write in two folders of a file system can rename or link another program's
//! socket, such as a key agent's in `/tmp`, from one into the other. The kernel
//! still knows the name under which it was bound, and that name decides here.
//!
//! The command can also replace the folder of that name with a link into the list.
//! So the service asks once more before the command runs, and remembers every
//! socket whose name was outside the list then.

use super::session_sockets::identity;
use super::socket_diag::{self, bound, Bound, FileNumbers};
use crate::profile::SocketPlaces;
use std::collections::HashSet;
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;

#[derive(Debug, Default)]
pub(super) struct MovedSockets {
    /// Device and inode of the list's own entries that are sockets. They may be
    /// reached whatever name they were bound under.
    entries: HashSet<(u64, u64)>,
    /// Bound outside the list before the command ran. The name is part of it: a
    /// file's number can belong to another program's new file later.
    outside: HashSet<Bound>,
    /// The kernel's table of mounts. It is opened before Landlock applies, because
    /// a profile can deny reading `/proc`.
    mounts: Option<File>,
}

impl MovedSockets {
    pub fn at_launch(places: &SocketPlaces) -> Result<Self, String> {
        let mut outside = bound(|_| true)
            .map_err(|errno| {
                let error = io::Error::from_raw_os_error(errno);
                format!("cannot ask under which names sockets were bound: {error}")
            })?
            .unwrap_or_default();
        outside.retain(|socket| lies_outside(places, &socket.name));
        Ok(Self {
            entries: places
                .sockets()
                .iter()
                .filter_map(|path| std::fs::symlink_metadata(path).ok())
                .map(|file| identity(&file))
                .collect(),
            outside: outside.into_iter().collect(),
            mounts: File::open("/proc/self/mountinfo").ok(),
        })
    }

    /// The descriptor that the service must keep open.
    pub fn descriptor(&self) -> Option<RawFd> {
        self.mounts.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// Whether a socket that lies in the list was bound outside it. A kernel that
    /// can't tell leaves it at where the socket lies.
    pub fn contains(&self, places: &SocketPlaces, file: &File, status: &Metadata) -> bool {
        if self.entries.contains(&identity(status)) {
            return false;
        }
        let numbers = FileNumbers {
            inode: status.ino() as u32,
            device: self.device(file, status),
        };
        match bound(|file| file == numbers) {
            Ok(sockets) => sockets
                .unwrap_or_default()
                .iter()
                .any(|socket| self.outside.contains(socket) || lies_outside(places, &socket.name)),
            // This process has run out of descriptors or memory. The command can
            // cause that, so it must not open anything.
            Err(_) => true,
        }
    }

    /// The number of the file's file system, as the kernel's answers have it. For
    /// some file systems (btrfs, overlayfs) `stat` makes up another one, and only
    /// the table of mounts has the right one.
    fn device(&self, file: &File, status: &Metadata) -> u32 {
        let listed = self.mounts.as_ref().and_then(|mounts| {
            let mount = mount_of(file).ok()??;
            device_of_mount(&read_from_start(mounts).ok()?, mount)
        });
        listed.unwrap_or_else(|| {
            socket_diag::device(libc::major(status.dev()), libc::minor(status.dev()))
        })
    }
}

/// Whether a socket with this name was bound outside the list, as far as the name
/// says it.
fn lies_outside(places: &SocketPlaces, name: &Path) -> bool {
    // Nothing says from which folder a relative name started, or what a descriptor
    // of that process below `/proc` meant. Servers use such names because an
    // address has room for only 108 bytes.
    if !name.is_absolute() || name.starts_with("/proc") {
        return false;
    }
    let (Some(folder), Some(last)) = (name.parent(), name.file_name()) else {
        return true;
    };
    // The last part is never a link: the server made the socket there.
    !folder
        .canonicalize()
        .is_ok_and(|folder| places.covers(&folder.join(last)))
}

/// The number of the mount through which the file was opened. `None` if the kernel
/// doesn't say.
fn mount_of(file: &File) -> io::Result<Option<u64>> {
    // Called by its number: the function came with glibc 2.28, and a program that
    // imports it doesn't start on an older system.
    // SAFETY: the structure has only numbers, for which zero is a value. The empty
    // name ends with a zero byte, and the kernel writes one structure.
    let (result, status) = unsafe {
        let mut status: libc::statx = std::mem::zeroed();
        let result = libc::syscall(
            libc::SYS_statx,
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            libc::STATX_MNT_ID,
            &mut status,
        );
        (result, status)
    };
    if result == -1 {
        let error = io::Error::last_os_error();
        // Kernels before 4.11 don't have the call.
        return if error.raw_os_error() == Some(libc::ENOSYS) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    Ok((status.stx_mask & libc::STATX_MNT_ID != 0).then_some(status.stx_mnt_id))
}

/// The whole text, whatever other threads have read of this open file.
fn read_from_start(file: &File) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    let mut piece = [0; 4096];
    loop {
        match file.read_at(&mut piece, text.len() as u64) {
            Ok(0) => return Ok(text),
            Ok(length) => text.extend_from_slice(&piece[..length]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Find a mount in the text of `mountinfo`. The first field is its number, and the
/// third one the device, as `major:minor`.
fn device_of_mount(text: &[u8], mount: u64) -> Option<u32> {
    let mount = mount.to_string();
    let line = text
        .split(|byte| *byte == b'\n')
        .find(|line| line.split(|byte| *byte == b' ').next() == Some(mount.as_bytes()))?;
    let device = line.split(|byte| *byte == b' ').nth(2)?;
    let (major, minor) = std::str::from_utf8(device).ok()?.split_once(':')?;
    Some(socket_diag::device(
        major.parse().ok()?,
        minor.parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SandboxOptionalRules;
    use std::io::Write;
    use std::os::unix::fs::symlink;

    fn places(entries: &[&Path]) -> SocketPlaces {
        let rules = SandboxOptionalRules {
            local_sockets: Some(entries.iter().map(|entry| entry.to_path_buf()).collect()),
            ..Default::default()
        };
        SocketPlaces::resolve(&rules).unwrap().unwrap()
    }

    #[test]
    fn a_name_is_outside_unless_it_leads_into_the_list_or_doesnt_say_where_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        for folder in ["listed/deeper", "listed2"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        symlink(root.join("listed"), root.join("in")).unwrap();
        symlink(root.join("listed2"), root.join("listed/out")).unwrap();
        // Where the socket was, another file may lie by now, or a link.
        symlink(root.join("listed2/x"), root.join("listed/last")).unwrap();
        let places = places(&[&root.join("listed")]);
        for (name, expected) in [
            ("listed/x", false),
            ("listed/deeper/x", false),
            ("listed/last", false),
            ("listed2/../in//deeper/./x", false),
            ("in/x", false),
            ("x", true),
            ("listed2/x", true),
            ("listed/out/x", true),
            ("listed/../x", true),
            // A folder that is gone.
            ("listed/gone/x", true),
        ] {
            let name = root.join(name);
            assert_eq!(lies_outside(&places, &name), expected, "{}", name.display());
        }
        for unknown in ["", "x", "../x", "/proc/self/fd/9/x", "/proc/7/cwd/x"] {
            assert!(!lies_outside(&places, Path::new(unknown)), "{unknown}");
        }
        for elsewhere in ["/", "/process/x", "/x"] {
            assert!(lies_outside(&places, Path::new(elsewhere)), "{elsewhere}");
        }
    }

    #[test]
    fn a_mount_is_found_by_its_whole_number() {
        let text = b"125 1 0:23 / /a rw - tmpfs tmpfs rw\n\
            25 1 0:41 /home /home rw,nosuid shared:3 - btrfs /dev/sda2 rw\n\
            26 25 259:1048575 / /b rw - ext4 /dev/sdb rw\n";
        assert_eq!(device_of_mount(text, 25), Some(41));
        assert_eq!(device_of_mount(text, 125), Some(23));
        assert_eq!(device_of_mount(text, 26), Some(259 << 20 | 1_048_575));
        assert_eq!(device_of_mount(text, 5), None);
        assert_eq!(device_of_mount(b"25 1", 25), None);
    }

    /// `stat` and the table of mounts differ only on some file systems. So the
    /// table here is a file that has another number for the real mount.
    #[test]
    fn the_device_comes_from_the_table_of_mounts_and_not_from_stat() {
        let mut table = tempfile::tempfile().unwrap();
        let status = table.metadata().unwrap();
        let mount = mount_of(&table).unwrap().expect("no number of the mount");
        // Longer than one piece of reading.
        for other in 1_000_000_000..1_000_000_200_u64 {
            writeln!(table, "{other} 1 0:1 / /a rw - tmpfs tmpfs rw").unwrap();
        }
        writeln!(table, "{mount} 1 9:77 / /b rw - btrfs /dev/sda2 rw").unwrap();
        let other = table.try_clone().unwrap();
        let by_stat = socket_diag::device(libc::major(status.dev()), libc::minor(status.dev()));
        assert_ne!(by_stat, 9 << 20 | 77);

        let mut sockets = MovedSockets {
            mounts: Some(table),
            ..Default::default()
        };
        assert_eq!(sockets.device(&other, &status), 9 << 20 | 77);
        sockets.mounts = None;
        assert_eq!(sockets.device(&other, &status), by_stat);
        // The kernel's own table names the mount too.
        sockets.mounts = Some(File::open("/proc/self/mountinfo").unwrap());
        let text = read_from_start(sockets.mounts.as_ref().unwrap()).unwrap();
        assert_eq!(
            device_of_mount(&text, mount),
            Some(sockets.device(&other, &status))
        );
    }
}
