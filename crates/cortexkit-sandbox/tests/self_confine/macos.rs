use super::{denied, SelfConfineError, UnixStream};
use cortexkit_sandbox::confine_self_to_open_files;

#[path = "macos_dns.rs"]
mod dns;
#[path = "macos_network.rs"]
mod network;
pub(super) use dns::dns_control;
pub(super) use network::{
    check_network, kernel_control, network_control, network_denied, unix_socket,
};

pub(super) const CASES: &[super::Case] = &[
    (
        "self_confine_macos_refuses_inherited_socket",
        inherited_socket,
    ),
    ("self_confine_macos_second_application", second_application),
    ("self_confine_macos_existing_thread", existing_thread),
    ("self_confine_macos_kqueue", kqueue),
    ("self_confine_macos_dns", dns::check_dns),
    (
        "self_confine_macos_socket_controls",
        network::check_socket_controls,
    ),
];

pub(super) fn entropy(bytes: &mut [u8]) {
    assert_eq!(
        unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) },
        0
    );
}

pub(super) unsafe fn extra_path_checks(_: i32, _: *const libc::c_char, _: *mut libc::stat) {}

pub(super) fn other_process_checks(pid: libc::pid_t) {
    // SAFETY: pid is the test's own child, and the proc info call has a buffer
    // large enough for the returned struct if the policy were not enforced.
    unsafe {
        denied(
            "ptrace",
            libc::ptrace(libc::PT_ATTACH, pid, std::ptr::null_mut(), 0) as _,
            libc::EPERM,
        );
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let result = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            std::mem::size_of_val(&info) as _,
        );
        let error = std::io::Error::last_os_error();
        assert_eq!(result, 0, "proc_pidinfo unexpectedly returned {result}");
        assert_eq!(
            error.raw_os_error(),
            Some(libc::EPERM),
            "proc_pidinfo: {error}"
        );

        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut args = [0u8; 4096];
        let mut size = args.len();
        denied(
            "sysctl KERN_PROCARGS2",
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as _,
                args.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            ) as _,
            libc::EPERM,
        );

        let (socket, _peer) = UnixStream::pair().unwrap();
        use std::os::fd::AsRawFd;
        denied(
            "fcntl F_SETOWN",
            libc::fcntl(socket.as_raw_fd(), libc::F_SETOWN, pid) as _,
            libc::EPERM,
        );
    }
}

fn kqueue() {
    let pid: libc::pid_t = std::env::var("SELF_CONFINE_VICTIM")
        .unwrap()
        .parse()
        .unwrap();
    confine_self_to_open_files().unwrap();
    // SAFETY: the target is the runner's helper child. Registration doesn't
    // change the target, and the syscall takes no output buffer in this call.
    unsafe {
        let queue = libc::kqueue();
        if queue < 0 {
            denied("kqueue", queue as _, libc::EPERM);
        } else {
            let event = libc::kevent {
                ident: pid as _,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD,
                fflags: libc::NOTE_EXIT | libc::NOTE_EXITSTATUS,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            denied(
                "kevent NOTE_EXITSTATUS for another process",
                libc::kevent(queue, &event, 1, std::ptr::null_mut(), 0, std::ptr::null()) as _,
                libc::EACCES,
            );
            libc::close(queue);
        }
    }
}

fn inherited_socket() {
    let (_a, _b) = UnixStream::pair().unwrap();
    assert!(matches!(
        confine_self_to_open_files(),
        Err(SelfConfineError::InheritedSocket)
    ));
}

fn second_application() {
    confine_self_to_open_files().unwrap();
    assert!(confine_self_to_open_files().is_err());
}

fn existing_thread() {
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = scope.spawn(move || {
            rx.recv().unwrap();
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
            denied(
                "open from a previously started thread",
                fd as _,
                libc::EPERM,
            );
        });
        confine_self_to_open_files().unwrap();
        tx.send(()).unwrap();
        thread.join().unwrap();
    });
}
