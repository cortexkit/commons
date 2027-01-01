//! The copy of the damaged files, which is all that a repair reads.

use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
};

use crate::damage::{
    exchange::wal_facts,
    files::{self, Facts, Source},
    folder, points, Places,
};

/// One copied file.
pub(super) struct Copied {
    pub(super) path: PathBuf,
    pub(super) facts: Facts,
    /// Places that the disk couldn't read; zeros in the copy.
    pub(super) lost: Vec<Range<u64>>,
}

pub(super) struct Copies {
    pub(super) database: Copied,
    /// `None` when there is no `-wal`, or an empty one.
    pub(super) wal: Option<Copied>,
}

/// Whether a copy of the database can share its blocks. Asked with a small file
/// in the repair's folder: the damaged file itself may be on blocks that fail.
pub(super) fn can_clone(places: &Places) -> bool {
    let folder = places.unfinished_copy();
    if cortexkit_lease::create_private_dir(&folder).is_err() {
        return false;
    }
    let [from, to] = folder::CLONED.map(|name| folder.join(name));
    let cloned = std::fs::write(&from, [1; 4096])
        .and_then(|()| clone(&std::fs::File::open(&from)?, &to))
        .unwrap_or(false);
    let _ = folder::clear_copy(places);
    cloned
}

/// Make `to` a copy of `from` that shares its blocks. `Ok(false)` when the file
/// system can't; then nothing is there.
#[cfg(target_vendor = "apple")]
fn clone(from: &std::fs::File, to: &Path) -> io::Result<bool> {
    match rustix::fs::fclonefileat(from, rustix::fs::CWD, to, rustix::fs::CloneFlags::empty()) {
        Ok(()) => {}
        Err(_) => return Ok(false),
    }
    cortexkit_lease::protect_file(to)?;
    Ok(true)
}

#[cfg(target_os = "linux")]
fn clone(from: &std::fs::File, to: &Path) -> io::Result<bool> {
    let copy = cortexkit_lease::create_private_file(to)?;
    if rustix::fs::ioctl_ficlone(&copy, from).is_ok() {
        return Ok(true);
    }
    drop(copy);
    std::fs::remove_file(to)?;
    Ok(false)
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
fn clone(_from: &std::fs::File, _to: &Path) -> io::Result<bool> {
    Ok(false)
}

fn copy_file(
    from: &Source,
    name: &Path,
    to: PathBuf,
    try_clone: bool,
    progress: &mut dyn FnMut(u64),
) -> io::Result<Copied> {
    points::may_fail("copy: a file")?;
    if try_clone && clone(from.file(), &to)? {
        points::cloned(name, &to);
        // The clone has the same blocks, so a block that can't be read is
        // unreadable in it, too. Reading it once finds these.
        let source = Source::open(&to)?;
        let (facts, lost) = source.facts()?;
        progress(facts.size);
        files::sync(source.file(), &to)?;
        return Ok(Copied {
            path: to,
            facts,
            lost,
        });
    }
    let (facts, lost) = files::copy(from, &to, progress)?;
    Ok(Copied {
        path: to,
        facts,
        lost,
    })
}

/// Copy the database and its `-wal` into the repair's folder and sync them.
/// `None` when a file has changed since: something writes to the store without
/// its lease.
pub(super) fn copy(
    places: &Places,
    try_clone: bool,
    progress: &mut dyn FnMut(u64),
) -> io::Result<Option<Copies>> {
    let folder = places.unfinished_copy();
    cortexkit_lease::create_private_dir(&folder)?;
    let name = places.file_name();
    let live = Source::live(&places.database)?;
    let to = folder.join(&name);
    let database = copy_file(&live, &places.database, to, try_clone, progress)?;
    points::passed("copy: the database is copied");
    let has_wal = files::metadata(&places.wal())?.is_some_and(|metadata| metadata.len() > 0);
    let wal = if has_wal {
        let to = folder.join(format!("{name}-wal"));
        let log = Source::open(&places.wal())?;
        Some(copy_file(&log, &places.wal(), to, try_clone, progress)?)
    } else {
        None
    };
    let copies = Copies { database, wal };
    if !copies.equal_the_files(places)? {
        return Ok(None);
    }
    points::passed("copy: everything is copied");
    Ok(Some(copies))
}

impl Copies {
    /// Whether the damaged files are still those that were copied.
    pub(super) fn equal_the_files(&self, places: &Places) -> io::Result<bool> {
        let database = Source::live(&places.database)?;
        let log = Source::open_if_present(&places.wal())?;
        Ok(database.facts()?.0 == self.database.facts
            && wal_facts(log.as_ref())?.as_ref() == self.wal.as_ref().map(|wal| &wal.facts))
    }

    pub(super) fn bytes(&self) -> u64 {
        self.database.facts.size + self.wal.as_ref().map_or(0, |wal| wal.facts.size)
    }

    /// Where the `-wal` is, or would be.
    pub(super) fn wal_path(&self) -> PathBuf {
        crate::damage::with_suffix(&self.database.path, "-wal")
    }
}
