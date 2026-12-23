//! An I/O error of the store is not damage, but the state must look again.

use std::cell::Cell;
use std::fs;
use std::io;

use cortexkit_trust::{
    Accepted, FileStore, KeyListState, KeyListStore, Loaded, Reloaded, Replace, StoreError,
};
use fs2::FileExt;

use super::file_store::{paths, store};
use super::repair::{assert_damaged, block_writes, files, floor, open, put, unblock_writes};
use super::*;

const DAMAGED: TrustError = TrustError::LocalStateDamaged;

/// A store on disk whose method with the name in `fail` fails once, before it does
/// anything.
struct FailingOnce<'a> {
    file: FileStore,
    fail: &'a Cell<&'static str>,
}

impl FailingOnce<'_> {
    fn check(&self, method: &str) -> Result<(), StoreError> {
        if self.fail.get() == method {
            self.fail.set("");
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        Ok(())
    }
}

impl KeyListStore for FailingOnce<'_> {
    fn load(&self) -> Result<Loaded, StoreError> {
        self.check("load")?;
        self.file.load()
    }

    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        self.check("replace")?;
        self.file.replace(expected, next)
    }

    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        self.check("revision")?;
        self.file.revision()
    }
}

struct Setup {
    data: tempfile::TempDir,
    f: Fixture,
    key: Value,
    store: FileStore,
}

impl Setup {
    /// A store that holds list 1.
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let f = Fixture::new();
        let store = store(data.path(), &f);
        let key = entry("peer-check");
        let setup = Self {
            data,
            f,
            key,
            store,
        };
        setup.store_list(1);
        setup
    }

    /// List 1 has an active key, which every later list retires.
    fn list(&self, seq: u64) -> VerifiedKeyList {
        let state = if seq == 1 { "active" } else { "retired" };
        self.f.list(seq, &[closed(&self.key, state, None)])
    }

    /// Store a list as another program would.
    fn store_list(&self, seq: u64) {
        open(&self.f, &self.store)
            .unwrap()
            .accept(self.list(seq).envelope_bytes())
            .unwrap();
    }

    fn failing<'a>(&self, fail: &'a Cell<&'static str>) -> KeyListState<FailingOnce<'a>> {
        let store = FailingOnce {
            file: self.store.clone(),
            fail,
        };
        KeyListState::open(self.f.root.clone(), store, &[]).unwrap()
    }
}

fn current_seq<S: KeyListStore>(state: &KeyListState<S>) -> u64 {
    state.current().unwrap().unwrap().seq()
}

#[test]
fn io_error_failed_write_is_over_after_the_next_call_that_works() {
    let s = Setup::new();
    let fail = Cell::new("");
    let mut state = s.failing(&fail);

    fail.set("replace");
    assert_eq!(state.accept(s.list(2).envelope_bytes()), Err(DAMAGED));
    assert_damaged(&state);
    assert_eq!(state.reload(), Ok(Reloaded::Unchanged));
    assert_eq!(current_seq(&state), 1);

    fail.set("replace");
    assert_eq!(state.accept(s.list(2).envelope_bytes()), Err(DAMAGED));
    assert!(matches!(
        state.accept(s.list(2).envelope_bytes()),
        Ok(Accepted::Advanced { changed_keys }) if changed_keys.len() == 1
    ));
    assert_eq!(current_seq(&state), 2);

    // The store was read and holds the current list, although the call refused its own.
    fail.set("replace");
    assert_eq!(state.accept(s.list(3).envelope_bytes()), Err(DAMAGED));
    assert_eq!(
        state.accept(s.list(1).envelope_bytes()),
        Err(TrustError::OlderList)
    );
    assert_eq!(current_seq(&state), 2);
}

#[test]
fn io_error_between_record_and_floor_does_not_hide_the_newer_list() {
    let s = Setup::new();
    let dir = paths(s.data.path());
    let mut state = open(&s.f, &s.store).unwrap();

    block_writes(&dir, "floor");
    assert_eq!(state.accept(s.list(2).envelope_bytes()), Err(DAMAGED));
    // The new list is stored, but the revision still names the one this state holds.
    assert_eq!(files(&dir)["keys.json"], s.list(2).envelope_bytes());
    assert_eq!(
        s.store.revision().unwrap(),
        Some(*s.list(1).document_digest())
    );
    assert_damaged(&state);
    assert_eq!(state.reload(), Err(DAMAGED));
    assert_damaged(&state);
    unblock_writes(&dir, "floor");

    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("lock"))
        .unwrap();
    FileExt::lock_exclusive(&lock).unwrap();
    assert_eq!(state.reload(), Err(TrustError::Busy));
    assert_damaged(&state);
    FileExt::unlock(&lock).unwrap();

    // This call reads the newer list and completes the floor, but refuses its own list.
    // The state doesn't use the newer one yet, so it must not go on with the old one.
    assert_eq!(
        state.accept(s.list(1).envelope_bytes()),
        Err(TrustError::OlderList)
    );
    assert_eq!(files(&dir)["floor"], floor(&s.list(2)));
    assert_damaged(&state);
    assert!(matches!(
        state.reload(),
        Ok(Reloaded::Advanced { changed_keys }) if changed_keys.len() == 1
    ));
    assert_eq!(current_seq(&state), 2);
}

#[test]
fn io_error_between_record_and_floor_is_completed_by_the_next_reload() {
    let s = Setup::new();
    let dir = paths(s.data.path());
    let mut state = open(&s.f, &s.store).unwrap();
    block_writes(&dir, "floor");
    assert_eq!(state.accept(s.list(2).envelope_bytes()), Err(DAMAGED));
    unblock_writes(&dir, "floor");
    assert_eq!(files(&dir)["floor"], floor(&s.list(1)));
    assert!(matches!(state.reload(), Ok(Reloaded::Advanced { .. })));
    assert_eq!(files(&dir)["floor"], floor(&s.list(2)));
    assert_eq!(current_seq(&state), 2);
}

#[test]
fn io_error_while_reading_keeps_the_list_until_the_next_reload() {
    for method in ["revision", "load"] {
        let s = Setup::new();
        let fail = Cell::new("");
        let mut state = s.failing(&fail);
        s.store_list(2);
        fail.set(method);
        assert_eq!(state.reload(), Err(DAMAGED), "{method}");
        assert_eq!(current_seq(&state), 1, "{method}");
        assert!(
            matches!(state.reload(), Ok(Reloaded::Advanced { .. })),
            "{method}"
        );
        assert_eq!(current_seq(&state), 2, "{method}");
    }

    // A state that has never read the store can't say that it is empty.
    let s = Setup::new();
    let fail = Cell::new("load");
    let store = FailingOnce {
        file: s.store.clone(),
        fail: &fail,
    };
    let mut state = KeyListState::open_for_repair(s.f.root.clone(), store).unwrap();
    assert_damaged(&state);
    assert!(matches!(state.reload(), Ok(Reloaded::Advanced { .. })));
    assert_eq!(current_seq(&state), 1);
}

#[test]
fn io_error_does_not_excuse_real_damage() {
    let s = Setup::new();
    let fail = Cell::new("");
    let mut state = s.failing(&fail);
    put(&paths(s.data.path()), "keys.json", b"x");
    assert_eq!(state.accept(s.list(2).envelope_bytes()), Err(DAMAGED));
    fail.set("load");
    for _ in 0..2 {
        assert_eq!(state.reload(), Err(DAMAGED));
        assert_damaged(&state);
        assert_eq!(state.accept(s.list(2).envelope_bytes()), Err(DAMAGED));
    }
    let mut state = open_for_repair(&s);
    state.repair(s.list(2).envelope_bytes(), 0).unwrap();
    assert_eq!(current_seq(&state), 2);
}

fn open_for_repair(s: &Setup) -> KeyListState<FileStore> {
    super::repair::open_for_repair(&s.f, &s.store)
}

/// On Windows, a file that somebody has open can keep others from opening or replacing it.
#[cfg(windows)]
mod windows {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use super::*;

    fn exclusive(path: &std::path::Path) -> fs::File {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    }

    #[test]
    fn windows_reader_waits_for_a_file_that_cannot_be_opened_yet() {
        let s = Setup::new();
        let dir = paths(s.data.path());
        for name in ["floor", "keys.json"] {
            let closing = AtomicBool::new(false);
            let (opened, is_open) = channel();
            let (start, started) = channel();
            std::thread::scope(|scope| {
                let (closing, path) = (&closing, dir.join(name));
                scope.spawn(move || {
                    let file = exclusive(&path);
                    opened.send(()).unwrap();
                    started.recv().unwrap();
                    std::thread::sleep(Duration::from_millis(200));
                    closing.store(true, Ordering::SeqCst);
                    drop(file);
                });
                is_open.recv().unwrap();
                start.send(()).unwrap();
                if name == "floor" {
                    assert_eq!(
                        s.store.revision().unwrap(),
                        Some(*s.list(1).document_digest())
                    );
                } else {
                    assert!(matches!(s.store.load(), Ok(Loaded::Record(_))));
                }
                assert!(closing.load(Ordering::SeqCst), "{name}");
            });
        }
    }

    #[test]
    fn windows_reader_gives_up_after_a_second() {
        let s = Setup::new();
        let mut state = open(&s.f, &s.store).unwrap();
        let file = exclusive(&paths(s.data.path()).join("floor"));
        let start = Instant::now();
        assert!(matches!(s.store.revision(), Err(StoreError::Io(_))));
        let elapsed = start.elapsed();
        assert!(elapsed >= Duration::from_secs(1), "{elapsed:?}");
        // Generous, because a busy machine may run the last attempt late.
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
        assert_eq!(state.reload(), Err(DAMAGED));
        assert_eq!(current_seq(&state), 1);
        drop(file);
        assert_eq!(state.reload(), Ok(Reloaded::Unchanged));
    }

    #[test]
    fn windows_readers_and_a_writer_do_not_fail_each_other() {
        let s = Setup::new();
        let lists: Vec<_> = (2..=200).map(|seq| s.list(seq)).collect();
        let done = AtomicBool::new(false);
        let (ready, is_ready) = channel();
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut reads = 0;
                while !done.load(Ordering::SeqCst) {
                    if let Err(error) = s.store.revision() {
                        return Err((reads, error));
                    }
                    if reads == 0 {
                        ready.send(()).unwrap();
                    }
                    reads += 1;
                }
                Ok(reads)
            });
            is_ready.recv().unwrap();
            let mut previous = *s.list(1).document_digest();
            let mut written = Ok(());
            for list in &lists {
                match s.store.replace(Some(&previous), list) {
                    Ok(Replace::Written) => previous = *list.document_digest(),
                    other => {
                        written = Err((list.seq(), other));
                        break;
                    }
                }
            }
            done.store(true, Ordering::SeqCst);
            let read = reader.join().unwrap();
            assert!(
                written.is_ok() && read.is_ok(),
                "writer {written:?}, reader {read:?}"
            );
        });
        assert_eq!(
            s.store.revision().unwrap(),
            Some(*lists.last().unwrap().document_digest())
        );
    }
}
