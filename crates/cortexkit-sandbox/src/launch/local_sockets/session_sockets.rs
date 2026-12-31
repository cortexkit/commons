//! Sockets of the user's session that stay closed under any name.
//!
//! The list compares where a socket lies when the command connects. The owner of
//! a socket may link or rename it within its file system, so a command could move
//! the session bus, a key ring or a container engine's socket into a listed folder.
//! All these have their sockets in one folder. The service knows those that are
//! there at the launch by the files themselves, whatever names they were bound under.

use crate::profile::SocketPlaces;
use std::collections::HashSet;
use std::fs::{Metadata, ReadDir};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

/// A session has a few dozen sockets, at most a few folders deep. More than this
/// is no session, and looking through it would hold up every launch.
const MOST: usize = 1024;
const DEEPEST: usize = 8;

/// Device and inode of every socket that the command must not reach.
#[derive(Debug, Default)]
pub(super) struct SessionSockets(HashSet<(u64, u64)>);

/// Device and inode, as `stat` has them.
pub(super) fn identity(file: &Metadata) -> (u64, u64) {
    (file.dev(), file.ino())
}

/// Where the system keeps this user's session. Not `XDG_RUNTIME_DIR`: whoever
/// starts the launcher could point that elsewhere.
fn folder() -> PathBuf {
    // SAFETY: geteuid has no preconditions and can't fail.
    format!("/run/user/{}", unsafe { libc::geteuid() }).into()
}

impl SessionSockets {
    pub fn of_user(places: &SocketPlaces) -> Result<Self, String> {
        // Without `/proc` nothing says which folders are mounts, and all of them
        // are looked through.
        let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        Self::below(&folder(), &program_mounts(&mounts), places)
    }

    pub fn contains(&self, file: &Metadata) -> bool {
        self.0.contains(&identity(file))
    }

    /// Fails if a socket could be there that this doesn't find.
    fn below(folder: &Path, mounts: &[PathBuf], places: &SocketPlaces) -> Result<Self, String> {
        let refuse = |path: &Path, why: &dyn std::fmt::Display| {
            format!(
                "cannot remember the session's sockets: {}: {why}",
                path.display()
            )
        };
        let folder = match folder.canonicalize() {
            Ok(folder) => folder,
            // Nobody has a session here.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(refuse(folder, &error)),
        };
        let mut found = HashSet::new();
        let mut count = 0;
        let mut waiting = vec![(folder, 0)];
        while let Some((folder, depth)) = waiting.pop() {
            if depth == DEEPEST {
                return Err(refuse(&folder, &"too many folders deep"));
            }
            let entries = match open_folder(&folder) {
                Ok(Some(entries)) => entries,
                Ok(None) => continue,
                Err(error) => return Err(refuse(&folder, &error)),
            };
            for entry in entries {
                let entry = entry.map_err(|error| refuse(&folder, &error))?;
                let path = entry.path();
                // A program made up what lies in such a mount, and need not answer.
                // Nothing can be moved out of it, so it matters only if a listed
                // folder lies in it as well.
                if mounts.contains(&path) && !places.lie_below(&path) {
                    continue;
                }
                let file = match entry.metadata() {
                    Ok(file) => file,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(refuse(&path, &error)),
                };
                if file.is_dir() {
                    waiting.push((path, depth + 1));
                } else if file.file_type().is_socket() {
                    count += 1;
                    if count > MOST {
                        return Err(refuse(&path, &format!("more than {MOST} sockets")));
                    }
                    if !places.covers(&path) {
                        found.insert(identity(&file));
                    }
                }
            }
        }
        // A listed socket stays open, also if it has another name there.
        for socket in places.sockets() {
            if let Ok(file) = std::fs::symlink_metadata(socket) {
                found.remove(&identity(&file));
            }
        }
        Ok(Self(found))
    }
}

/// `None` if there is nothing in the folder, or no folder any more.
fn open_folder(folder: &Path) -> io::Result<Option<ReadDir>> {
    match std::fs::read_dir(folder) {
        Ok(entries) => Ok(Some(entries)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        // systemd keeps an empty folder there that nobody may read.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && is_empty(folder) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Whether a folder that can't be read is known to be empty. A folder of the
/// kernel's own memory file system has 20 bytes for each entry, and two entries
/// that every folder has.
fn is_empty(folder: &Path) -> bool {
    let Ok(name) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the structure has only numbers, for which zero is a value. The
    // kernel reads `name`, which ends with a zero byte, and writes one structure.
    let system = unsafe {
        let mut system: libc::statfs = std::mem::zeroed();
        if libc::statfs(name.as_ptr(), &mut system) != 0 {
            return false;
        }
        system.f_type
    };
    i128::from(system) == i128::from(libc::TMPFS_MAGIC)
        && std::fs::symlink_metadata(folder).is_ok_and(|folder| folder.size() == 40)
}

/// Where programs of users provide a file system (FUSE), from the text of
/// `mountinfo`: the fifth field is the place, and the type follows a lone dash.
fn program_mounts(text: &[u8]) -> Vec<PathBuf> {
    let mount = |line: &[u8]| {
        let mut fields = line.split(|byte| *byte == b' ');
        let place = fields.nth(4)?;
        let kind = fields.skip_while(|field| *field != b"-").nth(1)?;
        kind.starts_with(b"fuse")
            .then(|| std::ffi::OsStr::from_bytes(&unescape(place)).into())
    };
    text.split(|byte| *byte == b'\n')
        .filter_map(mount)
        .collect()
}

/// The kernel writes a space, a tab, a line end and a backslash in a path as a
/// backslash and three octal digits.
fn unescape(text: &[u8]) -> Vec<u8> {
    let mut path = Vec::new();
    let mut rest = text;
    while let [first, after @ ..] = rest {
        rest = after;
        path.push(match after {
            [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', after @ ..] if *first == b'\\' => {
                rest = after;
                (a - b'0') * 64 + (b - b'0') * 8 + (c - b'0')
            }
            _ => *first,
        });
    }
    path
}

#[cfg(test)]
mod tests {
    use super::super::lookup::{find, path_to, Place};
    use super::super::moved_sockets::MovedSockets;
    use super::*;
    use crate::SandboxOptionalRules;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    fn places(entries: &[&Path]) -> SocketPlaces {
        let rules = SandboxOptionalRules {
            local_sockets: Some(entries.iter().map(|entry| entry.to_path_buf()).collect()),
            ..Default::default()
        };
        SocketPlaces::resolve(&rules).unwrap().unwrap()
    }

    #[test]
    fn a_session_socket_stays_closed_under_another_name() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let (session, listed) = (root.join("session"), root.join("listed"));
        for folder in ["session/deeper", "session/own", "listed"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        // Bound under names that say nothing, so that only the rule for the session's
        // sockets can close them.
        let folder = std::fs::File::open(&session).unwrap();
        let unnamed = path_to(&folder);
        let sockets = ["bus", "keys", "deeper/engine", "agent", "own/tool"]
            .map(|name| UnixListener::bind(unnamed.join(name)).unwrap());
        // One entry is a socket there, one a folder there, and one a second name.
        std::fs::hard_link(session.join("agent"), root.join("agent")).unwrap();
        let places = places(&[&listed, &root.join("agent"), &session.join("own")]);
        let remembered = SessionSockets::below(&session, &[], &places).unwrap();

        let moved = MovedSockets::default();
        let look = |path: PathBuf| match find(&places, &remembered, &moved, &path) {
            Ok(Place::Listed(_)) => Ok(()),
            Ok(Place::Announced(_)) => unreachable!(),
            Err(errno) => Err(errno),
        };
        std::fs::hard_link(session.join("bus"), listed.join("link")).unwrap();
        std::fs::rename(session.join("keys"), listed.join("moved")).unwrap();
        std::fs::rename(session.join("deeper"), listed.join("folder")).unwrap();
        for name in ["link", "moved", "folder/engine"] {
            assert_eq!(look(listed.join(name)), Err(libc::EPERM), "{name}");
        }
        std::fs::rename(session.join("own/tool"), listed.join("tool")).unwrap();
        let _new = UnixListener::bind(listed.join("new")).unwrap();
        for path in [listed.join("tool"), listed.join("new"), root.join("agent")] {
            assert_eq!(look(path.clone()), Ok(()), "{}", path.display());
        }
        drop(sockets);
    }

    #[test]
    fn a_folder_that_cant_be_looked_through_refuses_and_a_missing_one_doesnt() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let places = places(&[]);
        let look = |folder: &Path| SessionSockets::below(folder, &[], &places);
        assert!(look(&root.join("missing")).unwrap().0.is_empty());

        let deep = root.join("deep");
        std::fs::create_dir_all(deep.join("1/2/3/4/5/6/7")).unwrap();
        let _last = UnixListener::bind(deep.join("1/2/3/4/5/6/7/s")).unwrap();
        assert_eq!(look(&deep).unwrap().0.len(), 1);
        std::fs::create_dir(deep.join("1/2/3/4/5/6/7/8")).unwrap();
        assert!(look(&deep).unwrap_err().contains("too many folders deep"));

        let many = root.join("many");
        std::fs::create_dir(&many).unwrap();
        for number in 0..MOST {
            UnixListener::bind(many.join(number.to_string())).unwrap();
        }
        assert_eq!(look(&many).unwrap().0.len(), MOST);
        UnixListener::bind(many.join("more")).unwrap();
        assert!(look(&many).unwrap_err().contains("more than 1024 sockets"));

        // SAFETY: geteuid has no preconditions and can't fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        for (memory, parent) in [(false, root.as_path()), (true, Path::new("/dev/shm"))] {
            let Ok(directory) = tempfile::tempdir_in(parent) else {
                continue;
            };
            let shut = directory.path().join("shut");
            std::fs::create_dir(&shut).unwrap();
            let forbid = |mode| {
                std::fs::set_permissions(&shut, PermissionsExt::from_mode(mode)).unwrap();
            };
            let _hidden = UnixListener::bind(shut.join("socket")).unwrap();
            forbid(0);
            assert!(look(directory.path()).is_err());
            forbid(0o700);
            std::fs::remove_file(shut.join("socket")).unwrap();
            forbid(0);
            if memory && is_empty(&shut) {
                look(directory.path()).unwrap();
            }
            forbid(0o700);
        }
    }

    #[test]
    fn a_mount_of_a_users_program_is_left_out_unless_the_list_leads_into_it() {
        let text = b"25 1 0:23 / /run/user/7 rw - tmpfs tmpfs rw\n\
            26 25 0:41 / /run/user/7/a\\040b rw,nosuid shared:3 master:1 - fuse.portal portal rw\n\
            27 25 0:42 / /run/user/7/gvfs rw - fuse gvfsd rw\n\
            28 25 0:43 /fuse /run/user/7/fuse rw - ext4 fuse rw\n";
        let expected = ["/run/user/7/a b", "/run/user/7/gvfs"].map(PathBuf::from);
        assert_eq!(program_mounts(text), expected);

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mount = root.join("session/mount");
        std::fs::create_dir_all(mount.join("listed")).unwrap();
        let _socket = UnixListener::bind(mount.join("socket")).unwrap();
        for (entry, count) in [(root.join("session"), 0), (mount.join("listed"), 1)] {
            let places = places(&[&entry]);
            let session = root.join("session");
            let remembered = SessionSockets::below(&session, std::slice::from_ref(&mount), &places);
            assert_eq!(remembered.unwrap().0.len(), count);
        }
        let elsewhere = SessionSockets::below(&root.join("session"), &[mount], &places(&[]));
        assert_eq!(elsewhere.unwrap().0.len(), 0);
    }
}
