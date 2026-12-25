//! The rule that limits which local sockets a command without bubblewrap reaches.

#[cfg(target_os = "linux")]
use super::{
    canonicalize_missing_path, canonicalize_path, session::SessionDirs, validate_absolute,
    validate_normalized, SandboxOptionalRules, SandboxProfileError,
};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;

/// Sockets whose connections the caller gets over a channel of its own, together
/// with the process that asked.
///
/// A server that asks the kernel for the other end of a connection sees the
/// launcher's service, not the program. So nobody connects to these paths: the
/// service makes a pair of connected stream sockets, gives one end to the
/// command and sends the other one over `channel`. That message is the text
/// `ck-peer/1 <index in paths> <process number>` with two descriptors, in this
/// order: the caller's end of the connection, and a pidfd of the process that
/// asked. While the pidfd says that this process lives, the number means it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct AnnouncedSockets {
    /// Absolute paths. They needn't exist at the launch.
    pub paths: Vec<PathBuf>,
    /// The number, in the launcher, of an inherited descriptor (at least 3): one
    /// end of a `SOCK_SEQPACKET` pair whose other end the caller keeps. It must
    /// differ from every other descriptor that the caller passes.
    pub channel: i32,
}

impl AnnouncedSockets {
    /// Describe the sockets. The launcher checks the paths and the channel.
    pub fn new(paths: Vec<PathBuf>, channel: i32) -> Self {
        Self { paths, channel }
    }
}

/// The two lists with their links resolved, as they were at the launch.
#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
pub(crate) struct SocketPlaces {
    folders: Vec<PathBuf>,
    sockets: Vec<PathBuf>,
    announced: Vec<PathBuf>,
}

#[cfg(target_os = "linux")]
impl SocketPlaces {
    /// Returns `None` if the rule is off.
    pub fn resolve(rules: &SandboxOptionalRules) -> Result<Option<Self>, SandboxProfileError> {
        use std::os::unix::fs::FileTypeExt;

        let Some(entries) = &rules.local_sockets else {
            return Ok(None);
        };
        let mut places = Self::default();
        for entry in entries {
            const FIELD: &str = "local_sockets";
            validate_absolute(entry, FIELD)?;
            validate_normalized(entry, FIELD)?;
            let refuse = |why: &dyn std::fmt::Display| {
                SandboxProfileError::new(format!("{FIELD}: {}: {why}", entry.display()))
            };
            let resolved = canonicalize_path(entry).map_err(|error| refuse(&error))?;
            let kind = std::fs::symlink_metadata(&resolved)
                .map_err(|error| refuse(&error))?
                .file_type();
            if kind.is_dir() {
                places.folders.push(resolved);
            } else if kind.is_socket() {
                places.sockets.push(resolved);
            } else {
                return Err(refuse(&"neither a folder nor a socket"));
            }
        }
        for path in rules.announced_sockets.iter().flat_map(|rule| &rule.paths) {
            const FIELD: &str = "announced_sockets.paths";
            validate_absolute(path, FIELD)?;
            validate_normalized(path, FIELD)?;
            places
                .announced
                .push(canonicalize_missing_path(path.clone(), FIELD)?);
        }
        Ok(Some(places))
    }

    /// Whether a socket at this resolved path is in the list. Paths are compared
    /// component by component, so `/a/bc` doesn't lie below `/a/b`.
    pub fn covers(&self, path: &Path) -> bool {
        self.folders.iter().any(|folder| path.starts_with(folder))
            || self.sockets.iter().any(|socket| path == socket)
    }

    /// The listed entries that are sockets.
    pub fn sockets(&self) -> &[PathBuf] {
        &self.sockets
    }

    /// Whether an entry of the list lies in this folder.
    pub fn lie_below(&self, folder: &Path) -> bool {
        self.folders
            .iter()
            .chain(&self.sockets)
            .any(|entry| entry.starts_with(folder))
    }

    /// Whether the list has no entry, and so closes every socket.
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.sockets.is_empty()
    }

    /// The index, in the caller's list, of the announced socket with this
    /// resolved path.
    pub fn announced(&self, path: &Path) -> Option<usize> {
        self.announced
            .iter()
            .position(|announced| path == announced)
    }
}

#[cfg(target_os = "linux")]
impl SandboxOptionalRules {
    /// Whether `deny_app_launch` was asked for and direct Landlock leaves a way
    /// open: without `local_sockets` every one, with it only a listed bus.
    pub(crate) fn app_launch_open_under_landlock(&self, session: &SessionDirs) -> bool {
        self.deny_app_launch
            && self
                .local_sockets
                .as_ref()
                .is_none_or(|entries| entries.iter().any(|entry| session.is_reached_from(entry)))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    fn rules(entries: &[&Path], announced: &[&Path]) -> SandboxOptionalRules {
        SandboxOptionalRules {
            local_sockets: Some(entries.iter().map(|path| path.to_path_buf()).collect()),
            announced_sockets: Some(AnnouncedSockets::new(
                announced.iter().map(|path| path.to_path_buf()).collect(),
                3,
            )),
            ..Default::default()
        }
    }

    #[test]
    fn entries_are_existing_folders_or_sockets_with_their_links_resolved() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let (folder, socket, file) = (root.join("folder"), root.join("socket"), root.join("file"));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(&file, b"").unwrap();
        let _listener = UnixListener::bind(&socket).unwrap();
        symlink(&folder, root.join("to-folder")).unwrap();
        symlink(&socket, root.join("to-socket")).unwrap();

        let refused = |entry: &Path| SocketPlaces::resolve(&rules(&[entry], &[])).is_err();
        assert!(refused(Path::new("folder")));
        assert!(refused(&root.join("folder/../folder")));
        assert!(refused(&root.join("missing")));
        assert!(refused(&file));
        assert!(SocketPlaces::resolve(&SandboxOptionalRules::default())
            .unwrap()
            .is_none());

        let links = rules(
            &[&root.join("to-folder"), &root.join("to-socket")],
            &[&root.join("to-folder/later"), &socket],
        );
        let places = SocketPlaces::resolve(&links).unwrap().unwrap();
        for inside in [&folder, &folder.join("a/b"), &socket] {
            assert!(places.covers(inside), "{}", inside.display());
        }
        for outside in ["folder2/a", "folde", "socket/a", "socket2", "to-folder/a"] {
            assert!(!places.covers(&root.join(outside)), "{outside}");
        }
        assert!(!places.covers(&root));
        assert_eq!(places.announced(&folder.join("later")), Some(0));
        assert_eq!(places.announced(&socket), Some(1));
        assert_eq!(places.announced(&folder.join("later/x")), None);
        assert_eq!(places.announced(&folder), None);

        let nothing = SocketPlaces::resolve(&rules(&[], &[])).unwrap().unwrap();
        assert!(!nothing.covers(&socket));
        for wrong in [Path::new("relative"), &root.join("a/../b")] {
            assert!(SocketPlaces::resolve(&rules(&[], &[wrong])).is_err());
        }
    }

    #[test]
    fn app_launch_stays_open_only_without_the_list_or_with_a_bus_in_it() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let runtime = root.join("users/7");
        for folder in ["users/7/systemd", "other", "generated/deeper"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let _bus = UnixListener::bind(runtime.join("bus")).unwrap();
        let _agent = UnixListener::bind(runtime.join("agent")).unwrap();
        symlink(runtime.join("bus"), root.join("to-bus")).unwrap();
        let session = SessionDirs::new(
            root.join("users"),
            7,
            None,
            Some(format!("unix:dir={}/generated", root.display()).into()),
        );
        let open = |entries: Option<&[&str]>| {
            let rules = SandboxOptionalRules {
                deny_app_launch: true,
                local_sockets: entries
                    .map(|entries| entries.iter().map(|entry| root.join(entry)).collect()),
                ..Default::default()
            };
            rules.app_launch_open_under_landlock(&session)
        };
        assert!(open(None));
        assert!(!open(Some(&[])));
        for closed in ["other", "users/7/agent", "generated/deeper"] {
            assert!(!open(Some(&[closed])), "{closed}");
        }
        for bus in [
            "users/7/bus",
            "users/7/systemd",
            "users/7",
            "users",
            "",
            "to-bus",
            "generated",
        ] {
            assert!(open(Some(&["other", bus])), "{bus}");
        }
        assert!(!SandboxOptionalRules::default().app_launch_open_under_landlock(&session));
    }
}
