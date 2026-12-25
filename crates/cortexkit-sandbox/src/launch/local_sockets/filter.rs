//! Which system calls of the command go to the service, and which fail at once.
//!
//! A filter sees the numbers in a call, but no memory. So it can't tell where a
//! `connect` leads, nor of what kind the socket is: that call goes to the
//! service. Whatever else could connect, or send to a named socket without
//! connecting, is refused here.

use super::super::system_calls::{self, argument, jump, statement, ARCH, NATIVE_ARCH, NR};
use std::os::fd::OwnedFd;

/// The numbers of these calls for one kind of program.
struct Calls {
    kind: u32,
    connect: u32,
    socket: u32,
    socketpair: u32,
    /// Older 32-bit x86 programs make every socket call through this one.
    socketcall: Option<u32>,
}

/// A processor also runs the older, 32-bit kind of program.
#[cfg(target_arch = "x86_64")]
const KINDS: [Calls; 2] = [
    Calls {
        kind: NATIVE_ARCH,
        connect: 42,
        socket: 41,
        socketpair: 53,
        socketcall: None,
    },
    Calls {
        kind: 0x4000_0003,
        connect: 362,
        socket: 359,
        socketpair: 360,
        socketcall: Some(102),
    },
];
#[cfg(target_arch = "aarch64")]
const KINDS: [Calls; 2] = [
    Calls {
        kind: NATIVE_ARCH,
        connect: 203,
        socket: 198,
        socketpair: 199,
        socketcall: None,
    },
    Calls {
        kind: 0x4000_0028,
        connect: 283,
        socket: 281,
        socketpair: 288,
        socketcall: None,
    },
];
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const KINDS: [Calls; 0] = [];

/// `io_uring_setup`, `io_uring_enter` and `io_uring_register`, with the same
/// numbers for every kind of program.
const IO_URING: [u32; 3] = [425, 426, 427];
/// The x32 calls carry the value of the ordinary ones, and this bit in the number.
const X32: u32 = 0x4000_0000;
/// The part of a socket's type that isn't a flag, as in the kernel.
const TYPE: u32 = 0xf;

/// `served` says whether a service answers `connect`. Without one, `connect` is
/// allowed, and so no Unix socket may be made that could use it.
fn program(served: bool) -> Vec<libc::sock_filter> {
    let load = |offset| statement(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset);
    let and = |mask| statement(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, mask);
    let answer = |value| statement(libc::BPF_RET | libc::BPF_K, value);
    let refuse = |errno: i32| answer(libc::SECCOMP_RET_ERRNO | errno as u32);
    let equal = |value, yes, no| jump(libc::BPF_JEQ, value, yes, no);
    let allow = answer(libc::SECCOMP_RET_ALLOW);
    let ask = answer(libc::SECCOMP_RET_USER_NOTIF);

    let mut filter = vec![load(ARCH)];
    for calls in KINDS {
        let mut block = vec![
            load(NR),
            and(!X32),
            equal(calls.connect, 0, 1),
            if served { ask } else { allow },
        ];
        for call in IO_URING {
            // A ring connects without a system call for each connection. The last
            // two calls use one that exists already.
            block.extend([equal(call, 0, 1), refuse(libc::ENOSYS)]);
        }
        if let Some(call) = calls.socketcall {
            // Its arguments lie in memory.
            block.extend([equal(call, 0, 1), refuse(libc::EPERM)]);
        }
        if !served {
            block.extend([
                equal(calls.socket, 0, 4),
                load(argument(0)),
                equal(libc::AF_UNIX as u32, 0, 1),
                refuse(libc::EPERM),
                allow,
            ]);
        }
        for call in [calls.socket, calls.socketpair] {
            block.extend([
                equal(call, 0, 9),
                load(argument(0)),
                equal(libc::AF_UNIX as u32, 1, 0),
                allow,
                // A datagram socket can name another receiver in every message,
                // and the kernel makes one from other types as well.
                load(argument(1)),
                and(TYPE),
                equal(libc::SOCK_STREAM as u32, 2, 0),
                equal(libc::SOCK_SEQPACKET as u32, 1, 0),
                refuse(libc::EPERM),
                allow,
            ]);
        }
        block.push(allow);
        // Another kind of program skips the block.
        filter.push(equal(calls.kind, 0, block.len() as u8));
        filter.extend(block);
    }
    // No other kind runs on these processors.
    filter.push(refuse(libc::EPERM));
    filter
}

/// Install the filter for this thread and every program it starts. The
/// returned descriptor belongs to the service alone.
pub(super) fn install_for_service() -> Result<OwnedFd, String> {
    system_calls::install_with_listener(program(true))
}

/// Install the filter that needs no service, because it lets this thread and
/// its programs make no Unix socket but a connected pair.
pub(super) fn install_closed() -> Result<(), String> {
    system_calls::install(program(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOWED: u32 = libc::SECCOMP_RET_ALLOW;
    const ASKED: u32 = libc::SECCOMP_RET_USER_NOTIF;
    const REFUSED: u32 = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    const MISSING: u32 = libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32;

    /// Kind, `connect`, `socket`, `socketpair`, as in the kernel's own tables.
    #[cfg(target_arch = "x86_64")]
    const KNOWN: [(u32, [u32; 3]); 3] = [
        (0xC000_003E, [42, 41, 53]),
        (0xC000_003E, [X32 | 42, X32 | 41, X32 | 53]),
        (0x4000_0003, [362, 359, 360]),
    ];
    #[cfg(target_arch = "aarch64")]
    const KNOWN: [(u32, [u32; 3]); 2] = [
        (0xC000_00B7, [203, 198, 199]),
        (0x4000_0028, [283, 281, 288]),
    ];

    fn answer(served: bool, kind: u32, call: u32, arguments: [u32; 2]) -> u32 {
        let [first, second] = arguments;
        system_calls::tests::answer(&program(served), kind, call, [first, second, 0, 0, 0, 0])
    }

    #[test]
    fn every_connect_goes_to_the_service_and_nothing_connects_beside_it() {
        for (kind, [connect, socket, socketpair]) in KNOWN {
            // The number of a descriptor says nothing about what it is.
            for descriptor in [0, 7, u32::MAX] {
                assert_eq!(answer(true, kind, connect, [descriptor, 0]), ASKED);
                assert_eq!(answer(false, kind, connect, [descriptor, 0]), ALLOWED);
            }
            for served in [true, false] {
                let x32 = connect & X32;
                for ring in [425, 426, 427] {
                    assert_eq!(answer(served, kind, x32 | ring, [1, 1]), MISSING);
                }
                #[cfg(target_arch = "x86_64")]
                if kind == 0x4000_0003 {
                    assert_eq!(answer(served, kind, 102, [3, 0]), REFUSED);
                }
                for call in (0..1024).filter(|call| {
                    let known = [connect, socket, socketpair].map(|call| call & !X32);
                    !known.contains(call)
                        && !(425..=427).contains(call)
                        && !(kind == 0x4000_0003 && *call == 102)
                }) {
                    assert_eq!(answer(served, kind, x32 | call, [1, 2]), ALLOWED, "{call}");
                }
            }
        }
        for kind in [0, 1, 0xC000_0015] {
            for served in [true, false] {
                assert_eq!(answer(served, kind, 0, [0, 0]), REFUSED, "kind {kind:#x}");
            }
        }
    }

    #[test]
    fn only_stream_and_seqpacket_unix_sockets_can_be_made() {
        let flags = (libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u32;
        for (kind, [_, socket, socketpair]) in KNOWN {
            for call in [socket, socketpair] {
                for class in 0..16 {
                    for flags in [0, flags] {
                        let made = answer(true, kind, call, [1, class | flags]);
                        let expected = if [1, 5].contains(&class) {
                            ALLOWED
                        } else {
                            REFUSED
                        };
                        assert_eq!(made, expected, "call {call}, type {class}");
                        // Other families have datagram and raw sockets, too.
                        for family in [libc::AF_INET, libc::AF_INET6, libc::AF_NETLINK] {
                            let made = answer(true, kind, call, [family as u32, class | flags]);
                            assert_eq!(made, ALLOWED);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn without_a_service_no_unix_socket_can_be_made_but_a_pair() {
        for (kind, [_, socket, socketpair]) in KNOWN {
            for class in 0..16 {
                assert_eq!(answer(false, kind, socket, [1, class]), REFUSED);
                assert_eq!(answer(false, kind, socket, [2, class]), ALLOWED);
                assert_eq!(answer(false, kind, socketpair, [2, class]), ALLOWED);
                assert_eq!(
                    answer(false, kind, socketpair, [1, class]),
                    answer(true, kind, socketpair, [1, class])
                );
            }
        }
    }

    /// The kernel's own answers, on a thread that has the filter alone.
    #[test]
    fn the_closed_filter_leaves_the_network_open() {
        use std::net::{TcpListener, TcpStream};
        use std::os::unix::net::{UnixDatagram, UnixListener, UnixStream};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("socket");
        let _listener = UnixListener::bind(&path).unwrap();
        let network = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = network.local_addr().unwrap();
        UnixStream::connect(&path).unwrap();
        std::thread::spawn(move || {
            install_closed().unwrap();
            let refused = |error: std::io::Error| assert_eq!(error.raw_os_error(), Some(1));
            refused(UnixStream::connect(&path).unwrap_err());
            refused(UnixDatagram::unbound().unwrap_err());
            refused(UnixDatagram::pair().unwrap_err());
            UnixStream::pair().unwrap();
            TcpStream::connect(address).unwrap();
        })
        .join()
        .unwrap();
    }
}
