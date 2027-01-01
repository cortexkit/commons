//! The last step of a repair: the new database takes the place of the damaged
//! one. A note in the repair's folder makes it safe against a crash.
//!
//! Without a note, a repair that a crash cut ended before its exchange, and the
//! damaged files are untouched: what is in the folder goes. With one, every
//! opener of this crate finishes the exchange, or drops it when the damaged
//! database has changed since.
//!
//! # The steps
//!
//! They are in this order so that an older version of this crate, or plain
//! SQLite, always finds a database as a whole. It doesn't know the note, so after
//! a crash it opens whatever is there.
//!
//! 1. The note is written, and the copy of the damaged files gets its place in
//!    `damaged-store/`. In this order, so that a copy without a repair never stays
//!    behind. The damaged files are untouched.
//! 2. The committed pages of the `-wal` are written into `store.db`, as a
//!    checkpoint does at every ordinary close. The `-wal` still exists, so an
//!    opener that comes in the middle reads these pages from there.
//! 3. The `-shm` and then the `-wal` are removed. `store.db` holds everything
//!    that was committed. Without step 2, an opener would find the state of the
//!    last checkpoint here: the newest commits would be missing without a word.
//! 4. The new file is renamed over `store.db`. There is no moment without a
//!    `store.db`, in which an opener would begin an empty one, and no `-wal` of
//!    the old database that SQLite would replay into the new one.
//! 5. The rename is synced. Only then is the old file made useless for whoever
//!    still has it open.
//! 6. The note becomes that of a finished exchange. When step 5 fails, it stays as
//!    it is, and the next open does both again.
//!
//! So before step 4 it finds the damaged database as it was, after it the new
//! one. It may also write. The note names the digests of the damaged files, and
//! an opener that finds the note finishes the exchange only when they still
//! hold: otherwise the rename would throw away what was written since. Two
//! states are left alone by everybody else: the `-wal` is still the noted one
//! (every commit changes it), or there is none and `store.db` is exactly as
//! step 2 leaves it.
//!
//! # Everybody else stays out
//!
//! A digest is no lock: somebody could commit between the last comparison and the
//! rename. So [`Held`] keeps SQLite's own exclusive lock on the damaged database
//! from before that comparison until the new file is in place. Every connection
//! that has read the database holds a shared lock until it closes, so the lock
//! can't be had while there is one, and the exchange ends as "in use".
//!
//! On Windows, the lock has to go before the rename. A handle that nobody can
//! write beside takes its place, and the comparison is made again under it.
//!
//! The connection that has the lock also does step 2, by an ordinary checkpoint.
//! That is the one write to the damaged file that every version of SQLite has
//! done millions of times; it syncs the log before it writes and the database
//! before it returns. Only a file that was cut short needs help first: SQLite
//! refuses to write a log into a file that is much too short for it.

use std::{io, path::Path, time::Duration};

use rusqlite::{config::DbConfig, Connection, ErrorCode, OpenFlags, OptionalExtension};
use serde_json::Value;

use super::{
    files::{self, Facts, Plain, Source},
    folder::{self, InUse, Lock, Owner, FORMAT},
    is_log_without_database, kept, points,
    wal::{self, Wal},
    Places,
};

/// What `exchange.json` and `finished.json` say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    /// The complete new database.
    pub(crate) new: Facts,
    /// The damaged database as the repair found it.
    pub(crate) damaged: Facts,
    /// Its `-wal`, or `None` when it had none or an empty one.
    pub(crate) wal: Option<Facts>,
    /// The damaged database with the `-wal`'s committed pages in it.
    pub(crate) merged: Facts,
    /// The folder of the kept copy.
    pub(crate) kept: String,
    /// What the new database has in [`MARK_TABLE`], so that it can be told from
    /// another one that a person puts in its place, also after it has been written
    /// to.
    pub(crate) mark: String,
}

impl Note {
    #[cfg(feature = "repair")]
    fn to_json(&self) -> Value {
        let facts =
            |facts: &Facts| serde_json::json!({ "size": facts.size, "sha256": facts.sha256 });
        serde_json::json!({
            "about": "new.db is complete and takes the place of the damaged database.",
            "format": FORMAT,
            "new": facts(&self.new),
            "damaged": facts(&self.damaged),
            "wal": self.wal.as_ref().map(facts),
            "damaged_with_wal": facts(&self.merged),
            "kept_copy": self.kept,
            "mark": self.mark,
        })
    }

    /// `None` when there is no note, or one that this version doesn't understand.
    pub(crate) fn read(path: &Path) -> io::Result<Option<Self>> {
        Ok(match files::read_small(path)? {
            Plain::File(text) => Self::from_json(&text),
            Plain::Missing | Plain::Odd => None,
        })
    }

    /// Whether a database file with these facts is still the damaged one.
    fn is_damaged_one(&self, facts: &Facts) -> bool {
        *facts == self.damaged || (*facts == self.merged && *facts != self.new)
    }

    fn from_json(text: &[u8]) -> Option<Self> {
        fn facts(value: &Value) -> Option<Facts> {
            Some(Facts {
                size: value.get("size")?.as_u64()?,
                sha256: value.get("sha256")?.as_str()?.to_owned(),
            })
        }
        let value: Value = serde_json::from_slice(text).ok()?;
        if value.get("format")?.as_u64()? != FORMAT {
            return None;
        }
        Some(Self {
            new: facts(value.get("new")?)?,
            damaged: facts(value.get("damaged")?)?,
            wal: match value.get("wal")? {
                Value::Null => None,
                wal => Some(facts(wal)?),
            },
            merged: facts(value.get("damaged_with_wal")?)?,
            kept: value.get("kept_copy")?.as_str()?.to_owned(),
            mark: value.get("mark")?.as_str()?.to_owned(),
        })
    }
}

/// Whether a repair of this database was cut before the new file took its place.
pub(crate) fn is_pending(database: &Path) -> io::Result<bool> {
    let places = Places::of(database)?;
    Ok(folder::marked(&places)?.is_some()
        && files::exists(&places.note())?
        && files::exists(&places.new_database())?)
}

/// The facts of a `-wal`, with `None` for one that is empty: it holds nothing,
/// like none at all.
pub(crate) fn wal_facts(log: Option<&Source>) -> io::Result<Option<Facts>> {
    match log {
        Some(log) if log.len > 0 => Ok(Some(log.facts()?.0)),
        _ => Ok(None),
    }
}

/// The facts that `database` will have when the committed pages of the `-wal` are
/// in it, also when some of them are already.
pub(crate) fn merged_facts(database: &Source, log: &Source, wal: &Wal) -> io::Result<Facts> {
    let Some(pages) = wal.database_pages else {
        return Ok(database.facts()?.0);
    };
    let mut hasher = files::Hasher::default();
    let mut buf = vec![0; wal.page_size as usize];
    for page in 1..=pages {
        buf.fill(0);
        match wal.pages.get(&page) {
            Some(offset) => log.read_exact_at(*offset, &mut buf)?,
            None => {
                let offset = u64::from(page - 1) * u64::from(wal.page_size);
                database.read_what_is_there(offset, &mut buf);
            }
        }
        hasher.add(&buf);
    }
    Ok(hasher.finish())
}

/// Why an exchange doesn't happen. The damaged database is complete, except where
/// it says something else.
#[derive(Debug)]
// Only a repair says what it was. An open drops the exchange and goes on.
#[cfg_attr(not(feature = "repair"), allow(dead_code))]
pub(crate) enum Fault {
    /// Another connection has the database open.
    InUse,
    /// There is no database to take the place of, only its log. SQLite would
    /// delete that.
    NoDatabase,
    /// The damaged files aren't those of the note. Says how.
    Changed(&'static str),
    Failed(io::Error),
    /// The new database is in its place, but the disk hasn't confirmed that, or
    /// the note couldn't say so. The note must stay: the next open does it again.
    Unfinished(io::Error),
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<rusqlite::Error> for Fault {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::InUse,
            Some(ErrorCode::DiskFull) => {
                Self::Failed(io::Error::new(io::ErrorKind::StorageFull, error))
            }
            _ => Self::Failed(io::Error::other(error)),
        }
    }
}

/// The database with SQLite's exclusive lock on it.
///
/// The fields are dropped in the order in which they stand here.
pub(crate) struct Held {
    conn: Connection,
    database: Source,
    log: Option<Source>,
}

/// What to do about a rollback journal beside the database.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Journal {
    /// End. It holds a transaction that began after the repair looked, and SQLite
    /// would play it back into the database, as it must.
    Refuse,
    /// Let SQLite play it back.
    PlayBack,
}

impl Held {
    /// Take the lock, waiting for others as long as `wait`.
    pub(crate) fn take(places: &Places, wait: Duration) -> Result<Self, Fault> {
        Self::take_with(places, wait, Journal::Refuse)
    }

    fn take_with(places: &Places, wait: Duration, journal: Journal) -> Result<Self, Fault> {
        if is_log_without_database(places)? {
            return Err(Fault::NoDatabase);
        }
        // A rename would replace the link, not the database.
        if cfg!(windows) && is_link(&places.database)? {
            return Err(Fault::Changed("the database is reached through a link"));
        }
        let before = Source::live(&places.database)?;
        let left = files::metadata(&places.rollback_journal())?;
        if journal == Journal::Refuse && left.is_some_and(|journal| journal.len() > 0) {
            return Err(Fault::Changed(
                "a rollback journal lies beside the database",
            ));
        }
        // SQLite makes a log when there is none, and removes it when it closes: while
        // it has the lock, so nobody can have written to it. With this setting it
        // leaves a log as it is, which is for one that holds something.
        let keep_log = |conn: &Connection, holds_something: bool| {
            let setting = DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE;
            conn.set_db_config(setting, holds_something).map(drop)
        };
        let has_log = files::metadata(&places.wal())?.is_some_and(|log| log.len() > 0);
        let conn = Connection::open_with_flags(
            &places.database,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        keep_log(&conn, has_log)?;
        points::passed("exchange: before the lock");
        // With this mode, the first statement that reads takes the lock.
        conn.busy_timeout(wait)?;
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        conn.pragma_update(None, "mmap_size", 0)?;
        // Otherwise SQLite refuses a file that is shorter than its header says, and
        // already the next setting reads the file.
        conn.pragma_update(None, "writable_schema", true)?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        // Without these, a sync on a Mac leaves the drive's cache unflushed.
        conn.pragma_update(None, "fullfsync", true)?;
        conn.pragma_update(None, "checkpoint_fullfsync", true)?;
        // With this locking mode, the lock stays when the transaction ends. It is
        // rolled back, because SQLite begins by correcting the number of pages in the
        // header of a file that was cut, and nothing may be written here.
        conn.execute_batch("BEGIN EXCLUSIVE; ROLLBACK")?;
        // Now nobody changes or replaces the files any more, so only now is it
        // certain which ones these are. A log that was opened earlier could be one
        // that its last user has removed since, with a newer one in its place.
        let database = Source::live(&places.database)?;
        if !database.is_same_file(&before)? {
            return Err(Fault::Changed("another file has taken the database's name"));
        }
        // For writing, too: Windows syncs a file only through such a handle.
        let log = match Source::open_to_write(&places.wal()) {
            Ok(log) => Some(log),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        keep_log(&conn, log.as_ref().is_some_and(|log| log.len > 0))?;
        Ok(Self {
            conn,
            database,
            log,
        })
    }

    /// Whether the files are these.
    #[cfg(feature = "repair")]
    pub(crate) fn are(&self, database: &Facts, wal: Option<&Facts>) -> io::Result<bool> {
        Ok(self.database.facts()?.0 == *database && wal_facts(self.log.as_ref())?.as_ref() == wal)
    }

    /// Whether the damaged database is as this exchange has left it. Step 2 may
    /// have been cut, so `store.db` can be anything between its two states. A
    /// commit since would have changed the `-wal`, and a file that somebody has
    /// put here instead gives something else with it.
    fn is_as_noted(&self, places: &Places, note: &Note) -> io::Result<bool> {
        let now = wal_facts(self.log.as_ref())?;
        if now.is_none() {
            return Ok(self.database.facts()?.0 == note.merged);
        }
        if now != note.wal {
            return Ok(false);
        }
        let (Some(log), Some(wal)) = (&self.log, read_log(places)?) else {
            return Ok(false);
        };
        Ok(merged_facts(&self.database, log, &wal)? == note.merged)
    }

    /// Step 2.
    fn merge(&mut self, places: &Places, note: &Note) -> Result<(), Fault> {
        let Some(log) = self.log.as_ref().filter(|log| log.len > 0) else {
            return Ok(());
        };
        let Some(wal) = read_log(places)? else {
            return Ok(());
        };
        points::may_fail("exchange: the -wal goes into the database")?;
        // SQLite does both syncs by itself. Asked for here, too, they don't hang
        // on a setting.
        files::sync(log.file(), &places.wal())?;
        if let Some(pages) = wal.database_pages {
            let whole = u64::from(pages) * u64::from(wal.page_size);
            if self.database.len < whole {
                self.database.file().set_len(whole)?;
            }
        }
        let checkpoint = "PRAGMA wal_checkpoint(FULL)";
        let busy: bool = self.conn.query_row(checkpoint, [], |row| row.get(0))?;
        if busy {
            return Err(Fault::InUse);
        }
        files::sync(self.database.file(), &places.database)?;
        self.database.measure()?;
        if self.database.facts()?.0 != note.merged {
            return Err(Fault::Changed(
                "the -wal and the database give something else than the repair has read",
            ));
        }
        Ok(())
    }

    /// Steps 3 to 5.
    #[cfg(not(windows))]
    fn replace(self, places: &Places, _note: &Note) -> Result<(), Fault> {
        remove_log(places)?;
        points::may_fail("exchange: the new database takes its place")?;
        files::rename(&places.new_database(), &places.database)?;
        points::passed("exchange: the new database has the name");
        if let Err(error) = sync_replaced(places) {
            // The old file still has to be whole: a power cut can give it its name
            // back. But a connection that waits for the lock must not get it
            // either. It would read the damaged database and make a `-wal` for it
            // under the name that belongs to the new one now. So the lock stays
            // until this process ends.
            std::mem::forget(self);
            return Err(Fault::Unfinished(error));
        }
        self.spoil();
        Ok(())
    }

    /// Steps 3 to 5. Windows doesn't remove or replace a file that SQLite has
    /// open, so the lock must go first, and [`Guard`] takes its place.
    ///
    /// The rename fails while somebody else has the database open in a way that
    /// doesn't allow it, which often lasts only as long as one look at it: a virus
    /// scanner, a backup. Everybody can write between two attempts, so each one
    /// begins with the guard and the comparison again.
    #[cfg(windows)]
    fn replace(self, places: &Places, note: &Note) -> Result<(), Fault> {
        drop(self);
        let begun = std::time::Instant::now();
        loop {
            match replace_guarded(places, note) {
                Err(Fault::InUse) if begun.elapsed() < Duration::from_secs(1) => {
                    points::passed("exchange: the rename was refused");
                    std::thread::sleep(Duration::from_millis(20));
                }
                result => return result,
            }
        }
    }

    /// Make the replaced file useless. Its name is gone, but a connection that
    /// was opened during the exchange and has waited for the lock still has the
    /// file. This way, SQLite tells it that this isn't a database, and it opens
    /// again. The rename is on the disk by now, so nothing needs the file.
    #[cfg(not(windows))]
    fn spoil(&self) {
        use std::os::unix::fs::{FileExt, MetadataExt};
        let file = self.database.file();
        // Another name of the file, such as one in a backup made of hard links,
        // still needs it.
        if file.metadata().is_ok_and(|file| file.nlink() == 0)
            && file.write_all_at(&[0; 16], 0).is_ok()
        {
            super::live::forget(file);
        }
    }

    /// The mark of the repair that has made this database, if one has.
    fn mark(&self) -> rusqlite::Result<Option<String>> {
        mark_of(&self.conn)
    }
}

/// Keeps everybody from writing to the database on Windows while SQLite's lock is
/// gone: nobody can open a file for writing beside a handle that doesn't share
/// that, and a connection that already has it open keeps the guard from being
/// taken. Who only reads isn't kept out.
#[cfg(windows)]
struct Guard {
    database: Source,
    log: Option<Facts>,
}

#[cfg(windows)]
impl Guard {
    fn take(places: &Places) -> Result<Self, Fault> {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_DELETE: u32 = 4;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&places.database)
            .map_err(in_use_if_refused)?;
        let database = Source::of(std::sync::Arc::new(file), &places.database)?;
        let log = Source::open_if_present(&places.wal())?;
        Ok(Self {
            database,
            log: wal_facts(log.as_ref())?,
        })
    }

    /// Whether the log is the noted one, or gone.
    fn has_no_other_log(&self, note: &Note) -> bool {
        self.log.is_none() || self.log == note.wal
    }
}

/// One attempt at steps 3 to 5.
#[cfg(windows)]
fn replace_guarded(places: &Places, note: &Note) -> Result<(), Fault> {
    let guard = Guard::take(places)?;
    if !guard.has_no_other_log(note) || guard.database.facts()?.0 != note.merged {
        return Err(Fault::Changed("somebody has written to the database"));
    }
    remove_log(places).map_err(in_use_if_refused)?;
    points::may_fail("exchange: the new database takes its place")?;
    // The rename needs a file system that can take the name from a file that is
    // still open, as NTFS does. Any other refuses, and the repair ends as in use.
    std::fs::rename(places.new_database(), &places.database).map_err(in_use_if_refused)?;
    points::did("rename to", &places.database);
    points::passed("exchange: the new database has the name");
    sync_replaced(places).map_err(Fault::Unfinished)
}

#[cfg(windows)]
fn in_use_if_refused(error: io::Error) -> Fault {
    match error.raw_os_error() {
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE
        Some(5 | 32 | 1224) => Fault::InUse,
        _ => Fault::Failed(error),
    }
}

/// The `-wal` with the places of its pages. An error when the disk can't read all
/// of it: what it says would then be a guess.
fn read_log(places: &Places) -> io::Result<Option<Wal>> {
    match wal::read(&places.wal(), true)? {
        Some(wal) if !wal.unreadable.is_empty() => {
            Err(io::Error::other("the disk can't read all of the -wal"))
        }
        wal => Ok(wal),
    }
}

/// Step 3.
fn remove_log(places: &Places) -> io::Result<()> {
    points::passed("exchange: the -wal is in the database");
    files::remove_if_present(&places.shm())?;
    points::passed("exchange: the -shm is gone");
    files::remove_if_present(&places.wal())?;
    files::sync_folder(&places.directory)?;
    points::passed("exchange: the -wal is gone");
    Ok(())
}

/// Step 5: the rename is on the disk, in the folder that has the name now and in
/// the one that had it.
fn sync_replaced(places: &Places) -> io::Result<()> {
    points::may_fail("exchange: the new name is synced")?;
    files::sync_folder(&places.directory)?;
    files::sync_folder(&places.folder())
}

/// Step 6. Only after [`sync_replaced`].
fn finish_note(places: &Places) -> io::Result<()> {
    points::may_fail("exchange: the note gets its last name")?;
    files::rename(&places.note(), &places.finished_note())?;
    files::sync_folder(&places.folder())
}

/// Begin the exchange: write the note, then carry it out. The new file is
/// complete and synced, and the copy in the folder is complete, synced and equal to
/// the damaged files, which `held` has compared.
///
/// After [`Fault::Unfinished`], the new database is in its place and the note
/// must stay. After every other error, the damaged database is complete, no copy of
/// it is left, and the caller clears the folder.
#[cfg(feature = "repair")]
pub(crate) fn exchange(places: &Places, held: Held, note: &Note) -> Result<(), Fault> {
    let value = note.to_json();
    folder::write(&places.note(), |file| {
        serde_json::to_writer_pretty(file, &value).map_err(io::Error::from)
    })?;
    points::passed("exchange: the note is written");
    let copies = kept::Copies::of(places);
    let done = points::may_fail("exchange: the copy gets its place")
        .and_then(|()| copies.take_in(&places.unfinished_copy(), &note.kept))
        .map_err(Fault::from)
        .and_then(|()| {
            points::passed("exchange: the copy is kept");
            carry_out(places, held, note)
        });
    if !matches!(done, Ok(()) | Err(Fault::Unfinished(_))) {
        copies.give_up(&note.kept);
    }
    done
}

/// Steps 2 to 6. Each of them can be done again after a crash.
fn carry_out(places: &Places, mut held: Held, note: &Note) -> Result<(), Fault> {
    held.merge(places, note)?;
    held.replace(places, note)?;
    points::passed("exchange: the new database is in place");
    finish_note(places).map_err(Fault::Unfinished)?;
    points::passed("exchange: the note is finished");
    Ok(())
}

/// Whether `path` is the name of a link.
pub(crate) fn is_link(path: &Path) -> io::Result<bool> {
    Ok(files::symlink_metadata(path)?.is_some_and(|metadata| metadata.is_symlink()))
}

/// The table in which a repaired database says which repair has made it.
pub(crate) const MARK_TABLE: &str = "cortexkit_repair";

/// The mark of the repair that has made this database, if one has.
fn mark_of(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [MARK_TABLE],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(None);
    }
    let sql = format!("SELECT mark FROM {MARK_TABLE} WHERE id = 1");
    conn.query_row(&sql, [], |row| row.get(0)).optional()
}

/// A repair that has finished and whose report the program hasn't acknowledged.
#[derive(Debug, Clone)]
pub(crate) struct Finished {
    /// The mark of the database that it has made; `None` when the note can't be
    /// understood.
    pub(crate) mark: Option<String>,
}

impl Finished {
    /// Whether the report is about the database that `conn` has open. A person can
    /// have put a backup in its place since, which misses nothing of what the
    /// report says. When the mark can't be read, the report is told: once too often
    /// does less harm than never.
    pub(crate) fn is_about(&self, conn: &Connection) -> bool {
        match (&self.mark, mark_of(conn)) {
            (Some(mark), Ok(found)) => found.as_ref() == Some(mark),
            _ => true,
        }
    }
}

/// Remove a finished repair whose report isn't about the database that is in its
/// place now.
pub(crate) fn retire(places: &Places) {
    if let Ok(Ok(lock)) = Lock::take(places) {
        folder::clear(places, lock);
    }
}

/// Why an open can't go on after it has looked for a repair.
#[derive(Debug)]
pub(crate) enum Unsettled {
    /// Another process or connection has the files.
    InUse,
    /// The database file is missing, empty or can't be read. Says what a person
    /// has to know.
    Damaged(String),
    /// Something couldn't be read or done that decides what the files are. The
    /// next open tries again.
    Failed(io::Error),
}

impl From<io::Error> for Unsettled {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<InUse> for Unsettled {
    fn from(_: InUse) -> Self {
        Self::InUse
    }
}

/// How an exchange that a crash cut has ended now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// The new database is in its place.
    Done,
    /// It is dropped. The damaged database is there as the repair has found it, so
    /// the copy of it says nothing more.
    Undone,
    /// It is dropped, and something else than the repair has changed the database
    /// since, or that can't be told. The copy stays: nothing else may have what it
    /// has.
    Overtaken,
}

/// Finish or drop a repair that a crash cut. Every opener for writing calls
/// this first, and it holds the store's lease. Returns the finished repair whose
/// report the program hasn't acknowledged, if there is one.
///
/// "It couldn't be read" is never taken for "it isn't there" or "it is done": the
/// store then stays closed and the folder as it is. The same goes for a database
/// that is in use, whose exchange can't be decided. Only what is certain ends a
/// repair that was cut: that it is complete now, or that it can't be finished
/// because the damaged database, the new one or the kept copy isn't the noted one.
pub(crate) fn settle(
    places: &Places,
    owner: &Owner,
    wait: Duration,
) -> Result<Option<Finished>, Unsettled> {
    let marked = match folder::marked(places) {
        Ok(marked) => marked,
        Err(error) if folder::is_there(places)? => return Err(stuck(places, error)),
        Err(error) => return Err(error.into()),
    };
    let Some(marked_for) = marked else {
        return Ok(None);
    };
    // Nothing in somebody else's folder is changed, and that includes the lock.
    if marked_for != *owner {
        return match folder::is_worked_in(places)? {
            true => Err(Unsettled::InUse),
            false => Ok(None),
        };
    }
    settle_own(places, owner, wait).map_err(|unsettled| match unsettled {
        Unsettled::Failed(error) => stuck(places, error),
        other => other,
    })
}

/// An open that fails because of a cut repair fails every time when the reason
/// stays. So its error says what a program can do.
fn stuck(places: &Places, error: io::Error) -> Unsettled {
    Unsettled::Failed(io::Error::new(
        error.kind(),
        format!(
            "a repair of this database was cut and can't be finished now: {error}; it waits in {}, \
             and StoreLease::give_up_cut_repair gives it up",
            places.folder().display()
        ),
    ))
}

fn settle_own(
    places: &Places,
    owner: &Owner,
    wait: Duration,
) -> Result<Option<Finished>, Unsettled> {
    if let Some(finished) = finished(places)? {
        return Ok(Some(finished));
    }
    let lock = Lock::take(places)??;
    match folder::marked(places)? {
        Some(now) if now == *owner => {}
        Some(_) => return Ok(None),
        // Somebody else has finished. Taking the lock has made the folder again.
        None => {
            folder::remove_folder(places, lock);
            return Ok(None);
        }
    }
    if let Some(finished) = finished(places)? {
        return Ok(Some(finished));
    }
    if files::exists(&places.note())? {
        let note = Note::read(&places.note())?;
        let is_new_there = files::exists(&places.new_database())?;
        let ended = match (&note, is_new_there) {
            (Some(note), true) => go_on(places, note, wait)?,
            (Some(note), false) => is_put_in_place(places, note, wait)?,
            // The new database is still here, so the exchange hasn't come to the
            // rename, and the damaged one is complete. Nothing says which copy is of
            // this repair.
            (None, true) => Ended::Overtaken,
            (None, false) => {
                return Err(io::Error::other(format!(
                    "{} can't be understood, so nothing says whether the repair of this database \
                     was finished; the copy of the damaged files is in {}",
                    places.note().display(),
                    places.kept().display()
                ))
                .into());
            }
        };
        match (ended, note) {
            (Ended::Done, Some(note)) => {
                return Ok(Some(Finished {
                    mark: Some(note.mark),
                }));
            }
            // Before the note goes: a crash in between must not leave a copy that
            // nothing knows of.
            (Ended::Undone, Some(note)) => kept::Copies::of(places).give_up(&note.kept),
            _ => {}
        }
    }
    folder::clear(places, lock);
    Ok(None)
}

/// Give up a repair of this owner's database that was cut: remove the repair's
/// folder and leave the database, its log and the kept copy as they are. Returns
/// whether there was one. The caller holds the store's lease.
///
/// It is the way on when [`settle`] fails each time, so what couldn't be read there
/// doesn't keep this from its work, except where the next open would then do harm.
pub(crate) fn give_up(places: &Places, owner: &Owner) -> Result<bool, Unsettled> {
    match folder::marked(places) {
        Ok(Some(marked_for)) if marked_for == *owner => {}
        Ok(_) => return Ok(false),
        // The marker can't be read, which is why no open gets any further.
        Err(_) if folder::is_there(places)? => {}
        Err(error) => return Err(error.into()),
    }
    let is_finished = || matches!(finished(places), Ok(Some(_)));
    if is_finished() {
        return Ok(false);
    }
    let lock = Lock::take(places)??;
    if is_finished() {
        return Ok(false);
    }
    let folder = places.folder();
    if is_gone(places)? {
        return Err(Unsettled::Damaged(format!(
            "{} is missing or empty, and without the repair in {} the next open would begin an \
             empty database; StoreLease::restore_database puts a backup in its place",
            places.database.display(),
            folder.display()
        )));
    }
    if may_have_old_log(places)? {
        return Err(Unsettled::Damaged(format!(
            "{} may be the log of the damaged database and {} the repaired one, which SQLite would \
             damage with it; StoreLease::restore_database puts a backup in its place",
            places.wal().display(),
            places.database.display()
        )));
    }
    folder::clear(places, lock);
    // What is left of it does no harm, as long as it doesn't stop an open.
    folder::marked(places)?;
    if files::exists(&places.note())? {
        return Err(io::Error::other(format!("{} can't be removed", folder.display())).into());
    }
    Ok(true)
}

/// Whether the `-wal` of the damaged database can lie beside the new one, as
/// [`is_put_in_place`] explains. Only its step 3 may end that.
fn may_have_old_log(places: &Places) -> io::Result<bool> {
    // As long as the new database waits in the folder, the log is beside its own.
    if !files::exists(&places.note())? || files::exists(&places.new_database())? {
        return Ok(false);
    }
    let Some(log) = Source::open_if_present(&places.wal())?.filter(|log| log.len > 0) else {
        return Ok(false);
    };
    let Ok(Some(note)) = Note::read(&places.note()) else {
        return Ok(true);
    };
    let (log, unread) = log.facts()?;
    if unread.is_empty() && note.wal.as_ref() != Some(&log) {
        return Ok(false);
    }
    Ok(!note.is_damaged_one(&Source::live(&places.database)?.facts()?.0))
}

fn finished(places: &Places) -> io::Result<Option<Finished>> {
    if !files::exists(&places.finished_note())? {
        return Ok(None);
    }
    let note = Note::read(&places.finished_note())?;
    Ok(Some(Finished {
        mark: note.map(|note| note.mark),
    }))
}

/// Whether the database file is missing or holds nothing.
fn is_gone(places: &Places) -> io::Result<bool> {
    let database = files::metadata(&places.database)?;
    Ok(database.is_none_or(|file| file.is_file() && file.len() <= 1))
}

/// What a person has to know when the database can't be found or read while the
/// note of a repair is there.
fn damaged_beside_note(places: &Places, note: &Note, how: &str) -> Unsettled {
    Unsettled::Damaged(format!(
        "{} {how}, and a repair of it isn't finished; the damaged database is kept in {}, and \
         what the repair has made is in {}; StoreLease::restore_database puts a backup in its place",
        places.database.display(),
        places.kept().join(&note.kept).display(),
        places.folder().display()
    ))
}

/// Finish an exchange whose new database still waits in the folder, or drop it when
/// it can't be finished any more. Then the damaged database is complete, and the
/// repair can run again.
fn go_on(places: &Places, note: &Note, wait: Duration) -> Result<Ended, Unsettled> {
    if is_gone(places)? {
        return Err(damaged_beside_note(places, note, "is missing or empty"));
    }
    // This crate has made the new file, and the repair can make it again, so one
    // that can't be read is as good as none.
    let new = Source::plain(&places.new_database())
        .and_then(|new| new.map(|new| new.strict_facts()).transpose());
    if !matches!(new, Ok(Some(new)) if new == note.new) {
        return Ok(dropped(places, note));
    }
    let kept = places.kept().join(&note.kept);
    if !is_copy(places, &kept, note)? {
        // The process can have ended before the copy got its place.
        let unfinished = places.unfinished_copy();
        if files::exists(&kept)? || !is_copy(places, &unfinished, note)? {
            return Ok(dropped(places, note));
        }
        kept::Copies::of(places).take_in(&unfinished, &note.kept)?;
    }
    let mut dropped = Ended::Overtaken;
    let done = Held::take(places, wait).and_then(|held| {
        if !held.is_as_noted(places, note)? {
            return Err(Fault::Changed("somebody has written to the database"));
        }
        dropped = Ended::Undone;
        carry_out(places, held, note)
    });
    match done {
        Ok(()) => Ok(Ended::Done),
        Err(Fault::InUse) => Err(Unsettled::InUse),
        Err(Fault::NoDatabase) => Err(damaged_beside_note(places, note, "is missing or empty")),
        Err(Fault::Changed(_)) => Ok(Ended::Overtaken),
        // Then there may be no room for the store to write either, but the person
        // can still read in it.
        Err(Fault::Failed(error))
            if matches!(
                error.kind(),
                io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
            ) =>
        {
            Ok(dropped)
        }
        Err(Fault::Failed(error) | Fault::Unfinished(error)) => Err(error.into()),
    }
}

/// What an exchange leaves that is dropped before it came to the comparison.
/// Whether the database is as noted only decides about the copy, so this doesn't
/// wait for anybody.
fn dropped(places: &Places, note: &Note) -> Ended {
    let is_as_noted = Held::take(places, Duration::ZERO)
        .and_then(|held| held.is_as_noted(places, note).map_err(Fault::from));
    match is_as_noted {
        Ok(true) => Ended::Undone,
        _ => Ended::Overtaken,
    }
}

/// Whether the copy of the damaged files is in `folder`. It is all that can undo the
/// repair, and a person can have deleted it since. Its content was compared and
/// synced before the note was written, so here its sizes are enough.
fn is_copy(places: &Places, folder: &Path, note: &Note) -> io::Result<bool> {
    let size = |suffix: &str| -> io::Result<Option<u64>> {
        let path = folder.join(format!("{}{suffix}", places.file_name()));
        let file = files::symlink_metadata(&path)?;
        Ok(file.filter(|file| file.is_file()).map(|file| file.len()))
    };
    Ok(size("")? == Some(note.damaged.size)
        && size("-wal")?.unwrap_or(0) == note.wal.as_ref().map_or(0, |wal| wal.size))
}

/// The new database isn't in the folder any more: it has taken its place, or
/// somebody has removed it. In the first case, finish what is left. Otherwise, the
/// database that is there now isn't the one that the repair has made.
///
/// A file system can keep the rename through a power cut and lose the removal of
/// the `-wal` before it. SQLite would then replay the damaged database's log into
/// the new one, so step 3 is done again.
fn is_put_in_place(places: &Places, note: &Note, wait: Duration) -> Result<Ended, Unsettled> {
    if is_gone(places)? {
        return Err(damaged_beside_note(places, note, "is missing or empty"));
    }
    let unreadable = || damaged_beside_note(places, note, "can't be read");
    // An older version can have been killed while it turned the new database to a
    // `-wal`, and has left the journal of that.
    let held = match Held::take_with(places, wait, Journal::PlayBack) {
        Ok(held) => held,
        Err(Fault::InUse) => return Err(Unsettled::InUse),
        Err(Fault::Changed(_)) => return Ok(Ended::Overtaken),
        // SQLite can't make anything of it, which the damage can explain.
        Err(_) => {
            let (now, lost) = Source::live(&places.database)
                .and_then(|file| file.facts())
                .map_err(|_| unreadable())?;
            return match lost.is_empty() && note.is_damaged_one(&now) {
                true => Ok(Ended::Overtaken),
                false => Err(unreadable()),
            };
        }
    };
    let (now, _) = held.database.facts()?;
    if note.is_damaged_one(&now) {
        return Ok(match held.is_as_noted(places, note) {
            Ok(true) => Ended::Undone,
            _ => Ended::Overtaken,
        });
    }
    if now == note.new {
        let log = wal_facts(held.log.as_ref())?;
        if log.is_some() && log == note.wal {
            held.remove_old_log(places, note)
                .map_err(|fault| match fault {
                    Fault::InUse => Unsettled::InUse,
                    Fault::Failed(error) => Unsettled::Failed(error),
                    _ => unreadable(),
                })?;
        }
    } else if held.mark().map_err(|_| unreadable())?.as_ref() != Some(&note.mark) {
        // Somebody has put another database here.
        return Ok(Ended::Overtaken);
    }
    sync_replaced(places)?;
    finish_note(places)?;
    Ok(Ended::Done)
}

impl Held {
    /// Step 3 again, beside the new database.
    #[cfg(not(windows))]
    fn remove_old_log(self, places: &Places, _note: &Note) -> Result<(), Fault> {
        Ok(remove_log(places)?)
    }

    /// Step 3 again, beside the new database.
    #[cfg(windows)]
    fn remove_old_log(self, places: &Places, note: &Note) -> Result<(), Fault> {
        drop(self);
        let guard = Guard::take(places)?;
        if guard.log != note.wal || guard.database.facts()?.0 != note.new {
            return Err(Fault::InUse);
        }
        remove_log(places).map_err(in_use_if_refused)
    }
}

/// Sync a finished database file and return what it holds.
#[cfg(feature = "repair")]
pub(crate) fn complete(path: &Path) -> io::Result<Facts> {
    let file = Source::open_to_write(path)?;
    files::sync(file.file(), path)?;
    if let Some(folder) = path.parent() {
        files::sync_folder(folder)?;
    }
    file.strict_facts()
}
