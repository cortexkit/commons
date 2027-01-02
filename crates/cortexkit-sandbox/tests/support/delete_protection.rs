use super::{launcher, profile, read_failure};
use cortexkit_sandbox::{DeleteRule, LinuxMountPolicy, SandboxOptionalRules};
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[path = "delete_protection_bench.rs"]
mod bench;

fn run(mode: &str, mounts: bool) {
    let dir = tempfile::tempdir_in("/dev/shm").unwrap();
    run_in(mode, mounts, dir.path());
}

fn run_in(mode: &str, mounts: bool, fixture: &Path) {
    let mut profile = profile(fixture);
    let protected = profile.temp_dir.join("protected");
    let free = protected.join("allowed");
    fs::create_dir_all(&free).unwrap();
    fs::create_dir(protected.join("closed")).unwrap();
    fs::write(protected.join("kept"), b"kept").unwrap();
    fs::write(fixture.join("blocked-by-landlock"), b"outside write grant").unwrap();
    fs::write(free.join("source"), b"source").unwrap();
    fs::write(free.join("cannot-remove"), b"name exception").unwrap();
    std::os::unix::fs::symlink(protected.join("kept"), protected.join(".kept-link")).unwrap();
    std::os::unix::fs::symlink(&protected, free.join("alias")).unwrap();
    let child = std::env::current_exe().unwrap();
    profile
        .read_allow
        .extend([fixture.to_owned(), PathBuf::from("/proc"), child.clone()]);
    if mounts {
        profile.linux_mounts = Some(LinuxMountPolicy::default());
    }
    let mut rules = SandboxOptionalRules::default();
    if mode == "lanes" {
        rules.local_sockets = Some(Vec::new());
    }
    rules.delete = Some(DeleteRule {
        within: vec![protected.clone()],
        allow: vec![free.clone()],
        hidden_in: vec![protected.clone()],
        deny: vec![free.join("cannot-remove"), protected.join(".kept-link")],
    });
    let bytes = serde_json::to_vec(&rules.with_profile(&profile)).unwrap();
    let (mut command, failure) = launcher(
        &bytes,
        None,
        &[],
        &[
            child.to_str().unwrap(),
            "--exact",
            "delete_protection::child",
            "--nocapture",
        ],
    );
    let output = command
        .env("CK_SANDBOX_TEST_PROTECTED", &protected)
        .env("CK_SANDBOX_TEST_DELETE_CASE", mode)
        .output()
        .unwrap();
    drop(command);
    assert_eq!(read_failure(failure), "", "{output:?}");
    assert!(output.status.success(), "{output:?}");
    let report = String::from_utf8_lossy(&output.stderr);
    assert!(
        report.contains("sandbox-launch: delete_refusals="),
        "{report}"
    );
    assert!(!report.contains("unenforced=[delete]"), "{report}");
    assert!(protected.join("kept").is_file());
}

#[test]
fn direct_delete_protection_checks_paths_and_lives_under_landlock() {
    run("paths", false);
}

#[test]
fn direct_delete_protection_works_on_the_build_filesystem() {
    // The test executable can live on a different filesystem from /dev/shm.
    let parent = env!("CARGO_TARGET_TMPDIR");
    fs::create_dir_all(parent).unwrap();
    let dir = tempfile::tempdir_in(parent).unwrap();
    let path = CString::new(dir.path().as_os_str().as_bytes()).unwrap();
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is a C string and statfs writes one struct on success.
    assert_eq!(unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) }, 0);
    // SAFETY: statfs has succeeded and filled the output structure.
    let kind = unsafe { info.assume_init() }.f_type;
    println!(
        "delete fixture: {} (filesystem type {kind:#x})",
        dir.path().display()
    );
    run_in("paths", false, dir.path());
}

#[test]
#[ignore = "requires native bubblewrap"]
fn bubblewrap_delete_protection_uses_the_inner_launcher() {
    run("paths", true);
}

#[test]
fn delete_protection_keeps_ancestors_fixed_during_parallel_removals() {
    run("parallel", false);
}

#[test]
#[ignore = "needs room for 256 calling threads and the service workers"]
fn delete_protection_does_not_consume_connection_worker_slots() {
    run("lanes", false);
}

#[test]
fn child() {
    let Some(path) = std::env::var_os("CK_SANDBOX_TEST_PROTECTED") else {
        return;
    };
    let path = PathBuf::from(path);
    match std::env::var("CK_SANDBOX_TEST_DELETE_CASE")
        .unwrap()
        .as_str()
    {
        "paths" => paths(&path),
        "parallel" => parallel(&path),
        "lanes" => lanes(&path),
        _ => panic!("unknown test case"),
    }
}

fn code<T: std::fmt::Debug>(answer: io::Result<T>, expected: i32) {
    assert_eq!(answer.unwrap_err().raw_os_error(), Some(expected));
}

fn paths(protected: &Path) {
    let kept = protected.join("kept");
    let free = protected.join("allowed");
    let source = free.join("source");
    let fresh = protected.join("fresh");
    fs::write(&kept, b"can truncate and write").unwrap();
    code(fs::remove_file(&kept), libc::EPERM);
    code(fs::remove_dir(protected.join("closed")), libc::EPERM);
    code(fs::rename(&kept, free.join("taken")), libc::EPERM);
    code(fs::rename(&source, &kept), libc::EPERM);
    code(
        rename_with_flags(&source, &kept, libc::RENAME_EXCHANGE),
        libc::EPERM,
    );
    code(
        rename_with_flags(&source, &kept, libc::RENAME_NOREPLACE),
        libc::EEXIST,
    );
    code(fs::remove_dir(&free), libc::EPERM);
    code(fs::remove_file(free.join("cannot-remove")), libc::EPERM);
    code(fs::remove_file(protected.join(".kept-link")), libc::EPERM);
    let outside = protected
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("blocked-by-landlock");
    code(fs::remove_file(&outside), libc::EACCES);

    fs::rename(&source, &fresh).unwrap();
    assert!(!source.exists());
    code(fs::remove_file(free.join("alias/kept")), libc::EPERM);
    std::env::set_current_dir(&free).unwrap();
    code(fs::remove_file("../kept"), libc::EPERM);
    fs::remove_file("alias").unwrap();
    let hidden = protected.join(".hidden");
    fs::create_dir(&hidden).unwrap();
    fs::write(hidden.join("ok"), b"hidden entry").unwrap();
    fs::remove_file(hidden.join("ok")).unwrap();
    fs::remove_dir(&hidden).unwrap();

    let name = CString::new(free.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is a C string, and successful open returns a new descriptor.
    let dir = unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_DIRECTORY) };
    assert!(dir >= 0, "{}", io::Error::last_os_error());
    let dir = unsafe { OwnedFd::from_raw_fd(dir) };
    // SAFETY: names live through the synchronous syscall; a null address is
    // deliberately passed once to check the syscall's EFAULT result.
    let unlink = |name| unsafe {
        match libc::unlinkat(dir.as_raw_fd(), name, 0) {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    };
    code(unlink(c"../kept".as_ptr()), libc::EPERM);
    fs::write(
        "magic-link-fixture",
        b"should not be removed through procfs",
    )
    .unwrap();
    code(
        fs::remove_file(format!(
            "/proc/self/fd/{}/magic-link-fixture",
            dir.as_raw_fd()
        )),
        libc::EPERM,
    );
    fs::remove_file("magic-link-fixture").unwrap();
    code(unlink(c"missing".as_ptr()), libc::ENOENT);
    code(unlink(std::ptr::null()), libc::EFAULT);
    let long = CString::new(vec![b'x'; libc::PATH_MAX as usize]).unwrap();
    code(unlink(long.as_ptr()), libc::ENAMETOOLONG);
    fs::create_dir("nonempty").unwrap();
    fs::set_permissions("nonempty", fs::Permissions::from_mode(0o1777)).unwrap();
    // SAFETY: this is the only test in the target. Restore the mask after
    // exercising removal while the target and its service have different masks.
    let mask = unsafe { libc::umask(0o077) };
    fs::write("nonempty/ordinary", b"child").unwrap();
    let mode = fs::metadata("nonempty/ordinary")
        .unwrap()
        .permissions()
        .mode();
    code(fs::remove_dir("nonempty/"), libc::ENOTEMPTY);
    code(fs::remove_file("nonempty"), libc::EISDIR);
    unlink(c"nonempty/ordinary".as_ptr()).unwrap();
    // SAFETY: restore the value returned by the kernel for this process.
    unsafe { libc::umask(mask) };
    assert_eq!(mode & 0o777, 0o600);
    fs::remove_dir("nonempty/").unwrap();
}

fn rename_with_flags(old: &Path, new: &Path, flags: libc::c_uint) -> io::Result<()> {
    let old = CString::new(old.as_os_str().as_bytes()).unwrap();
    let new = CString::new(new.as_os_str().as_bytes()).unwrap();
    // SAFETY: Linux reads two valid C strings during the syscall.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            old.as_ptr(),
            libc::AT_FDCWD,
            new.as_ptr(),
            flags,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn parallel(protected: &Path) {
    let ancestor = protected.join("closed");
    let kept = ancestor.join("kept");
    fs::write(&kept, b"keep this entry").unwrap();
    let together = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            together.wait();
            let destination = protected.join("allowed/moved");
            for _ in 0..32 {
                code(fs::rename(&ancestor, &destination), libc::EPERM);
            }
        });
        together.wait();
        for _ in 0..32 {
            code(fs::remove_file(&kept), libc::EPERM);
        }
    });
    assert_eq!(fs::read(&kept).unwrap(), b"keep this entry");
}

fn lanes(protected: &Path) {
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let kept = protected.join("kept");
    let together = std::sync::Barrier::new(257);
    std::thread::scope(|scope| {
        for _ in 0..256 {
            scope.spawn(|| {
                together.wait();
                code(fs::remove_file(&kept), libc::EPERM);
            });
        }
        together.wait();
        TcpStream::connect_timeout(&server.local_addr().unwrap(), Duration::from_secs(5)).unwrap();
    });
    assert_eq!(fs::read(kept).unwrap(), b"kept");
}
