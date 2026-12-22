use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Barrier;
use std::time::Duration;

use cortexkit_trust::{Accepted, FileStore, KeyListState, KeyListStore, Replace, StoreError};
use fs2::FileExt;

use super::file_store::{paths, store};
use super::*;

const DAMAGED: TrustError = TrustError::LocalStateDamaged;

pub(super) type Files = BTreeMap<String, Vec<u8>>;

/// Write a file the way the store does: owner-only from the start.
pub(super) fn put(dir: &Path, name: &str, bytes: &[u8]) {
    let path = dir.join(name);
    let _ = fs::remove_file(&path);
    cortexkit_lease::create_private_file(&path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

/// The files a store keeps in one folder. Ignores the lock, folders and temporary files.
pub(super) fn files(dir: &Path) -> Files {
    let Ok(entries) = fs::read_dir(dir) else {
        return Files::new();
    };
    entries
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| (entry.file_name().into_string().unwrap(), entry.path()))
        .filter(|(name, _)| name != "lock" && !name.starts_with('.'))
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

/// The exact text that 0.1.0 wrote.
pub(super) fn floor(list: &VerifiedKeyList) -> Vec<u8> {
    format!(
        r#"{{"key_id":"{ROOT_ID}","seq":{},"sha256":"{}"}}"#,
        list.seq(),
        list.document_digest_hex()
    )
    .into_bytes()
}

/// Make every write of `name` fail, as if the process had stopped just before it:
/// the names of all temporary files it could use are taken.
pub(super) fn block_writes(dir: &Path, name: &str) {
    for ticket in 0..4096 {
        fs::write(blocked(dir, name, ticket), b"").unwrap();
    }
}

pub(super) fn unblock_writes(dir: &Path, name: &str) {
    for ticket in 0..4096 {
        fs::remove_file(blocked(dir, name, ticket)).unwrap();
    }
}

fn blocked(dir: &Path, name: &str, ticket: u64) -> std::path::PathBuf {
    dir.join(format!(".{name}.{}.{ticket}.tmp", std::process::id()))
}

/// Three valid lists, each following the one before: a key is active, retired, compromised.
fn lists(f: &Fixture) -> [VerifiedKeyList; 3] {
    let key = entry("peer-check");
    [
        f.list(1, std::slice::from_ref(&key)),
        f.list(2, &[closed(&key, "retired", None)]),
        f.list(3, &[closed(&key, "compromised", None)]),
    ]
}

pub(super) fn open(f: &Fixture, store: &FileStore) -> Result<KeyListState<FileStore>, TrustError> {
    KeyListState::open(f.root.clone(), store.clone(), &[])
}

pub(super) fn open_for_repair(f: &Fixture, store: &FileStore) -> KeyListState<FileStore> {
    KeyListState::open_for_repair(f.root.clone(), store.clone()).unwrap()
}

pub(super) fn assert_damaged<S: KeyListStore>(state: &KeyListState<S>) {
    assert_eq!(
        state.current().unwrap_err().kind,
        RefusalKind::LocalStateDamaged
    );
}

#[test]
fn repair_replaces_every_kind_of_damage_and_keeps_the_files() {
    let f = Fixture::new();
    let [one, two, three] = lists(&f);
    let record = two.envelope_bytes();
    let too_long = vec![b' '; MAX_ENVELOPE_BYTES + 1];
    let long_floor = vec![b' '; 513];
    type Damage<'a> = &'a [(&'a str, &'a [u8])];
    let cases: &[(&str, Damage)] = &[
        ("record", &[("keys.json", b"x"), ("floor", &floor(&two))]),
        ("floor", &[("keys.json", record), ("floor", b"x")]),
        ("both", &[("keys.json", b""), ("floor", b"")]),
        ("no record", &[("floor", &floor(&two))]),
        ("no floor", &[("keys.json", b"x")]),
        ("long record", &[("keys.json", &too_long)]),
        (
            "long floor",
            &[("keys.json", record), ("floor", &long_floor)],
        ),
        (
            "older record",
            &[("keys.json", one.envelope_bytes()), ("floor", &floor(&two))],
        ),
    ];
    for (case, damage) in cases {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        for (name, bytes) in *damage {
            put(&dir, name, bytes);
        }
        let before = files(&dir);
        assert_eq!(open(&f, &store).err(), Some(DAMAGED), "{case}");
        let mut state = open_for_repair(&f, &store);
        assert_damaged(&state);
        assert_eq!(state.accept(three.envelope_bytes()), Err(DAMAGED), "{case}");
        assert!(
            matches!(
                state.repair(three.envelope_bytes(), 3),
                Ok(Accepted::Advanced { .. })
            ),
            "{case}"
        );
        assert_eq!(state.current().unwrap().unwrap().seq(), 3);
        let reopened = open(&f, &store).unwrap();
        assert_eq!(reopened.current().unwrap().unwrap().seq(), 3);
        assert_eq!(files(&dir.join("damaged")), before, "{case}");
        cortexkit_lease::verify_private(&dir.join("damaged")).unwrap();
        for name in before.keys() {
            cortexkit_lease::verify_private(&dir.join("damaged").join(name)).unwrap();
        }
    }
}

#[test]
fn repair_puts_the_newest_damaged_files_in_place_of_an_older_set() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let [_, two, three] = lists(&f);
    let store = store(data.path(), &f);
    let dir = paths(data.path());
    put(&dir, "keys.json", b"first damage");
    put(&dir, "floor", b"first damage");
    let mut state = open_for_repair(&f, &store);
    state.repair(two.envelope_bytes(), 0).unwrap();
    fs::remove_file(dir.join("floor")).unwrap();
    put(&dir, "keys.json", b"second damage");
    state.repair(three.envelope_bytes(), 0).unwrap();
    let kept = Files::from([("keys.json".into(), b"second damage".to_vec())]);
    assert_eq!(files(&dir.join("damaged")), kept);
}

#[test]
fn repair_refuses_a_list_older_than_the_caller_knows() {
    let f = Fixture::new();
    let [_, two, three] = lists(&f);
    for damaged in [true, false] {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        if damaged {
            put(&dir, "keys.json", b"x");
        }
        let before = files(&dir);
        let mut state = open_for_repair(&f, &store);
        assert_eq!(
            state.repair(two.envelope_bytes(), 3),
            Err(TrustError::OlderList)
        );
        assert_eq!(files(&dir), before);
        state.repair(three.envelope_bytes(), 3).unwrap();
        // The candidate is verified before its sequence is compared.
        let other = Fixture::new().list(1, &[entry("peer-check")]);
        assert_eq!(
            state.repair(other.envelope_bytes(), 9),
            Err(TrustError::InvalidSignature)
        );
    }
}

#[test]
fn repair_follows_whatever_is_still_readable() {
    let f = Fixture::new();
    let [one, two, _] = lists(&f);
    let key = entry("peer-check");
    let other_two = f.list(2, std::slice::from_ref(&key));
    let retired = f.list(2, &[closed(&key, "retired", None)]);
    let reopened = f.list(3, std::slice::from_ref(&key));
    let broken_digest = format!(r#"{{"key_id":"{ROOT_ID}","seq":2,"sha256":"?"}}"#).into_bytes();
    let garbage = b"x".to_vec();
    let bytes = |list: &VerifiedKeyList| list.envelope_bytes().to_vec();
    for (case, record, floor, candidate, expected) in [
        (
            "floor: older",
            &garbage,
            &floor(&two),
            &one,
            Some(TrustError::OlderList),
        ),
        (
            "floor: same sequence, other list",
            &garbage,
            &floor(&two),
            &other_two,
            Some(TrustError::ConflictingList),
        ),
        ("floor: same list", &garbage, &floor(&two), &two, None),
        (
            "floor: only the sequence",
            &garbage,
            &broken_digest,
            &one,
            Some(TrustError::OlderList),
        ),
        (
            "record: older",
            &bytes(&two),
            &garbage,
            &one,
            Some(TrustError::OlderList),
        ),
        (
            "record: same sequence, other list",
            &bytes(&two),
            &garbage,
            &other_two,
            Some(TrustError::ConflictingList),
        ),
        (
            "record: closed key comes back",
            &bytes(&retired),
            &garbage,
            &reopened,
            Some(TrustError::StateRegressed),
        ),
        ("record: same list", &bytes(&two), &garbage, &two, None),
    ] {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        put(&dir, "keys.json", record);
        put(&dir, "floor", floor);
        let before = files(&dir);
        let mut state = open_for_repair(&f, &store);
        let result = state.repair(candidate.envelope_bytes(), 1);
        assert_eq!(result.err(), expected, "{case}");
        if expected.is_some() {
            assert_damaged(&state);
            for (name, bytes) in before {
                assert_eq!(fs::read(dir.join(name)).unwrap(), bytes, "{case}");
            }
            assert!(!dir.join("damaged").exists(), "{case}");
        } else {
            assert_eq!(files(&dir)["floor"], self::floor(candidate), "{case}");
        }
    }
}

#[test]
fn repair_follows_the_list_in_memory_when_the_files_say_nothing() {
    let f = Fixture::new();
    let [one, two, three] = lists(&f);
    // Neither garbage nor a wiped folder makes this process forget its list.
    for garbage in [true, false] {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        let mut state = open(&f, &store).unwrap();
        state.accept(two.envelope_bytes()).unwrap();
        for name in ["keys.json", "floor"] {
            fs::remove_file(dir.join(name)).unwrap();
            if garbage {
                put(&dir, name, b"x");
            }
        }
        assert_eq!(
            state.repair(one.envelope_bytes(), 0),
            Err(TrustError::OlderList)
        );
        assert_damaged(&state);
        assert!(
            matches!(state.repair(three.envelope_bytes(), 0), Ok(Accepted::Advanced { changed_keys }) if changed_keys.len() == 1)
        );
        assert_eq!(
            open(&f, &store).unwrap().current().unwrap().unwrap().seq(),
            3
        );
        // With nothing to look at, there is no reason to make the folder.
        assert_eq!(dir.join("damaged").exists(), garbage);

        // An intact but older record is damage for a process that has seen a newer one.
        put(&dir, "keys.json", one.envelope_bytes());
        fs::remove_file(dir.join("floor")).unwrap();
        assert_eq!(
            state.repair(two.envelope_bytes(), 0),
            Err(TrustError::OlderList)
        );
        assert_eq!(
            state.repair(three.envelope_bytes(), 0),
            Ok(Accepted::Unchanged)
        );
        assert_eq!(
            files(&dir.join("damaged"))["keys.json"],
            one.envelope_bytes()
        );
        assert_eq!(
            open(&f, &store).unwrap().current().unwrap().unwrap().seq(),
            3
        );
    }
}

#[test]
fn repair_is_accept_on_an_empty_or_sound_store() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let [one, two, _] = lists(&f);
    let store = store(data.path(), &f);
    let dir = paths(data.path());
    let mut state = open_for_repair(&f, &store);
    assert!(state.current().unwrap().is_none());
    assert_eq!(files(&dir), Files::new());
    assert!(matches!(
        state.repair(two.envelope_bytes(), 0),
        Ok(Accepted::Advanced { .. })
    ));
    assert_eq!(
        state.repair(two.envelope_bytes(), 2),
        Ok(Accepted::Unchanged)
    );
    assert_eq!(
        state.repair(one.envelope_bytes(), 0),
        Err(TrustError::OlderList)
    );
    let current = open_for_repair(&f, &store);
    assert_eq!(current.current().unwrap().unwrap().seq(), 2);
    // Called directly, the store points the caller to the normal write.
    assert!(matches!(
        store.repair(Some(&two), &[], &two),
        Ok(Replace::LostRace)
    ));
    assert!(!dir.join("damaged").exists());
}

#[test]
fn repair_leaves_a_store_alone_that_is_not_private_or_not_plain_files() {
    let f = Fixture::new();
    let [one, two, _] = lists(&f);
    type Prepare = fn(&Path);
    let cases: Vec<(&str, Prepare)> = vec![
        ("record is a folder", |dir| {
            fs::create_dir(dir.join("keys.json")).unwrap()
        }),
        ("record not private", |dir| shared(dir, "keys.json")),
        ("floor not private", |dir| shared(dir, "floor")),
        ("folder not private", |dir| loosen(dir)),
        ("parent not private", |dir| loosen(dir.parent().unwrap())),
        ("old set not private", |dir| {
            fs::create_dir(dir.join("damaged")).unwrap();
            loosen(&dir.join("damaged"));
        }),
    ];
    // Making a link on Windows needs a privilege that test accounts may lack.
    #[cfg(windows)]
    let links: [(&str, Prepare); 0] = [];
    #[cfg(unix)]
    let links: [(&str, Prepare); 2] = [
        ("record is a link", |dir| {
            put(dir, "elsewhere", b"x");
            std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("keys.json")).unwrap();
        }),
        ("old set is a link", |dir| {
            cortexkit_lease::create_private_dir(&dir.join("elsewhere")).unwrap();
            std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("damaged")).unwrap();
        }),
    ];
    for (case, prepare) in cases.into_iter().chain(links) {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        // A damaged floor beside such a file or folder doesn't make the store repairable.
        put(&dir, "floor", b"x");
        prepare(&dir);
        let before = files(&dir);
        let mut state = open_for_repair(&f, &store);
        assert_eq!(
            state.repair(two.envelope_bytes(), 0),
            Err(DAMAGED),
            "{case}"
        );
        assert_damaged(&state);
        assert_eq!(files(&dir), before, "{case}");
        assert_eq!(files(&dir.join("damaged")), Files::new(), "{case}");
        assert!(matches!(
            store.repair(Some(&one), &[], &two),
            Err(StoreError::Damaged | StoreError::Io(_))
        ));
    }
}

/// A file that other accounts may read. On Windows it only inherits its permissions.
pub(super) fn shared(dir: &Path, name: &str) {
    let _ = fs::remove_file(dir.join(name));
    fs::write(dir.join(name), b"x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
}

fn loosen(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(windows)]
    cortexkit_lease::reset_to_inherited(dir, false).unwrap();
}

#[test]
fn repair_that_stops_between_two_writes_can_be_repeated() {
    let f = Fixture::new();
    let [_, two, three] = lists(&f);
    for (stop, damaged_floor) in [
        ("old set", false),
        ("keys.json", false),
        ("floor", false),
        ("floor", true),
    ] {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        put(&dir, "keys.json", b"x");
        let floor = if damaged_floor {
            b"x".to_vec()
        } else {
            floor(&two)
        };
        put(&dir, "floor", &floor);
        let before = files(&dir);
        let obstacle = dir.join("damaged").join("keys.json");
        if stop == "old set" {
            // A folder can't be removed as a file, so the copy fails.
            cortexkit_lease::create_private_dir(&dir.join("damaged")).unwrap();
            cortexkit_lease::create_private_dir(&obstacle).unwrap();
        } else {
            block_writes(&dir, stop);
        }
        let mut state = open_for_repair(&f, &store);
        assert_eq!(state.repair(three.envelope_bytes(), 0), Err(DAMAGED));
        if stop == "floor" {
            assert_eq!(files(&dir)["keys.json"], three.envelope_bytes());
        } else {
            assert_eq!(files(&dir), before);
        }
        if stop == "old set" {
            fs::remove_dir(obstacle).unwrap();
        } else {
            assert_eq!(files(&dir.join("damaged")), before);
            unblock_writes(&dir, stop);
        }
        // The next process finds the damage, or the finished repair if only the
        // floor was still an older, readable one.
        match open(&f, &store) {
            Ok(state) => {
                assert_eq!((stop, damaged_floor), ("floor", false));
                assert_eq!(state.current().unwrap().unwrap().seq(), 3);
            }
            Err(error) => {
                assert_ne!((stop, damaged_floor), ("floor", false));
                assert_eq!(error, DAMAGED);
                let mut state = open_for_repair(&f, &store);
                assert_eq!(
                    state.repair(two.envelope_bytes(), 0).err(),
                    // Once the new record is on the disk, it counts too.
                    (stop == "floor").then_some(TrustError::OlderList)
                );
                state.repair(three.envelope_bytes(), 0).unwrap();
            }
        }
        assert_eq!(
            open(&f, &store).unwrap().current().unwrap().unwrap().seq(),
            3
        );
    }
}

#[test]
fn repair_by_two_handles_keeps_the_newest_list() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let [one, two, three] = lists(&f);
    let first = store(data.path(), &f);
    let second = store(data.path(), &f);
    let dir = paths(data.path());
    put(&dir, "keys.json", b"x");
    let mut early = open_for_repair(&f, &first);
    let mut late = open_for_repair(&f, &second);
    early.repair(two.envelope_bytes(), 0).unwrap();
    // The second handle still believes that the store is damaged.
    assert_damaged(&late);
    assert!(matches!(
        second.repair(None, &[], &one),
        Ok(Replace::LostRace)
    ));
    assert_eq!(
        late.repair(one.envelope_bytes(), 0),
        Err(TrustError::OlderList)
    );
    late.repair(three.envelope_bytes(), 0).unwrap();
    assert_eq!(files(&dir.join("damaged"))["keys.json"], b"x");

    for _ in 0..20 {
        put(&dir, "keys.json", b"y");
        fs::remove_file(dir.join("floor")).unwrap();
        let barrier = Barrier::new(3);
        std::thread::scope(|scope| {
            for list in [&one, &two, &three] {
                let (f, barrier) = (&f, &barrier);
                let data = data.path();
                scope.spawn(move || {
                    let store =
                        FileStore::new(data, f.root.clone(), Duration::from_secs(20)).unwrap();
                    barrier.wait();
                    let mut state = open_for_repair(f, &store);
                    match state.repair(list.envelope_bytes(), 0) {
                        Ok(_) | Err(TrustError::OlderList) => (),
                        error => panic!("{error:?}"),
                    }
                });
            }
        });
        assert_eq!(
            open(&f, &first).unwrap().current().unwrap().unwrap().seq(),
            3
        );
        assert_eq!(files(&dir.join("damaged"))["keys.json"], b"y");
    }
}

#[test]
fn repair_waits_for_the_same_lock_as_every_other_write() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let [one, ..] = lists(&f);
    let store = store(data.path(), &f);
    let dir = paths(data.path());
    let mut state = open_for_repair(&f, &store);
    put(&dir, "keys.json", b"x");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("lock"))
        .unwrap();
    FileExt::lock_exclusive(&lock).unwrap();
    assert!(matches!(
        store.repair(None, &[], &one),
        Err(StoreError::Busy)
    ));
    assert_eq!(state.repair(one.envelope_bytes(), 0), Err(TrustError::Busy));
    assert_eq!(
        KeyListState::open_for_repair(f.root.clone(), store.clone()).err(),
        Some(TrustError::Busy)
    );
    assert_eq!(files(&dir)["keys.json"], b"x");
    FileExt::unlock(&lock).unwrap();
    state.repair(one.envelope_bytes(), 0).unwrap();
}

#[test]
fn stores_written_by_0_1_0_open_and_can_be_repaired() {
    let f = Fixture::new();
    let [_, two, three] = lists(&f);
    // 0.1.0 leaves no floor if it stopped between its very first two writes.
    for with_floor in [true, false] {
        let data = tempfile::tempdir().unwrap();
        let store = store(data.path(), &f);
        let dir = paths(data.path());
        put(&dir, "keys.json", two.envelope_bytes());
        if with_floor {
            put(&dir, "floor", &floor(&two));
        }
        let mut state = open(&f, &store).unwrap();
        assert_eq!(state.current().unwrap().unwrap().seq(), 2);
        let expected = Files::from([
            ("keys.json".into(), two.envelope_bytes().to_vec()),
            ("floor".into(), floor(&two)),
        ]);
        assert_eq!(files(&dir), expected);
        put(&dir, "keys.json", b"x");
        state.repair(three.envelope_bytes(), 0).unwrap();
        let expected = Files::from([
            ("keys.json".into(), three.envelope_bytes().to_vec()),
            ("floor".into(), floor(&three)),
        ]);
        assert_eq!(files(&dir), expected);
    }
}

#[test]
fn repair_works_below_folders_with_spaces_and_other_scripts() {
    let data = tempfile::tempdir().unwrap();
    let f = Fixture::new();
    let [one, ..] = lists(&f);
    let folder = data.path().join("Program Data çğ 鍵");
    fs::create_dir(&folder).unwrap();
    // On Windows the second form starts with \\?\, which turns off path cleanup.
    for folder in [folder.clone(), folder.canonicalize().unwrap()] {
        let store = store(&folder, &f);
        let dir = paths(&folder);
        put(&dir, "keys.json", b"x");
        open_for_repair(&f, &store)
            .repair(one.envelope_bytes(), 0)
            .unwrap();
        assert_eq!(
            open(&f, &store).unwrap().current().unwrap().unwrap().seq(),
            1
        );
        assert_eq!(files(&dir.join("damaged"))["keys.json"], b"x");
    }
}
