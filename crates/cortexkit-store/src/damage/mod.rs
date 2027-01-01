//! What every opener needs to know about damage, with or without the feature
//! `repair`: whether the write-ahead log lost commits ([`wal`]), the copies of
//! damaged files kept beside the database ([`kept`]), what a repair that a crash
//! cut has left ([`folder`], [`exchange`]), and how a backup takes the place of a
//! database ([`restore`]).

pub(crate) mod exchange;
pub(crate) mod files;
pub(crate) mod folder;
pub(crate) mod kept;
mod live;
pub(crate) mod points;
pub(crate) mod restore;
pub(crate) mod wal;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// `path` with `suffix` appended to its file name, as SQLite names its own
/// files beside a database.
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// The names that belong to one database file. All of them lie in its own
/// directory, so that a rename between them stays on one file system.
#[derive(Debug, Clone)]
pub(crate) struct Places {
    pub(crate) database: PathBuf,
    pub(crate) directory: PathBuf,
    stem: String,
}

/// Ends the name of the folder in which a repair works.
const FOLDER_ENDING: &str = ".cortexkit-repair";

impl Places {
    /// The places for the database at `path`. SQLite puts its `-wal` beside the
    /// file that a symbolic link leads to, and a rename over the link would
    /// replace the link instead of the database, so a link is resolved first.
    pub(crate) fn of(path: &Path) -> std::io::Result<Self> {
        let database = follow(std::path::absolute(path)?)?;
        let directory = database
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let stem = database
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "store".into());
        Ok(Self {
            database,
            directory,
            stem,
        })
    }

    pub(crate) fn file_name(&self) -> String {
        self.database
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub(crate) fn wal(&self) -> PathBuf {
        with_suffix(&self.database, "-wal")
    }

    pub(crate) fn shm(&self) -> PathBuf {
        with_suffix(&self.database, "-shm")
    }

    pub(crate) fn rollback_journal(&self) -> PathBuf {
        with_suffix(&self.database, "-journal")
    }

    /// The folder in which a repair works, see [`folder`]: `store.db.cortexkit-repair/`
    /// for `store.db`.
    pub(crate) fn folder(&self) -> PathBuf {
        with_suffix(&self.database, FOLDER_ENDING)
    }

    fn marker(&self) -> PathBuf {
        self.folder().join("marker.json")
    }

    fn note(&self) -> PathBuf {
        self.folder().join("exchange.json")
    }

    /// The note of an exchange that is done.
    pub(crate) fn finished_note(&self) -> PathBuf {
        self.folder().join("finished.json")
    }

    pub(crate) fn report(&self) -> PathBuf {
        self.folder().join("report.json")
    }

    /// The new database while it is built and until it takes the damaged one's
    /// place.
    pub(crate) fn new_database(&self) -> PathBuf {
        self.folder().join("new.db")
    }

    /// The copy of the damaged files until it is complete.
    pub(crate) fn unfinished_copy(&self) -> PathBuf {
        self.folder().join("copy")
    }

    /// `damaged-store/` for `store.db`.
    pub(crate) fn kept(&self) -> PathBuf {
        self.directory.join(format!("damaged-{}", self.stem))
    }
}

/// Whether the database file is missing or empty while its `-wal` still holds
/// something. SQLite takes that for a new database: it deletes the `-wal` and
/// begins an empty one.
///
/// SQLite itself never leaves these files so, not even when the process ends in
/// the middle of the first open. It turns a database to a `-wal` by writing that
/// into the first page of the main file, through a rollback journal and synced,
/// and only then makes the `-wal`. So somebody has removed or emptied the main
/// file, or the disk has lost it, and the `-wal` can hold all that is left.
///
/// A file that was cut but isn't empty needs no such care. SQLite then reads the
/// `-wal` and reports the pages that are missing.
///
/// An error when the file system doesn't answer. SQLite may get an answer a
/// moment later, so the caller must not open the database then.
pub(crate) fn is_log_without_database(places: &Places) -> std::io::Result<bool> {
    let is_empty = || -> std::io::Result<bool> {
        // SQLite counts a single byte as none: it writes one into an empty file
        // on a FAT disk of a Mac.
        let database = files::metadata(&places.database)?;
        Ok(database.is_none_or(|file| file.is_file() && file.len() <= 1))
    };
    // Another opener may just be making this database, so the main file is asked
    // about again once the log is known to be there.
    Ok(is_empty()?
        && files::metadata(&places.wal())?.is_some_and(|log| log.len() >= wal::SMALLEST)
        && is_empty()?)
}

/// Says to a person what [`is_log_without_database`] has found.
pub(crate) fn log_without_database(places: &Places) -> String {
    format!(
        "{} is missing or empty, and its write-ahead log {} still holds data; opening the \
         database would delete that log",
        places.database.display(),
        places.wal().display()
    )
}

/// Whether `path` is the folder of some repair or lies in one.
pub(crate) fn is_in_repair_folder(path: &Path) -> bool {
    let named = |path: &Path| {
        path.components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            name.to_ascii_lowercase().ends_with(FOLDER_ENDING)
        })
    };
    // The names in the path can also be links into it.
    let resolved = path
        .parent()
        .and_then(|parent| std::fs::canonicalize(parent).ok());
    named(path) || resolved.is_some_and(|parent| named(&parent))
}

/// Where a chain of symbolic links ends, which may be a name that nothing has
/// yet: SQLite makes the database there. On Windows, SQLite takes a link's own
/// name for the files beside it.
///
/// An error when a name can't be asked about. Taken for an ordinary file, a link
/// would lead every later question to the wrong files, and SQLite, which follows
/// it, to the right ones.
fn follow(mut path: PathBuf) -> std::io::Result<PathBuf> {
    if cfg!(windows) {
        return Ok(path);
    }
    // SQLite gives up after as many.
    for _ in 0..200 {
        points::may_look(&path)?;
        let target = match std::fs::read_link(&path) {
            Ok(target) => target,
            // Not a link, or nothing.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::InvalidInput | std::io::ErrorKind::NotFound
                ) =>
            {
                return Ok(path);
            }
            Err(error) => return Err(error),
        };
        path = match path.parent() {
            Some(parent) => parent.join(target),
            None => target,
        };
    }
    Err(std::io::Error::other(format!(
        "too many links lead on from {}",
        path.display()
    )))
}
