//! The folder in which a repair works, `store.db.cortexkit-repair/` beside
//! `store.db`.
//!
//! | In the folder | |
//! |---|---|
//! | `marker.json` | Says that a repair of this crate made the folder, for which database and for whom. The first file in it and the last one out. |
//! | `new.db` | The new database until it takes its place. |
//! | `copy/` | The copy of the damaged files until it is complete. |
//! | `report.json` | What the repair found missing and did, for the program. |
//! | `exchange.json` | The note: the new database is complete and takes the place of the damaged one, see [`exchange`](super::exchange). |
//! | `finished.json` | The note once that is done. The folder stays with it until the program has acknowledged the report. |
//! | `*.lease` | The lock of whoever works in here. |
//!
//! An open for writing looks for the folder, which is one question to the file
//! system. It touches something in it only when the marker proves that this
//! crate made it, for the same database and the same owner. It leaves alone what
//! a later version made, or what a person has put there. Only files with the
//! names above are ever removed; when anything else is in the folder, that stays,
//! and the folder with it.
//!
//! # Two owners
//!
//! The store's lease carries the name of its module, so two programs that open
//! the same file under different names each get one. The lock in the folder is
//! the same for both: while one repairs, the other's open ends as "in use". An
//! older version doesn't know the lock. The owner that is recorded in the
//! database refuses it, unless it opens the file by a URI, which has no owner.
//! The exchange itself excludes everybody, by SQLite's own lock.

#[cfg(feature = "repair")]
use std::io::Write;
use std::{io, path::Path};

use cortexkit_lease::{FileLeaseStore, LeaseError, LeaseHandle, LeaseKey, LeaseStore};
use serde_json::Value;

use super::{
    files::{self, Plain},
    with_suffix, Places,
};
use crate::StorageDescriptor;

pub(super) const FORMAT: u64 = 1;
/// How a marker begins, whatever else it says.
#[cfg(feature = "repair")]
const BEGINNING: &str =
    "{\n  \"about\": \"cortexkit-store repairs the damaged database beside this folder";

/// Whose database a repair works on. A program that opens it under another name
/// has no business with that repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) module_id: String,
    pub(crate) storage_namespace: String,
}

impl Owner {
    pub(crate) fn of(descriptor: &StorageDescriptor) -> Self {
        Self {
            module_id: descriptor.module_id.clone(),
            storage_namespace: descriptor.storage_namespace.clone(),
        }
    }
}

/// Another process works in the folder.
#[derive(Debug)]
pub(crate) struct InUse;

/// Held by whoever changes something in the folder.
pub(crate) struct Lock(Box<dyn LeaseHandle>);

impl Lock {
    pub(crate) fn take(places: &Places) -> io::Result<Result<Self, InUse>> {
        // The folder is one database's, so the lock needs no name of its own.
        let key = LeaseKey::new("cortexkit-store", "sqlite", "repair");
        match FileLeaseStore::new(places.folder()).acquire(&key) {
            Ok(lease) => Ok(Ok(Self(lease))),
            Err(LeaseError::Held { .. }) => Ok(Err(InUse)),
            Err(LeaseError::Io(error)) => Err(error),
        }
    }
}

/// Whether somebody works in the folder. Leaves nothing in it, as taking the lock
/// would.
pub(super) fn is_worked_in(places: &Places) -> io::Result<bool> {
    FileLeaseStore::new(places.folder()).any_held()
}

fn is_folder(path: &Path) -> io::Result<bool> {
    Ok(files::symlink_metadata(path)?.is_some_and(|metadata| metadata.is_dir()))
}

/// Whether the folder of a repair is there. Its name is longer than any that SQLite
/// makes, so a database can have a name for which there can't be such a folder.
pub(super) fn is_there(places: &Places) -> io::Result<bool> {
    match is_folder(&places.folder()) {
        Err(error) if files::is_too_long(&error) => Ok(false),
        answer => answer,
    }
}

/// For whom the folder was made, or `None` when there is no folder or nothing
/// proves that this version may touch it. An error when that can't be told: a
/// repair may wait there for its end.
pub(crate) fn marked(places: &Places) -> io::Result<Option<Owner>> {
    if !is_there(places)? {
        return Ok(None);
    }
    Ok(match files::read_small(&places.marker())? {
        Plain::File(text) => read_marker(places, &text),
        Plain::Missing | Plain::Odd => None,
    })
}

fn read_marker(places: &Places, text: &[u8]) -> Option<Owner> {
    let value: Value = serde_json::from_slice(text).ok()?;
    let text = |name: &str| value.get(name)?.as_str();
    if value.get("format")?.as_u64()? != FORMAT || text("database")? != places.file_name() {
        return None;
    }
    Some(Owner {
        module_id: text("module_id")?.to_owned(),
        storage_namespace: text("storage_namespace")?.to_owned(),
    })
}

/// Write a file of the folder so that it is there as a whole or not at all.
#[cfg(feature = "repair")]
pub(crate) fn write(
    path: &Path,
    content: impl FnOnce(&mut io::BufWriter<std::fs::File>) -> io::Result<()>,
) -> io::Result<()> {
    let unfinished = with_suffix(path, ".partial");
    files::remove_if_present(&unfinished)?;
    let mut file = io::BufWriter::new(cortexkit_lease::create_private_file(&unfinished)?);
    content(&mut file)?;
    file.write_all(b"\n")?;
    let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
    files::sync(&file, &unfinished)?;
    drop(file);
    files::rename(&unfinished, path)?;
    path.parent().map_or(Ok(()), files::sync_folder)
}

/// Why a repair can't begin.
#[cfg(feature = "repair")]
pub(crate) enum Blocked {
    InUse,
    /// Something else has the folder's name. Says what.
    InTheWay(String),
}

/// Make the folder of a repair, mark it and lock it. The caller has called
/// [`settle`](super::exchange::settle), so what is still there isn't its own.
#[cfg(feature = "repair")]
pub(crate) fn begin(places: &Places, owner: &Owner) -> io::Result<Result<Lock, Blocked>> {
    let folder = places.folder();
    if files::exists(&folder)? {
        if let Some(why) = in_the_way(places)? {
            return Ok(Err(Blocked::InTheWay(why)));
        }
    }
    cortexkit_lease::create_private_dir(&folder)?;
    let lock = match Lock::take(places)? {
        Ok(lock) => lock,
        Err(InUse) => return Ok(Err(Blocked::InUse)),
    };
    super::points::passed("begin: the folder is there");
    // Whoever had the lock before may have left something meanwhile.
    if let Some(why) = in_the_way(places)? {
        return Ok(Err(Blocked::InTheWay(why)));
    }
    let marker = serde_json::json!({
        "about": "cortexkit-store repairs the damaged database beside this folder. The next open \
                  for writing finishes the repair or removes this folder.",
        "format": FORMAT,
        "database": places.file_name(),
        "module_id": owner.module_id,
        "storage_namespace": owner.storage_namespace,
    });
    write(&places.marker(), |file| {
        serde_json::to_writer_pretty(file, &marker).map_err(io::Error::from)
    })?;
    files::sync_folder(&places.directory)?;
    super::points::passed("begin: the folder is marked");
    Ok(Ok(lock))
}

/// What keeps a new repair from using the folder. A crash can leave one whose
/// marker isn't complete; nothing else was in it then.
#[cfg(feature = "repair")]
fn in_the_way(places: &Places) -> io::Result<Option<String>> {
    let folder = places.folder();
    if !is_folder(&folder)? {
        return Ok(Some(format!("{} isn't a folder", folder.display())));
    }
    if let Some(owner) = marked(places)? {
        return Ok(Some(format!(
            "{} is from a repair for ({:?}, {:?})",
            folder.display(),
            owner.module_id,
            owner.storage_namespace
        )));
    }
    let partial = with_suffix(&places.marker(), ".partial");
    for entry in std::fs::read_dir(&folder)? {
        let entry = entry?;
        let is_lock = entry.path().extension().is_some_and(|end| end == "lease");
        if is_lock || (entry.path() == partial && is_beginning(&partial)?) {
            continue;
        }
        return Ok(Some(format!(
            "{} holds {:?}, and nothing in it says that it is from a repair",
            folder.display(),
            entry.file_name()
        )));
    }
    Ok(None)
}

/// Whether a file holds nothing but a part of a marker. What a power cut kept
/// from the disk can be zeros.
#[cfg(feature = "repair")]
fn is_beginning(path: &Path) -> io::Result<bool> {
    let Plain::File(text) = files::read_small(path)? else {
        return Ok(false);
    };
    let beginning = BEGINNING.as_bytes();
    let compared = text.len().min(beginning.len());
    Ok(text.iter().all(|byte| *byte == 0) || text[..compared] == beginning[..compared])
}

/// Remove everything that a repair has made in the folder, the marker last, and
/// then the folder. Whatever can't be removed stays for the next time: it takes
/// space and does no other harm.
pub(crate) fn clear(places: &Places, lock: Lock) {
    let cleared = || -> io::Result<()> {
        // The note first: without the new file, it would say that the exchange
        // is done.
        remove_notes(places)?;
        for suffix in ["", "-journal", "-wal", "-shm"] {
            files::remove_if_present(&with_suffix(&places.new_database(), suffix))?;
        }
        clear_copy(places)?;
        files::remove_if_present(&places.report())?;
        for unfinished in [places.marker(), places.note(), places.report()] {
            files::remove_if_present(&with_suffix(&unfinished, ".partial"))?;
        }
        files::remove_if_present(&places.marker())?;
        Ok(())
    };
    if cleared().is_ok() {
        remove_folder(places, lock);
    }
}

/// Remove both notes, durably.
pub(crate) fn remove_notes(places: &Places) -> io::Result<()> {
    let mut noted = files::remove_if_present(&places.note())?;
    noted |= files::remove_if_present(&places.finished_note())?;
    match noted {
        true => files::sync_folder(&places.folder()),
        false => Ok(()),
    }
}

/// Remove the unfinished copy: the files that a repair makes in it, and the folder
/// if nothing else is there.
pub(crate) fn clear_copy(places: &Places) -> io::Result<()> {
    let copy = places.unfinished_copy();
    if !is_folder(&copy)? {
        return Ok(());
    }
    let name = places.file_name();
    for suffix in ["", "-journal", "-wal", "-shm"] {
        files::remove_if_present(&copy.join(format!("{name}{suffix}")))?;
    }
    for tried in CLONED {
        files::remove_if_present(&copy.join(tried))?;
    }
    // Fails while something else is in it, which is right.
    let _ = std::fs::remove_dir(copy);
    Ok(())
}

/// Two small files in the folder of the copy, with which a repair finds out
/// whether files can share their blocks here.
pub(crate) const CLONED: [&str; 2] = ["a", "b"];

/// Remove the folder with nothing but the lock in it.
pub(super) fn remove_folder(places: &Places, lock: Lock) {
    if lock.0.remove().is_ok() {
        // Fails while something else is in it, which is right.
        let _ = std::fs::remove_dir(places.folder());
        let _ = files::sync_folder(&places.directory);
    }
}
