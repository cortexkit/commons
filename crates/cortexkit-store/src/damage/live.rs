//! Descriptors of a database file that SQLite can have open in this process.
//!
//! On Unix, a process that closes any descriptor of a file loses every lock it
//! has on that file, also those that it took through another descriptor. SQLite
//! keeps a shared lock for as long as a connection to a database with a `-wal` is
//! open. When the crate read such a file and closed it, that lock would be gone
//! without a word, and the next process that opens the database would take itself
//! for the only one: it would write the `-wal` into the database and delete it
//! while the first process still writes to it.
//!
//! Nothing in this crate can know every connection of its process: a program can
//! have opened some without it. So a descriptor of a database that is in its
//! place is never closed. It stays here until the process ends, one for each
//! file, and is used again. When two threads open the same file at once, the second
//! descriptor is kept as well, and only the first is used again. Only a repair and the end of one that was cut need
//! any. The one exception is a file that the crate has replaced and made useless,
//! see [`forget`].
//!
//! On Windows, a lock belongs to one handle, and closing another doesn't matter.

use std::{fs::File, io, path::Path, sync::Arc};

#[cfg(unix)]
use super::points;

/// Open the database file at `path` for reading and writing.
#[cfg(not(unix))]
pub(super) fn open(path: &Path) -> io::Result<Arc<File>> {
    let file = File::options().read(true).write(true).open(path)?;
    Ok(Arc::new(file))
}

#[cfg(unix)]
static OPEN: std::sync::Mutex<Open> = std::sync::Mutex::new(Open {
    shared: Vec::new(),
    aside: Vec::new(),
});

/// Every descriptor that this module keeps. The lock is only held to look into the
/// lists and to add to them, never while the file system is asked: a disk that
/// doesn't answer must not hold up the databases on other disks.
#[cfg(unix)]
struct Open {
    /// One for each file, to be used again.
    shared: Vec<(FileId, Arc<File>)>,
    /// Kept open only because they can't be closed. The file is `None` when the
    /// file system didn't say which one it is.
    aside: Vec<(Option<FileId>, Arc<File>)>,
}

#[cfg(unix)]
impl Open {
    fn lock() -> std::sync::MutexGuard<'static, Self> {
        OPEN.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn shared(&self, file: FileId) -> Option<Arc<File>> {
        let mut shared = self.shared.iter();
        let (_, file) = shared.find(|(id, _)| *id == file)?;
        Some(Arc::clone(file))
    }
}

/// The device and the number of a file on it. No other file gets them while a
/// descriptor of this one is open.
#[cfg(unix)]
type FileId = (u64, u64);

#[cfg(unix)]
fn id(metadata: &std::fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

/// Open the database file at `path` for reading and writing, or take the
/// descriptor that is already open.
#[cfg(unix)]
pub(super) fn open(path: &Path) -> io::Result<Arc<File>> {
    let named = id(&std::fs::metadata(path)?);
    if let Some(file) = Open::lock().shared(named) {
        return Ok(file);
    }
    points::passed(OPENS);
    let file = Arc::new(File::options().read(true).write(true).open(path)?);
    // From here on, the descriptor must end up in one of the lists.
    let opened = points::may_fail(ASKS)
        .and_then(|()| file.metadata())
        .map(|metadata| id(&metadata));
    let mut open = Open::lock();
    match &opened {
        // Another thread can have been faster with the same file.
        Ok(opened) if *opened == named && open.shared(named).is_none() => {
            open.shared.push((named, Arc::clone(&file)));
        }
        // Another file has taken the name since, or nobody knows which one this is.
        // Under a number that isn't certain, a later call would get a descriptor of
        // the wrong file.
        _ => open
            .aside
            .push((opened.as_ref().ok().copied(), Arc::clone(&file))),
    }
    Ok(open.shared(opened?).unwrap_or(file))
}

/// Between the question which file has the name and its opening.
#[cfg(unix)]
const OPENS: &str = "live: the file is opened";
/// The question which file was opened.
#[cfg(unix)]
const ASKS: &str = "live: the open file is asked";

/// Whether two descriptors are of the same file.
#[cfg(unix)]
pub(super) fn is_same(a: &File, b: &File) -> io::Result<bool> {
    Ok(id(&a.metadata()?) == id(&b.metadata()?))
}

/// SQLite's own handle doesn't let anybody rename or replace the file there.
#[cfg(not(unix))]
pub(super) fn is_same(_: &File, _: &File) -> io::Result<bool> {
    Ok(true)
}

/// Let a file go that no name leads to any more and that SQLite no longer takes
/// for a database. A connection that still has it open has nothing in it that a
/// lock could protect. Otherwise the replaced database would keep its space until
/// the process ends.
#[cfg(unix)]
pub(super) fn forget(file: &File) {
    let Ok(metadata) = file.metadata() else {
        return;
    };
    let gone = id(&metadata);
    let mut open = Open::lock();
    let shared = open.shared.extract_if(.., |(id, _)| *id == gone);
    let mut closed: Vec<_> = shared.map(|(_, file)| file).collect();
    let aside = open.aside.extract_if(.., |(id, _)| *id == Some(gone));
    closed.extend(aside.map(|(_, file)| file));
    // Closing can take a while, too.
    drop(open);
    drop(closed);
}

#[cfg(all(test, unix, feature = "repair", feature = "test-support"))]
mod tests {
    use std::{path::PathBuf, sync::mpsc, time::Duration};

    use super::{super::points::armed, *};

    /// Two files in a folder of their own.
    fn files(test: &str) -> [PathBuf; 2] {
        let folder =
            std::env::temp_dir().join(format!("cortexkit-live-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        ["one", "two"].map(|name| {
            let path = folder.join(name);
            std::fs::write(&path, name).unwrap();
            path
        })
    }

    fn number(path: &Path) -> FileId {
        id(&std::fs::metadata(path).unwrap())
    }

    fn is_aside(file: Option<FileId>, opened: &File) -> bool {
        use std::os::fd::AsRawFd;
        let open = Open::lock();
        let mut aside = open.aside.iter();
        aside.any(|(id, kept)| *id == file && kept.as_raw_fd() == opened.as_raw_fd())
    }

    #[test]
    fn a_file_that_took_the_name_meanwhile_isnt_taken_for_the_first() {
        let [one, two] = files("renamed");
        let (first, second) = (number(&one), number(&two));
        // The first file keeps a name, so that its number isn't given away.
        std::fs::hard_link(&one, one.with_file_name("first")).unwrap();
        let (from, to) = (two.clone(), one.clone());
        armed::meanwhile_at(Some((
            OPENS,
            Box::new(move || std::fs::rename(from, to).unwrap()),
        )));
        let opened = open(&one).unwrap();
        assert_eq!(id(&opened.metadata().unwrap()), second);
        assert!(is_aside(Some(second), &opened));
        assert!(Open::lock().shared(first).is_none());
        let again = open(&one.with_file_name("first")).unwrap();
        assert_eq!(id(&again.metadata().unwrap()), first);
    }

    #[test]
    fn a_file_that_doesnt_say_which_one_it_is_isnt_shared() {
        let [one, _] = files("unknown");
        let number = number(&one);
        let unknown = || {
            let open = Open::lock();
            open.aside.iter().filter(|(id, _)| id.is_none()).count()
        };
        let before = unknown();
        armed::fill_disk_at(Some(ASKS));
        let failed = open(&one);
        armed::fill_disk_at(None);
        assert!(failed.is_err());
        assert_eq!(unknown(), before + 1, "the descriptor isn't kept aside");
        assert!(Open::lock().shared(number).is_none());
        open(&one).unwrap();
        assert!(Open::lock().shared(number).is_some());
    }

    #[test]
    fn a_slow_disk_doesnt_hold_up_another_database() {
        let [slow, other] = files("slow");
        let same = slow.clone();
        armed::meanwhile_at(Some((
            OPENS,
            Box::new(move || {
                // This one waits for its disk now.
                let (done, opened) = mpsc::channel();
                std::thread::spawn(move || {
                    let both = [open(&other).is_ok(), open(&same).is_ok()];
                    let _ = done.send(both);
                });
                let opened = opened.recv_timeout(Duration::from_secs(20));
                assert_eq!(opened, Ok([true, true]), "another open waits for this one");
            }),
        )));
        let opened = open(&slow).unwrap();
        // The other thread was first, so its descriptor is the shared one, and the
        // second is still open.
        let shared = Open::lock().shared(number(&slow)).unwrap();
        assert!(Arc::ptr_eq(&opened, &shared));
        let open = Open::lock();
        let mut aside = open.aside.iter();
        assert!(aside.any(|(id, _)| *id == Some(number(&slow))));
    }
}
