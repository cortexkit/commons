#![forbid(unsafe_code)]

use cortexkit_cow::{backend, BackendKind, ChangeKind};
use std::{
    path::Path,
    time::{Duration, SystemTime},
};

fn write_at(path: &Path, content: &str, time: SystemTime) {
    std::fs::write(path, content).unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

#[tokio::test]
async fn an_edit_of_the_same_length_and_second_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    std::fs::create_dir(&lower).unwrap();
    let second = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let early = second + Duration::from_millis(200);
    let late = second + Duration::from_millis(700);
    for name in ["fraction.txt", "exact.txt", "same.txt"] {
        write_at(&lower.join(name), "old1\n", early);
    }
    let cow = backend(BackendKind::Rcopy);
    cow.start(&lower, &merged).unwrap();
    write_at(&merged.join("fraction.txt"), "new2\n", late);
    write_at(&merged.join("exact.txt"), "new2\n", early);
    // Another time alone, as a file system with coarse times leaves it, is no
    // change.
    write_at(
        &merged.join("same.txt"),
        "old1\n",
        second + Duration::from_secs(2),
    );

    let diff = cow.diff(&lower, &merged).await.unwrap();

    let changes: Vec<_> = diff
        .files
        .iter()
        .map(|file| (file.path.to_str().unwrap(), file.op))
        .collect();
    assert_eq!(
        changes,
        [
            ("exact.txt", ChangeKind::Modified),
            ("fraction.txt", ChangeKind::Modified)
        ]
    );
    for file in &diff.files {
        let text = file.diff.as_deref().unwrap();
        assert!(text.ends_with("-old1\n+new2\n"), "{text}");
    }
}

// Longer than one chunk of the comparison, with the difference at the end.
#[tokio::test]
async fn an_edit_at_the_end_of_a_long_file_is_reported() {
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    let mut content = "line\n".repeat(60_000);
    for dir in [&lower, &merged] {
        std::fs::create_dir(dir).unwrap();
        std::fs::write(dir.join("unchanged.txt"), &content).unwrap();
    }
    content.push_str("old\n");
    std::fs::write(lower.join("long.txt"), &content).unwrap();
    content.replace_range(content.len() - 4.., "new\n");
    std::fs::write(merged.join("long.txt"), &content).unwrap();

    let diff = backend(BackendKind::Rcopy)
        .diff(&lower, &merged)
        .await
        .unwrap();

    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, Path::new("long.txt"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_is_captured_as_the_path_it_holds() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    std::fs::create_dir_all(lower.join("folder")).unwrap();
    std::fs::write(lower.join("file.txt"), "content of the file\n").unwrap();
    std::fs::write(lower.join("becomes-link"), "text\n").unwrap();
    symlink("file.txt", lower.join("kept")).unwrap();
    symlink("one.txt", lower.join("moved")).unwrap();
    let cow = backend(BackendKind::Rcopy);
    cow.start(&lower, &merged).unwrap();
    for (name, target) in [
        ("to-file", "file.txt"),
        ("to-folder", "folder"),
        ("to-nothing", "absent"),
    ] {
        symlink(target, merged.join(name)).unwrap();
    }
    for (name, target) in [("moved", "two.txt"), ("becomes-link", "file.txt")] {
        std::fs::remove_file(merged.join(name)).unwrap();
        symlink(target, merged.join(name)).unwrap();
    }

    let diff = cow.diff(&lower, &merged).await.unwrap();

    let changes: Vec<_> = diff
        .files
        .iter()
        .map(|file| {
            (
                file.path.to_str().unwrap(),
                file.op,
                file.diff.as_deref().unwrap(),
            )
        })
        .collect();
    let added = |name: &str, target: &str| {
        format!(
            "diff --git a/{name} b/{name}\nnew file mode 120000\n--- /dev/null\n+++ b/{name}\n@@ -0,0 +1 @@\n+{target}\n\\ No newline at end of file\n"
        )
    };
    let becomes_link = added("becomes-link", "file.txt");
    let to_file = added("to-file", "file.txt");
    let to_folder = added("to-folder", "folder");
    let to_nothing = added("to-nothing", "absent");
    assert_eq!(
        changes,
        [
            (
                "becomes-link",
                ChangeKind::Removed,
                "diff --git a/becomes-link b/becomes-link\ndeleted file mode 100644\n--- a/becomes-link\n+++ /dev/null\n@@ -1 +0,0 @@\n-text\n"
            ),
            ("becomes-link", ChangeKind::Added, becomes_link.as_str()),
            (
                "moved",
                ChangeKind::Modified,
                "diff --git a/moved b/moved\n--- a/moved\n+++ b/moved\n@@ -1 +1 @@\n-one.txt\n\\ No newline at end of file\n+two.txt\n\\ No newline at end of file\n"
            ),
            ("to-file", ChangeKind::Added, to_file.as_str()),
            ("to-folder", ChangeKind::Added, to_folder.as_str()),
            ("to-nothing", ChangeKind::Added, to_nothing.as_str()),
        ]
    );
}

// A project folder can hold the socket of a running tool. Opening it fails.
#[cfg(unix)]
#[tokio::test]
async fn a_socket_does_not_stop_the_capture() {
    let root = tempfile::tempdir().unwrap();
    let lower = root.path().join("lower");
    let merged = root.path().join("merged");
    for dir in [&lower, &merged] {
        std::fs::create_dir(dir).unwrap();
        std::os::unix::net::UnixListener::bind(dir.join("both.sock")).unwrap();
    }
    std::os::unix::net::UnixListener::bind(merged.join("new.sock")).unwrap();

    let diff = backend(BackendKind::Rcopy)
        .diff(&lower, &merged)
        .await
        .unwrap();

    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, Path::new("new.sock"));
    assert!(diff.files[0].diff.is_none());
}
