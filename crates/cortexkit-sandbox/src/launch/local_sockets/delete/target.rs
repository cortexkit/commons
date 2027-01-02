use super::{at, errno, kernel, stat, EPERM};
use std::ffi::{CStr, CString};
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;

pub(super) struct Target(OwnedFd);

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Identity {
    mount: u64,
    inode: u64,
}

pub(super) struct Entry {
    pub parent: OwnedFd,
    pub name: CString,
    /// Actual last component, without trailing slashes or special final names.
    pub component: Option<CString>,
}

impl Entry {
    pub fn exists(&self) -> Result<(), i32> {
        stat(
            self.parent.as_raw_fd(),
            &self.name,
            libc::AT_SYMLINK_NOFOLLOW,
        )
        .map(drop)
    }

    pub fn unlink(&self, flags: i32) -> Result<(), i32> {
        // SAFETY: both the saved name and its opened parent live through the call.
        super::result(
            unsafe { libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), flags) }.into(),
        )
    }
}

impl Target {
    pub fn new(
        thread: libc::pid_t,
        root: Identity,
        mounts: &Metadata,
        creds: &[u8],
    ) -> Result<Self, i32> {
        let process = CString::new(format!("/proc/{thread}")).map_err(|_| EPERM)?;
        // This descriptor continues to refer to the same process even if it
        // dies and the kernel reuses its number while we're reading procfs.
        let proc =
            at(libc::AT_FDCWD, &process, libc::O_PATH | libc::O_DIRECTORY).map_err(|_| EPERM)?;
        let descriptor = proc.as_raw_fd();
        let mut status = Vec::new();
        let mut file = File::from(at(descriptor, c"status", libc::O_RDONLY).map_err(|_| EPERM)?);
        file.read_to_end(&mut status).map_err(|_| EPERM)?;
        if !matches_credentials(&status, creds)? {
            return Err(EPERM);
        }
        let ns = File::from(at(descriptor, c"ns/mnt", libc::O_PATH).map_err(|_| EPERM)?);
        let ns = ns.metadata().map_err(|_| EPERM)?;
        let caller_root = at(descriptor, c"root", libc::O_PATH).map_err(|_| EPERM)?;
        if (ns.dev(), ns.ino()) != (mounts.dev(), mounts.ino())
            || identity(caller_root.as_fd())? != root
        {
            return Err(EPERM);
        }
        Ok(Self(proc))
    }

    pub fn entry(&self, dir: RawFd, path: &CStr) -> Result<Entry, i32> {
        let bytes = path.to_bytes();
        if bytes.is_empty() {
            return Err(libc::ENOENT);
        }
        let absolute = bytes[0] == b'/';
        let base = if absolute {
            None
        } else {
            Some(self.base(dir)?)
        };
        let start = base.as_ref().map_or(libc::AT_FDCWD, AsRawFd::as_raw_fd);
        let Some(last) = bytes.iter().rposition(|&byte| byte != b'/') else {
            return Ok(Entry {
                parent: at(start, c"/", libc::O_PATH | libc::O_DIRECTORY)?,
                name: path.to_owned(),
                component: None,
            });
        };
        let slash = bytes[..last].iter().rposition(|&byte| byte == b'/');
        let offset = slash.map_or(0, |index| index + 1);
        let name = CString::new(&bytes[offset..]).map_err(|_| libc::EFAULT)?;
        let component = match &bytes[offset..=last] {
            b"." | b".." => None,
            other => Some(CString::new(other).map_err(|_| libc::EFAULT)?),
        };
        let parent = if slash.is_none() {
            open_parent(start, c".")?
        } else {
            let path = CString::new(&bytes[..offset]).map_err(|_| libc::EFAULT)?;
            open_parent(start, &path)?
        };
        Ok(Entry {
            parent,
            name,
            component,
        })
    }

    fn base(&self, dir: RawFd) -> Result<OwnedFd, i32> {
        let proc = self.0.as_raw_fd();
        if dir == libc::AT_FDCWD {
            return at(proc, c"cwd", libc::O_PATH).map_err(|_| EPERM);
        }
        if dir < 0 {
            return Err(libc::EBADF);
        }
        // Procfs uses the calling thread's table, even when it unshared that
        // table from its thread group. This works for O_PATH descriptors too.
        let path = CString::new(format!("fd/{dir}")).map_err(|_| EPERM)?;
        at(proc, &path, libc::O_PATH).map_err(|error| match error {
            libc::ENOENT => libc::EBADF,
            _ => EPERM,
        })
    }
}

fn open_parent(start: RawFd, path: &CStr) -> Result<OwnedFd, i32> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
    let how = OpenHow {
        flags: (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: RESOLVE_NO_MAGICLINKS,
    };
    // SAFETY: path and the initialized structure live through the call, and a
    // successful open yields a fresh descriptor owned by this process.
    unsafe {
        kernel::new_descriptor(libc::syscall(
            libc::SYS_openat2,
            start,
            path.as_ptr(),
            &how,
            size_of::<OpenHow>(),
        ))
    }
    .map_err(|error| match errno(error) {
        libc::ELOOP | libc::ENOSYS => EPERM,
        error => error,
    })
}

pub(super) fn identity(dir: BorrowedFd<'_>) -> Result<Identity, i32> {
    let info = stat(dir.as_raw_fd(), c"", libc::AT_EMPTY_PATH).map_err(|_| EPERM)?;
    if info.stx_mask & (libc::STATX_MNT_ID | libc::STATX_INO)
        != (libc::STATX_MNT_ID | libc::STATX_INO)
    {
        return Err(EPERM);
    }
    Ok(Identity {
        mount: info.stx_mnt_id,
        inode: info.stx_ino,
    })
}

pub(super) fn credentials(status: &[u8]) -> Result<Vec<u8>, i32> {
    let mut result = Vec::new();
    for key in [
        b"Uid:".as_slice(),
        b"Gid:",
        b"Groups:",
        b"CapInh:",
        b"CapPrm:",
        b"CapEff:",
        b"CapAmb:",
    ] {
        let line = status
            .split(|&byte| byte == b'\n')
            .find(|line| line.starts_with(key))
            .ok_or(EPERM)?;
        result.extend_from_slice(line);
        result.push(b'\n');
    }
    // Umask governs creation, not unlink, rmdir, or rename. A rename
    // whiteout is created by the kernel with a fixed mode, independent of umask.
    Ok(result)
}

fn matches_credentials(status: &[u8], expected: &[u8]) -> Result<bool, i32> {
    Ok(credentials(status)? == expected
        && status
            .split(|&byte| byte == b'\n')
            .any(|line| line == b"NoNewPrivs:\t1"))
}

#[test]
fn delete_protection_checks_filesystem_credentials_and_no_setuid_gain() {
    let baseline = "Uid:\t700\t700\t700\t700\nGid:\t700\t700\t700\t700\nGroups:\t55 700\n\
        CapInh:\t000\nCapPrm:\t000\nCapEff:\t000\nCapAmb:\t000\nNoNewPrivs:\t1\nUmask:\t0002\n";
    let accepted = credentials(baseline.as_bytes()).unwrap();
    assert!(matches_credentials(baseline.as_bytes(), &accepted).unwrap());
    for (original, alternative) in [
        ("Uid:\t700\t700\t700\t700", "Uid:\t700\t700\t700\t900"),
        ("Gid:\t700\t700\t700\t700", "Gid:\t700\t700\t700\t900"),
        ("Groups:\t55 700", "Groups:\t700"),
        ("CapEff:\t000", "CapEff:\t001"),
        ("NoNewPrivs:\t1", "NoNewPrivs:\t0"),
    ] {
        let changed = baseline.replace(original, alternative);
        assert!(
            !matches_credentials(changed.as_bytes(), &accepted).unwrap(),
            "{changed}"
        );
    }
    let umask = baseline.replace("Umask:\t0002", "Umask:\t0077");
    assert!(matches_credentials(umask.as_bytes(), &accepted).unwrap());
}

pub(super) fn read_path(thread: libc::pid_t, address: u64) -> Result<CString, i32> {
    const LIMIT: usize = libc::PATH_MAX as usize;
    // Split at page boundaries so a valid string at the end of readable
    // memory does not depend on the accessibility of the following page.
    const PAGE: usize = 4096;
    let mut name = [0; LIMIT];
    let mut offset = 0;
    while offset < LIMIT {
        let from = address.checked_add(offset as u64).ok_or(libc::EFAULT)?;
        let count = (PAGE - from as usize % PAGE).min(LIMIT - offset);
        let part = &mut name[offset..offset + count];
        let read = kernel::read_memory_part(thread, from, part).map_err(errno)?;
        if let Some(nul) = part[..read].iter().position(|&byte| byte == 0) {
            return Ok(CStr::from_bytes_with_nul(&name[..=offset + nul])
                .expect("first NUL")
                .to_owned());
        }
        if read < count {
            return Err(libc::EFAULT);
        }
        offset += read;
    }
    Err(libc::ENAMETOOLONG)
}

#[test]
fn delete_protection_acts_on_the_directory_opened_before_a_name_changed() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    let alias = dir.path().join("alias");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    std::fs::write(first.join("fixture"), b"first").unwrap();
    std::fs::write(second.join("fixture"), b"second").unwrap();
    std::os::unix::fs::symlink(&first, &alias).unwrap();
    let alias_name =
        CString::new(std::os::unix::ffi::OsStrExt::as_bytes(alias.as_os_str())).unwrap();
    let parent = open_parent(libc::AT_FDCWD, &alias_name).unwrap();
    let entry = Entry {
        parent,
        name: c"fixture".to_owned(),
        component: Some(c"fixture".to_owned()),
    };
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    entry.unlink(0).unwrap();
    assert!(!first.join("fixture").exists());
    assert_eq!(std::fs::read(second.join("fixture")).unwrap(), b"second");
}
