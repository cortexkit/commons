use super::SelfConfineError;
use crate::launch::{landlock_backend, system_calls};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};

#[path = "linux/filter.rs"]
mod filter;

pub(crate) fn confine(readable: &[OwnedFd]) -> Result<(), SelfConfineError> {
    // Don't let a signal handler create a thread between the count and Landlock.
    // A thread already present at the count is a refusal, even if it would soon exit.
    let mut all = std::mem::MaybeUninit::uninit();
    let mut previous = std::mem::MaybeUninit::uninit();
    // SAFETY: both sets point to valid storage, and the set is used only if initialized.
    let result = unsafe {
        if libc::sigfillset(all.as_mut_ptr()) != 0 {
            return Err(setup("make a signal mask", io::Error::last_os_error()));
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, all.as_ptr(), previous.as_mut_ptr())
    };
    if result != 0 {
        return Err(setup(
            "block signals during confinement",
            io::Error::from_raw_os_error(result),
        ));
    }
    let result = install(readable);
    // SAFETY: pthread_sigmask initialized previous when it returned zero.
    let restored = unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, previous.as_ptr(), std::ptr::null_mut())
    };
    result?;
    if restored != 0 {
        return Err(setup(
            "restore the signal mask",
            io::Error::from_raw_os_error(restored),
        ));
    }
    Ok(())
}

fn install(readable: &[OwnedFd]) -> Result<(), SelfConfineError> {
    let pid = std::process::id();
    if status_threads(pid).map_err(|error| setup("count Linux threads", error))? != 1 {
        return Err(SelfConfineError::MoreThanOneThread);
    }

    // A legacy executable's personality can make PROT_READ imply PROT_EXEC,
    // which would invalidate a filter that only rejects PROT_EXEC explicitly.
    // SAFETY: the query argument reads the personality without changing it.
    let personality = unsafe { libc::syscall(libc::SYS_personality, u32::MAX as libc::c_ulong) };
    if personality < 0 {
        return Err(setup(
            "read the Linux process personality",
            io::Error::last_os_error(),
        ));
    }
    const READ_IMPLIES_EXEC: libc::c_long = 0x0040_0000;
    if personality & READ_IMPLIES_EXEC != 0 {
        return Err(setup(
            "prevent newly executable mappings",
            "the Linux process personality makes readable mappings executable",
        ));
    }

    system_calls::set_no_new_privs().map_err(|error| setup("set no_new_privs", error))?;
    landlock_backend::confine_to_readable_directories(readable)
        .map_err(|error| setup("apply Landlock", error))?;
    system_calls::install(filter::allow_open_files(pid, !readable.is_empty()))
        .map_err(|error| setup("install the seccomp allow list", error))
}

fn status_threads(pid: u32) -> io::Result<u32> {
    let mut file = std::fs::File::open("/proc/self/status")?;
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fstatfs writes fs on success and the file is alive for the call.
    if unsafe { libc::fstatfs(file.as_raw_fd(), fs.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidData, reason);
    // The statfs field is signed with glibc and unsigned with musl.
    if i128::from(unsafe { fs.assume_init() }.f_type) != i128::from(libc::PROC_SUPER_MAGIC) {
        return Err(invalid("/proc/self/status is not on procfs"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let status = String::from_utf8_lossy(&bytes);
    let number = |name| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .trim()
            .parse::<u32>()
            .ok()
    };
    // NStgid's rightmost value is the PID in the innermost namespace, even
    // when the procfs mount was made from an ancestor namespace.
    let owner = status
        .lines()
        .find_map(|line| line.strip_prefix("NStgid:"))
        .and_then(|value| value.split_ascii_whitespace().last())
        .and_then(|value| value.parse::<u32>().ok());
    if owner != Some(pid) {
        return Err(invalid("/proc/self/status does not describe this process"));
    }
    number("Threads:")
        .filter(|count| *count > 0)
        .ok_or_else(|| invalid("the kernel did not report a thread count"))
}

fn setup(operation: &'static str, detail: impl std::fmt::Display) -> SelfConfineError {
    SelfConfineError::SetupFailed(operation, detail.to_string())
}
