use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use cortexkit_trust::{
    Accepted, FileStore, KeyListState, KeyListStore, Loaded, Reloaded, Replace, StoreError,
};
use fs2::FileExt;

use super::*;

const TIMEOUT: Duration = Duration::from_millis(200);

pub(super) fn store(data: &Path, fixture: &Fixture) -> FileStore {
    FileStore::new(data, fixture.root.clone(), TIMEOUT).unwrap()
}

pub(super) fn paths(data: &Path) -> std::path::PathBuf {
    data.join("trust").join(ROOT_ID)
}

#[test]
fn file_store_distinguishes_empty_missing_and_damaged() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let store = store(data.path(), &f);
    assert!(matches!(store.load(), Ok(Loaded::Empty)));
    let bundle = f.list(1, &[entry("peer-check")]);
    let bundled = &[bundle.envelope_bytes()];
    let mut state = KeyListState::open(f.root.clone(), store.clone(), bundled).unwrap();
    assert_eq!(state.current().unwrap().unwrap().seq(), 1);
    let path = paths(data.path()).join("keys.json");
    fs::write(&path, b"not an envelope").unwrap();
    assert!(matches!(store.load(), Err(StoreError::Damaged)));
    assert!(matches!(
        KeyListState::open(f.root.clone(), store.clone(), bundled),
        Err(TrustError::LocalStateDamaged)
    ));
    fs::remove_file(path).unwrap();
    assert!(matches!(store.load(), Err(StoreError::Damaged)));
    assert_eq!(
        state.accept(bundle.envelope_bytes()),
        Err(TrustError::LocalStateDamaged)
    );
    assert_eq!(
        state.current().unwrap_err().kind,
        RefusalKind::LocalStateDamaged
    );
    assert!(matches!(
        KeyListState::open(f.root.clone(), store, bundled),
        Err(TrustError::LocalStateDamaged)
    ));
}

#[test]
fn file_store_cas_and_reload_never_move_backwards() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let store = store(data.path(), &f);
    let key = entry("peer-check");
    let one = f.list(1, std::slice::from_ref(&key));
    let two = f.list(2, &[closed(&key, "retired", None)]);
    let three = f.list(3, &[closed(&key, "compromised", None)]);
    let mut winner =
        KeyListState::open(f.root.clone(), store.clone(), &[one.envelope_bytes()]).unwrap();
    let racing = RacingStore {
        file: store.clone(),
        before_replace: std::cell::RefCell::new(Some(|| {
            assert!(
                matches!(winner.accept(three.envelope_bytes()), Ok(Accepted::Advanced { changed_keys }) if changed_keys.len() == 1)
            );
        })),
    };
    let mut late = KeyListState::open(f.root.clone(), racing, &[]).unwrap();
    // The competing writer commits between the reader's check and its compare-and-swap.
    assert_eq!(
        late.accept(two.envelope_bytes()),
        Err(TrustError::OlderList)
    );
    assert!(
        matches!(late.reload(), Ok(Reloaded::Advanced { changed_keys }) if changed_keys.len() == 1 && changed_keys[0].purpose == Purpose::PeerCheck)
    );
    assert_eq!(late.current().unwrap().unwrap().seq(), 3);
    assert_eq!(late.reload(), Ok(Reloaded::Unchanged));

    // A valid but older envelope cannot hide behind an older floor after a restore.
    fs::write(paths(data.path()).join("keys.json"), two.envelope_bytes()).unwrap();
    fs::remove_file(paths(data.path()).join("floor")).unwrap();
    assert_eq!(late.reload(), Err(TrustError::LocalStateDamaged));
    assert_eq!(
        late.current().unwrap_err().kind,
        RefusalKind::LocalStateDamaged
    );
}

struct RacingStore<F> {
    file: FileStore,
    before_replace: std::cell::RefCell<Option<F>>,
}

impl<F: FnOnce()> KeyListStore for RacingStore<F> {
    fn load(&self) -> Result<Loaded, StoreError> {
        self.file.load()
    }

    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        if let Some(competing_write) = self.before_replace.borrow_mut().take() {
            competing_write();
        }
        let result = self.file.replace(expected, next)?;
        assert_eq!(result, Replace::LostRace);
        Ok(result)
    }

    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        self.file.revision()
    }
}

#[test]
fn file_store_open_heals_floor_after_envelope_rename() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let store = store(data.path(), &f);
    let key = entry("peer-check");
    let one = f.list(1, std::slice::from_ref(&key));
    let two = f.list(2, &[closed(&key, "retired", None)]);
    let mut reader =
        KeyListState::open(f.root.clone(), store.clone(), &[one.envelope_bytes()]).unwrap();
    let dir = paths(data.path());
    let temp = dir.join("crash-temp");
    cortexkit_lease::create_private_file(&temp)
        .unwrap()
        .write_all(two.envelope_bytes())
        .unwrap();
    cortexkit_lease::durable_replace(&temp, &dir.join("keys.json")).unwrap();
    assert_eq!(store.revision().unwrap(), Some(*one.document_digest()));
    assert_eq!(reader.reload(), Ok(Reloaded::Unchanged));
    let repaired = KeyListState::open(f.root.clone(), store.clone(), &[]).unwrap();
    assert_eq!(repaired.current().unwrap().unwrap().seq(), 2);
    assert_eq!(store.revision().unwrap(), Some(*two.document_digest()));
    assert!(
        matches!(reader.reload(), Ok(Reloaded::Advanced { changed_keys }) if changed_keys.len() == 1)
    );
}

#[test]
fn file_store_lock_child() {
    let Some(path) = std::env::var_os("CORTEXKIT_TRUST_TEST_LOCK_PATH") else {
        return;
    };
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    FileExt::lock_exclusive(&file).unwrap();
    println!("\ntrust lock held");
    std::io::stdout().flush().unwrap();
    // Keep the lock until the parent drops the pipe, including on parent panic.
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
}

#[test]
fn file_store_lock_timeout_leaves_revision_and_unchanged_reload_available() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let store = store(data.path(), &f);
    let key = entry("peer-check");
    let one = f.list(1, std::slice::from_ref(&key));
    let two = f.list(2, &[closed(&key, "retired", None)]);
    let mut state =
        KeyListState::open(f.root.clone(), store.clone(), &[one.envelope_bytes()]).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "file_store::file_store_lock_child",
            "--nocapture",
        ])
        .env(
            "CORTEXKIT_TRUST_TEST_LOCK_PATH",
            paths(data.path()).join("lock"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let release = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    assert!(output
        .by_ref()
        .lines()
        .any(|line| line.unwrap() == "trust lock held"));
    let start = Instant::now();
    let accepted = state.accept(two.envelope_bytes());
    let elapsed = start.elapsed();
    let revision = store.revision();
    let reloaded = state.reload();
    drop(release);
    assert!(child.wait().unwrap().success());
    assert_eq!(accepted, Err(TrustError::Busy));
    assert!(
        elapsed >= TIMEOUT && elapsed < Duration::from_millis(500),
        "timeout took {elapsed:?}"
    );
    assert_eq!(revision.unwrap(), Some(*one.document_digest()));
    assert_eq!(reloaded, Ok(Reloaded::Unchanged));
    assert_eq!(state.current().unwrap().unwrap().seq(), 1);
}

#[test]
fn file_store_permissions_are_owner_only() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let store = store(data.path(), &f);
    let bundle = f.list(1, &[entry("peer-check")]);
    KeyListState::open(f.root.clone(), store, &[bundle.envelope_bytes()]).unwrap();
    let dir = paths(data.path());
    for path in [
        data.path().join("trust"),
        dir.clone(),
        dir.join("lock"),
        dir.join("floor"),
        dir.join("keys.json"),
    ] {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = fs::symlink_metadata(&path).unwrap();
            assert_eq!(
                metadata.permissions().mode() & 0o777,
                if metadata.is_dir() { 0o700 } else { 0o600 }
            );
        }
        #[cfg(windows)]
        // Check the owner and each grant, and ensure the access list cannot inherit grants.
        cortexkit_lease::verify_private(&path).unwrap();
    }
}
