//! Puts a backup in the place of a database.
//!
//! The old database can be damaged so that SQLite makes nothing of it, so this
//! can't ask SQLite to put its log away first, as a repair does. Three things must
//! not happen, whenever the process or the power ends:
//!
//! - the old log lies beside the backup. SQLite would play it in;
//! - the old database lies there without its log. Its newest commits would be
//!   missing without a word;
//! - nothing lies there. The next open would begin an empty database.
//!
//! So a small file that isn't a database takes the name in between. Every program,
//! also one with an older version of this crate, gets an error from SQLite then,
//! and the restore can be made again. The steps, each on the disk before the next:
//!
//! 1. The backup is copied into a new folder in `damaged-store/`, and the old
//!    database gets a second name there.
//! 2. The small file is renamed over `store.db`.
//! 3. The old `-journal`, `-wal` and `-shm` are moved into the folder.
//! 4. The copy of the backup is renamed over `store.db`.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use super::{
    exchange::{self, Fault, Held},
    files::{self, Source},
    folder::{self, Lock, Owner},
    kept::{self, Copies, KeptCopy, KeptKind},
    points, with_suffix, Places,
};
use crate::{LeaseError, StorageDescriptor, StoreError};

/// How long this waits for a connection that is just being closed.
const WAIT: Duration = Duration::from_secs(2);

/// What lies in the place of the database between steps 2 and 4.
const PLACEHOLDER: &str = "This isn't a database. cortexkit-store was ended while it put a backup \
    here. Restore the backup again. The files that were here are in the newest folder in the \
    folder beside this file whose name begins with \"damaged-\".\n";

/// Put a copy of the database file `backup` in the place of the store's database,
/// and move that one with all its files into `damaged-store/`. Returns where it is,
/// or `None` when there was nothing. The caller holds the store's lease.
pub(crate) fn restore(
    descriptor: &StorageDescriptor,
    database: &Path,
    backup: &Path,
) -> Result<Option<KeptCopy>, StoreError> {
    let places = Places::of(database).map_err(StoreError::Io)?;
    let backup = open_backup(backup)?;
    if cfg!(windows) && exchange::is_link(&places.database).map_err(StoreError::Io)? {
        return Err(StoreError::Backend(format!(
            "{} is a link; restore the file that it leads to",
            places.database.display()
        )));
    }
    let in_use = || {
        StoreError::Lease(LeaseError::Held {
            key: crate::lease_key(descriptor),
        })
    };
    let repair = match keep_repairs_out(&places, &Owner::of(descriptor)) {
        Ok(Ok(lock)) => lock,
        Ok(Err(folder::InUse)) => return Err(in_use()),
        Err(error) => return Err(StoreError::Io(error)),
    };
    let held = match hold(&places).map_err(StoreError::Io)? {
        Ok(held) => held,
        Err(folder::InUse) => return Err(in_use()),
    };
    // Windows moves no file that SQLite has open, and then refuses when anybody
    // else has it open.
    let held = held.filter(|_| cfg!(not(windows)));

    let kept = exchange_files(&places, &backup).map_err(StoreError::Io)?;
    drop(held);
    // A repair of the old database is of no use here, whether it was cut or its
    // report waits for the program.
    if let Some(lock) = repair {
        folder::clear(&places, lock);
    }
    Ok(kept)
}

/// Open the backup after asking whether the file is a whole database by itself.
fn open_backup(path: &Path) -> Result<Source, StoreError> {
    let refused = |why: &str| StoreError::Backend(format!("{} {why}", path.display()));
    let file = std::fs::canonicalize(path).map_err(StoreError::Io)?;
    for suffix in ["-wal", "-journal"] {
        let beside = files::metadata(&with_suffix(&file, suffix)).map_err(StoreError::Io)?;
        if beside.is_some_and(|file| file.len() > 0) {
            return Err(refused(&format!(
                "has a {suffix} file, so it isn't a whole database by itself; open it with SQLite \
                 and close it first"
            )));
        }
    }
    let mut begin = [0; 16];
    let source = Source::plain(&file).map_err(StoreError::Io)?;
    let Some(source) = source.filter(|source| source.len >= 512) else {
        return Err(refused("isn't a database"));
    };
    source
        .read_exact_at(0, &mut begin)
        .map_err(StoreError::Io)?;
    if &begin != b"SQLite format 3\0" {
        return Err(refused("isn't a database"));
    }
    Ok(source)
}

/// Lock the folder of a repair of this database, if there is one that is this
/// owner's. Another owner's is only asked whether somebody works in it.
fn keep_repairs_out(
    places: &Places,
    owner: &Owner,
) -> io::Result<Result<Option<Lock>, folder::InUse>> {
    match folder::marked(places)? {
        None => Ok(Ok(None)),
        Some(marked_for) if marked_for == *owner => Ok(Lock::take(places)?.map(Some)),
        Some(_) => Ok(match folder::is_worked_in(places)? {
            true => Err(folder::InUse),
            false => Ok(None),
        }),
    }
}

/// Take SQLite's lock on the old database, so that nobody writes to it while its
/// files move. `None` when SQLite can't make anything of these files or would have
/// to change them first. Then only the store's lease keeps others out.
fn hold(places: &Places) -> io::Result<Result<Option<Held>, folder::InUse>> {
    let journal = files::metadata(&places.rollback_journal())?;
    if journal.is_some_and(|journal| journal.len() > 0) {
        return Ok(Ok(None));
    }
    match Held::take(places, WAIT) {
        // Closing it later removes no log: SQLite sees that its file has another name
        // then.
        Ok(held) => Ok(Ok(Some(held))),
        // The files were replaced meanwhile, so somebody is at work.
        Err(Fault::InUse | Fault::Changed(_)) => Ok(Err(folder::InUse)),
        Err(_) => Ok(Ok(None)),
    }
}

/// Steps 1 to 4. When one fails before the backup has the name, everything is as it
/// was.
fn exchange_files(places: &Places, backup: &Source) -> io::Result<Option<KeptCopy>> {
    let is_there = files::exists(&places.database)?;
    let copies = Copies::of(places);
    // Without the database, the log can be all that is left.
    let kind = match is_there {
        true => KeptKind::Database,
        false => KeptKind::WriteAheadLog,
    };
    let (name, folder) = copies.new_folder(kind)?;
    let moved = Move { places, folder };
    if let Err(error) = moved.up_to_the_backup(backup, is_there) {
        return Err(match moved.back(is_there) {
            Ok(()) => {
                copies.discard(&name, kind);
                error
            }
            Err(second) => io::Error::new(
                error.kind(),
                format!(
                    "the backup couldn't be put in place ({error}), nor the old files back \
                     ({second}); they are in {}",
                    moved.folder.display()
                ),
            ),
        });
    }
    points::passed("restore: the backup has the name");
    let synced = points::may_fail("restore: the new name is synced")
        .and_then(|()| files::sync_folder(&places.directory))
        .and_then(|()| files::sync_folder(&moved.folder));
    synced.map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "the backup is in its place, but the disk didn't confirm it: {error}; the old \
                 files are in {}",
                moved.folder.display()
            ),
        )
    })?;
    let kept = copies.find(&name)?;
    if kept.is_none() {
        copies.discard(&name, kind);
    }
    Ok(kept)
}

/// The old files on their way into the folder of a kept copy.
struct Move<'a> {
    places: &'a Places,
    folder: PathBuf,
}

/// In this order. A database without its log opens as an older state of itself,
/// and one without a journal as a half-written one, so these two leave only once
/// the placeholder has the database's name.
const BESIDE: [&str; 3] = ["-journal", "-wal", "-shm"];

impl Move<'_> {
    fn beside(&self, suffix: &str) -> PathBuf {
        with_suffix(&self.places.database, suffix)
    }

    fn kept(&self, suffix: &str) -> PathBuf {
        let name = self.places.file_name();
        self.folder.join(format!("{name}{suffix}"))
    }

    fn up_to_the_backup(&self, backup: &Source, is_there: bool) -> io::Result<()> {
        let database = &self.places.database;
        let staged = self.folder.join(kept::STAGED);
        let placeholder = self.folder.join(kept::PLACEHOLDER);
        points::may_fail("restore: the backup is copied")?;
        let (_, unreadable) = files::copy(backup, &staged, |_| {})?;
        if !unreadable.is_empty() {
            return Err(io::Error::other("the disk can't read all of the backup"));
        }
        let mut file = cortexkit_lease::create_private_file(&placeholder)?;
        file.write_all(PLACEHOLDER.as_bytes())?;
        files::sync(&file, &placeholder)?;
        drop(file);
        points::passed("restore: the backup is copied");
        // A second name leaves no moment without a database. Where the file system
        // has none, a short one can't be avoided.
        if is_there && std::fs::hard_link(database, self.kept("")).is_err() {
            files::rename(database, &self.kept(""))?;
        }
        files::sync_folder(&self.folder)?;
        files::sync_folder(&self.places.kept())?;
        files::sync_folder(&self.places.directory)?;
        points::passed("restore: the old database has a second name");

        points::may_fail("restore: the placeholder takes the name")?;
        files::rename(&placeholder, database)?;
        files::sync_folder(&self.places.directory)?;
        points::passed("restore: the placeholder has the name");

        for suffix in BESIDE {
            if files::exists(&self.beside(suffix))? {
                files::rename(&self.beside(suffix), &self.kept(suffix))?;
            }
            points::passed("restore: a file beside it is moved");
        }
        files::sync_folder(&self.folder)?;
        files::sync_folder(&self.places.directory)?;

        points::may_fail("restore: the backup takes the name")?;
        files::rename(&staged, database)
    }

    /// Put everything back, in the other order.
    fn back(&self, was_there: bool) -> io::Result<()> {
        let database = &self.places.database;
        for suffix in BESIDE {
            if files::exists(&self.kept(suffix))? {
                files::rename(&self.kept(suffix), &self.beside(suffix))?;
            }
        }
        files::sync_folder(&self.places.directory)?;
        if !was_there {
            files::remove_if_present(database)?;
        } else if files::exists(&self.kept(""))? {
            files::rename(&self.kept(""), database)?;
            // A rename between two names of one file does nothing.
            files::remove_if_present(&self.kept(""))?;
        }
        files::sync_folder(&self.places.directory)
    }
}
