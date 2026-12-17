use std::io;
use std::os::fd::RawFd;
use std::process::Output;

const PREFIX: &str = "target descriptors: ";

pub fn report_open_fds() {
    // Shell redirections can save a descriptor in the slot being probed. Check
    // the table directly without opening any descriptor or relaxing policy.
    // SAFETY: getdtablesize takes no arguments and only reads the process's
    // descriptor limit.
    let limit = unsafe { libc::getdtablesize() };
    assert!(limit > 2);
    let open: Vec<_> = (0..limit)
        .filter(|&fd| {
            // SAFETY: F_GETFD only reads the descriptor flags; for a closed
            // slot it fails with EBADF and has no effect.
            if unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0 {
                return true;
            }
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
            false
        })
        .collect();
    eprintln!("{PREFIX}{open:?}");
}

pub fn assert_open_fds(output: &Output, kept: &[RawFd]) {
    let mut expected = vec![0, 1, 2];
    expected.extend_from_slice(kept);
    expected.sort_unstable();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reported: Vec<_> = stderr
        .lines()
        .filter_map(|line| line.strip_prefix(PREFIX))
        .collect();
    assert_eq!(reported, [format!("{expected:?}")], "{output:?}");
}
