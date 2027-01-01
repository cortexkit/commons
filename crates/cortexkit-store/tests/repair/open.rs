//! What every open does with a database file that is gone, and with things that
//! have the names of a repair but aren't from one.

use std::path::{Path, PathBuf};

use cortexkit_store::{
    open_sqlite,
    repair::{
        kit::{leave_wal, with_no_answer_about, FIRST_IN_EXCHANGE},
        refusal, RepairEnd,
    },
    StoreError,
};

use crate::{
    interrupted::{damaged, files, stopped_at},
    sample::{descriptor, fresh, repair, Folder},
};

fn wal(folder: &Folder) -> PathBuf {
    folder.0.join("store/store.db-wal")
}

fn work(folder: &Folder) -> PathBuf {
    folder.0.join("store/store.db.cortexkit-repair")
}

/// How a database file can be gone.
const LOSSES: [fn(&Path); 2] = [
    |store| std::fs::remove_file(store).unwrap(),
    |store| std::fs::write(store, "").unwrap(),
];

/// A database whose newest commits are only in its log.
fn with_log() -> (Folder, Vec<u8>) {
    let folder = fresh();
    leave_wal(&folder.store(), |conn| {
        conn.execute("INSERT INTO sent VALUES (900001, 'one', 1)", [])?;
        Ok(())
    })
    .unwrap();
    let log = std::fs::read(wal(&folder)).unwrap();
    assert!(log.len() > 4096);
    (folder, log)
}

#[test]
fn an_open_that_gets_no_answer_touches_nothing() {
    for lose in LOSSES {
        for asked in ["store.db", "store.db-wal"] {
            let (folder, log) = with_log();
            lose(&folder.store());
            let before = files(&folder);
            let asked = folder.0.join("store").join(asked);
            let error = with_no_answer_about(&asked, || {
                open_sqlite(&descriptor(&folder.store())).map(drop)
            })
            .unwrap_err();
            assert!(matches!(error, StoreError::Io(_)), "{asked:?}: {error:?}");
            assert_eq!(files(&folder), before, "{asked:?}");
            assert!(std::fs::read(wal(&folder)).unwrap() == log, "{asked:?}");
        }
    }
    // Whether a repair waits for its end can't be told either.
    let folder = damaged();
    stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
    for asked in [work(&folder), work(&folder).join("marker.json")] {
        let error = with_no_answer_about(&asked, || {
            open_sqlite(&descriptor(&folder.store())).map(drop)
        })
        .unwrap_err();
        assert!(matches!(error, StoreError::Io(_)), "{asked:?}: {error:?}");
    }
    let store = open_sqlite(&descriptor(&folder.store())).unwrap();
    assert!(store.finished_repair().unwrap().is_some());
}

/// A link is resolved before anything is asked, so its log is looked for in the
/// right place.
#[cfg(unix)]
#[test]
fn a_link_that_gives_no_answer_isnt_taken_for_a_file() {
    let (folder, log) = with_log();
    let link = folder.0.join("link.db");
    std::os::unix::fs::symlink("store/store.db", &link).unwrap();
    std::fs::remove_file(folder.store()).unwrap();
    let error = with_no_answer_about(&link, || open_sqlite(&descriptor(&link)).map(drop));
    assert!(matches!(error, Err(StoreError::Io(_))), "{error:?}");
    assert!(!folder.store().exists());
    assert!(std::fs::read(wal(&folder)).unwrap() == log);
    let error = open_sqlite(&descriptor(&link)).map(drop).unwrap_err();
    assert!(error.is_damaged(), "{error:?}");
}

#[test]
fn a_repair_doesnt_let_sqlite_have_a_log_without_its_database() {
    for lose in LOSSES {
        let (folder, log) = with_log();
        lose(&folder.store());
        let before = files(&folder);
        let RepairEnd::NotRepairable(refused) = repair(&folder.store()) else {
            panic!("there is nothing to repair");
        };
        assert_eq!(refused.code, refusal::DATABASE_MISSING);
        for file in [folder.store(), wal(&folder)] {
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(
                refused.detail.contains(&format!("{name} ")),
                "{}",
                refused.detail
            );
        }
        assert_eq!(files(&folder), before);
        assert!(std::fs::read(wal(&folder)).unwrap() == log);
    }
}

#[test]
fn a_cut_exchange_whose_database_is_gone_keeps_everything() {
    for lose in LOSSES {
        let folder = damaged();
        stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
        lose(&folder.store());
        let log = std::fs::read(wal(&folder)).unwrap();
        let new = std::fs::read(work(&folder).join("new.db")).unwrap();
        let error = open_sqlite(&descriptor(&folder.store()))
            .map(drop)
            .unwrap_err();
        assert!(error.is_damaged(), "{error:?}");
        assert!(std::fs::read(wal(&folder)).unwrap() == log);
        assert!(std::fs::read(work(&folder).join("new.db")).unwrap() == new);
        assert!(work(&folder).join("exchange.json").exists());
    }
}

const MARKER: &str = r#"{ "format": 1, "database": "store.db", "module_id": "sample",
    "storage_namespace": "default" }"#;

/// A folder with this marker and the start of a new database.
fn with_marker(marker: impl FnOnce(&Path)) -> Folder {
    let folder = fresh();
    std::fs::create_dir(work(&folder)).unwrap();
    std::fs::write(work(&folder).join("new.db"), "somebody's").unwrap();
    marker(&work(&folder).join("marker.json"));
    folder
}

#[test]
fn only_a_small_ordinary_file_is_a_marker() {
    let large = with_marker(|marker| {
        let text = MARKER.replace('{', &format!("{{{}", " ".repeat(100_000)));
        std::fs::write(marker, text).unwrap();
    });
    let is_folder = with_marker(|marker| std::fs::create_dir(marker).unwrap());
    for folder in [large, is_folder] {
        drop(open_sqlite(&descriptor(&folder.store())).unwrap());
        assert!(work(&folder).join("new.db").exists());
    }
    // With an ordinary marker, the folder counts as a repair's and is removed.
    let folder = with_marker(|marker| std::fs::write(marker, MARKER).unwrap());
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    assert!(!work(&folder).exists());
}

#[cfg(unix)]
fn make_pipe(path: &Path) {
    let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: the path is a C string that lives through the call.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
}

/// Nobody ever writes into the pipe, so whoever opens it in the ordinary way waits
/// for good.
#[cfg(unix)]
#[test]
fn a_pipe_in_the_place_of_the_new_database_doesnt_hold_anybody() {
    let open: fn(&Path) = |path| drop(open_sqlite(&descriptor(path)).unwrap());
    let repair: fn(&Path) = |path| {
        let end = repair(path);
        assert!(matches!(end, RepairEnd::Repaired(_)), "{end:?}");
    };
    for (act, is_damaged_after) in [(open, true), (repair, false)] {
        let folder = damaged();
        stopped_at(&folder.store(), FIRST_IN_EXCHANGE);
        let new = work(&folder).join("new.db");
        std::fs::remove_file(&new).unwrap();
        make_pipe(&new);
        let (done, acted) = std::sync::mpsc::channel();
        let store = folder.store();
        std::thread::spawn(move || {
            act(&store);
            let _ = done.send(());
        });
        let acted = acted.recv_timeout(std::time::Duration::from_secs(40));
        assert_eq!(acted, Ok(()), "it waits for the pipe or has failed");
        assert!(!new.exists());
        let is_damaged = crate::interrupted::is_damaged(&folder.store());
        assert_eq!(is_damaged, is_damaged_after);
    }
}

#[cfg(unix)]
#[test]
fn a_marker_that_is_a_pipe_or_a_link_doesnt_hold_an_open() {
    let pipe = with_marker(make_pipe);
    let to_pipe = with_marker(|marker| {
        let pipe = marker.with_file_name("pipe");
        make_pipe(&pipe);
        std::os::unix::fs::symlink(pipe, marker).unwrap();
    });
    let to_marker = with_marker(|marker| {
        let other = marker.with_file_name("other.json");
        std::fs::write(&other, MARKER).unwrap();
        std::os::unix::fs::symlink(other, marker).unwrap();
    });
    for folder in [pipe, to_pipe, to_marker] {
        let (done, opened) = std::sync::mpsc::channel();
        let store = folder.store();
        std::thread::spawn(move || {
            let _ = done.send(open_sqlite(&descriptor(&store)).is_ok());
        });
        let opened = opened.recv_timeout(std::time::Duration::from_secs(20));
        assert_eq!(opened, Ok(true));
        assert!(work(&folder).join("new.db").exists());
    }
}

#[test]
fn what_a_repair_doesnt_make_stays_in_its_folder() {
    let folder = damaged();
    stopped_at(&folder.store(), "copy: the database is copied");
    let mine = [
        "copy/letter.txt",
        "copy/photos/one.jpg",
        "copy/store.db.bak",
        "notes.txt",
    ];
    std::fs::create_dir(work(&folder).join("copy/photos")).unwrap();
    for file in mine {
        std::fs::write(work(&folder).join(file), "mine").unwrap();
    }
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    for file in mine {
        assert_eq!(
            std::fs::read_to_string(work(&folder).join(file)).unwrap(),
            "mine",
            "{file}"
        );
    }
    assert!(!work(&folder).join("copy/store.db").exists());
    // The next repair says what is in its way.
    let RepairEnd::NotRepairable(refused) = repair(&folder.store()) else {
        panic!("the folder isn't free");
    };
    assert_eq!(refused.code, refusal::FOLDER_IN_THE_WAY);
}

#[cfg(unix)]
#[test]
fn a_linked_copy_folder_isnt_cleared() {
    let folder = with_marker(|marker| {
        std::fs::write(marker, MARKER).unwrap();
        let elsewhere = marker.with_file_name("../elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("store.db"), "mine").unwrap();
        std::os::unix::fs::symlink(elsewhere, marker.with_file_name("copy")).unwrap();
    });
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    let mine = folder.0.join("store/elsewhere/store.db");
    assert_eq!(std::fs::read_to_string(mine).unwrap(), "mine");
}

#[test]
fn nothing_is_put_into_the_folder_of_another_owner() {
    let folder = with_marker(|marker| {
        std::fs::write(marker, MARKER.replace("sample", "another")).unwrap();
    });
    drop(open_sqlite(&descriptor(&folder.store())).unwrap());
    let mut left: Vec<_> = std::fs::read_dir(work(&folder))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["marker.json", "new.db"]);
}

/// A rename would replace the link and leave the damaged database where it is.
#[cfg(windows)]
#[test]
fn a_database_behind_a_link_isnt_repaired_on_windows() {
    let folder = damaged();
    let link = folder.0.join("link.db");
    if let Err(error) = std::os::windows::fs::symlink_file(folder.store(), &link) {
        // Only an administrator or a developer's machine may make links.
        eprintln!("not tested: {error}");
        return;
    }
    let RepairEnd::NotRepairable(refused) = repair(&link) else {
        panic!("a link isn't the database");
    };
    assert_eq!(refused.code, refusal::REACHED_BY_LINK);
    assert!(link.symlink_metadata().unwrap().is_symlink());
}
