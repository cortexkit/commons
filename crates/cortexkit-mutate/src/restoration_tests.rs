use super::*;

#[test]
fn panic_unwinds_saved_bytes_before_releasing_tree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("lib.rs");
    fs::write(&file, b"original\r\nbytes\n").unwrap();
    let edit = Edit {
        file: "lib.rs".into(),
        old: "original".into(),
        new: "mutated".into(),
    };
    let caught = std::panic::catch_unwind(|| {
        let _saved = Saved::new(&root, &[edit], true).unwrap();
        fs::write(&file, b"mutated").unwrap();
        panic!("fixture panic after mutation");
    });
    assert!(caught.is_err());
    assert_eq!(fs::read(file).unwrap(), b"original\r\nbytes\n");
}

#[test]
fn saved_restore_checks_original_bytes_and_reports_a_failed_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let original = b"original\r\nnon-utf8: \xff\n";
    let file = root.join("lib.rs");
    fs::write(&file, original).unwrap();
    let edit = Edit {
        file: "lib.rs".into(),
        old: "original".into(),
        new: "mutated".into(),
    };
    let mut saved = Saved::new(&root, std::slice::from_ref(&edit), true).unwrap();
    fs::write(&file, b"mutated").unwrap();
    saved.restore().unwrap();
    assert_eq!(fs::read(&file).unwrap(), original);

    let failed_file = root.join("unwritable.rs");
    fs::write(&failed_file, b"saved bytes").unwrap();
    let failed_edit = Edit {
        file: "unwritable.rs".into(),
        old: "saved".into(),
        new: "mutated".into(),
    };
    let mut failed = Saved::new(&root, &[failed_edit], true).unwrap();
    fs::remove_file(&failed_file).unwrap();
    fs::create_dir(&failed_file).unwrap();
    let error = failed.restore().unwrap_err();
    assert!(
        error.contains("restore failed") && error.contains("unwritable.rs"),
        "restore must name an unrestored source file: {error}"
    );
    failed.active = false;
}

#[test]
fn a_lockfile_that_cannot_be_read_does_not_keep_the_sources_from_being_restored() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("lib.rs");
    let lock = root.join("Cargo.lock");
    fs::write(&file, b"original").unwrap();
    fs::write(&lock, b"locked").unwrap();
    let edit = Edit {
        file: "lib.rs".into(),
        old: "original".into(),
        new: "mutated".into(),
    };
    let mut saved = Saved::new(&root, &[edit], true).unwrap();
    fs::write(&file, b"mutated").unwrap();
    // Reading a directory fails on every system, also for an administrator.
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();

    assert!(!saved.unchanged());
    let error = saved.restore().unwrap_err();

    assert_eq!(fs::read(&file).unwrap(), b"original");
    assert!(error.contains("cannot read Cargo.lock"), "{error}");
    saved.active = false;
}
