#![forbid(unsafe_code)]

use cortexkit_cow::{backend, BackendKind};
use std::path::Path;

const KINDS: [BackendKind; 8] = [
    BackendKind::Apfs,
    BackendKind::Btrfs,
    BackendKind::Zfs,
    BackendKind::LinuxReflink,
    BackendKind::Overlayfs,
    BackendKind::WindowsBlockClone,
    BackendKind::Projfs,
    BackendKind::Rcopy,
];

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Everything below `dir`, with the content of the files. Links aren't followed.
fn contents(dir: &Path) -> Vec<(std::path::PathBuf, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(contents(&entry.path()));
        }
        let content = kind.is_file().then(|| std::fs::read(entry.path()).unwrap());
        found.push((entry.path(), content));
    }
    found.sort();
    found
}

/// Start every backend in a tree of its own, with a source at `outer/source`.
/// `prepare` may add links and returns the destination to ask for.
fn assert_refused(prepare: impl Fn(&Path) -> std::path::PathBuf) {
    for kind in KINDS {
        let root = tempfile::tempdir().unwrap();
        let outer = root.path().join("outer");
        let source = outer.join("source");
        std::fs::create_dir_all(source.join("sub")).unwrap();
        std::fs::write(source.join("marker"), "keep me").unwrap();
        std::fs::write(outer.join("neighbour"), "keep me, too").unwrap();
        let merged = prepare(root.path());
        let before = contents(root.path());

        let cow = backend(kind);
        let error = cow.start(&source, &merged).unwrap_err();

        // A backend that this computer can't run refuses for that reason.
        if cow.probe().available {
            assert!(error.message().contains("overlaps"), "{kind}: {error}");
        }
        assert_eq!(
            contents(root.path()),
            before,
            "{kind}: a refusal must neither create nor remove anything"
        );
    }
}

#[test]
fn the_source_itself_is_refused_as_destination() {
    assert_refused(|root| root.join("outer/source"));
}

#[test]
fn the_source_named_through_a_detour_is_refused_as_destination() {
    assert_refused(|root| root.join("outer/source/sub/.."));
}

#[test]
fn the_source_named_through_a_missing_folder_is_refused_as_destination() {
    assert_refused(|root| root.join("outer/missing/../source"));
}

#[test]
fn a_destination_inside_the_source_is_refused() {
    assert_refused(|root| root.join("outer/source/copy"));
    assert_refused(|root| root.join("outer/source/new/deep/copy"));
}

#[test]
fn a_destination_around_the_source_is_refused() {
    assert_refused(|root| root.join("outer"));
}

#[test]
fn a_destination_whose_name_differs_only_in_case_is_refused() {
    let probe = tempfile::tempdir().unwrap();
    std::fs::create_dir(probe.path().join("source")).unwrap();
    if !probe.path().join("SOURCE").exists() {
        eprintln!("this file system tells upper and lower case apart");
        return;
    }
    assert_refused(|root| root.join("OUTER/Source"));
    assert_refused(|root| root.join("OUTER/Source/copy"));
    assert_refused(|root| root.join("Outer"));
}

#[cfg(unix)]
#[test]
fn a_destination_that_reaches_the_source_through_a_link_is_refused() {
    use std::os::unix::fs::symlink;
    let link = |root: &Path, target: &str| symlink(root.join(target), root.join("link")).unwrap();
    assert_refused(|root| {
        link(root, "outer");
        root.join("link/source")
    });
    assert_refused(|root| {
        link(root, "outer/source");
        root.join("link/new/copy")
    });
    assert_refused(|root| {
        link(root, "outer/source");
        root.join("link")
    });
    assert_refused(|root| {
        link(root, "outer");
        root.join("link")
    });
}

#[test]
fn a_neighbour_whose_name_begins_like_the_source_is_accepted() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let merged = root.path().join("source-copy");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("marker"), "keep me").unwrap();
    let cow = backend(BackendKind::Rcopy);
    cow.start(&source, &merged).unwrap();
    assert_eq!(std::fs::read(merged.join("marker")).unwrap(), b"keep me");
    cow.stop(&merged).unwrap();
    assert_eq!(names(root.path()), ["source"]);
}

#[cfg(unix)]
#[test]
fn a_destination_without_a_name_of_its_own_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir_all(root.path().join("target/sub")).unwrap();
    std::fs::write(root.path().join("target/kept"), "keep me").unwrap();
    let before = contents(root.path());
    let error = backend(BackendKind::Rcopy)
        .start(&source, &root.path().join("target/sub/.."))
        .unwrap_err();
    assert!(error.message().contains("doesn't end in a name"), "{error}");
    assert_eq!(contents(root.path()), before);
}

// Windows drops `link\..` from a path before it looks at the disk, so this path
// leads to the source. Following the junction first leads to another folder.
#[cfg(windows)]
#[test]
fn the_source_named_through_a_junction_and_back_is_refused_as_destination() {
    assert_refused(|root| {
        let child = root.join("other").join("child");
        std::fs::create_dir_all(&child).unwrap();
        let link = root.join("outer").join("link");
        let made = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .args([&link, &child])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        link.join("..").join("source")
    });
}

// Mounting needs its own process: a user namespace in which this test is root.
#[cfg(target_os = "linux")]
#[test]
fn a_destination_that_shows_files_of_the_source_through_a_mount_is_refused() {
    use std::process::Command;
    const INSIDE: &str = "CORTEXKIT_COW_TEST_MOUNTS";
    let bind = |from: &Path, to: &Path| {
        std::fs::create_dir_all(from).unwrap();
        std::fs::create_dir_all(to).unwrap();
        let mounted = Command::new("mount")
            .arg("--bind")
            .args([from, to])
            .status();
        assert!(mounted.unwrap().success());
    };
    if std::env::var_os(INSIDE).is_none() {
        // The mounts end with the process, and only then can this be removed.
        let temporary = tempfile::tempdir().unwrap();
        let unshared = |program: &std::ffi::OsStr| {
            let mut command = Command::new("unshare");
            command
                .args(["--user", "--map-root-user", "--mount"])
                .arg(program)
                .env(INSIDE, "1")
                .env("TMPDIR", temporary.path());
            command
        };
        let possible = unshared("true".as_ref()).output();
        if !possible.is_ok_and(|output| output.status.success()) {
            assert!(
                std::env::var_os("CK_REQUIRE_MOUNT_NAMESPACE").is_none(),
                "this computer has to let a test mount folders (unshare failed)"
            );
            eprintln!(
                "SKIPPED a_destination_that_shows_files_of_the_source_through_a_mount_is_refused: \
                 this computer doesn't let a test mount folders (unshare failed)"
            );
            return;
        }
        let status = unshared(std::env::current_exe().unwrap().as_os_str())
            .args([
                "--exact",
                "a_destination_that_shows_files_of_the_source_through_a_mount_is_refused",
                "--nocapture",
            ])
            .status();
        assert!(status.unwrap().success());
        return;
    }

    let page = |folder: &Path| {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("page"), "keep me").unwrap();
    };
    // A folder of the source is mounted elsewhere, and the destination is in it.
    assert_refused(|root| {
        page(&root.join("outer/source/docs/notes"));
        bind(&root.join("outer/source/docs"), &root.join("shared"));
        root.join("shared/notes")
    });
    // The source has a folder from elsewhere mounted inside it.
    assert_refused(|root| {
        page(&root.join("elsewhere/notes"));
        bind(&root.join("elsewhere"), &root.join("outer/source/sub"));
        root.join("elsewhere/notes")
    });
    // The source is mounted below the destination.
    assert_refused(|root| {
        bind(&root.join("outer/source"), &root.join("target/deep"));
        root.join("target")
    });

    // A mount of the file system alone is no reason to refuse.
    let root = tempfile::tempdir().unwrap();
    page(&root.path().join("outer/source"));
    page(&root.path().join("outer/target"));
    bind(&root.path().join("outer"), &root.path().join("shared"));
    std::fs::write(root.path().join("outer/target/old"), "").unwrap();
    backend(BackendKind::Rcopy)
        .start(
            &root.path().join("outer/source"),
            &root.path().join("shared/target"),
        )
        .unwrap();
    assert_eq!(names(&root.path().join("outer/target")), ["page"]);
}
