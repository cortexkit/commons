//! What the service learns about the program behind a call.

use super::kernel;
use std::ffi::OsStr;
use std::io;
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// The process that this thread belongs to. Needs to read `/proc`.
pub(super) fn of_thread(thread: libc::pid_t) -> io::Result<libc::pid_t> {
    std::fs::read_to_string(format!("/proc/{thread}/status"))?
        .lines()
        .find_map(|line| line.strip_prefix("Tgid:")?.trim().parse().ok())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// A copy of the thread's descriptor. Linux has descriptors for single threads
/// since 6.9. Before, only the first thread's number leads to the process, and for
/// another one `/proc` has to say which process that is.
pub(super) fn copy_descriptor(thread: libc::pid_t, number: RawFd) -> io::Result<OwnedFd> {
    let owner = kernel::open_thread(thread)
        .or_else(|_| kernel::open_process(thread))
        .or_else(|_| kernel::open_process(of_thread(thread)?))?;
    kernel::copy_descriptor(&owner, number)
}

/// Whether [`copy_descriptor`] can work for every thread, and with `announced`
/// also what an announced connection needs. Landlock can deny a profile the
/// whole of `/proc`. The answer holds only in a process that was started after
/// the rules were made: they can name the folder of the one that applied them.
pub(super) fn can_be_looked_up(announced: bool) -> Result<(), String> {
    // SAFETY: getpid has no preconditions and can't fail.
    let own = unsafe { libc::getpid() };
    if !announced && kernel::open_thread(own).is_ok() {
        return Ok(());
    }
    of_thread(own).map(drop).map_err(|error| {
        let what = if announced {
            "announced_sockets needs"
        } else {
            "before Linux 6.9, local_sockets needs"
        };
        format!("{what} a profile that allows reading /proc: {error}")
    })
}

/// Whether the thread's descriptor closes when the program starts another one.
/// A copy of the descriptor doesn't say, so this also needs to read `/proc`.
pub(super) fn closes_on_exec(thread: libc::pid_t, number: RawFd) -> io::Result<bool> {
    std::fs::read_to_string(format!("/proc/{thread}/fdinfo/{number}"))?
        .lines()
        .find_map(|line| i32::from_str_radix(line.strip_prefix("flags:")?.trim(), 8).ok())
        .map(|flags| flags & libc::O_CLOEXEC != 0)
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// The path of an address as this process has to open it: a relative one starts
/// at the thread's working folder, and `/proc/self` means the thread.
pub(super) fn path_for(thread: libc::pid_t, text: &[u8]) -> PathBuf {
    let own = [&b"/proc/self/"[..], b"/proc/thread-self/"];
    if let Some(rest) = own.iter().find_map(|prefix| text.strip_prefix(*prefix)) {
        return join(format!("/proc/{thread}/"), rest);
    }
    if text.starts_with(b"/") {
        return join(String::new(), text);
    }
    join(format!("/proc/{thread}/cwd/"), text)
}

fn join(start: String, rest: &[u8]) -> PathBuf {
    // Not `Path::join`, which would let a second slash start anew.
    let mut path = start.into_bytes();
    path.extend_from_slice(rest);
    OsStr::from_bytes(&path).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn a_later_thread_leads_to_its_process_and_its_descriptors() {
        let file = tempfile::tempfile().unwrap();
        let number = file.as_raw_fd();
        // SAFETY: gettid has no preconditions and can't fail.
        let own = || unsafe { libc::gettid() };
        let (told, thread) = std::sync::mpsc::channel();
        let (_running, wait) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            told.send(own()).unwrap();
            let _ = wait.recv();
        });
        let thread = thread.recv().unwrap();
        let process = std::process::id() as libc::pid_t;
        assert_ne!(thread, process);
        assert_eq!(of_thread(thread).unwrap(), process);
        // The way of a kernel without descriptors for threads.
        assert!(kernel::open_process(thread).is_err());
        let older = kernel::open_process(of_thread(thread).unwrap()).unwrap();
        for copy in [
            kernel::copy_descriptor(&older, number).unwrap(),
            copy_descriptor(thread, number).unwrap(),
        ] {
            assert_ne!(copy.as_raw_fd(), number);
            let links = [number, copy.as_raw_fd()]
                .map(|number| std::fs::read_link(format!("/proc/self/fd/{number}")).unwrap());
            assert_eq!(links[0], links[1]);
        }
        assert!(closes_on_exec(thread, number).unwrap());
        super::super::super::fds::set_cloexec(number, false).unwrap();
        assert!(!closes_on_exec(thread, number).unwrap());
        assert!(of_thread(libc::pid_t::MAX).is_err());
    }

    #[test]
    fn a_path_is_read_as_the_calling_thread_means_it() {
        for (text, path) in [
            ("/a//b", "/a//b"),
            ("a/../b", "/proc/7/cwd/a/../b"),
            ("./a", "/proc/7/cwd/./a"),
            ("/proc/self/fd/3/a", "/proc/7/fd/3/a"),
            ("/proc/self//a", "/proc/7//a"),
            ("/proc/thread-self/cwd/a", "/proc/7/cwd/a"),
            ("/proc/selfish/a", "/proc/selfish/a"),
        ] {
            assert_eq!(path_for(7, text.as_bytes()), PathBuf::from(path), "{text}");
        }
    }
}
