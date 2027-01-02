//! Delete operations must use the exact parent descriptors the policy checked.

mod mounts;
mod target;

use super::filter::Remove;
use super::kernel::{self, Call, Listener};
use crate::DeleteRule;
use libc::EPERM;
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub(super) struct Deletes {
    rules: mounts::Names,
    mounts: mounts::Mounts,
    root: target::Identity,
    namespace: fs::Metadata,
    credentials: Vec<u8>,
    refusals: Mutex<Refusals>,
}

#[derive(Default)]
pub(super) struct Refusals {
    pub first: Option<PathBuf>,
    pub count: u64,
}

impl Deletes {
    /// Take the mount snapshot in the final mount namespace, before Landlock
    /// can deny opening procfs. These are credentials and names, not authority
    /// to perform operations: the service opens the actual parents afterwards.
    pub fn new(rules: &DeleteRule) -> io::Result<Self> {
        let mut rules = rules.clone();
        for path in rules
            .within
            .iter_mut()
            .chain(&mut rules.allow)
            .chain(&mut rules.hidden_in)
            .chain(&mut rules.deny)
        {
            *path = kernel_spelling(path)?;
        }
        Ok(Self {
            rules: mounts::Names::new(rules),
            mounts: mounts::Mounts::load()?,
            root: target::identity(at(libc::AT_FDCWD, c"/", libc::O_PATH).map_err(os)?.as_fd())
                .map_err(os)?,
            namespace: fs::metadata("/proc/self/ns/mnt")?,
            credentials: target::credentials(&fs::read("/proc/thread-self/status")?).map_err(os)?,
            refusals: Mutex::default(),
        })
    }

    pub fn evaluate(
        &self,
        listener: &Listener,
        call: Call,
        remove: Remove,
    ) -> Option<Result<(), i32>> {
        listener
            .is_valid(call.id)
            .then(|| self.perform(listener, call, remove))
    }

    pub fn check_service(&self) -> io::Result<()> {
        let current = fs::read("/proc/thread-self/status")?;
        if target::credentials(&current).map_err(os)? != self.credentials {
            return Err(os(EPERM));
        }
        Ok(())
    }

    pub fn report(&self) -> (u64, Option<PathBuf>) {
        let refusals = self
            .refusals
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        (refusals.count, refusals.first.clone())
    }

    fn refuse(&self, path: PathBuf) -> i32 {
        let mut refusals = self
            .refusals
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        refusals.first.get_or_insert(path);
        refusals.count = refusals.count.saturating_add(1);
        EPERM
    }

    fn perform(&self, listener: &Listener, call: Call, remove: Remove) -> Result<(), i32> {
        let caller =
            target::Target::new(call.thread, self.root, &self.namespace, &self.credentials)?;
        match remove {
            Remove::Unlink { dir, path, flags } => {
                if flags & !libc::AT_REMOVEDIR != 0 {
                    return Err(libc::EINVAL);
                }
                let path = target::read_path(call.thread, path)?;
                let entry = caller.entry(dir, &path)?;
                if let Some(path) = self.protected(&entry)? {
                    entry.exists()?;
                    return Err(self.refuse(path));
                }
                live(listener, call)?;
                entry.unlink(flags)
            }
            Remove::Rename {
                old_dir,
                old,
                new_dir,
                new,
                flags,
            } => {
                let exchange = libc::RENAME_EXCHANGE;
                let no_replace = libc::RENAME_NOREPLACE;
                let whiteout = libc::RENAME_WHITEOUT;
                if flags & !(exchange | no_replace | whiteout) != 0
                    || flags & exchange != 0 && flags & (no_replace | whiteout) != 0
                {
                    return Err(libc::EINVAL);
                }
                let old = target::read_path(call.thread, old)?;
                let new = target::read_path(call.thread, new)?;
                let old = caller.entry(old_dir, &old)?;
                let new = caller.entry(new_dir, &new)?;
                if let Some(path) = self.protected(&old)? {
                    old.exists()?;
                    return Err(self.refuse(path));
                }
                let protected = self.protected(&new)?;
                if let Some(path) = &protected {
                    if flags & exchange != 0 {
                        old.exists()?;
                        new.exists()?;
                        return Err(self.refuse(path.clone()));
                    }
                }
                // Checking for absence separately is not sufficient. Another
                // thread can create an entry at the destination before rename.
                let guard_target = protected.is_some() && flags & no_replace == 0;
                let operation = if guard_target {
                    flags | no_replace
                } else {
                    flags
                };
                live(listener, call)?;
                // SAFETY: both names and descriptors live through the call.
                let answer = result(unsafe {
                    libc::syscall(
                        libc::SYS_renameat2,
                        old.parent.as_raw_fd(),
                        old.name.as_ptr(),
                        new.parent.as_raw_fd(),
                        new.name.as_ptr(),
                        operation,
                    )
                });
                if guard_target && answer == Err(libc::EEXIST) {
                    return Err(self.refuse(protected.expect("guarded target")));
                }
                answer
            }
        }
    }

    fn protected(&self, entry: &target::Entry) -> Result<Option<PathBuf>, i32> {
        let Some(name) = entry.component.as_deref() else {
            // These are special final names (root, `.` or `..`), never
            // removable directory entries. Let the kernel return its usual errors.
            return Ok(None);
        };
        // A sandboxed rename cannot move a protected ancestor out of the
        // rule: that operation protects the source name as well. If a free
        // folder moves into the protected tree meanwhile, an in-flight call
        // can only remove an entry from the formerly free folder it opened.
        // This does not synchronize with programs outside this sandbox.
        let (blocked, visible) = self
            .mounts
            .protected(&self.rules, entry.parent.as_fd(), name)?;
        Ok(blocked.then_some(visible))
    }
}

fn kernel_spelling(path: &Path) -> io::Result<PathBuf> {
    // At a mount boundary the filesystem below the mountpoint can do bytewise
    // lookups even though the mountpoint's own name is case-insensitive. Use
    // the kernel's spelling of the existing prefix, not its spelling in JSON.
    for ancestor in path.ancestors() {
        let name = CString::new(ancestor.as_os_str().as_bytes())?;
        // A deny can explicitly retain the final symlink as a name in its
        // own right. Don't turn it back into a rule about its target here.
        match at(libc::AT_FDCWD, &name, libc::O_PATH | libc::O_NOFOLLOW) {
            Ok(dir) => {
                let base = fd_path(dir.as_fd()).map_err(os)?;
                return Ok(base.join(path.strip_prefix(ancestor).expect("ancestor")));
            }
            Err(libc::ENOENT) => {}
            Err(error) => return Err(os(error)),
        }
    }
    Err(os(libc::ENOENT))
}

fn live(listener: &Listener, call: Call) -> Result<(), i32> {
    listener.is_valid(call.id).then_some(()).ok_or(libc::ENOENT)
}

fn at(dir: RawFd, name: &CStr, flags: i32) -> Result<OwnedFd, i32> {
    // SAFETY: name is a C string, these flags don't create a file, and a
    // successful open yields a fresh descriptor owned by this process.
    unsafe {
        kernel::new_descriptor(libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC).into())
    }
    .map_err(errno)
}

fn stat(dir: RawFd, name: &CStr, flags: i32) -> Result<libc::statx, i32> {
    let mut info = std::mem::MaybeUninit::zeroed();
    // SAFETY: name and info are valid through the call, which fills info on success.
    result(unsafe {
        libc::syscall(
            libc::SYS_statx,
            dir,
            name.as_ptr(),
            flags,
            libc::STATX_BASIC_STATS | libc::STATX_MNT_ID,
            info.as_mut_ptr(),
        )
    })?;
    // SAFETY: statx succeeded.
    Ok(unsafe { info.assume_init() })
}

fn fd_path(fd: BorrowedFd<'_>) -> Result<PathBuf, i32> {
    let path = fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(|_| EPERM)?;
    if path.is_absolute() && !path.as_os_str().as_bytes().ends_with(b" (deleted)") {
        Ok(path)
    } else {
        Err(EPERM)
    }
}

fn result(value: libc::c_long) -> Result<(), i32> {
    if value == -1 {
        Err(errno(io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

fn errno(error: io::Error) -> i32 {
    error.raw_os_error().unwrap_or(EPERM)
}

fn os(errno: i32) -> io::Error {
    io::Error::from_raw_os_error(errno)
}

#[test]
fn delete_protection_canceled_call_has_no_filesystem_effect() {
    let fixture = tempfile::tempdir_in("/dev/shm").unwrap();
    let entry = fixture.path().join("entry");
    fs::write(&entry, b"no caller is waiting").unwrap();
    let argument = std::ffi::CString::new(entry.as_os_str().as_bytes()).unwrap();
    let config = Deletes::new(&DeleteRule {
        within: vec![fixture.path().join("protected")],
        ..Default::default()
    })
    .unwrap();
    super::super::system_calls::set_no_new_privs().unwrap();
    let not_a_notification = Listener(fs::File::open("/dev/null").unwrap().into());
    // SAFETY: gettid just reports the current thread's ID.
    let thread = unsafe { libc::gettid() };
    let call = Call {
        id: 0,
        thread,
        arch: 0,
        number: 0,
        arguments: [0; 6],
    };
    let operation = Remove::Unlink {
        dir: libc::AT_FDCWD,
        path: argument.as_ptr() as u64,
        flags: 0,
    };
    assert_eq!(
        config.perform(&not_a_notification, call, operation),
        Err(libc::ENOENT)
    );
    assert!(entry.exists());
}
