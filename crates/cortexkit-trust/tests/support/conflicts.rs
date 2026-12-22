use std::cell::RefCell;
use std::fs;

use cortexkit_trust::{
    Accepted, FileStore, KeyListState, KeyListStore, Loaded, Replace, StoreError,
};

use super::file_store::{paths, store};
use super::repair::{
    assert_damaged, block_writes, files, floor, open, open_for_repair, put, shared, unblock_writes,
    Files,
};
use super::*;

const DAMAGED: TrustError = TrustError::LocalStateDamaged;

/// A store whose current list 2 retires key 0.
struct Setup {
    data: tempfile::TempDir,
    f: Fixture,
    c: Contradiction,
    store: FileStore,
}

impl Setup {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let f = Fixture::new();
        let store = store(data.path(), &f);
        let setup = Self {
            data,
            f,
            c: Contradiction::new(),
            store,
        };
        setup.open().accept(&setup.list(2, &[0])).unwrap();
        setup
    }

    /// The bytes of a list that retires these keys.
    fn list(&self, seq: u64, retired: &[usize]) -> Vec<u8> {
        self.verified(seq, retired).envelope_bytes().to_vec()
    }

    fn verified(&self, seq: u64, retired: &[usize]) -> VerifiedKeyList {
        self.c.retiring(&self.f, seq, retired)
    }

    fn open(&self) -> KeyListState<FileStore> {
        open(&self.f, &self.store).unwrap()
    }

    fn dir(&self) -> std::path::PathBuf {
        paths(self.data.path())
    }

    /// Only the current list, with nothing refused beside it.
    fn sound(&self, seq: u64, retired: &[usize]) -> Files {
        let list = self.verified(seq, retired);
        Files::from([
            ("keys.json".into(), list.envelope_bytes().to_vec()),
            ("floor".into(), floor(&list)),
        ])
    }
}

#[test]
fn conflicting_list_is_kept_and_the_next_list_must_follow_both() {
    // The same without and with a restart in between.
    for restart in [false, true] {
        let s = Setup::new();
        let mut state = s.open();
        assert_eq!(
            state.accept(&s.list(2, &[1])),
            Err(TrustError::ConflictingList)
        );
        // The current list stays in use.
        assert_eq!(
            state.current().unwrap().unwrap().envelope_bytes(),
            s.list(2, &[0])
        );
        let mut expected = s.sound(2, &[0]);
        expected.insert("conflict-1.json".into(), s.list(2, &[1]));
        assert_eq!(files(&s.dir()), expected);
        cortexkit_lease::verify_private(&s.dir().join("conflict-1.json")).unwrap();
        if restart {
            state = s.open();
        }
        assert_eq!(state.accept(&s.list(2, &[0])), Ok(Accepted::Unchanged));
        for ignores_one in [[0], [1]] {
            assert_eq!(
                state.accept(&s.list(3, &ignores_one)),
                Err(TrustError::StateRegressed)
            );
        }
        assert_eq!(files(&s.dir()), expected);
        state.accept(&s.list(3, &[0, 1])).unwrap();
        assert_eq!(files(&s.dir()), s.sound(3, &[0, 1]));
        assert_eq!(s.open().current().unwrap().unwrap().seq(), 3);
    }
}

#[test]
fn conflicting_lists_are_kept_once_and_at_most_four() {
    let s = Setup::new();
    for n in [1, 1, 2, 3, 2, 4, 5] {
        // A new state each time: the files alone decide what is already known.
        assert_eq!(
            s.open().accept(&s.list(2, &[n])),
            Err(TrustError::ConflictingList)
        );
    }
    let mut expected = s.sound(2, &[0]);
    for n in 1..5 {
        expected.insert(format!("conflict-{n}.json"), s.list(2, &[n]));
    }
    assert_eq!(files(&s.dir()), expected);
    for missing in 1..5 {
        let retired: Vec<_> = (0..5).filter(|n| *n != missing).collect();
        assert_eq!(
            s.open().accept(&s.list(3, &retired)),
            Err(TrustError::StateRegressed),
            "{missing}"
        );
    }
    // The fifth was not kept, so nothing knows that it closed the last key.
    s.open().accept(&s.list(3, &[0, 1, 2, 3, 4])).unwrap();
    assert_eq!(files(&s.dir()), s.sound(3, &[0, 1, 2, 3, 4]));
}

#[test]
fn conflicting_list_kept_by_another_process_counts_at_once() {
    let s = Setup::new();
    let mut reader = s.open();
    let mut other = s.open();
    assert!(other.accept(&s.list(2, &[1])).is_err());
    assert_eq!(
        reader.accept(&s.list(3, &[0])),
        Err(TrustError::StateRegressed)
    );

    // Even if it is kept between this process's check and its write.
    let s = Setup::new();
    let store = Between {
        file: s.store.clone(),
        run: RefCell::new(Some(|| {
            assert!(s.open().accept(&s.list(2, &[1])).is_err());
        })),
    };
    let mut state = KeyListState::open(s.f.root.clone(), store, &[]).unwrap();
    assert_eq!(
        state.accept(&s.list(3, &[0])),
        Err(TrustError::StateRegressed)
    );
    assert_eq!(files(&s.dir())["keys.json"], s.list(2, &[0]));
}

#[test]
fn conflicting_list_is_only_kept_beside_the_list_it_contradicts() {
    let s = Setup::new();
    let store = Between {
        file: s.store.clone(),
        run: RefCell::new(Some(|| {
            s.open().accept(&s.list(3, &[0])).unwrap();
        })),
    };
    let mut state = KeyListState::open(s.f.root.clone(), store, &[]).unwrap();
    // While this process refuses it, another one stores a newer list.
    assert_eq!(state.accept(&s.list(2, &[1])), Err(TrustError::OlderList));
    assert_eq!(files(&s.dir()), s.sound(3, &[0]));
    assert!(state.reload().is_ok());
}

/// Lets another process act just before the first write.
struct Between<F> {
    file: FileStore,
    run: RefCell<Option<F>>,
}

impl<F: FnOnce()> Between<F> {
    fn act(&self) {
        if let Some(run) = self.run.borrow_mut().take() {
            run();
        }
    }
}

impl<F: FnOnce()> KeyListStore for Between<F> {
    fn load(&self) -> Result<Loaded, StoreError> {
        self.file.load()
    }

    fn replace(
        &self,
        expected: Option<&[u8; 32]>,
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        self.act();
        self.file.replace(expected, next)
    }

    fn revision(&self) -> Result<Option<[u8; 32]>, StoreError> {
        self.file.revision()
    }

    fn keep_conflict(&self, refused: &VerifiedKeyList) -> Result<Replace, StoreError> {
        self.act();
        self.file.keep_conflict(refused)
    }

    fn repair(
        &self,
        current: Option<&VerifiedKeyList>,
        conflicts: &[VerifiedKeyList],
        next: &VerifiedKeyList,
    ) -> Result<Replace, StoreError> {
        self.act();
        self.file.repair(current, conflicts, next)
    }
}

#[test]
fn repair_after_another_process_repaired_first_stores_the_newer_list() {
    let s = Setup::new();
    put(&s.dir(), "keys.json", b"x");
    let store = Between {
        file: s.store.clone(),
        run: RefCell::new(Some(|| {
            open_for_repair(&s.f, &s.store)
                .repair(&s.list(3, &[0]), 0)
                .unwrap();
        })),
    };
    let mut state = KeyListState::open_for_repair(s.f.root.clone(), store).unwrap();
    assert!(matches!(
        state.repair(&s.list(4, &[0]), 0),
        Ok(Accepted::Advanced { .. })
    ));
    assert_eq!(files(&s.dir()), s.sound(4, &[0]));
}

#[test]
fn repair_replaces_a_sound_record_that_ignores_a_list_refused_in_memory() {
    let s = Setup::new();
    let mut state = s.open();
    assert!(state.accept(&s.list(2, &[1])).is_err());
    // A program with version 0.1.0 doesn't know the refused list and stores one that
    // reopens key 1. The refused list's own file is lost as well.
    fs::remove_file(s.dir().join("conflict-1.json")).unwrap();
    for (name, bytes) in s.sound(3, &[0]) {
        put(&s.dir(), &name, &bytes);
    }
    assert_eq!(state.accept(&s.list(4, &[0, 1])), Err(DAMAGED));
    state.repair(&s.list(4, &[0, 1]), 0).unwrap();
    assert_eq!(files(&s.dir()), s.sound(4, &[0, 1]));
}

#[test]
fn list_kept_in_a_damaged_store_takes_no_damaged_files_place() {
    // The second one is refused before its bytes are looked at.
    for damaged in [b"y".to_vec(), vec![b' '; MAX_ENVELOPE_BYTES + 1]] {
        let s = Setup::new();
        put(&s.dir(), "keys.json", b"x");
        put(&s.dir(), "conflict-1.json", &damaged);
        assert_eq!(
            open_for_repair(&s.f, &s.store).repair(&s.list(2, &[1]), 0),
            Err(TrustError::ConflictingList)
        );
        let kept = files(&s.dir());
        assert_eq!(kept["conflict-1.json"], damaged);
        assert_eq!(kept["conflict-2.json"], s.list(2, &[1]));
    }
}

#[test]
fn conflicting_lists_survive_until_the_new_record_is_written() {
    for stop in ["conflict-1.json", "keys.json", "floor"] {
        let s = Setup::new();
        if stop == "conflict-1.json" {
            block_writes(&s.dir(), stop);
        }
        let refused = s.open().accept(&s.list(2, &[1]));
        if stop == "conflict-1.json" {
            // It stopped before the refused list was saved: nothing has changed.
            assert_eq!(refused, Err(DAMAGED));
            assert_eq!(files(&s.dir()), s.sound(2, &[0]));
            unblock_writes(&s.dir(), stop);
            assert!(s.open().accept(&s.list(2, &[1])).is_err());
        } else {
            block_writes(&s.dir(), stop);
            assert_eq!(s.open().accept(&s.list(3, &[0, 1])), Err(DAMAGED));
            assert_eq!(files(&s.dir())["conflict-1.json"], s.list(2, &[1]));
            unblock_writes(&s.dir(), stop);
        }
        let written = stop == "floor";
        let mut state = s.open();
        assert_eq!(
            state.current().unwrap().unwrap().seq(),
            if written { 3 } else { 2 }
        );
        assert_eq!(
            state.accept(&s.list(3 + u64::from(written), &[0])),
            Err(TrustError::StateRegressed)
        );
        state.accept(&s.list(4, &[0, 1])).unwrap();
        assert_eq!(files(&s.dir()), s.sound(4, &[0, 1]));
    }
}

#[test]
fn conflicting_lists_left_behind_are_checked_again_and_removed() {
    for next in [3, 4] {
        let s = Setup::new();
        assert!(s.open().accept(&s.list(2, &[1])).is_err());
        s.open().accept(&s.list(3, &[0, 1])).unwrap();
        // The process stopped after the new record and before the removal.
        put(&s.dir(), "conflict-1.json", &s.list(2, &[1]));
        s.open().accept(&s.list(next, &[0, 1])).unwrap();
        assert_eq!(files(&s.dir()), s.sound(next, &[0, 1]));
    }
    // A record that ignores a kept list can't come from this version, so the store
    // is damaged until a list follows both.
    let s = Setup::new();
    put(&s.dir(), "conflict-1.json", &s.list(1, &[1]));
    assert_eq!(open(&s.f, &s.store).err(), Some(DAMAGED));
    let mut state = open_for_repair(&s.f, &s.store);
    assert_eq!(
        state.repair(&s.list(3, &[0]), 0),
        Err(TrustError::StateRegressed)
    );
    state.repair(&s.list(3, &[0, 1]), 0).unwrap();
    assert_eq!(files(&s.dir()), s.sound(3, &[0, 1]));
}

#[test]
fn damaged_conflicting_list_is_a_damaged_store_until_repaired() {
    let stranger = Fixture::new();
    let foreign = stranger.list(2, &[entry("peer-check")]);
    let too_long = vec![b' '; MAX_ENVELOPE_BYTES + 1];
    for damage in [b"x", foreign.envelope_bytes(), &too_long] {
        let s = Setup::new();
        let mut state = s.open();
        for n in [1, 2] {
            assert!(s.open().accept(&s.list(2, &[n])).is_err());
        }
        put(&s.dir(), "conflict-1.json", damage);
        let before = files(&s.dir());
        assert!(matches!(s.store.load(), Err(StoreError::Damaged)));
        assert_eq!(open(&s.f, &s.store).err(), Some(DAMAGED));
        assert_eq!(state.accept(&s.list(3, &[0, 1, 2])), Err(DAMAGED));
        assert_damaged(&state);
        // The record and the other refused list are still readable.
        for ignores_one in [[0], [2]] {
            assert_eq!(
                state.repair(&s.list(3, &ignores_one), 0),
                Err(TrustError::StateRegressed)
            );
        }
        assert_eq!(files(&s.dir()), before);
        state.repair(&s.list(3, &[0, 2]), 0).unwrap();
        assert_eq!(files(&s.dir()), s.sound(3, &[0, 2]));
        assert_eq!(files(&s.dir().join("damaged")), before);

        // It stopped after the new record and before the damaged list was removed.
        put(&s.dir(), "conflict-1.json", damage);
        assert_eq!(open(&s.f, &s.store).err(), Some(DAMAGED));
        state.repair(&s.list(3, &[0, 2]), 0).unwrap();
        assert_eq!(files(&s.dir()), s.sound(3, &[0, 2]));
    }

    let s = Setup::new();
    shared(&s.dir(), "conflict-4.json");
    let before = files(&s.dir());
    let mut state = open_for_repair(&s.f, &s.store);
    assert_eq!(state.repair(&s.list(3, &[0]), 0), Err(DAMAGED));
    assert_eq!(files(&s.dir()), before);
}

#[test]
fn kept_conflicting_list_without_a_record_is_a_damaged_store() {
    let s = Setup::new();
    assert!(s.open().accept(&s.list(2, &[1])).is_err());
    for name in ["keys.json", "floor"] {
        fs::remove_file(s.dir().join(name)).unwrap();
    }
    assert!(matches!(s.store.load(), Err(StoreError::Damaged)));
    let mut state = open_for_repair(&s.f, &s.store);
    assert_damaged(&state);
    assert_eq!(state.repair(&s.list(1, &[]), 0), Err(TrustError::OlderList));
    state.repair(&s.list(3, &[1]), 0).unwrap();
    assert_eq!(files(&s.dir()), s.sound(3, &[1]));
}

#[test]
fn repair_follows_conflicting_lists_held_in_memory() {
    let s = Setup::new();
    let mut witness = s.open();
    let mut earlier = s.open();
    assert!(witness.accept(&s.list(2, &[1])).is_err());
    let mut later = s.open();
    // It learns of the refused list while it refuses another one.
    assert!(earlier.accept(&s.list(3, &[0])).is_err());
    for name in ["keys.json", "floor", "conflict-1.json"] {
        put(&s.dir(), name, b"x");
    }
    // One state refused the list itself, the others read it from the files.
    for state in [&mut witness, &mut earlier, &mut later] {
        for ignores_one in [[0], [1]] {
            assert_eq!(
                state.repair(&s.list(3, &ignores_one), 0),
                Err(TrustError::StateRegressed)
            );
        }
    }
    witness.repair(&s.list(3, &[0, 1]), 0).unwrap();
    assert_eq!(files(&s.dir()), s.sound(3, &[0, 1]));
}

#[test]
fn list_that_contradicts_a_damaged_store_is_kept_too() {
    let s = Setup::new();
    put(&s.dir(), "keys.json", b"x");
    // Only the digest in the floor shows the contradiction.
    assert_eq!(
        open_for_repair(&s.f, &s.store).repair(&s.list(2, &[1]), 0),
        Err(TrustError::ConflictingList)
    );
    assert_eq!(files(&s.dir())["conflict-1.json"], s.list(2, &[1]));
    let mut state = open_for_repair(&s.f, &s.store);
    // The recorded list alone no longer answers which of the two is right.
    assert_eq!(
        state.repair(&s.list(2, &[0]), 0),
        Err(TrustError::ConflictingList)
    );
    assert_eq!(files(&s.dir())["conflict-2.json"], s.list(2, &[0]));
    for ignores_one in [[0], [1]] {
        assert_eq!(
            open_for_repair(&s.f, &s.store).repair(&s.list(3, &ignores_one), 0),
            Err(TrustError::StateRegressed)
        );
    }
    // The state that refused list 2 still remembers it when its file is lost.
    for name in ["floor", "conflict-1.json", "conflict-2.json"] {
        put(&s.dir(), name, b"x");
    }
    assert_eq!(
        state.repair(&s.list(3, &[1]), 0),
        Err(TrustError::StateRegressed)
    );
    state.repair(&s.list(3, &[0, 1]), 0).unwrap();
    assert_eq!(files(&s.dir()), s.sound(3, &[0, 1]));
}

#[test]
fn old_list_is_not_kept_as_a_contradiction_of_another_old_one() {
    let s = Setup::new();
    let mut state = s.open();
    state.accept(&s.list(3, &[0])).unwrap();
    put(&s.dir(), "keys.json", &s.list(2, &[0]));
    put(&s.dir(), "floor", b"x");
    let before = files(&s.dir());
    assert_eq!(
        state.repair(&s.list(2, &[1]), 0),
        Err(TrustError::OlderList)
    );
    assert_eq!(files(&s.dir()), before);
}
