#[cfg(unix)]
use super::NotPrivate;
use super::{create_private_dir_at, create_private_file_at, remove_at, verify_private_handle};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "cortexkit-lease-at-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open_dir(path: &Path) -> File {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        options
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path).unwrap()
}

#[test]
fn creates_and_verifies_a_directory_and_rw_file() {
    let root = TempDir::new();
    let dir = create_private_dir_at(&open_dir(&root.0), OsStr::new("dir")).unwrap();
    verify_private_handle(&dir).unwrap();
    let mut file = create_private_file_at(&dir, OsStr::new("file")).unwrap();
    verify_private_handle(&file).unwrap();
    file.write_all(b"contents").unwrap();
    file.rewind().unwrap();
    let mut contents = Vec::new();
    file.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, b"contents");
    assert_eq!(fs::read(root.0.join("dir/file")).unwrap(), b"contents");
}

#[test]
fn existing_entries_are_refused_and_unchanged() {
    let root = TempDir::new();
    fs::create_dir(root.0.join("dir")).unwrap();
    fs::write(root.0.join("file"), b"original file").unwrap();
    fs::write(root.0.join("dir/keep"), b"original child").unwrap();
    let parent = open_dir(&root.0);
    for name in [OsStr::new("file"), OsStr::new("dir")] {
        assert_eq!(
            create_private_file_at(&parent, name).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists,
            "file creation over {name:?}"
        );
        assert_eq!(
            create_private_dir_at(&parent, name).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists,
            "directory creation over {name:?}"
        );
    }
    assert_eq!(fs::read(root.0.join("file")).unwrap(), b"original file");
    assert_eq!(
        fs::read(root.0.join("dir/keep")).unwrap(),
        b"original child"
    );
}

#[test]
fn invalid_names_are_refused() {
    let root = TempDir::new();
    // Neither creator can succeed against a plain file as a parent. The name
    // error must take precedence over any error from looking up that parent.
    let parent = File::create(root.0.join("not-a-directory")).unwrap();
    let mut invalid = vec!["", ".", "..", "a/b", "a/", "/a", "a\0b"];
    if cfg!(windows) {
        invalid.extend(["a\\b", "a\\", "\\a", "a:stream", "C:a"]);
    }
    for name in invalid.into_iter().map(OsStr::new) {
        assert_eq!(
            create_private_file_at(&parent, name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "file name {name:?}"
        );
        assert_eq!(
            create_private_dir_at(&parent, name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "directory name {name:?}"
        );
        assert_eq!(
            remove_at(&parent, name).unwrap_err().kind(),
            io::ErrorKind::InvalidInput,
            "removal name {name:?}"
        );
    }
}

#[test]
fn creates_in_the_held_parent_after_its_path_is_replaced() {
    let root = TempDir::new();
    let original = root.0.join("original");
    super::create_private_dir(&original).unwrap();
    let dir = open_dir(&original);
    let renamed = root.0.join("renamed");
    fs::rename(&original, &renamed).unwrap();
    fs::create_dir(&original).unwrap();
    verify_private_handle(&dir).unwrap();
    create_private_file_at(&dir, OsStr::new("file")).unwrap();
    create_private_dir_at(&dir, OsStr::new("dir")).unwrap();
    assert!(renamed.join("file").is_file());
    assert!(renamed.join("dir").is_dir());
    assert_eq!(fs::read_dir(original).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn symlink_entry_is_refused_and_target_is_unchanged() {
    let root = TempDir::new();
    let target = root.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), b"original child").unwrap();
    let link = root.0.join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let parent = open_dir(&root.0);
    let name = OsStr::new("link");
    assert_eq!(
        create_private_file_at(&parent, name).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        create_private_dir_at(&parent, name).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read_link(link).unwrap(), target);
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"original child");
}

#[cfg(unix)]
#[test]
fn widened_directory_is_not_private() {
    use std::os::unix::fs::PermissionsExt;

    let root = TempDir::new();
    let dir = open_dir(&root.0);
    for (mode, principal_prefix) in [(0o710, "group"), (0o701, "everyone")] {
        dir.set_permissions(fs::Permissions::from_mode(mode))
            .unwrap();
        assert!(matches!(
            verify_private_handle(&dir),
            Err(NotPrivate::Access { principal }) if principal.starts_with(principal_prefix)
        ));
    }
}

#[test]
fn removes_a_created_file() {
    let root = TempDir::new();
    let parent = open_dir(&root.0);
    let name = OsStr::new("file");
    drop(create_private_file_at(&parent, name).unwrap());
    remove_at(&parent, name).unwrap();
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[test]
fn removes_an_empty_created_directory() {
    let root = TempDir::new();
    let parent = open_dir(&root.0);
    let name = OsStr::new("dir");
    drop(create_private_dir_at(&parent, name).unwrap());
    remove_at(&parent, name).unwrap();
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
}

#[test]
fn refuses_to_remove_a_nonempty_directory() {
    let root = TempDir::new();
    fs::create_dir(root.0.join("dir")).unwrap();
    fs::write(root.0.join("dir/keep"), b"original child").unwrap();
    assert_eq!(
        remove_at(&open_dir(&root.0), OsStr::new("dir"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::DirectoryNotEmpty
    );
    assert_eq!(
        fs::read(root.0.join("dir/keep")).unwrap(),
        b"original child"
    );
}

#[cfg(unix)]
#[test]
fn removes_the_symlink_not_its_target() {
    let root = TempDir::new();
    let target = root.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("keep"), b"original child").unwrap();
    let link = root.0.join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    remove_at(&open_dir(&root.0), OsStr::new("link")).unwrap();
    assert_eq!(
        fs::symlink_metadata(link).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(fs::read(target.join("keep")).unwrap(), b"original child");
}
