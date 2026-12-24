use super::*;
use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

struct Setup {
    data: tempfile::TempDir,
    outputs: SavedOutputs,
}

impl Setup {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let outputs = SavedOutputs::new(data.path(), "runner-a", "harness-a").unwrap();
        Self { data, outputs }
    }

    fn session(&self, session: &str) -> PathBuf {
        folder(self.data.path(), "runner-a", "harness-a", session).unwrap()
    }

    /// Save a file and give it a size and an age without writing the bytes.
    fn save_old(&self, call_key: &str, age: Duration, bytes: u64) -> PathBuf {
        let saved = self.outputs.save("session-1", call_key, "x").unwrap();
        let file = File::options().write(true).open(&saved.path).unwrap();
        file.set_len(bytes).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
        saved.path.into()
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_saved_file_holds_the_text_where_the_reader_looks() {
    let setup = Setup::new();
    let before = SystemTime::now();
    let saved = setup
        .outputs
        .save("session-1", "call-1", "one\ntwo ü")
        .unwrap();
    let path = Path::new(&saved.path);
    assert_eq!(
        path,
        setup.session("session-1").join(file_name("call-1")),
        "the documented place"
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "one\ntwo ü");
    assert_eq!(
        crate::saved_output::opens(setup.data.path(), "harness-a", "session-1", path),
        crate::saved_output::Opens::Yes
    );
    let kept = saved.until.duration_since(before).unwrap();
    assert!(kept >= KEEP && kept < KEEP + DAY, "{kept:?}");
    saved.remove().unwrap();
    assert!(!path.exists());
}

#[test]
fn folders_and_files_belong_to_the_user_alone() {
    let setup = Setup::new();
    let saved = setup.outputs.save("session-1", "call-1", "text").unwrap();
    let mut path = Path::new(&saved.path);
    for _ in 0..4 {
        cortexkit_lease::verify_private(path).unwrap();
        path = path.parent().unwrap();
    }
    assert_eq!(path, setup.data.path());
}

#[cfg(unix)]
#[test]
fn folders_have_mode_0700_and_files_0600_also_after_an_open_folder() {
    use std::os::unix::fs::PermissionsExt;

    let setup = Setup::new();
    let root = setup.data.path().join(FOLDER);
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let saved = setup.outputs.save("session-1", "call-1", "text").unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let path = Path::new(&saved.path);
    assert_eq!(mode(path), 0o600);
    for folder in path.ancestors().skip(1).take(3) {
        assert_eq!(mode(folder), 0o700, "{}", folder.display());
    }
}

#[test]
fn the_same_call_replaces_its_file_and_leaves_nothing_else() {
    let setup = Setup::new();
    let first = setup.outputs.save("session-1", "call-1", "first").unwrap();
    let second = setup.outputs.save("session-1", "call-1", "2nd").unwrap();
    assert_eq!(first.path, second.path);
    assert_eq!(fs::read_to_string(&second.path).unwrap(), "2nd");
    assert_eq!(names(&setup.session("session-1")), [file_name("call-1")]);
}

#[test]
fn a_failed_save_leaves_no_file_behind() {
    let setup = Setup::new();
    let folder = setup.session("session-1");
    // A folder stands where the final name should go.
    fs::create_dir_all(folder.join(file_name("call-1"))).unwrap();
    setup
        .outputs
        .save("session-1", "call-1", "text")
        .unwrap_err();
    assert_eq!(names(&folder), [file_name("call-1")]);
    assert!(folder.join(file_name("call-1")).is_dir());

    let too_large = "x".repeat(MAX_FOLDER_BYTES as usize + 1);
    let error = setup
        .outputs
        .save("session-2", "call-1", &too_large)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert!(!setup.session("session-2").exists());
}

#[test]
fn a_bad_data_folder_or_module_id_is_an_error() {
    let data = std::env::temp_dir();
    for (data, module) in [(Path::new("relative"), "runner-a"), (&data, "..")] {
        let error = SavedOutputs::new(data, module, "harness-a").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

#[cfg(unix)]
#[test]
fn a_link_on_the_way_is_never_followed() {
    use std::os::unix::fs::symlink;

    let elsewhere = tempfile::tempdir().unwrap();
    fs::set_permissions(
        elsewhere.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let keep = elsewhere.path().join(session_folder("harness-a", "kept"));
    fs::create_dir(&keep).unwrap();
    let old = keep.join(file_name("call-1"));
    fs::write(&old, "not ours").unwrap();
    let later = SystemTime::now() + 30 * DAY;

    // In place of the root, of the runner's folder, of the session's folder.
    for depth in 0..3 {
        let setup = Setup::new();
        let session = setup.session("kept");
        let link = session.ancestors().nth(2 - depth).unwrap();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(if depth == 2 { &keep } else { elsewhere.path() }, link).unwrap();
        setup.outputs.save("kept", "call-2", "text").unwrap_err();
        if depth < 2 {
            setup.outputs.clean(later).unwrap_err();
            setup.outputs.forget("kept").unwrap_err();
        } else {
            setup.outputs.clean(later).unwrap();
            setup.outputs.forget("kept").unwrap();
            assert!(!link.exists(), "the link itself goes");
        }
        assert_eq!(fs::read_to_string(&old).unwrap(), "not ours");
        assert_eq!(names(&keep), [file_name("call-1")]);
    }

    // In place of the file: the link is replaced, its target stays.
    let setup = Setup::new();
    let path = setup.outputs.save("kept", "call-1", "first").unwrap().path;
    fs::remove_file(&path).unwrap();
    symlink(&old, &path).unwrap();
    setup.outputs.save("kept", "call-1", "second").unwrap();
    assert!(!fs::symlink_metadata(&path).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&path).unwrap(), "second");
    assert_eq!(fs::read_to_string(&old).unwrap(), "not ours");
}

#[test]
fn forget_removes_one_session_only() {
    let setup = Setup::new();
    setup.outputs.forget("session-1").unwrap();
    for session in ["session-1", "session-2"] {
        for call in ["call-1", "call-2"] {
            setup.outputs.save(session, call, "text").unwrap();
        }
    }
    let other = SavedOutputs::new(setup.data.path(), "runner-b", "harness-a").unwrap();
    let others = other.save("session-1", "call-1", "text").unwrap();
    setup.outputs.forget("session-1").unwrap();
    setup.outputs.forget("session-1").unwrap();
    assert!(!setup.session("session-1").exists());
    assert_eq!(names(&setup.session("session-2")).len(), 2);
    assert!(Path::new(&others.path).exists());
}

#[test]
fn clean_removes_files_after_seven_days_from_its_own_folder_only() {
    let setup = Setup::new();
    setup.outputs.clean(SystemTime::now()).unwrap();
    let old = setup.save_old("old", KEEP, 1);
    let young = setup.save_old("young", KEEP - Duration::from_secs(60), 1);
    let part = setup.session("session-1").join(part_name());
    fs::rename(setup.save_old("crashed", KEEP, 1), &part).unwrap();
    let foreign = setup.session("session-1").join("foreign");
    fs::write(&foreign, "x").unwrap();
    let file = File::options().write(true).open(&foreign).unwrap();
    file.set_modified(SystemTime::now() - 2 * KEEP).unwrap();
    drop(file);

    let other = SavedOutputs::new(setup.data.path(), "runner-b", "harness-a").unwrap();
    let others = other.save("session-1", "old", "text").unwrap();
    let file = File::options().write(true).open(&others.path).unwrap();
    file.set_modified(SystemTime::now() - 2 * KEEP).unwrap();
    drop(file);

    setup.outputs.clean(SystemTime::now()).unwrap();
    assert!(!old.exists() && !part.exists());
    assert!(young.exists() && foreign.exists());
    assert!(Path::new(&others.path).exists(), "another runner's file");

    fs::remove_file(&foreign).unwrap();
    setup.outputs.clean(SystemTime::now() + KEEP).unwrap();
    assert!(!setup.session("session-1").exists(), "nor an empty folder");
}

#[test]
fn clean_removes_the_oldest_first_until_the_folder_is_small_enough() {
    let setup = Setup::new();
    let half = MAX_FOLDER_BYTES / 2;
    let newest = setup.save_old("a", DAY, half);
    let oldest = setup.save_old("b", 3 * DAY, 1);
    let middle = setup.save_old("c", 2 * DAY, half);
    setup.outputs.clean(SystemTime::now()).unwrap();
    assert!(!oldest.exists(), "one byte over");
    assert!(
        middle.exists() && newest.exists(),
        "exactly the limit stays"
    );

    let one_more = setup.save_old("d", Duration::ZERO, 1);
    setup.outputs.clean(SystemTime::now()).unwrap();
    assert!(!middle.exists());
    assert!(newest.exists() && one_more.exists());
}
