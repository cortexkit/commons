//! Descriptor sweep before the single-threaded launcher applies its backend.
//! Only stdio, the launcher's channels, and explicitly kept fds survive.

use std::io;
use std::os::fd::RawFd;

pub(super) fn set_cloexec(fd: RawFd, enabled: bool) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let updated = if enabled {
        flags | libc::FD_CLOEXEC
    } else {
        flags & !libc::FD_CLOEXEC
    };
    if updated != flags && unsafe { libc::fcntl(fd, libc::F_SETFD, updated) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn inherit_on_exec(keep_fds: &[RawFd]) -> io::Result<()> {
    for &fd in keep_fds {
        set_cloexec(fd, false)?;
    }
    Ok(())
}

pub(super) fn close_inherited(
    profile: Option<RawFd>,
    failure: Option<RawFd>,
    keep_fds: &[RawFd],
    caller_fds: &[RawFd],
) -> io::Result<()> {
    let mut keep: Vec<_> = profile.into_iter().chain(failure).collect();
    keep.extend_from_slice(keep_fds);
    keep.extend_from_slice(caller_fds);
    keep.sort_unstable();
    keep.dedup();
    #[cfg(target_os = "linux")]
    {
        let close = |start: u32, end: u32| {
            if start <= end
                && unsafe { libc::syscall(libc::SYS_close_range, start, end, 0_u32) } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        };
        let mut next = 3_u32;
        for fd in keep.into_iter().map(|fd| fd as u32) {
            close(next, fd - 1)?;
            next = fd + 1;
        }
        close(next, u32::MAX)?;
    }
    #[cfg(not(target_os = "linux"))]
    {
        // The launcher is single-threaded here. Collect before closing so the
        // directory reader's own descriptor is not invalidated during iteration.
        let descriptors: Vec<i32> = std::fs::read_dir("/dev/fd")?
            .map(|item| item.map(|item| item.file_name().to_string_lossy().parse::<i32>().ok()))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .filter(|fd| *fd >= 3 && keep.binary_search(fd).is_err())
            .collect();
        for fd in descriptors {
            if unsafe { libc::close(fd) } != 0
                && std::io::Error::last_os_error().raw_os_error() != Some(libc::EBADF)
            {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::fd::IntoRawFd;
    #[test]
    #[ignore]
    fn descriptor_sweep_child() {
        if std::env::var_os("CK_DESCRIPTOR_SWEEP_CHILD").is_none() {
            return;
        }
        let fd = std::fs::File::open("/dev/null").unwrap().into_raw_fd();
        let kept = [3, 4, 7, 9];
        for target in kept.into_iter().chain([10]) {
            assert!(unsafe { libc::dup2(fd, target) } >= 0);
        }
        if !kept.contains(&fd) && fd != 10 {
            unsafe {
                libc::close(fd);
            }
        }
        super::close_inherited(Some(3), Some(4), &[7], &[9]).unwrap();
        let closed = unsafe { libc::fcntl(10, libc::F_GETFD) } < 0;
        let markers = kept
            .into_iter()
            .all(|fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0);
        std::process::exit(if closed && markers { 0 } else { 42 });
    }
    #[test]
    fn descriptor_sweep_preserves_only_selected_fds() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "launch::fds::tests::descriptor_sweep_child",
                "--ignored",
                "--nocapture",
            ])
            .env("CK_DESCRIPTOR_SWEEP_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "descriptor 10 must close while 3/4/7/9 survive: {} {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
