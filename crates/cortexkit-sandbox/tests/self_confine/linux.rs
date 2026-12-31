use super::{denied, io, AsRawFd, Read, SelfConfineError, UnixStream, Write};
use cortexkit_sandbox::confine_self_to_open_files;
use std::os::fd::{FromRawFd, OwnedFd};

pub(super) const CASES: &[super::Case] = &[
    ("self_confine_linux_second_thread", second_thread),
    ("self_confine_linux_executable_memory", executable_memory),
    (
        "self_confine_linux_descriptor_transfer",
        descriptor_transfer,
    ),
    ("self_confine_linux_limits", limits),
    (
        "self_confine_linux_namespace_and_kernel_services",
        namespace_and_kernel_services,
    ),
];

pub(super) fn entropy(bytes: &mut [u8]) {
    let count =
        unsafe { libc::syscall(libc::SYS_getrandom, bytes.as_mut_ptr(), bytes.len(), 0u32) };
    assert_eq!(count as usize, bytes.len());
}

pub(super) fn unconnected_socket() -> OwnedFd {
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    assert!(fd >= 0, "{}", io::Error::last_os_error());
    // SAFETY: socket returned a new and valid descriptor owned by this test.
    unsafe { OwnedFd::from_raw_fd(fd) }
}

pub(super) unsafe fn extra_path_checks(fd: i32, path: *const libc::c_char, stat: *mut libc::stat) {
    // SAFETY: the caller passes the same valid paths/buffers used for libc's wrappers.
    unsafe {
        denied(
            "newfstatat AT_EMPTY_PATH with a path",
            libc::syscall(
                libc::SYS_newfstatat,
                fd,
                c"existing".as_ptr(),
                stat,
                libc::AT_EMPTY_PATH,
            ),
            libc::EPERM,
        );
        let how = [libc::O_RDONLY as u64, 0, 0];
        denied(
            "openat2",
            libc::syscall(
                libc::SYS_openat2,
                fd,
                path,
                how.as_ptr(),
                std::mem::size_of_val(&how),
            ),
            libc::EPERM,
        );
    }
}

pub(super) fn other_process_checks(pid: libc::pid_t) {
    // SAFETY: pid belongs to the test's own child. The empty vectors are
    // valid for a zero-length read; PTRACE_SEIZE does not stop the child.
    unsafe {
        denied(
            "ptrace",
            libc::syscall(libc::SYS_ptrace, libc::PTRACE_SEIZE, pid, 0usize, 0usize),
            libc::EPERM,
        );
        denied(
            "process_vm_readv",
            libc::syscall(
                libc::SYS_process_vm_readv,
                pid,
                0usize,
                0usize,
                0usize,
                0usize,
                0usize,
            ),
            libc::EPERM,
        );
        denied(
            "tgkill other process",
            libc::syscall(libc::SYS_tgkill, pid, pid, libc::SIGCONT),
            libc::EPERM,
        );
        let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
        // Linux encodes a process scheduler clock as the complemented PID
        // followed by the three-bit clock selector.
        let clock = ((!pid) << 3) | 2;
        denied(
            "other process CPU clock",
            libc::syscall(libc::SYS_clock_gettime, clock, time.as_mut_ptr()),
            libc::EPERM,
        );
        // Musl's raise uses tkill, which cannot verify the thread group. Use
        // tgkill explicitly to test the confined process's own signal scope.
        assert_eq!(
            libc::syscall(
                libc::SYS_tgkill,
                libc::getpid(),
                libc::syscall(libc::SYS_gettid),
                libc::SIGCONT
            ),
            0
        );
    }
}

fn second_thread() {
    std::thread::scope(|scope| {
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let thread = scope.spawn(move || receiver.recv().unwrap());
        assert!(matches!(
            confine_self_to_open_files(),
            Err(SelfConfineError::MoreThanOneThread)
        ));
        sender.send(()).unwrap();
        thread.join().unwrap();
    });
}

fn executable_memory() {
    confine_self_to_open_files().unwrap();
    // SAFETY: the test only operates on mappings that it allocates.
    unsafe {
        let p = libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        assert_ne!(p, libc::MAP_FAILED);
        denied(
            "mprotect executable",
            libc::mprotect(p, 4096, libc::PROT_READ | libc::PROT_EXEC) as _,
            libc::EPERM,
        );
        denied(
            "mmap executable",
            // Musl's mmap wrapper can turn EPERM into ENOMEM. Check what the
            // kernel returns before the C library translates it.
            libc::syscall(
                libc::SYS_mmap,
                0usize,
                4096usize,
                libc::PROT_READ | libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1i32,
                0usize,
            ),
            libc::EPERM,
        );
        assert_eq!(libc::munmap(p, 4096), 0);
    }
}

fn descriptor_transfer() {
    let (a, mut b) = UnixStream::pair().unwrap();
    let file = tempfile::tempfile().unwrap();
    let mut payload = [42u8];
    let mut iov = libc::iovec {
        iov_base: payload.as_mut_ptr().cast(),
        iov_len: payload.len(),
    };
    let mut control = [0usize; 8];
    // SAFETY: the iovec and control buffer live until the send and receive
    // finish, and the control buffer is aligned and larger than the cmsg.
    unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut iov;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(4) as _;
        let cmsg = libc::CMSG_FIRSTHDR(&message);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(4) as _;
        libc::CMSG_DATA(cmsg)
            .cast::<i32>()
            .write_unaligned(file.as_raw_fd());
        assert_eq!(libc::sendmsg(a.as_raw_fd(), &message, 0), 1);
        confine_self_to_open_files().unwrap();
        denied(
            "recvmsg SCM_RIGHTS",
            libc::recvmsg(b.as_raw_fd(), &mut message, 0) as _,
            libc::EPERM,
        );
    }
    let mut actual = [0u8];
    b.read_exact(&mut actual).unwrap();
    assert_eq!(actual, payload);
    (&a).write_all(&payload).unwrap();
    b.read_exact(&mut actual).unwrap();
    assert_eq!(actual, payload);
}

fn limits() {
    let mut original = std::mem::MaybeUninit::uninit();
    // SAFETY: all getrlimit outputs point to valid storage, and the requested
    // change before confinement only lowers this child's soft limit by one.
    unsafe {
        assert_eq!(
            libc::getrlimit(libc::RLIMIT_NOFILE, original.as_mut_ptr()),
            0
        );
        let original = original.assume_init();
        let lower = libc::rlimit {
            rlim_cur: original.rlim_cur - 1,
            rlim_max: original.rlim_max,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &lower), 0);
        confine_self_to_open_files().unwrap();
        let mut after = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, after.as_mut_ptr()), 0);
        assert_eq!(after.assume_init().rlim_cur, lower.rlim_cur);
        denied(
            "setrlimit",
            libc::setrlimit(libc::RLIMIT_NOFILE, &original) as _,
            libc::EPERM,
        );
        denied(
            "prlimit64 write",
            libc::syscall(
                libc::SYS_prlimit64,
                0i32,
                libc::RLIMIT_NOFILE,
                &original,
                0usize,
            ),
            libc::EPERM,
        );
    }
}

fn namespace_and_kernel_services() {
    let mut pair = [-1; 2];
    confine_self_to_open_files().unwrap();
    // The filter must refuse each call before the kernel reads any arguments.
    unsafe {
        denied(
            "socketpair",
            libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()) as _,
            libc::EPERM,
        );
        denied(
            "clone namespace",
            libc::syscall(
                libc::SYS_clone,
                libc::CLONE_NEWUSER | libc::SIGCHLD,
                0usize,
                0usize,
                0usize,
                0usize,
            ),
            libc::EPERM,
        );
        denied(
            "clone3 fallback",
            libc::syscall(libc::SYS_clone3, 0usize, 0usize),
            libc::ENOSYS,
        );
        denied(
            "unshare",
            libc::unshare(libc::CLONE_NEWNS) as _,
            libc::EPERM,
        );
        denied("setns", libc::setns(-1, 0) as _, libc::EPERM);
        for (name, call) in [
            ("io_uring_setup", libc::SYS_io_uring_setup),
            ("io_uring_enter", libc::SYS_io_uring_enter),
            ("io_uring_register", libc::SYS_io_uring_register),
            ("bpf", libc::SYS_bpf),
            ("perf_event_open", libc::SYS_perf_event_open),
            ("keyctl", libc::SYS_keyctl),
            ("add_key", libc::SYS_add_key),
            ("request_key", libc::SYS_request_key),
        ] {
            denied(
                name,
                libc::syscall(call, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize),
                libc::EPERM,
            );
        }
    }
}
