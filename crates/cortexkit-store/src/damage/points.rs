//! Where a test can stop the process or make the disk fail.
//!
//! Without the feature `test-support` these functions do nothing and cost nothing.

#[cfg(not(feature = "test-support"))]
use std::path::Path;

/// Called between two steps that a crash could separate.
#[cfg(not(feature = "test-support"))]
#[inline(always)]
pub(crate) fn passed(_point: &'static str) {}

#[cfg(not(feature = "test-support"))]
#[inline(always)]
pub(crate) fn unreadable(_path: &Path, _offset: u64, _len: usize) -> bool {
    false
}

/// Called before a step that a full disk could end.
#[cfg(not(feature = "test-support"))]
#[inline(always)]
pub(crate) fn may_fail(_point: &'static str) -> std::io::Result<()> {
    Ok(())
}

/// Called when something asks the file system about a path.
#[cfg(not(feature = "test-support"))]
#[inline(always)]
pub(crate) fn may_look(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Something was done to a file that has to be in a certain order.
#[cfg(not(feature = "test-support"))]
#[inline(always)]
pub(crate) fn did(_what: &'static str, _path: &Path) {}

/// This much was read of a file, without SQLite.
#[cfg(not(feature = "test-support"))]
#[inline(always)]
pub(crate) fn read(_bytes: usize) {}

/// `to` now shares the blocks of `from`, the unreadable ones included.
#[cfg(all(feature = "repair", not(feature = "test-support")))]
#[inline(always)]
pub(crate) fn cloned(_from: &Path, _to: &Path) {}

/// How many pages the new database can have, if a test has set it.
#[cfg(all(feature = "repair", not(feature = "test-support")))]
#[inline(always)]
pub(crate) fn most_pages() -> Option<u32> {
    None
}

/// The free space of a directory, if a test has set it.
#[cfg(all(feature = "repair", not(feature = "test-support")))]
#[inline(always)]
pub(crate) fn free_space(_directory: &Path) -> Option<u64> {
    None
}

#[cfg(all(feature = "repair", feature = "test-support"))]
pub(crate) use armed::{cloned, free_space, most_pages};
#[cfg(feature = "test-support")]
pub(crate) use armed::{did, may_fail, may_look, passed, read, unreadable};

#[cfg(feature = "test-support")]
pub(crate) mod armed {
    use std::{
        cell::{Cell, RefCell},
        ops::Range,
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, Ordering},
            Mutex, OnceLock,
        },
    };

    /// The environment variable that names the point where this process ends.
    pub(crate) const STOP_AT: &str = "CORTEXKIT_STORE_STOP_AT";
    /// The exit code of a process that ended at such a point.
    pub(crate) const STOPPED: i32 = 86;

    pub(crate) fn passed(point: &'static str) {
        static WANTED: OnceLock<Option<String>> = OnceLock::new();
        let wanted = WANTED.get_or_init(|| std::env::var(STOP_AT).ok());
        if wanted.as_deref() == Some(point) {
            // Ends without running destructors, as a killed process does.
            std::process::exit(STOPPED);
        }
        let meanwhile = MEANWHILE.with_borrow_mut(|meanwhile| match meanwhile {
            Some((at, _)) if *at == point => meanwhile.take(),
            _ => None,
        });
        if let Some((_, run)) = meanwhile {
            run();
        }
    }

    /// Something that happens when this thread comes to a point for the first time.
    type Meanwhile = (&'static str, Box<dyn FnOnce()>);

    /// Run something else when this thread comes to this point.
    #[cfg(feature = "repair")]
    pub(crate) fn meanwhile_at(meanwhile: Option<Meanwhile>) {
        MEANWHILE.set(meanwhile);
    }

    thread_local! {
        static READ: Cell<u64> = const { Cell::new(0) };
        static FULL_AT: Cell<Option<&'static str>> = const { Cell::new(None) };
        static MEANWHILE: RefCell<Option<Meanwhile>> = const { RefCell::new(None) };
        static UNKNOWN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
        static DONE: RefCell<Option<Vec<(&'static str, PathBuf)>>> = const { RefCell::new(None) };
    }

    pub(crate) fn may_fail(point: &'static str) -> std::io::Result<()> {
        if FULL_AT.get() == Some(point) {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }

    pub(crate) fn may_look(path: &Path) -> std::io::Result<()> {
        match UNKNOWN.with_borrow(|unknown| unknown.as_deref() == Some(path)) {
            true => Err(std::io::Error::other("made unknown by a test")),
            false => Ok(()),
        }
    }

    /// From now on, asking whether this path exists fails, for this thread and
    /// not for SQLite.
    #[cfg(feature = "repair")]
    pub(crate) fn make_unknown(path: Option<PathBuf>) {
        UNKNOWN.set(path);
    }

    /// From now on, the disk is full at this point, for this thread.
    #[cfg(feature = "repair")]
    pub(crate) fn fill_disk_at(point: Option<&'static str>) {
        FULL_AT.set(point);
    }

    #[cfg(feature = "repair")]
    thread_local! {
        static MOST_PAGES: Cell<Option<u32>> = const { Cell::new(None) };
    }

    #[cfg(feature = "repair")]
    pub(crate) fn most_pages() -> Option<u32> {
        MOST_PAGES.get()
    }

    /// From now on, SQLite finds the disk full when a new database gets larger,
    /// for this thread.
    #[cfg(feature = "repair")]
    pub(crate) fn limit_pages(pages: Option<u32>) {
        MOST_PAGES.set(pages);
    }

    pub(crate) fn did(what: &'static str, path: &Path) {
        DONE.with_borrow_mut(|done| {
            if let Some(done) = done {
                done.push((what, path.to_path_buf()));
            }
        });
    }

    /// What this thread does to files while `during` runs.
    #[cfg(feature = "repair")]
    pub(crate) fn record<T>(during: impl FnOnce() -> T) -> (T, Vec<(&'static str, PathBuf)>) {
        DONE.set(Some(Vec::new()));
        let result = during();
        (result, DONE.take().unwrap_or_default())
    }

    pub(crate) fn read(bytes: usize) {
        READ.set(READ.get() + bytes as u64);
    }

    /// How much this thread has read so far.
    #[cfg(feature = "repair")]
    pub(crate) fn bytes_read() -> u64 {
        READ.get()
    }

    type Unreadable = Vec<(PathBuf, Range<u64>)>;
    static ANY: AtomicBool = AtomicBool::new(false);
    static UNREADABLE: Mutex<Unreadable> = Mutex::new(Vec::new());

    /// From now on, reading any of these bytes of the file at `path` fails.
    pub(crate) fn make_unreadable(path: &Path, bytes: Range<u64>) {
        UNREADABLE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((path.to_path_buf(), bytes));
        ANY.store(true, Ordering::SeqCst);
    }

    #[cfg(feature = "repair")]
    static FREE_SPACE: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());

    /// From now on, a repair finds this much free space in the directory.
    #[cfg(feature = "repair")]
    pub(crate) fn limit_free_space(directory: &Path, bytes: u64) {
        FREE_SPACE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((directory.to_path_buf(), bytes));
    }

    #[cfg(feature = "repair")]
    pub(crate) fn free_space(directory: &Path) -> Option<u64> {
        FREE_SPACE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .rev()
            .find(|(limited, _)| limited == directory)
            .map(|(_, bytes)| *bytes)
    }

    #[cfg(feature = "repair")]
    pub(crate) fn cloned(from: &Path, to: &Path) {
        let mut all = UNREADABLE.lock().unwrap_or_else(|p| p.into_inner());
        let copied: Unreadable = all
            .iter()
            .filter(|(file, _)| file == from)
            .map(|(_, bytes)| (to.to_path_buf(), bytes.clone()))
            .collect();
        all.extend(copied);
    }

    pub(crate) fn unreadable(path: &Path, offset: u64, len: usize) -> bool {
        ANY.load(Ordering::SeqCst)
            && UNREADABLE
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .any(|(file, bytes)| {
                    file == path && bytes.start < offset + len as u64 && offset < bytes.end
                })
    }
}
