use crate::launch::system_calls::{argument, jump, statement, ARCH, NATIVE_ARCH, NR};
use libc::{c_long, sock_filter};

const LOAD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
const RETURN: u32 = libc::BPF_RET | libc::BPF_K;
const EQUAL: u32 = libc::BPF_JEQ;
const AND: u32 = libc::BPF_ALU | libc::BPF_AND | libc::BPF_K;
const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
const REFUSE: u32 = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;

pub(super) fn allow_open_files(pid: u32, readable: bool) -> Vec<sock_filter> {
    let mut filter = vec![
        statement(LOAD, ARCH),
        jump(EQUAL, NATIVE_ARCH, 1, 0),
        statement(RETURN, libc::SECCOMP_RET_KILL_PROCESS),
        statement(LOAD, NR),
    ];

    for call in [
        // All of these operate on existing descriptors. In particular, neither
        // recvmsg nor recvmmsg is here: seccomp cannot inspect the msghdr for
        // SCM_RIGHTS, and receiving a descriptor would create a new capability.
        libc::SYS_read,
        libc::SYS_readv,
        libc::SYS_pread64,
        libc::SYS_preadv,
        libc::SYS_write,
        libc::SYS_writev,
        libc::SYS_pwrite64,
        libc::SYS_pwritev,
        libc::SYS_lseek,
        libc::SYS_close,
        libc::SYS_fstat,
        // recvfrom has no ancillary-data buffer and cannot receive descriptors.
        libc::SYS_recvfrom,
        // No pkey_mprotect, shmat or mremap: the thread must not be able to add
        // executable pages by a route other than mmap or mprotect either.
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_madvise,
        libc::SYS_nanosleep,
        libc::SYS_gettimeofday,
        libc::SYS_getrandom,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_getuid,
        libc::SYS_geteuid,
        libc::SYS_getgid,
        libc::SYS_getegid,
        libc::SYS_getrlimit,
        libc::SYS_set_tid_address,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        libc::SYS_futex,
        libc::SYS_sched_yield,
        libc::SYS_restart_syscall,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ] {
        clause(&mut filter, call, &[statement(RETURN, ALLOW)]);
    }
    // Glibc tries clone3 first and retries with clone only on ENOSYS. clone3's
    // flags live behind a pointer so seccomp can't tell thread creation from fork.
    clause(
        &mut filter,
        libc::SYS_clone3,
        &[statement(
            RETURN,
            libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32,
        )],
    );

    // Do not allow arbitrary fcntl commands: F_SETOWN can direct signals to
    // other processes, and F_DUPFD can make new descriptor numbers.
    clause(
        &mut filter,
        libc::SYS_fcntl,
        &[
            statement(LOAD, argument(1)),
            jump(EQUAL, libc::F_GETFL as u32, 1, 0),
            jump(EQUAL, libc::F_GETFD as u32, 0, 1),
            statement(RETURN, ALLOW),
            statement(RETURN, REFUSE),
        ],
    );
    if readable {
        // Landlock checks the resolved path. The filter additionally blocks
        // writable opens, including O_PATH (which Landlock does not check).
        let flags = (libc::O_CLOEXEC
            | libc::O_DIRECTORY
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | libc::O_NOCTTY
            | libc::O_LARGEFILE) as u32;
        let open = |argument_index| {
            [
                statement(LOAD, argument(argument_index)),
                statement(AND, !flags),
                jump(EQUAL, 0, 0, 1),
                statement(RETURN, ALLOW),
                statement(RETURN, REFUSE),
            ]
        };
        #[cfg(target_arch = "x86_64")]
        clause(&mut filter, libc::SYS_open, &open(1));
        clause(&mut filter, libc::SYS_openat, &open(2));
        clause(
            &mut filter,
            libc::SYS_getdents64,
            &[statement(RETURN, ALLOW)],
        );
        // dlopen uses file-backed executable mappings. Keep the existing ban
        // on executable anonymous memory, on W+X, and on adding execute later.
        clause(
            &mut filter,
            libc::SYS_mmap,
            &[
                statement(LOAD, argument(2)),
                statement(AND, libc::PROT_EXEC as u32),
                jump(EQUAL, 0, 6, 0),
                statement(LOAD, argument(2)),
                statement(AND, libc::PROT_WRITE as u32),
                jump(EQUAL, 0, 0, 4),
                statement(LOAD, argument(3)),
                statement(AND, libc::MAP_ANONYMOUS as u32),
                jump(EQUAL, 0, 0, 1),
                statement(RETURN, ALLOW),
                statement(RETURN, REFUSE),
            ],
        );
    }
    for call in [libc::SYS_mmap, libc::SYS_mprotect] {
        if readable && call == libc::SYS_mmap {
            continue;
        }
        clause(
            &mut filter,
            call,
            &[
                statement(LOAD, argument(2)),
                statement(AND, libc::PROT_EXEC as u32),
                jump(EQUAL, 0, 0, 1),
                statement(RETURN, ALLOW),
                statement(RETURN, REFUSE),
            ],
        );
    }

    // Negative clock IDs can encode another process or thread. The standard
    // clocks (including this process's or thread's CPU clock) are nonnegative.
    for call in [
        libc::SYS_clock_gettime,
        libc::SYS_clock_getres,
        libc::SYS_clock_nanosleep,
    ] {
        clause(
            &mut filter,
            call,
            &[
                statement(LOAD, argument(0)),
                statement(AND, 1 << 31),
                jump(EQUAL, 0, 0, 1),
                statement(RETURN, ALLOW),
                statement(RETURN, REFUSE),
            ],
        );
    }

    // Rust writes to connected sockets with send(..., MSG_NOSIGNAL), which
    // Linux implements as sendto with a null destination. A destination would
    // let an inherited datagram socket send to a new peer.
    clause(
        &mut filter,
        libc::SYS_sendto,
        &[
            statement(LOAD, argument(4)),
            jump(EQUAL, 0, 0, 5),
            statement(LOAD, argument(4) + 4),
            jump(EQUAL, 0, 0, 3),
            statement(LOAD, argument(5)),
            jump(EQUAL, 0, 0, 1),
            statement(RETURN, ALLOW),
            statement(RETURN, REFUSE),
        ],
    );

    // Rust and the C library may raise a signal on their own thread. The
    // kernel checks that tgkill's target tid is a member of this process.
    check_int(&mut filter, libc::SYS_tgkill, pid);
    check_int(&mut filter, libc::SYS_sched_getaffinity, 0);

    // Glibc can implement getrlimit using prlimit64. A non-null new-limit
    // pointer would change a limit rather than just read it.
    clause(
        &mut filter,
        libc::SYS_prlimit64,
        &[
            statement(LOAD, argument(0)),
            jump(EQUAL, 0, 1, 0),
            jump(EQUAL, pid, 0, 5),
            statement(LOAD, argument(2)),
            jump(EQUAL, 0, 0, 3),
            statement(LOAD, argument(2) + 4),
            jump(EQUAL, 0, 0, 1),
            statement(RETURN, ALLOW),
            statement(RETURN, REFUSE),
        ],
    );

    const REQUIRED: u32 = (libc::CLONE_THREAD | libc::CLONE_VM | libc::CLONE_SIGHAND) as u32;
    const THREAD_FLAGS: u32 = REQUIRED
        | (libc::CLONE_FS
            | libc::CLONE_FILES
            | libc::CLONE_SYSVSEM
            | libc::CLONE_SETTLS
            | libc::CLONE_PARENT_SETTID
            | libc::CLONE_CHILD_CLEARTID
            | libc::CLONE_CHILD_SETTID
            | libc::CLONE_DETACHED) as u32;
    clause(
        &mut filter,
        libc::SYS_clone,
        &[
            statement(LOAD, argument(0) + 4),
            jump(EQUAL, 0, 0, 7),
            statement(LOAD, argument(0)),
            statement(AND, !THREAD_FLAGS),
            jump(EQUAL, 0, 0, 4),
            statement(LOAD, argument(0)),
            statement(AND, REQUIRED),
            jump(EQUAL, REQUIRED, 0, 1),
            statement(RETURN, ALLOW),
            statement(RETURN, REFUSE),
        ],
    );

    // Future calls and calls from the x32 (32-bit pointer) ABI on x86-64 aren't
    // in the allow list, so the kernel refuses them without using their arguments.
    filter.push(statement(RETURN, REFUSE));
    filter
}

fn check_int(filter: &mut Vec<sock_filter>, call: c_long, expected: u32) {
    clause(
        filter,
        call,
        &[
            statement(LOAD, argument(0)),
            jump(EQUAL, expected, 0, 1),
            statement(RETURN, ALLOW),
            statement(RETURN, REFUSE),
        ],
    );
}

// Every matching clause returns, so on a mismatch the filter's current value
// still holds the syscall number for the next clause.
fn clause(filter: &mut Vec<sock_filter>, call: c_long, body: &[sock_filter]) {
    filter.push(jump(
        EQUAL,
        call as u32,
        0,
        u8::try_from(body.len()).expect("short filter clause"),
    ));
    filter.extend_from_slice(body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::system_calls::tests::{answer, answer_wide};

    #[test]
    fn confined_helper_readable_linux_filters_files_and_mappings() {
        let filter = allow_open_files(100, true);
        for (call, expected) in [
            (libc::SYS_getdents64, ALLOW),
            (libc::SYS_openat2, REFUSE),
            (libc::SYS_newfstatat, REFUSE),
            (libc::SYS_statx, REFUSE),
            (libc::SYS_execve, REFUSE),
            (libc::SYS_execveat, REFUSE),
            (libc::SYS_socket, REFUSE),
            (libc::SYS_unlinkat, REFUSE),
            (libc::SYS_renameat2, REFUSE),
        ] {
            assert_eq!(
                answer(&filter, NATIVE_ARCH, call as u32, [0; 6]),
                expected,
                "syscall {call}"
            );
        }
        for (flags, expected) in [
            (libc::O_RDONLY | libc::O_CLOEXEC, ALLOW),
            (libc::O_PATH, REFUSE),
            (libc::O_CREAT, REFUSE),
            (libc::O_RDWR, REFUSE),
            (libc::O_TRUNC, REFUSE),
        ] {
            let args = [0, 0, flags as u32, 0, 0, 0];
            assert_eq!(
                answer(&filter, NATIVE_ARCH, libc::SYS_openat as u32, args),
                expected,
                "open flags {flags:#x}"
            );
        }
        for (protection, flags, expected) in [
            (libc::PROT_READ | libc::PROT_EXEC, libc::MAP_PRIVATE, ALLOW),
            (
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                ALLOW,
            ),
            (
                libc::PROT_EXEC,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                REFUSE,
            ),
            (
                libc::PROT_WRITE | libc::PROT_EXEC,
                libc::MAP_PRIVATE,
                REFUSE,
            ),
        ] {
            let args = [0, 0, protection as u32, flags as u32, 0, 0];
            assert_eq!(
                answer(&filter, NATIVE_ARCH, libc::SYS_mmap as u32, args),
                expected,
                "mapping protection {protection:#x}, flags {flags:#x}"
            );
        }
        let args = [0, 0, libc::PROT_EXEC as u32, 0, 0, 0];
        assert_eq!(
            answer(&filter, NATIVE_ARCH, libc::SYS_mprotect as u32, args),
            REFUSE
        );
    }

    #[test]
    fn self_confine_linux_filter_denies_unlisted_calls() {
        // A surrounding sandbox, kernel permissions or Landlock can also
        // deny these calls in the child tests. Check the filter independently
        // so those denials can't mask an accidental grant in the allow list.
        let filter = allow_open_files(100, false);
        for (name, call) in [
            ("openat", libc::SYS_openat),
            ("openat2", libc::SYS_openat2),
            ("unlinkat", libc::SYS_unlinkat),
            ("renameat2", libc::SYS_renameat2),
            ("newfstatat", libc::SYS_newfstatat),
            ("statx", libc::SYS_statx),
            ("socket", libc::SYS_socket),
            ("socketpair", libc::SYS_socketpair),
            ("connect", libc::SYS_connect),
            ("bind", libc::SYS_bind),
            ("accept4", libc::SYS_accept4),
            ("recvmsg", libc::SYS_recvmsg),
            ("recvmmsg", libc::SYS_recvmmsg),
            ("execve", libc::SYS_execve),
            ("execveat", libc::SYS_execveat),
            ("kill", libc::SYS_kill),
            ("tkill", libc::SYS_tkill),
            ("ptrace", libc::SYS_ptrace),
            ("process_vm_readv", libc::SYS_process_vm_readv),
            ("setrlimit", libc::SYS_setrlimit),
            ("io_uring_setup", libc::SYS_io_uring_setup),
            ("io_uring_enter", libc::SYS_io_uring_enter),
            ("io_uring_register", libc::SYS_io_uring_register),
            ("bpf", libc::SYS_bpf),
            ("perf_event_open", libc::SYS_perf_event_open),
            ("add_key", libc::SYS_add_key),
            ("request_key", libc::SYS_request_key),
            ("keyctl", libc::SYS_keyctl),
            ("unshare", libc::SYS_unshare),
            ("setns", libc::SYS_setns),
            ("unknown", 8191),
        ] {
            assert_eq!(
                answer(&filter, NATIVE_ARCH, call as u32, [0; 6]),
                REFUSE,
                "{name}"
            );
        }
        assert_eq!(
            answer(&filter, NATIVE_ARCH ^ 1, libc::SYS_read as u32, [0; 6]),
            libc::SECCOMP_RET_KILL_PROCESS
        );
        assert_eq!(
            answer(
                &filter,
                NATIVE_ARCH,
                libc::SYS_read as u32 | 0x4000_0000,
                [0; 6]
            ),
            REFUSE
        );
    }

    #[test]
    fn self_confine_linux_filter_checks_arguments() {
        let filter = allow_open_files(100, false);
        let flags = (libc::CLONE_THREAD | libc::CLONE_VM | libc::CLONE_SIGHAND) as u32;
        for (name, call, args, expected) in [
            (
                "clone namespace",
                libc::SYS_clone,
                [flags | libc::CLONE_NEWUSER as u32, 0, 0, 0, 0, 0],
                REFUSE,
            ),
            (
                "clone process",
                libc::SYS_clone,
                [libc::SIGCHLD as u32, 0, 0, 0, 0, 0],
                REFUSE,
            ),
            (
                "clone thread",
                libc::SYS_clone,
                [flags, 0, 0, 0, 0, 0],
                ALLOW,
            ),
            (
                "clone3 fallback",
                libc::SYS_clone3,
                [0; 6],
                libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32,
            ),
            (
                "executable mmap",
                libc::SYS_mmap,
                [0, 0, libc::PROT_EXEC as u32, 0, 0, 0],
                REFUSE,
            ),
            (
                "executable mprotect",
                libc::SYS_mprotect,
                [0, 0, libc::PROT_EXEC as u32, 0, 0, 0],
                REFUSE,
            ),
            (
                "fcntl signal",
                libc::SYS_fcntl,
                [0, libc::F_SETOWN as u32, 0, 0, 0, 0],
                REFUSE,
            ),
            (
                "limit increase",
                libc::SYS_prlimit64,
                [0, 0, 100, 0, 0, 0],
                REFUSE,
            ),
            (
                "other process limit",
                libc::SYS_prlimit64,
                [101, 0, 0, 0, 0, 0],
                REFUSE,
            ),
            (
                "other process signal",
                libc::SYS_tgkill,
                [101, 101, 0, 0, 0, 0],
                REFUSE,
            ),
            (
                "other process CPU clock",
                libc::SYS_clock_gettime,
                [u32::MAX - 5, 0, 0, 0, 0, 0],
                REFUSE,
            ),
        ] {
            assert_eq!(
                answer(&filter, NATIVE_ARCH, call as u32, args),
                expected,
                "{name}"
            );
        }
        // A non-null pointer may have a zero low word. In that case the high
        // word still has to make the filter refuse it.
        for (call, args) in [
            (libc::SYS_prlimit64, [0, 0, 1 << 32, 0, 0, 0]),
            (libc::SYS_sendto, [0, 0, 0, 0, 1 << 32, 0]),
            (
                libc::SYS_clone,
                [u64::from(flags) | (1 << 32), 0, 0, 0, 0, 0],
            ),
        ] {
            assert_eq!(
                answer_wide(&filter, NATIVE_ARCH, call as u32, args),
                REFUSE,
                "syscall {call}"
            );
        }
    }
}
