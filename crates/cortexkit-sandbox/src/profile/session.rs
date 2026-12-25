//! Where a Linux login session keeps the sockets that start programs on request.

use super::canonicalize_missing_path;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

/// Entries of a runtime directory that lead to a service which starts programs:
/// the D-Bus session bus, the user's systemd folder (`private`, `notify` and
/// newer systemd sockets) and the session bus daemon's own folder.
pub(crate) const SESSION_ENTRIES: [&str; 3] = ["bus", "systemd", "dbus-1"];

/// The folders that can hold the session sockets of the launching user.
#[derive(Debug, Clone)]
pub(crate) struct SessionDirs {
    /// Holds one runtime directory for each logged-in user.
    pub users: PathBuf,
    /// The launching user's runtime directories, with links resolved.
    pub runtime: BTreeSet<PathBuf>,
    /// Where `DBUS_SESSION_BUS_ADDRESS` places the session bus.
    pub bus: BusAddress,
}

/// The parts of a D-Bus address list that need handling of their own. An
/// abstract socket isn't one of them: Landlock's scope covers it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BusAddress {
    /// Sockets, with links resolved.
    pub sockets: BTreeSet<PathBuf>,
    /// Folders, with links resolved, in which the bus picks a socket name.
    pub directories: BTreeSet<PathBuf>,
    /// An address names no local socket, or can't be read.
    pub unknown: bool,
}

impl BusAddress {
    /// Parse a list as the D-Bus specification describes it: addresses are
    /// separated by `;`, and each has comma-separated keys with percent-encoded
    /// values.
    fn parse(list: &OsStr, has_runtime_dir: bool) -> Self {
        let mut bus = Self::default();
        for address in list.as_bytes().split(|byte| *byte == b';') {
            if !address.is_empty() && bus.add(address, has_runtime_dir).is_none() {
                bus.unknown = true;
            }
        }
        bus
    }

    /// Returns `None` for an address that names no local socket or can't be read.
    fn add(&mut self, address: &[u8], has_runtime_dir: bool) -> Option<()> {
        let mut place = None;
        for pair in address.strip_prefix(b"unix:")?.split(|byte| *byte == b',') {
            let equals = pair.iter().position(|byte| *byte == b'=')?;
            let (key, value) = (&pair[..equals], percent_decode(&pair[equals + 1..])?);
            let names_place = [&b"path"[..], b"dir", b"tmpdir", b"runtime", b"abstract"];
            if names_place.contains(&key) && place.replace((key, value)).is_some() {
                return None;
            }
        }
        let (key, value) = place?;
        if key == b"abstract" {
            return Some(());
        }
        if key == b"runtime" {
            // The socket is `bus` in the runtime directory, which is hidden.
            return (value == b"yes" && has_runtime_dir).then_some(());
        }
        let path = PathBuf::from(OsString::from_vec(value));
        if !path.is_absolute() || path.as_os_str().as_bytes().contains(&0) {
            return None;
        }
        if key == b"path" {
            self.sockets.insert(resolve(&path));
        } else {
            self.directories.insert(resolve(&path));
        }
        Some(())
    }

    fn names(&self, socket: &Path) -> bool {
        self.sockets.contains(socket)
            || is_generated_socket_name(socket)
                && socket
                    .parent()
                    .is_some_and(|dir| self.directories.contains(dir))
    }
}

/// The D-Bus specification gives this prefix to a socket that a bus creates in
/// a folder it was told to use.
pub(crate) fn is_generated_socket_name(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"dbus-"))
}

fn percent_decode(text: &[u8]) -> Option<Vec<u8>> {
    let hex = |byte: u8| char::from(byte).to_digit(16);
    let mut bytes = text.iter().copied();
    let mut decoded = Vec::new();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'%' {
            (hex(bytes.next()?)? * 16 + hex(bytes.next()?)?) as u8
        } else {
            byte
        });
    }
    Some(decoded)
}

impl SessionDirs {
    pub fn of_launcher() -> Self {
        // SAFETY: geteuid has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() };
        Self::new(
            "/run/user".into(),
            uid,
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS"),
        )
    }

    /// The XDG base directory specification says to ignore a relative
    /// `XDG_RUNTIME_DIR`.
    pub fn new(
        users: PathBuf,
        uid: u32,
        runtime_dir: Option<OsString>,
        bus_address: Option<OsString>,
    ) -> Self {
        let runtime_dir = runtime_dir
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute());
        let bus = bus_address
            .map(|list| BusAddress::parse(&list, runtime_dir.is_some()))
            .unwrap_or_default();
        let runtime = [Some(users.join(uid.to_string())), runtime_dir]
            .into_iter()
            .flatten()
            .map(|dir| resolve(&dir))
            .collect();
        Self {
            users,
            runtime,
            bus,
        }
    }

    /// The hidden names, whether or not they exist.
    pub fn hidden(&self) -> Vec<PathBuf> {
        self.runtime
            .iter()
            .flat_map(|dir| SESSION_ENTRIES.map(|name| dir.join(name)))
            .collect()
    }

    /// Whether `path` names, or leads through links to, a socket that must be
    /// hidden.
    pub fn hides(&self, path: &Path) -> bool {
        self.hides_entry(path) || self.bus.names(&resolve(path))
    }

    /// Whether this folder or socket is, contains or lies in a place where a
    /// session service listens, also through links.
    pub fn is_reached_from(&self, path: &Path) -> bool {
        let resolved = resolve(path);
        let sockets = self.hidden().into_iter().map(|entry| resolve(&entry));
        self.hides(path)
            || sockets
                .chain(self.bus.sockets.iter().cloned())
                .chain(self.bus.directories.iter().cloned())
                .any(|place| place.starts_with(&resolved))
    }

    /// Whether `path` names, or leads through links to, a hidden entry of a
    /// runtime directory.
    pub fn hides_entry(&self, path: &Path) -> bool {
        let resolved = resolve(path);
        self.hidden().iter().any(|entry| {
            path.starts_with(entry)
                || resolved.starts_with(entry)
                || resolved.starts_with(resolve(entry))
        })
    }
}

/// Resolve links, also for a path that doesn't exist yet. A path that can't be
/// resolved, such as a link loop, is kept as written.
pub(crate) fn resolve(path: &Path) -> PathBuf {
    canonicalize_missing_path(path.to_owned(), "session socket").unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
#[test]
fn bus_address_lists_are_read_or_marked_unknown() {
    let parse = |list: &str| BusAddress::parse(list.as_ref(), true);
    let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<BTreeSet<_>>();
    let known = |sockets: &[&str], directories: &[&str]| BusAddress {
        sockets: paths(sockets),
        directories: paths(directories),
        unknown: false,
    };
    // None of these paths exists, so resolving them changes nothing.
    assert_eq!(
        parse("unix:path=/ck-none/a%2cb%20c,guid=0123;unix:guid=0123,path=/ck-none/d;"),
        known(&["/ck-none/a,b c", "/ck-none/d"], &[])
    );
    assert_eq!(
        parse("unix:dir=/ck-none/e;unix:tmpdir=/ck-none/f"),
        known(&[], &["/ck-none/e", "/ck-none/f"])
    );
    for list in [
        "",
        "unix:abstract=/tmp/dbus-x,guid=0123",
        "unix:runtime=yes",
    ] {
        assert_eq!(parse(list), known(&[], &[]), "{list}");
    }
    for list in [
        "tcp:host=localhost,port=4100",
        "nonce-tcp:host=localhost,port=4100,noncefile=/ck-none/n",
        "unixexec:path=/ck-none/program",
        "autolaunch:",
        "not an address",
        "unix:",
        "unix:guid=0123",
        "unix:path",
        "unix:path=relative",
        "unix:path=/ck-none/%2",
        "unix:path=/ck-none/%zz",
        "unix:path=/ck-none/%00",
        "unix:path=/ck-none/a,abstract=b",
        "unix:runtime=no",
    ] {
        let unknown = BusAddress {
            unknown: true,
            ..Default::default()
        };
        assert_eq!(parse(list), unknown, "{list}");
    }
    // An unreadable address doesn't discard the others in the list.
    let mixed = parse("tcp:host=localhost;unix:path=/ck-none/a");
    assert!(mixed.unknown);
    assert_eq!(mixed.sockets, paths(&["/ck-none/a"]));
    // Without XDG_RUNTIME_DIR this form names no place.
    assert!(BusAddress::parse("unix:runtime=yes".as_ref(), false).unknown);
}
