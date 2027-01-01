//! The folder `damaged-store/` beside `store.db`: copies of damaged files, and
//! files that a backup has replaced, each in a folder of its own that is named after
//! the time it was made.
//!
//! They exist so that a repair or a restore can be undone and so that commits that
//! SQLite no longer reads aren't lost for good. They also hold what a person has deleted
//! since, so a program removes them after a while
//! ([`delete_expired_damaged_copies`]).
//!
//! A database whose name differs only in its ending has the same folder, and a
//! person can put files there. So a copy counts only when it holds this
//! database's file, and only the files that this crate puts there are removed.
//!
//! A log that is kept because it lost commits has a record beside it, also after
//! the program has acknowledged the loss: it tells whether a loss that an open
//! finds has been reported before.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use cortexkit_lease::{create_private_dir, create_private_file};
use serde_json::Value;

use super::{
    exchange::Note,
    files::{self, Plain, Source},
    folder::{self, InUse, Lock},
    wal::{self, Evidence, Lost, FRAME_HEADER},
    Places,
};
use crate::{sqlite_backend::store_file, StorageDescriptor, StoreError};

/// How long [`delete_expired_damaged_copies`] keeps a copy.
const KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A folder with this ending isn't complete.
const UNFINISHED: &str = ".partial";
/// How old an incomplete folder is when nobody can still be working on it.
const ABANDONED: Duration = Duration::from_secs(24 * 60 * 60);
const WAL_ENDING: &str = "-wal";
/// The record of a loss that the program hasn't acknowledged, and its name once
/// it has.
const LOST: &str = "lost-commits.json";
const ACKNOWLEDGED: &str = "acknowledged.json";
/// The backup, and what keeps its place, until a restore is done. They are in the
/// folder of the files that it replaces.
pub(super) const STAGED: &str = "restored.partial";
pub(super) const PLACEHOLDER: &str = "placeholder.partial";
const RECORD_FORMAT: u64 = 1;

/// What a kept copy holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeptKind {
    /// The whole database, as it was before a repair or a restored backup
    /// ([`StoreLease::restore_database`](crate::StoreLease::restore_database))
    /// replaced it.
    Database,
    /// Only the write-ahead log: it held commits that SQLite no longer reads
    /// ([`LostCommits`]), or a backup was restored where the database itself was
    /// gone.
    WriteAheadLog,
}

/// A copy of damaged files, or the files that a backup has replaced, kept beside the
/// database.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeptCopy {
    /// The name of its folder, for [`delete_damaged_copy`].
    pub name: String,
    /// When it was made.
    pub made_at: SystemTime,
    /// The size of its files. On a file system that shares equal blocks, it may
    /// take less.
    pub bytes: u64,
    /// What it holds.
    pub kind: KeptKind,
}

/// The write-ahead log held committed transactions that SQLite no longer reads,
/// because an entry before them is damaged. The store opens without them.
///
/// This is evidence, not proof. With `PRAGMA synchronous = NORMAL`, or on a
/// drive that reports a flush it didn't make, a plain power cut leaves the same
/// trace.
///
/// Every open that looks for it reports a loss until the program calls
/// [`acknowledge_lost_commits`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LostCommits {
    /// What [`acknowledge_lost_commits`] takes. `None` when nothing could be
    /// written about the loss, most likely because the disk is full: then the
    /// next open looks again.
    pub name: Option<String>,
    /// Whether a copy of the write-ahead log was kept. [`kept_damaged_copies`]
    /// lists it under `name`, until it is deleted.
    pub kept: bool,
    /// Whether a whole later transaction shows the loss. Without that, a commit
    /// may have been lost, or a power cut has only torn the last transaction,
    /// which nobody had been told was written. Only a repair asks about that,
    /// because the promises of a program hang on it; an open lets it pass, and
    /// [`SqliteOpener::refuse_lost_commits`](crate::SqliteOpener::refuse_lost_commits)
    /// doesn't refuse for it.
    pub certain: bool,
    /// Technical detail in English, for a log.
    pub detail: String,
}

fn copies_of(descriptor: &StorageDescriptor) -> Result<Option<Copies>, StoreError> {
    let Some(path) = store_file(descriptor)? else {
        return Ok(None);
    };
    let places = Places::of(&path).map_err(StoreError::Io)?;
    Ok(Some(Copies::of(&places)))
}

/// The copies of damaged files kept for this store, oldest first: whole
/// databases that a repair or a backup replaced, and write-ahead logs that lost
/// commits.
///
/// Empty for an in-memory database.
pub fn kept_damaged_copies(descriptor: &StorageDescriptor) -> Result<Vec<KeptCopy>, StoreError> {
    match copies_of(descriptor)? {
        Some(copies) => copies.list().map_err(StoreError::Io),
        None => Ok(Vec::new()),
    }
}

/// Delete one kept copy. `name` is a [`KeptCopy::name`]. Returns whether there
/// was such a copy; any other name deletes nothing.
///
/// Deleting the copy of a write-ahead log doesn't acknowledge the loss
/// ([`acknowledge_lost_commits`]).
///
/// An `Err`, and nothing is deleted, while a repair of the database runs or one
/// that was cut still needs this copy. The next open for writing ends that.
pub fn delete_damaged_copy(descriptor: &StorageDescriptor, name: &str) -> Result<bool, StoreError> {
    let Some(copies) = copies_of(descriptor)? else {
        return Ok(false);
    };
    let needed = copies.needed(descriptor)?;
    if needed.name.as_deref() == Some(name) {
        return Err(StoreError::Backend(format!(
            "the repair that has kept {name} isn't finished; the next open of the store finishes it"
        )));
    }
    // Only a name from the list is used in a path, so a name with a separator
    // can't lead anywhere else.
    let list = copies.list().map_err(StoreError::Io)?;
    let Some(copy) = list.iter().find(|copy| copy.name == name) else {
        return Ok(false);
    };
    copies.delete(copy).map_err(StoreError::Io)?;
    Ok(true)
}

/// Delete the kept copies that are older than 30 days at `now`. Returns how many
/// there were. Nothing in this crate calls it: a program does, for example once
/// a day. A copy that a cut repair still needs stays, and while a repair runs, this
/// ends as an `Err`.
pub fn delete_expired_damaged_copies(
    descriptor: &StorageDescriptor,
    now: SystemTime,
) -> Result<usize, StoreError> {
    let Some(copies) = copies_of(descriptor)? else {
        return Ok(0);
    };
    let needed = copies.needed(descriptor)?;
    let mut deleted = 0;
    for copy in copies.list().map_err(StoreError::Io)? {
        let is_needed = needed.name.as_ref() == Some(&copy.name);
        if !is_needed && is_older(now, copy.made_at, KEEP_FOR) {
            copies.delete(&copy).map_err(StoreError::Io)?;
            deleted += 1;
        }
    }
    copies.finish_deletions(now).map_err(StoreError::Io)?;
    Ok(deleted)
}

/// Say that the person or the program knows about a loss of commits and goes on
/// without them. `name` is [`LostCommits::name`]. Returns whether there is such
/// a loss; acknowledging it twice does no harm.
///
/// After that, no open reports this loss again, and a repair no longer ends
/// because of it. The copy of the write-ahead log stays.
pub fn acknowledge_lost_commits(
    descriptor: &StorageDescriptor,
    name: &str,
) -> Result<bool, StoreError> {
    let Some(copies) = copies_of(descriptor)? else {
        return Ok(false);
    };
    let losses = copies.losses().map_err(StoreError::Io)?;
    let Some(loss) = losses.iter().find(|loss| loss.name == name) else {
        return Ok(false);
    };
    if !loss.acknowledged {
        let folder = copies.folder.join(name);
        files::rename(&folder.join(LOST), &folder.join(ACKNOWLEDGED)).map_err(StoreError::Io)?;
        files::sync_folder(&folder).map_err(StoreError::Io)?;
    }
    Ok(true)
}

fn is_older(now: SystemTime, made_at: SystemTime, age: Duration) -> bool {
    now.duration_since(made_at).is_ok_and(|since| since > age)
}

/// The copies kept for one database.
pub(crate) struct Copies {
    places: Places,
    folder: PathBuf,
    /// The names of the two files that a copy can hold.
    database: String,
    wal: String,
}

/// What a repair still needs.
struct Needed {
    /// The copy that the note of a cut repair names.
    name: Option<String>,
    /// Keeps a repair from beginning or going on meanwhile. `None` when there is no
    /// folder of one.
    _lock: Option<Lock>,
}

/// The record of one loss.
struct Loss {
    name: String,
    acknowledged: bool,
    kept: bool,
    certain: bool,
    detail: String,
    /// `None` when the record can't be read.
    evidence: Option<Evidence>,
}

impl Loss {
    fn report(&self) -> LostCommits {
        LostCommits {
            name: Some(self.name.clone()),
            kept: self.kept,
            certain: self.certain,
            detail: self.detail.clone(),
        }
    }
}

impl Copies {
    pub(crate) fn of(places: &Places) -> Self {
        let database = places.file_name();
        Self {
            places: places.clone(),
            folder: places.kept(),
            wal: format!("{database}{WAL_ENDING}"),
            database,
        }
    }

    /// Ask before a copy is deleted: without it, a repair can't be undone.
    fn needed(&self, descriptor: &StorageDescriptor) -> Result<Needed, StoreError> {
        let io = StoreError::Io;
        if folder::marked(&self.places).map_err(io)?.is_none() {
            return Ok(Needed {
                name: None,
                _lock: None,
            });
        }
        let lock = Lock::take(&self.places).map_err(io)?.map_err(|InUse| {
            StoreError::Lease(cortexkit_lease::LeaseError::Held {
                key: crate::lease_key(descriptor),
            })
        })?;
        let name = match Note::read(&self.places.note()).map_err(io)? {
            Some(note) => Some(note.kept),
            None if files::exists(&self.places.note()).map_err(io)? => {
                return Err(StoreError::Io(io::Error::other(format!(
                    "{} can't be understood, so nothing says which copy it needs",
                    self.places.note().display()
                ))));
            }
            None => None,
        };
        Ok(Needed {
            name,
            _lock: Some(lock),
        })
    }

    /// The folders in here whose name says when they were made, oldest first.
    fn folders(&self) -> io::Result<Vec<(String, SystemTime, KeptKind)>> {
        let entries = match std::fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let mut folders = Vec::new();
        for entry in entries {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let whole = name.strip_suffix(UNFINISHED).unwrap_or(&name);
            if let Some((made_at, kind)) = read_name(whole) {
                if entry.file_type()?.is_dir() {
                    folders.push((name, made_at, kind));
                }
            }
        }
        folders.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
        Ok(folders)
    }

    /// The size of a copy's file, or `None` when the copy doesn't have it.
    fn size(&self, name: &str, file: &str) -> io::Result<Option<u64>> {
        match std::fs::symlink_metadata(self.folder.join(name).join(file)) {
            Ok(metadata) => Ok(metadata.is_file().then_some(metadata.len())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn list(&self) -> io::Result<Vec<KeptCopy>> {
        let mut copies = Vec::new();
        for (name, made_at, kind) in self.folders()? {
            if name.ends_with(UNFINISHED) {
                continue;
            }
            let counts = match kind {
                KeptKind::Database => &self.database,
                KeptKind::WriteAheadLog => &self.wal,
            };
            if self.size(&name, counts)?.is_some() {
                let mut bytes = 0;
                for file in self.files() {
                    bytes += self.size(&name, &file)?.unwrap_or(0);
                }
                copies.push(KeptCopy {
                    name,
                    made_at,
                    bytes,
                    kind,
                });
            }
        }
        Ok(copies)
    }

    /// Every file that this crate puts into a copy, except the record of a loss. The
    /// database comes first.
    fn files(&self) -> [String; 6] {
        let beside = |suffix: &str| format!("{}{suffix}", self.database);
        [
            self.database.clone(),
            self.wal.clone(),
            beside("-journal"),
            beside("-shm"),
            STAGED.into(),
            PLACEHOLDER.into(),
        ]
    }

    fn remove_files(&self, name: &str, kind: KeptKind) -> io::Result<()> {
        // A person can have put a database beside a log that was kept alone.
        let own = match kind {
            KeptKind::Database => 0,
            KeptKind::WriteAheadLog => 1,
        };
        for file in &self.files()[own..] {
            files::remove_if_present(&self.folder.join(name).join(file))?;
        }
        Ok(())
    }

    /// Make the folder for files that a backup replaces. It isn't listed before the
    /// database or its log is in it.
    pub(super) fn new_folder(&self, kind: KeptKind) -> io::Result<(String, PathBuf)> {
        create_private_dir(&self.folder)?;
        let name = free_name(&self.folder, kind)?;
        let folder = self.folder.join(&name);
        create_private_dir(&folder)?;
        Ok((name, folder))
    }

    /// Remove a folder from [`Copies::new_folder`], which the old files aren't in.
    pub(super) fn discard(&self, name: &str, kind: KeptKind) {
        let _ = self.remove_files(name, kind);
        self.remove_empty(&self.folder.join(name));
    }

    pub(super) fn find(&self, name: &str) -> io::Result<Option<KeptCopy>> {
        let list = self.list()?;
        Ok(list.into_iter().find(|copy| copy.name == name))
    }

    /// A name for the copy of a whole database.
    #[cfg(feature = "repair")]
    pub(crate) fn new_name(&self) -> io::Result<String> {
        free_name(&self.folder, KeptKind::Database)
    }

    /// Take in the copy of a whole database that is complete in another folder of
    /// the same file system.
    pub(crate) fn take_in(&self, copy: &Path, name: &str) -> io::Result<()> {
        create_private_dir(&self.folder)?;
        put_in_place(copy, &self.folder, name)
    }

    /// Delete the copy of a repair that has changed nothing.
    pub(crate) fn give_up(&self, name: &str) {
        if let Ok(list) = self.list() {
            for copy in list.iter().filter(|copy| copy.name == name) {
                let _ = self.delete(copy);
            }
        }
    }

    /// Delete a copy. The database goes first: without it, the folder no longer
    /// counts as a copy, so a crash in between leaves nothing that looks whole.
    fn delete(&self, copy: &KeptCopy) -> io::Result<()> {
        self.remove_files(&copy.name, copy.kind)?;
        self.remove_empty(&self.folder.join(&copy.name));
        Ok(())
    }

    /// Remove a folder if nothing is left in it, and then this one.
    fn remove_empty(&self, folder: &Path) {
        // Both fail while something else is in them, which is right.
        let _ = std::fs::remove_dir(folder);
        let _ = std::fs::remove_dir(&self.folder);
    }

    /// Delete what a crash has left of a deletion or of a copy being made.
    fn finish_deletions(&self, now: SystemTime) -> io::Result<()> {
        for (name, made_at, kind) in self.folders()? {
            let folder = self.folder.join(&name);
            if name.ends_with(UNFINISHED) {
                if is_older(now, made_at, ABANDONED) {
                    for file in [&self.wal, LOST] {
                        files::remove_if_present(&folder.join(file))?;
                    }
                    self.remove_empty(&folder);
                }
                continue;
            }
            let counts = match kind {
                KeptKind::Database => &self.database,
                KeptKind::WriteAheadLog => &self.wal,
            };
            // With a backup in it, a restore can still be working on it.
            let is_idle = self.size(&name, STAGED)?.is_none() || is_older(now, made_at, ABANDONED);
            if is_idle && self.size(&name, counts)?.is_none() {
                self.remove_files(&name, kind)?;
                self.remove_empty(&folder);
            }
        }
        Ok(())
    }

    /// Every loss that has a record, oldest first.
    fn losses(&self) -> io::Result<Vec<Loss>> {
        let mut losses = Vec::new();
        for (name, _, kind) in self.folders()? {
            if kind != KeptKind::WriteAheadLog || name.ends_with(UNFINISHED) {
                continue;
            }
            let folder = self.folder.join(&name);
            for (file, acknowledged) in [(LOST, false), (ACKNOWLEDGED, true)] {
                let text = match files::read_small(&folder.join(file))? {
                    Plain::File(text) => text,
                    Plain::Missing => continue,
                    // Counts as a record that can't be read.
                    Plain::Odd => Vec::new(),
                };
                let kept = self.size(&name, &self.wal)?.is_some();
                let (detail, certain, evidence) = match read_record(&text, &self.database) {
                    Record::Ours {
                        detail,
                        certain,
                        evidence,
                    } => (detail, certain, Some(evidence)),
                    // Better one report too many. The log beside it says whose
                    // it is.
                    Record::Unreadable if kept => {
                        ("the record of this loss can't be read".into(), true, None)
                    }
                    Record::Unreadable | Record::Other => break,
                };
                losses.push(Loss {
                    name,
                    acknowledged,
                    kept,
                    certain,
                    detail,
                    evidence,
                });
                break;
            }
        }
        Ok(losses)
    }

    /// The losses that the program hasn't acknowledged, the certain ones first.
    #[cfg(feature = "repair")]
    pub(crate) fn unacknowledged(&self) -> io::Result<Vec<LostCommits>> {
        let losses = self.losses()?;
        let open = losses.iter().filter(|loss| !loss.acknowledged);
        let mut open: Vec<_> = open.map(Loss::report).collect();
        open.sort_by_key(|loss| !loss.certain);
        Ok(open)
    }

    /// What a repair has to tell about a loss that it has found, or about commits
    /// that may be lost. `None` once the program has acknowledged it. The program
    /// needs the name for that, so what has no record yet gets one, with a copy of
    /// the log.
    #[cfg(feature = "repair")]
    pub(crate) fn told(
        &self,
        places: &Places,
        lost: &Lost,
        certain: bool,
    ) -> io::Result<Option<LostCommits>> {
        let losses = self.losses()?;
        let mut same = losses
            .iter()
            .filter(|loss| self.is_same(loss, &lost.evidence));
        let first = same.next();
        if first.is_some_and(|loss| loss.acknowledged) || same.any(|loss| loss.acknowledged) {
            return Ok(None);
        }
        Ok(Some(match first {
            Some(loss) => loss.report(),
            None => self.keep_or_say(places, lost, certain),
        }))
    }

    fn keep_or_say(&self, places: &Places, lost: &Lost, certain: bool) -> LostCommits {
        let kept = self.keep(places, lost, certain);
        kept.unwrap_or_else(|error| LostCommits {
            name: None,
            kept: false,
            certain,
            detail: format!("{}; it couldn't be recorded: {error}", lost.detail),
        })
    }

    /// Whether a record is about the loss that this evidence shows. The open that
    /// follows a loss writes over the damaged entries, and a later one then finds
    /// another of the lost commits first. The kept log has all of them.
    fn is_same(&self, loss: &Loss, evidence: &Evidence) -> bool {
        if loss.evidence.as_ref() == Some(evidence) {
            return true;
        }
        let kept = Source::open(&self.folder.join(&loss.name).join(&self.wal));
        let mut there = [0; FRAME_HEADER];
        kept.is_ok_and(|kept| {
            evidence.offset + FRAME_HEADER as u64 <= kept.len
                && kept.read_exact_at(evidence.offset, &mut there).is_ok()
        }) && there == evidence.bytes
    }

    /// Keep the `-wal` of a loss that has no record yet.
    fn keep(&self, places: &Places, lost: &Lost, certain: bool) -> io::Result<LostCommits> {
        let copy = Unfinished::begin(&self.folder)?;
        let log = copy.path.join(&self.wal);
        let mut detail = lost.detail.clone();
        let copied = Source::open(&places.wal()).and_then(|wal| files::copy(&wal, &log, |_| {}));
        let kept = match copied {
            Ok((_, unreadable)) => {
                if !unreadable.is_empty() {
                    detail.push_str("; the disk can't read all of the -wal, so its copy has gaps");
                }
                true
            }
            // Most likely the disk is full. The record is small.
            Err(error) => {
                let _ = files::remove_if_present(&log);
                detail.push_str(&format!("; the -wal couldn't be kept: {error}"));
                false
            }
        };
        let written = create_private_file(&copy.path.join(LOST)).and_then(|mut file| {
            let record = write_record(&self.database, &detail, certain, &lost.evidence);
            file.write_all(record.as_bytes())?;
            file.sync_all()
        });
        if let Err(error) = written {
            copy.discard();
            return Err(error);
        }
        Ok(LostCommits {
            name: Some(copy.finish()?),
            kept,
            certain,
            detail,
        })
    }

    /// Forget the acknowledged losses whose log is gone and that nothing in the
    /// `-wal` shows any more.
    fn forget(&self, losses: &[Loss], evidence: Option<&Evidence>) {
        for loss in losses {
            let shown = evidence.is_some_and(|evidence| self.is_same(loss, evidence));
            if loss.acknowledged && !loss.kept && !shown {
                let folder = self.folder.join(&loss.name);
                let _ = files::remove_if_present(&folder.join(ACKNOWLEDGED));
                self.remove_empty(&folder);
            }
        }
    }
}

/// Look for lost commits in the `-wal` before SQLite opens the database: SQLite
/// cuts the file at the damaged entry, and its next checkpoint removes what lies
/// behind. A loss is kept and recorded once and reported until it is
/// acknowledged, also when nothing in the `-wal` shows it any more.
///
/// Errors don't end the look. Without these commits, the store is as SQLite
/// would have shown it anyway, and a `-wal` that can't be read is SQLite's to
/// report.
pub(crate) fn look(places: &Places) -> Option<LostCommits> {
    let copies = Copies::of(places);
    let losses = copies.losses().unwrap_or_default();
    let lost = wal::read(&places.wal(), false)
        .ok()
        .flatten()
        .and_then(|wal| wal.lost);
    copies.forget(&losses, lost.as_ref().map(|lost| &lost.evidence));
    if let Some(lost) = &lost {
        let known = losses
            .iter()
            .find(|loss| copies.is_same(loss, &lost.evidence));
        match known {
            Some(known) if !known.acknowledged => return Some(known.report()),
            Some(_) => {}
            None => return Some(copies.keep_or_say(places, lost, true)),
        }
    }
    // One that a repair has recorded can be less than certain.
    let open = losses.iter().filter(|loss| !loss.acknowledged);
    open.min_by_key(|loss| !loss.certain).map(Loss::report)
}

fn write_record(database: &str, detail: &str, certain: bool, evidence: &Evidence) -> String {
    let mut text = serde_json::to_string_pretty(&serde_json::json!({
        "about": "The -wal of this database lost commits. An open that looks for it reports it \
                  until the program acknowledges it.",
        "format": RECORD_FORMAT,
        "database": database,
        "detail": detail,
        "certain": certain,
        "evidence": { "offset": evidence.offset, "bytes": files::hex(&evidence.bytes) },
    }))
    .unwrap_or_default();
    text.push('\n');
    text
}

enum Record {
    Ours {
        detail: String,
        certain: bool,
        evidence: Evidence,
    },
    /// About another database, or from a later version.
    Other,
    Unreadable,
}

fn read_record(text: &[u8], database: &str) -> Record {
    let Ok(value) = serde_json::from_slice::<Value>(text) else {
        return Record::Unreadable;
    };
    let named = value.get("database").and_then(Value::as_str);
    let format = value.get("format").and_then(Value::as_u64);
    match (named, format) {
        (Some(named), Some(RECORD_FORMAT)) if named == database => {}
        (Some(_), Some(_)) => return Record::Other,
        _ => return Record::Unreadable,
    }
    let read = || {
        let evidence = value.get("evidence")?;
        let bytes = files::from_hex(evidence.get("bytes")?.as_str()?)?;
        Some(Record::Ours {
            detail: value.get("detail")?.as_str()?.to_owned(),
            certain: value.get("certain")?.as_bool()?,
            evidence: Evidence {
                offset: evidence.get("offset")?.as_u64()?,
                bytes: bytes.try_into().ok()?,
            },
        })
    };
    read().unwrap_or(Record::Unreadable)
}

/// A name for a new copy that nothing in the folder has.
fn free_name(folder: &Path, kind: KeptKind) -> io::Result<String> {
    let base = write_time(SystemTime::now());
    for nth in 1u32.. {
        let mut name = match nth {
            1 => base.clone(),
            nth => format!("{base}-{nth}"),
        };
        if kind == KeptKind::WriteAheadLog {
            name.push_str(WAL_ENDING);
        }
        let taken = files::exists(&folder.join(&name))?
            || files::exists(&folder.join(format!("{name}{UNFINISHED}")))?;
        if !taken {
            return Ok(name);
        }
    }
    Err(io::Error::other("no free name for a kept copy"))
}

/// A new folder for the copy of a log. It isn't listed until
/// [`Unfinished::finish`].
struct Unfinished {
    folder: PathBuf,
    name: String,
    path: PathBuf,
}

impl Unfinished {
    fn begin(folder: &Path) -> io::Result<Self> {
        create_private_dir(folder)?;
        let name = free_name(folder, KeptKind::WriteAheadLog)?;
        let path = folder.join(format!("{name}{UNFINISHED}"));
        create_private_dir(&path)?;
        Ok(Self {
            folder: folder.to_path_buf(),
            name,
            path,
        })
    }

    fn finish(self) -> io::Result<String> {
        put_in_place(&self.path, &self.folder, &self.name)?;
        Ok(self.name)
    }

    /// Remove the folder, which this value has made.
    fn discard(&self) {
        let _ = std::fs::remove_dir_all(&self.path);
        let _ = std::fs::remove_dir(&self.folder);
    }
}

/// Give a complete copy its name, durably.
fn put_in_place(copy: &Path, folder: &Path, name: &str) -> io::Result<()> {
    files::sync_folder(copy)?;
    files::rename(copy, &folder.join(name))?;
    files::sync_folder(folder)?;
    match folder.parent() {
        Some(parent) => files::sync_folder(parent),
        None => Ok(()),
    }
}

/// `20260714T101112Z`, in UTC.
fn write_time(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = date(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// When the copy with this name was made.
#[cfg(feature = "repair")]
pub(crate) fn made_at(name: &str) -> Option<SystemTime> {
    Some(read_name(name)?.0)
}

/// What a folder's name says, or `None` for a folder that isn't a kept copy.
fn read_name(name: &str) -> Option<(SystemTime, KeptKind)> {
    let (rest, kind) = match name.strip_suffix(WAL_ENDING) {
        Some(rest) => (rest, KeptKind::WriteAheadLog),
        None => (name, KeptKind::Database),
    };
    let (time, nth) = match rest.split_once('-') {
        Some((time, nth)) => (time, Some(nth)),
        None => (rest, None),
    };
    if nth.is_some_and(|nth| nth.parse::<u32>().is_err()) {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u64> {
        let part = time.get(range)?;
        part.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    if time.len() != 16 || time.get(8..9) != Some("T") || !time.ends_with('Z') {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(4..6)?, digits(6..8)?);
    let (hour, minute, second) = (digits(9..11)?, digits(11..13)?, digits(13..15)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some((UNIX_EPOCH + Duration::from_secs(seconds), kind))
}

/// Days since 1970-01-01 of a date in the Gregorian calendar. Years start in
/// March here, so that the leap day is a year's last day.
fn days(year: u64, month: u64, day: u64) -> u64 {
    let year = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let before = year * 365 + year / 4 - year / 100 + year / 400;
    before + day_of_year - 719_468
}

/// The date that is `days` after 1970-01-01. The reverse of [`days`].
fn date(days: u64) -> (u64, u64, u64) {
    let days = days + 719_468;
    let (era, day_of_era) = (days / 146_097, days % 146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_when_the_copy_was_made() {
        for (seconds, name) in [
            (0, "19700101T000000Z"),
            (951_782_399, "20000228T235959Z"),
            (951_782_400, "20000229T000000Z"),
            (1_784_023_872, "20260714T101112Z"),
            (4_107_542_400, "21000301T000000Z"),
        ] {
            let time = UNIX_EPOCH + Duration::from_secs(seconds);
            assert_eq!(write_time(time), name);
            assert_eq!(read_name(name), Some((time, KeptKind::Database)));
            assert_eq!(
                read_name(&format!("{name}-3-wal")),
                Some((time, KeptKind::WriteAheadLog))
            );
        }
        for other in [
            "",
            "backup",
            "20260714T101112Z.partial",
            "20260714T101112Z-x",
            "20261314T101112Z",
            "../20260714T1011",
        ] {
            assert_eq!(read_name(other), None, "{other}");
        }
    }
}
