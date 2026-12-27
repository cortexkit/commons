//! Reads the SQLite store of a module that isn't running, without changing a
//! file or taking the module's lease.
//!
//! Whether a store is in use can't be told from its `-wal` and `-shm` files: a
//! module that ended leaves them behind on many systems. [`Store::read`] asks the
//! operating system who holds the store instead, before and after the read.
//!
//! This crate contains no SQLite. The module opens the URI it is given with its
//! own copy:
//!
//! ```rust,ignore
//! use cortexkit_doctor::store::{Store, READ_PRAGMAS};
//! use rusqlite::{config::DbConfig, Connection, OpenFlags};
//!
//! let read = Store::new(&path).read(|uri| {
//!     let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
//!     let conn = Connection::open_with_flags(uri, flags)?;
//!     conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
//!     conn.execute_batch(READ_PRAGMAS)?;
//!     inspect(&conn)
//! });
//! let findings = match read {
//!     Ok(None) => vec![], // the module has no store yet
//!     Ok(Some(inspected)) => inspected?,
//!     Err(not_read) => vec![not_read.finding()],
//! };
//! ```

mod ask;

use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};

use cortexkit_causes::StaticCauseDefinition;
use cortexkit_lease::FileLeaseStore;

use crate::causes;
use crate::{Finding, FindingId, Fix, Severity};

/// SQL to run on the connection before the first read: no waiting for a lock,
/// no temporary files, and no functions called by the store's own schema.
pub const READ_PRAGMAS: &str =
    "PRAGMA busy_timeout=0; PRAGMA temp_store=MEMORY; PRAGMA trusted_schema=OFF;";

/// The header of a `-wal` file. A file that isn't longer holds no change.
const LOG_HEADER_BYTES: u64 = 32;

/// Shorter than any database: SQLite's smallest page.
const MIN_DATABASE_BYTES: u64 = 512;

/// A module's SQLite store and the folders its leases are in.
#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
    lease_dirs: Vec<PathBuf>,
}

/// Why a store wasn't read, or why what was read doesn't count.
#[derive(Debug)]
#[non_exhaustive]
pub enum NotRead {
    /// Somebody has the store in use, or had it in use while it was read.
    InUse,
    /// The store is on a network file system, so a module on another computer
    /// could have it in use without this computer knowing.
    NetworkFileSystem,
    /// The `-wal` file has content, but no lease file was found. Whoever wrote it
    /// keeps the lease in another folder, so nobody can tell if they still run.
    LogWithoutLease,
    /// The newest changes are in the `-wal` file, and SQLite could read them only
    /// by creating a file, or would delete them.
    LogNeedsWrite,
    /// A write was interrupted, and SQLite could read the store only after
    /// undoing it from the `-journal` file.
    InterruptedWrite,
    /// The store is a link to a file outside the folder the link is in.
    LinkElsewhere,
    /// The operating system or the file system refused to answer.
    CannotAsk(io::Error),
}

impl NotRead {
    /// The finding a check reports instead of the store's own findings:
    /// `store.in_use` if somebody has or may have the store in use, and
    /// `store.not_checked` if it can't be read for another reason. Both have
    /// severity `info` and no fix. The module helper writes the cause only for
    /// callers that ask for `causes/v1`.
    ///
    /// Finding ids are unique in a check's output, so a module with several
    /// stores reports each of the two ids at most once.
    pub fn finding(&self) -> Finding {
        let (id, summary, definition) = self.finding_parts();
        let id = FindingId::new(id).expect("a fixed, valid id");
        Finding::new(id, Severity::Info, summary, vec![], Fix::none(false))
            .expect("a fixed, valid summary")
            .with_causes(vec![causes::make(definition)])
            .expect("a fixed, valid cause")
    }

    fn finding_parts(&self) -> (&'static str, &'static str, StaticCauseDefinition) {
        match self {
            Self::InUse => (
                "store.in_use",
                "The store is in use, so it wasn't checked.",
                causes::NOT_CHECKED_IN_USE,
            ),
            Self::NetworkFileSystem => (
                "store.in_use",
                "The store is on a network file system, where another computer may be using it, so it wasn't checked.",
                causes::NOT_CHECKED_NETWORK_DISK,
            ),
            Self::LogWithoutLease => (
                "store.in_use",
                "The store has a log of recent changes but no lock file beside it, so it may be in use and wasn't checked.",
                causes::NOT_CHECKED_MAYBE_IN_USE,
            ),
            Self::LogNeedsWrite => (
                "store.not_checked",
                "The store's newest changes can't be read without changing its files, so it wasn't checked.",
                causes::NOT_CHECKED_NEEDS_START,
            ),
            Self::InterruptedWrite => (
                "store.not_checked",
                "The last write to the store was interrupted and is undone at the module's next start, so the store wasn't checked.",
                causes::NOT_CHECKED_NEEDS_START,
            ),
            Self::LinkElsewhere => (
                "store.not_checked",
                "The store is a link to a file in another folder, so it wasn't checked.",
                causes::NOT_CHECKED_ELSEWHERE,
            ),
            Self::CannotAsk(_) => (
                "store.not_checked",
                "The system couldn't tell whether the store is in use, so it wasn't checked.",
                causes::NOT_CHECKED_UNREADABLE,
            ),
        }
    }
}

impl std::fmt::Display for NotRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.finding_parts().1)?;
        match self {
            Self::CannotAsk(error) => write!(f, " ({error})"),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for NotRead {}

impl From<io::Error> for NotRead {
    fn from(error: io::Error) -> Self {
        Self::CannotAsk(error)
    }
}

impl Store {
    /// A store whose module takes its `cortexkit-lease` lease in the folder of
    /// the database file, as `cortexkit-store` does. Every `*.lease` file in that
    /// folder counts, so the module doesn't name its lease key.
    pub fn new(database: impl Into<PathBuf>) -> Self {
        Self {
            path: database.into(),
            lease_dirs: Vec::new(),
        }
    }

    /// Also asks about the leases in `dir`, for a module that takes them in
    /// another folder than the database's.
    pub fn with_lease_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.lease_dirs.push(dir.into());
        self
    }

    /// Calls `read` with a SQLite URI for the store if nobody has it in use, and
    /// returns what `read` returned. `Ok(None)` means that there is no store.
    ///
    /// Afterwards this asks again and compares the store's files. If somebody
    /// has used the store meanwhile, what `read` returned is dropped, errors
    /// included, and the result is [`NotRead::InUse`].
    ///
    /// `read` opens the URI with `SQLITE_OPEN_READONLY | SQLITE_OPEN_URI`, sets
    /// `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`, runs [`READ_PRAGMAS`], and closes the
    /// connection before it returns. Without that setting, SQLite tries to take an
    /// exclusive lock when the connection closes.
    ///
    /// The lease is never taken. If the `-wal` file has content, SQLite itself
    /// takes shared locks on the store until the connection closes; a module that
    /// starts meanwhile can still open, read and write the store.
    ///
    /// Don't call this in a process that has the store open itself: its own locks
    /// aren't reported, and on Unix asking releases them.
    pub fn read<T>(&self, read: impl FnOnce(&str) -> T) -> Result<Option<T>, NotRead> {
        let Some(files) = Files::find(self)? else {
            return Ok(None);
        };
        // Compared at the end: a module that both started and ended during the
        // read holds nothing by then, but it has written its lease file.
        let before = files.state()?;
        files.ask()?;
        let uri = files.uri(before.has_lease)?;
        let value = read(&uri);
        files.ask()?;
        if files.state()? != before {
            return Err(NotRead::InUse);
        }
        Ok(Some(value))
    }
}

/// Where a store's files really are.
struct Files {
    database: PathBuf,
    lease_dirs: Vec<PathBuf>,
}

/// Everything about a store's files that a module changes when it uses them.
#[derive(PartialEq)]
struct State {
    files: Vec<(PathBuf, Option<FileState>)>,
    has_lease: bool,
}

#[derive(PartialEq)]
struct FileState {
    len: u64,
    modified: SystemTime,
    /// Tells a replaced file from the one before it, where the system knows it.
    created: Option<SystemTime>,
}

impl Files {
    fn find(store: &Store) -> Result<Option<Self>, NotRead> {
        // `absolute` also gives a bare file name a parent folder.
        let given = std::path::absolute(&store.path)?;
        let is_link = match std::fs::symlink_metadata(&given) {
            Ok(entry) => entry.file_type().is_symlink(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let folder = given.parent().unwrap_or(&given).canonicalize()?;
        let database = given.canonicalize()?;
        if !std::fs::metadata(&database)?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file").into());
        }
        let mut lease_dirs = vec![folder.clone()];
        if is_link {
            if !database.starts_with(&folder) {
                return Err(NotRead::LinkElsewhere);
            }
            // Some SQLite builds put their files beside the link instead of the
            // file it leads to. Those would not be seen by a read of that file.
            for suffix in ["-wal", "-journal"] {
                if len(&beside(&given, suffix))? > 0 {
                    return Err(NotRead::InUse);
                }
            }
            lease_dirs.extend(database.parent().map(Path::to_path_buf));
        }
        lease_dirs.extend(store.lease_dirs.iter().cloned());
        Ok(Some(Self {
            database,
            lease_dirs,
        }))
    }

    /// Fails if somebody has the store in use now. Takes no lock.
    fn ask(&self) -> Result<(), NotRead> {
        self.ask_with(ask::on_network)
    }

    fn ask_with(&self, on_network: fn(&Path) -> io::Result<bool>) -> Result<(), NotRead> {
        if on_network(&self.database)? {
            return Err(NotRead::NetworkFileSystem);
        }
        for dir in &self.lease_dirs {
            if FileLeaseStore::new(dir).any_held()? {
                return Err(NotRead::InUse);
            }
        }
        if ask::open_elsewhere(&self.database)? {
            return Err(NotRead::InUse);
        }
        Ok(())
    }

    /// The URI with which SQLite reads the store's newest state and changes
    /// nothing, if there is one.
    fn uri(&self, has_lease: bool) -> Result<String, NotRead> {
        if starts_with_content(&beside(&self.database, "-journal"))? {
            return Err(NotRead::InterruptedWrite);
        }
        let log = len(&beside(&self.database, "-wal"))?;
        let parameters = if log > 0 && !has_lease {
            return Err(NotRead::LogWithoutLease);
        } else if log <= LOG_HEADER_BYTES {
            // Everything is in the database file, also when a module ended right after
            // it wrote the header of the log. `immutable` takes no locks and opens no
            // other file. Without it, SQLite would take a log with only a header for
            // empty, find the header all the same, and look again for about ten seconds.
            "mode=ro&immutable=1"
        } else if !beside(&self.database, "-shm").try_exists()?
            // SQLite takes the `-wal` of an empty database for a leftover and
            // deletes it.
            || len(&self.database)? < MIN_DATABASE_BYTES
            || has_damaged_start(&beside(&self.database, "-wal"))?
        {
            return Err(NotRead::LogNeedsWrite);
        } else {
            // `immutable` would leave out the `-wal` file. With a `-shm` file that
            // it may only read, SQLite builds the index of the `-wal` in memory.
            "mode=ro&readonly_shm=1"
        };
        Ok(format!("file:{}?{parameters}", percent(&self.database)?))
    }

    fn state(&self) -> io::Result<State> {
        let mut paths: Vec<_> = ["", "-wal", "-shm", "-journal"]
            .map(|suffix| beside(&self.database, suffix))
            .into();
        for dir in &self.lease_dirs {
            let entries = match std::fs::read_dir(dir) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for entry in entries {
                let path = entry?.path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "lease")
                {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        paths.dedup();
        let mut has_lease = false;
        let mut files = Vec::new();
        for path in paths {
            let state = existing(&path)?
                .map(|metadata| {
                    metadata.modified().map(|modified| FileState {
                        len: metadata.len(),
                        modified,
                        created: metadata.created().ok(),
                    })
                })
                .transpose()?;
            has_lease |= state.is_some() && path.extension().is_some_and(|name| name == "lease");
            files.push((path, state));
        }
        Ok(State { files, has_lease })
    }
}

/// The file SQLite keeps beside a database under its name and `suffix`.
fn beside(database: &Path, suffix: &str) -> PathBuf {
    let mut path = database.as_os_str().to_os_string();
    path.push(suffix);
    path.into()
}

fn existing(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    if_exists(|| std::fs::metadata(path))
}

/// What `ask` finds out about a file, or `None` if the file doesn't exist.
///
/// Windows refuses access to a file that a program has deleted but another still
/// has open, as a `-wal` file is for a moment when a module closes its store. So
/// a refusal counts only if it lasts.
fn if_exists<T>(ask: impl Fn() -> io::Result<T>) -> io::Result<Option<T>> {
    let mut attempts = if cfg!(windows) { 20 } else { 1 };
    loop {
        attempts -= 1;
        match ask() {
            Ok(answer) => return Ok(Some(answer)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempts > 0 => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

/// The file's length, with 0 for a missing file.
fn len(path: &Path) -> io::Result<u64> {
    Ok(existing(path)?.map_or(0, |metadata| metadata.len()))
}

/// Whether a journal asks SQLite to undo a write. SQLite sets the first byte
/// before it changes the database, and clears it or removes the file when the
/// write is complete.
fn starts_with_content(journal: &Path) -> io::Result<bool> {
    let Some(mut journal) = if_exists(|| File::open(journal))? else {
        return Ok(false);
    };
    let mut first = [0];
    Ok(journal.read(&mut first)? == 1 && first[0] != 0)
}

/// Whether SQLite would throw this `-wal` file away because of its first bytes. A
/// normal start does that and works. With a `-shm` file that it may only read, SQLite
/// can't: it looks for these bytes again and again, about ten seconds for each read, and
/// then reports an error that looks like damage.
fn has_damaged_start(log: &Path) -> io::Result<bool> {
    let Some(mut log) = if_exists(|| File::open(log))? else {
        return Ok(false);
    };
    // Magic number, format, page size, checkpoint, two salts, two checksums; each has
    // four bytes, the highest first. SQLite ignores a file shorter than this.
    let mut start = [0; 32];
    if let Err(error) = log.read_exact(&mut start) {
        return match error.kind() {
            io::ErrorKind::UnexpectedEof => Ok(false),
            _ => Err(error),
        };
    }
    let number =
        |at: usize| u32::from_be_bytes([start[at], start[at + 1], start[at + 2], start[at + 3]]);
    let page = number(8);
    // The last bit of the magic number only says how the checksums are made.
    let valid =
        number(0) & !1 == 0x377f_0682 && page.is_power_of_two() && (512..=65536).contains(&page);
    // Without salts, SQLite finds what it expects from a file that it ignores.
    let salted = start[16..24] != [0; 8];
    Ok(!valid && salted)
}

/// The path as the path of a `file:` URI. On Windows this keeps the `\\?\` that
/// `canonicalize` puts in front, encoded, so that SQLite can open long paths.
fn percent(path: &Path) -> io::Result<String> {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes()
    };
    #[cfg(windows)]
    let bytes = path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path is not Unicode"))?
        .as_bytes();
    let mut encoded = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || b"/:-_.".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No test can mount a network file system, so this one replaces the answer
    /// to that question.
    #[test]
    #[cfg(any(target_os = "linux", target_vendor = "apple", windows))]
    fn a_store_on_a_network_file_system_may_be_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("store.db");
        std::fs::write(&database, "").unwrap();
        let files = Files::find(&Store::new(database)).unwrap().unwrap();
        files.ask().unwrap();
        let asked = files.ask_with(|_| Ok(true));
        assert!(matches!(asked, Err(NotRead::NetworkFileSystem)));
    }

    #[test]
    fn a_store_that_may_be_in_use_has_another_finding_than_one_that_cannot_be_read() {
        for (reasons, id) in [
            (
                vec![
                    NotRead::InUse,
                    NotRead::NetworkFileSystem,
                    NotRead::LogWithoutLease,
                ],
                "store.in_use",
            ),
            (
                vec![
                    NotRead::LogNeedsWrite,
                    NotRead::InterruptedWrite,
                    NotRead::LinkElsewhere,
                    NotRead::CannotAsk(io::ErrorKind::Other.into()),
                ],
                "store.not_checked",
            ),
        ] {
            for reason in reasons {
                assert_eq!(reason.finding().id().as_str(), id, "{reason}");
            }
        }
    }
}
