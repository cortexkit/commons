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
        let before = [names(root.path()), names(&outer), names(&source)];

        let cow = backend(kind);
        let error = cow.start(&source, &merged).unwrap_err();

        // A backend that this computer can't run refuses for that reason.
        if cow.probe().available {
            assert!(error.message().contains("overlaps"), "{kind}: {error}");
        }
        assert_eq!(
            std::fs::read(source.join("marker")).unwrap(),
            b"keep me",
            "{kind}"
        );
        assert_eq!(
            [names(root.path()), names(&outer), names(&source)],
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
