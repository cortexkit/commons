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
use crate::{
    check_successor, verify, KeyListStore, Loaded, Replace, StoreError, TrustRoot, VerifiedKeyList,
    MAX_ENVELOPE_BYTES,
};

const FLOOR_LIMIT: usize = 512;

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

impl FileStore {
    /// `data_dir` is the application's existing data directory. Each attempt to
    /// acquire the advisory lock waits at most `lock_timeout` before reporting busy.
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
        let Some(bytes) = read_private(&self.dir.join("floor"), FLOOR_LIMIT)? else {
            return Ok(None);
        };
        let floor: Floor = serde_json::from_slice(&bytes).map_err(|_| StoreError::Damaged)?;
        if floor.key_id != self.root.key_id || !(1..=MAX_SEQUENCE).contains(&floor.seq) {
            return Err(StoreError::Damaged);
        }
        let digest = decode_hex(&floor.sha256).ok_or(StoreError::Damaged)?;
        Ok(Some((floor.seq, digest)))
    }

    // Called with the lock held. Check the actual signed bytes, not just the floor.
    fn checked_record(&self) -> Result<Option<VerifiedKeyList>, StoreError> {
        let floor = self.floor()?;
        let Some(bytes) = read_private(&self.dir.join("keys.json"), MAX_ENVELOPE_BYTES)? else {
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
        self.write_record("floor", &bytes)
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
        self.write_record("keys.json", next.envelope_bytes())?;
        self.write_floor(next)?;
        Ok(Replace::Written)
    }

    /// Read only the atomically replaced floor, without taking the lock. A
    /// matching digest cannot detect damage to `keys.json` until a full read.
    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        Ok(self.floor()?.map(|(_, digest)| digest))
    }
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
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(StoreError::Damaged);
    }
    verify_private(path).map_err(|_| StoreError::Damaged)?;
    if created {
        sync_dir(path.parent().ok_or(StoreError::Damaged)?)?;
    }
    Ok(())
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
    let file = match options.open(path) {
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
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(StoreError::Damaged);
    }
    Ok(Some(bytes))
}
