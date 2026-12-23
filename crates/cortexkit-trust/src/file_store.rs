use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cortexkit_lease::{
    create_private_dir, create_private_file, durable_replace, sync_dir, verify_private,
    verify_private_handle,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};

use crate::document::{decode_hex, valid_key_id};
use crate::json::MAX_SEQUENCE;
use crate::state::{contains, MAX_CONFLICTS};
use crate::successor::still_contradicting;
use crate::{
    check_successor, verify, KeyListStore, Loaded, Replace, StoreError, TrustError, TrustRoot,
    VerifiedKeyList, MAX_ENVELOPE_BYTES,
};

const FLOOR_LIMIT: usize = 512;
const FLOOR: &str = "floor";
const RECORD: &str = "keys.json";
/// Refused lists that contradict the record. The next list must follow them too.
const CONFLICTS: [&str; MAX_CONFLICTS] = [
    "conflict-1.json",
    "conflict-2.json",
    "conflict-3.json",
    "conflict-4.json",
];
/// The one place beside the record where a repair keeps the files it replaced.
const DAMAGED_DIR: &str = "damaged";

/// Local trust store under `<data_dir>/trust/<root key_id>/`.
#[derive(Clone, Debug)]
pub struct FileStore {
    dir: PathBuf,
    root: TrustRoot,
    lock_timeout: Duration,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Floor {
    key_id: String,
    seq: u64,
    sha256: String,
}

/// What a damaged store still says about the lists it has seen.
#[derive(Default)]
struct Readable {
    /// The digest is separate, because the sequence alone already rules out older lists.
    floor: Option<(u64, Option<[u8; 32]>)>,
    lists: Vec<VerifiedKeyList>,
    /// Every file that exists, readable or not.
    files: Vec<&'static str>,
}

impl Readable {
    /// Whether `next` may follow what is readable and the lists the caller holds.
    fn check(&self, held: &[&VerifiedKeyList], next: &VerifiedKeyList) -> Result<(), TrustError> {
        let known = || self.lists.iter().chain(held.iter().copied());
        // First, so that an old list isn't reported as contradicting another old one.
        if self.floor.is_some_and(|(seq, _)| next.seq() < seq)
            || known().any(|list| next.seq() < list.seq())
        {
            return Err(TrustError::OlderList);
        }
        if let Some((seq, Some(digest))) = self.floor {
            if next.seq() == seq && &digest != next.document_digest() {
                return Err(TrustError::ConflictingList);
            }
        }
        known().try_for_each(|list| check_successor(list, next))
    }
}

impl FileStore {
    /// `data_dir` is the application's existing data directory. Each attempt to
    /// acquire the advisory lock waits at most `lock_timeout` before reporting busy.
    ///
    /// On Windows, a call can also wait up to a second for each file of the store that
    /// another program is replacing or keeps open.
    pub fn new(
        data_dir: impl AsRef<Path>,
        root: TrustRoot,
        lock_timeout: Duration,
    ) -> Result<Self, StoreError> {
        // A caller-provided root ID is also a single path component. A Windows
        // colon could select an alternate stream rather than a directory.
        if !valid_key_id(&root.key_id)
            || (cfg!(windows) && (root.key_id.contains(':') || root.key_id.ends_with('.')))
        {
            return Err(StoreError::Io(io::ErrorKind::InvalidInput.into()));
        }
        let trust = data_dir.as_ref().join("trust");
        let dir = trust.join(&root.key_id);
        ensure_dir(&trust)?;
        ensure_dir(&dir)?;
        Ok(Self {
            dir,
            root,
            lock_timeout,
        })
    }

    fn lock(&self) -> Result<File, StoreError> {
        let path = self.dir.join("lock");
        let lock = match create_private_file(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                open_private(&path, true)?.ok_or(StoreError::Damaged)?
            }
            Err(error) => return Err(error.into()),
        };
        verify_private_handle(&lock).map_err(|_| StoreError::Damaged)?;
        let start = Instant::now();
        loop {
            match FileExt::try_lock_exclusive(&lock) {
                Ok(()) => return Ok(lock),
                Err(error)
                    if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    let remaining = self.lock_timeout.saturating_sub(start.elapsed());
                    if remaining.is_zero() {
                        return Err(StoreError::Busy);
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(5)));
                    if start.elapsed() >= self.lock_timeout {
                        return Err(StoreError::Busy);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn floor(&self) -> Result<Option<(u64, [u8; 32])>, StoreError> {
        let Some(bytes) = read_private(&self.dir.join(FLOOR), FLOOR_LIMIT)? else {
            return Ok(None);
        };
        match self.parse_floor(&bytes) {
            Some((seq, Some(digest))) => Ok(Some((seq, digest))),
            _ => Err(StoreError::Damaged),
        }
    }

    fn parse_floor(&self, bytes: &[u8]) -> Option<(u64, Option<[u8; 32]>)> {
        let floor: Floor = serde_json::from_slice(bytes).ok()?;
        (floor.key_id == self.root.key_id && (1..=MAX_SEQUENCE).contains(&floor.seq))
            .then(|| (floor.seq, decode_hex(&floor.sha256)))
    }

    // Called with the lock held. A refused list that can't be read any more leaves open
    // what the next list must follow, so it counts as damage like a lost record.
    fn checked_record(&self) -> Result<Option<VerifiedKeyList>, StoreError> {
        let record = self.checked_list()?;
        let mut outdated = Vec::new();
        for name in CONFLICTS {
            let Some(bytes) = read_private(&self.dir.join(name), MAX_ENVELOPE_BYTES)? else {
                continue;
            };
            let refused = verify(&bytes, &self.root).map_err(|_| StoreError::Damaged)?;
            let record = record.as_ref().ok_or(StoreError::Damaged)?;
            match check_successor(&refused, record) {
                Ok(()) => outdated.push(name),
                Err(TrustError::ConflictingList) => (),
                Err(_) => return Err(StoreError::Damaged),
            }
        }
        self.remove_outdated(&outdated);
        Ok(record)
    }

    /// Remove refused lists that the record follows. One that stays behind does no
    /// harm: the next reader compares it with the record again.
    fn remove_outdated(&self, names: &[&str]) {
        for name in names {
            let _ = remove_if_present(&self.dir.join(name));
        }
    }

    fn write_conflict(&self, refused: &VerifiedKeyList) -> Result<(), StoreError> {
        let mut free = None;
        for name in CONFLICTS {
            match read_private(&self.dir.join(name), MAX_ENVELOPE_BYTES) {
                Ok(None) => free = free.or(Some(name)),
                Ok(Some(bytes)) => {
                    if verify(&bytes, &self.root)
                        .is_ok_and(|kept| kept.document_digest() == refused.document_digest())
                    {
                        return Ok(());
                    }
                }
                // Another damaged file must not be overwritten here.
                Err(StoreError::Damaged) => (),
                Err(error) => return Err(error),
            }
        }
        match free {
            Some(name) => self.write_record(name, refused.envelope_bytes()),
            None => Ok(()),
        }
    }

    // Check the actual signed bytes, not just the floor.
    fn checked_list(&self) -> Result<Option<VerifiedKeyList>, StoreError> {
        let floor = self.floor()?;
        let Some(bytes) = read_private(&self.dir.join(RECORD), MAX_ENVELOPE_BYTES)? else {
            return if floor.is_some() {
                Err(StoreError::Damaged)
            } else {
                Ok(None)
            };
        };
        let list = verify(&bytes, &self.root).map_err(|_| StoreError::Damaged)?;
        if let Some((seq, digest)) = floor {
            if list.seq() < seq || (list.seq() == seq && list.document_digest() != &digest) {
                return Err(StoreError::Damaged);
            }
            if list.seq() == seq {
                return Ok(Some(list));
            }
        }
        // A crash between renames can leave a valid newer envelope with an older
        // floor. Finish that write so lock-free observers will see the advance.
        self.write_floor(&list)?;
        Ok(Some(list))
    }

    fn write_floor(&self, list: &VerifiedKeyList) -> Result<(), StoreError> {
        let floor = Floor {
            key_id: self.root.key_id.clone(),
            seq: list.seq(),
            sha256: list.document_digest_hex().into(),
        };
        let bytes = serde_json::to_vec(&floor).map_err(|_| StoreError::Damaged)?;
        self.write_record(FLOOR, &bytes)
    }

    fn read_conflicts(&self) -> Result<Vec<Vec<u8>>, StoreError> {
        CONFLICTS
            .iter()
            .filter_map(|name| read_private(&self.dir.join(name), MAX_ENVELOPE_BYTES).transpose())
            .collect()
    }

    fn write_list(&self, list: &VerifiedKeyList) -> Result<(), StoreError> {
        self.write_record(RECORD, list.envelope_bytes())?;
        self.write_floor(list)
    }

    /// Collect what a damaged store still says. A file that can't be opened as the
    /// owner's private regular file, or whose bytes the disk doesn't return, is an
    /// error: its contents may be intact and newer than the list about to replace them.
    fn readable(&self) -> Result<Readable, StoreError> {
        let mut readable = Readable::default();
        for name in record_files() {
            let limit = if name == FLOOR {
                FLOOR_LIMIT
            } else {
                MAX_ENVELOPE_BYTES
            };
            let Some(file) = open_private(&self.dir.join(name), false)? else {
                continue;
            };
            readable.files.push(name);
            let Some(bytes) = read_limited(file, limit)? else {
                continue;
            };
            if name == FLOOR {
                readable.floor = self.parse_floor(&bytes);
            } else {
                readable.lists.extend(verify(&bytes, &self.root));
            }
        }
        Ok(readable)
    }

    /// Copy the files instead of renaming them: if the process stops before the new
    /// record is written, the store must still be damaged, not empty.
    fn keep_damaged(&self, files: &[&str]) -> Result<(), StoreError> {
        if files.is_empty() {
            return Ok(());
        }
        let dir = self.dir.join(DAMAGED_DIR);
        ensure_dir(&dir)?;
        for name in record_files() {
            remove_if_present(&dir.join(name))?;
        }
        for name in files {
            let mut from = open_private(&self.dir.join(name), false)?.ok_or(StoreError::Damaged)?;
            let mut to = create_private_file(&dir.join(name))?;
            io::copy(&mut from, &mut to)?;
            to.sync_all()?;
        }
        Ok(sync_dir(&dir)?)
    }

    fn write_record(&self, name: &str, bytes: &[u8]) -> Result<(), StoreError> {
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
        for _ in 0..128 {
            let ticket = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let temp = self
                .dir
                .join(format!(".{name}.{}.{ticket}.tmp", std::process::id()));
            let mut file = match create_private_file(&temp) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            };
            let written = file.write_all(bytes);
            drop(file);
            let result = written.and_then(|()| durable_replace(&temp, &self.dir.join(name)));
            if result.is_err() {
                let _ = fs::remove_file(temp);
            }
            return result.map_err(StoreError::from);
        }
        Err(StoreError::Io(io::ErrorKind::AlreadyExists.into()))
    }
}

impl KeyListStore for FileStore {
    fn load(&self) -> Result<Loaded, StoreError> {
        let _lock = self.lock()?;
        Ok(match self.checked_record()? {
            None => Loaded::Empty,
            Some(list) => Loaded::Record(list.envelope),
        })
    }

    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        if next.root() != &self.root {
            return Err(StoreError::Damaged);
        }
        let _lock = self.lock()?;
        let previous = self.checked_record()?;
        if previous.as_ref().map(VerifiedKeyList::document_digest) != expected {
            return Ok(Replace::LostRace);
        }
        if let Some(previous) = &previous {
            check_successor(previous, next).map_err(|_| StoreError::Damaged)?;
            if previous.seq() == next.seq() {
                return Ok(Replace::Written);
            }
        }
        // Another process may have kept one since the caller looked.
        for bytes in self.read_conflicts()? {
            let refused = verify(&bytes, &self.root).map_err(|_| StoreError::Damaged)?;
            check_successor(&refused, next).map_err(StoreError::Refused)?;
        }
        self.write_list(next)?;
        // Only now: until the new record is stored, the next list must still follow them.
        self.remove_outdated(&CONFLICTS);
        Ok(Replace::Written)
    }

    /// Read only the atomically replaced floor, without taking the lock. A
    /// matching digest cannot detect damage to `keys.json` until a full read.
    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        Ok(self.floor()?.map(|(_, digest)| digest))
    }

    fn conflicts(&self) -> Result<Vec<Vec<u8>>, StoreError> {
        let _lock = self.lock()?;
        self.read_conflicts()
    }

    fn keep_conflict(&self, refused: &VerifiedKeyList) -> Result<Replace, StoreError> {
        if refused.root() != &self.root {
            return Err(StoreError::Damaged);
        }
        let _lock = self.lock()?;
        match self.checked_record()? {
            Some(record)
                if check_successor(&record, refused) == Err(TrustError::ConflictingList) =>
            {
                self.write_conflict(refused)?;
                Ok(Replace::Written)
            }
            _ => Ok(Replace::LostRace),
        }
    }

    /// The replaced files are copied to `damaged/` beside the record first, where they
    /// take the place of an earlier set. Folders and files that aren't owner-only, links
    /// and other file types are never repaired.
    fn repair(
        &self,
        current: Option<&VerifiedKeyList>,
        conflicts: &[VerifiedKeyList],
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        if next.root() != &self.root {
            return Err(StoreError::Damaged);
        }
        let _lock = self.lock()?;
        match self.checked_record() {
            Ok(record) if fits(record.as_ref(), current, conflicts) => {
                return Ok(Replace::LostRace)
            }
            Ok(_) | Err(StoreError::Damaged) => (),
            Err(error) => return Err(error),
        }
        verify_dir(self.dir.parent().ok_or(StoreError::Damaged)?)?;
        verify_dir(&self.dir)?;
        let readable = self.readable()?;
        let held: Vec<_> = current.into_iter().chain(conflicts).collect();
        if let Err(error) = readable.check(&held, next) {
            // The contradiction must outlive the damage, as it does in a sound store.
            if error == TrustError::ConflictingList && !contains(&readable.lists, next) {
                self.write_conflict(next)?;
            }
            return Err(StoreError::Refused(error));
        }
        self.keep_damaged(&readable.files)?;
        self.write_list(next)?;
        // An unreadable one would keep the store damaged, so a failure counts here.
        for name in CONFLICTS {
            remove_if_present(&self.dir.join(name))?;
        }
        Ok(Replace::Written)
    }
}

/// Whether a sound record agrees with what the caller holds.
fn fits(
    record: Option<&VerifiedKeyList>,
    current: Option<&VerifiedKeyList>,
    conflicts: &[VerifiedKeyList],
) -> bool {
    match record {
        None => current.is_none() && conflicts.is_empty(),
        Some(record) => {
            current.is_none_or(|current| check_successor(current, record).is_ok())
                && still_contradicting(conflicts, record).is_ok()
        }
    }
}

fn record_files() -> impl Iterator<Item = &'static str> {
    [FLOOR, RECORD].into_iter().chain(CONFLICTS)
}

fn ensure_dir(path: &Path) -> Result<(), StoreError> {
    let created = match fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            create_private_dir(path)?;
            true
        }
        Err(error) => return Err(error.into()),
    };
    verify_dir(path)?;
    if created {
        sync_dir(path.parent().ok_or(StoreError::Damaged)?)?;
    }
    Ok(())
}

fn verify_dir(path: &Path) -> Result<(), StoreError> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(StoreError::Damaged);
    }
    verify_private(path).map_err(|_| StoreError::Damaged)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(not(windows))]
fn open_when_replaced(options: &OpenOptions, path: &Path) -> io::Result<File> {
    options.open(path)
}

/// Windows refuses to open a file at the moment another process replaces it. Try again
/// for at most a second, because the file is sound and can be opened right afterwards.
#[cfg(windows)]
fn open_when_replaced(options: &OpenOptions, path: &Path) -> io::Result<File> {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DELETE_PENDING, ERROR_SHARING_VIOLATION,
    };
    const LIMIT: Duration = Duration::from_secs(1);
    let start = Instant::now();
    loop {
        let error = match options.open(path) {
            Ok(file) => return Ok(file),
            Err(error) => error,
        };
        let replacing = matches!(
            error.raw_os_error().map(|code| code as u32),
            Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED | ERROR_DELETE_PENDING)
        );
        let remaining = LIMIT.saturating_sub(start.elapsed());
        if !replacing || remaining.is_zero() {
            return Err(error);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

fn open_private(path: &Path, write: bool) -> Result<Option<File>, StoreError> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match open_when_replaced(&options, path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(StoreError::Damaged);
    }
    verify_private_handle(&file).map_err(|_| StoreError::Damaged)?;
    Ok(Some(file))
}

fn read_private(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, StoreError> {
    let Some(file) = open_private(path, false)? else {
        return Ok(None);
    };
    read_limited(file, limit)?
        .map(Some)
        .ok_or(StoreError::Damaged)
}

/// `None` if the file is larger than anything the store writes there.
fn read_limited(file: File, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() <= limit).then_some(bytes))
}
