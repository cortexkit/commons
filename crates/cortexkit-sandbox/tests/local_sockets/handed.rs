//! What the caller may hand to the command, and what not.

use crate::launch::{service_works, Folders, Launch, Server};
use std::io::{self, Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram, UnixListener, UnixStream};

/// Descriptor 3 stands for a kept one.
fn hand(folders: &Folders, place: i32, descriptor: OwnedFd, target: &[&str]) -> Launch {
    let mut launch = Launch::program(folders, target);
    if place == 3 {
        launch.kept = Some(descriptor);
    } else {
        launch.standard.push((place, descriptor));
    }
    launch
}

fn refused(what: &str, place: i32, descriptor: OwnedFd) {
    let ended = hand(&Folders::new(), place, descriptor, &["/bin/true"])
        .start()
        .end();
    assert_eq!(ended.reason, "rule_rejected\n", "{what} at {place}");
    assert_eq!(ended.status.code(), Some(78), "{what} at {place}");
}

fn accepted(what: &str, place: i32, descriptor: OwnedFd) {
    let ended = hand(&Folders::new(), place, descriptor, &["/bin/true"])
        .start()
        .end();
    assert_eq!(ended.reason, "", "{what} at {place}: {}", ended.report);
    assert!(
        ended.status.success(),
        "{what} at {place}: {}",
        ended.report
    );
}

fn socket(kind: libc::c_int) -> OwnedFd {
    // SAFETY: the call returns a new descriptor, which is checked.
    unsafe {
        let socket = libc::socket(libc::AF_UNIX, kind | libc::SOCK_CLOEXEC, 0);
        assert!(socket >= 0);
        OwnedFd::from_raw_fd(socket)
    }
}

#[test]
fn an_unconnected_unix_socket_is_not_handed_over() {
    if service_works() {
        // Not as standard error: this launcher program can't write its own message
        // there and ends with another status, though it starts nothing.
        for place in [0, 1, 3] {
            refused("stream", place, socket(libc::SOCK_STREAM));
        }
        refused("seqpacket", 3, socket(libc::SOCK_SEQPACKET));
    }
}

#[test]
fn a_unix_datagram_socket_is_not_handed_over() {
    if service_works() {
        // Every standard stream is looked at, and every kept descriptor.
        for place in 0..4 {
            let (connected, _other) = UnixDatagram::pair().unwrap();
            refused("connected datagram", place, connected.into());
        }
        for place in [0, 3] {
            refused("datagram", place, UnixDatagram::unbound().unwrap().into());
        }
    }
}

#[test]
fn a_connection_to_a_server_with_a_name_is_not_handed_over() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    // Also not to a listed one: the command can connect to that itself.
    for name in ["other/server", "listed/server"] {
        let path = folders.path(name);
        let _server = Server::at(&path);
        for place in [0, 3] {
            refused(name, place, UnixStream::connect(&path).unwrap().into());
        }
    }
    let name = format!("ck-handed-over-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(name).unwrap();
    let _server = Server::on(UnixListener::bind_addr(&address).unwrap());
    let connection = UnixStream::connect_addr(&address).unwrap();
    refused("abstract", 3, connection.into());
}

#[test]
fn a_ring_is_not_handed_over() {
    if !service_works() {
        return;
    }
    for place in [0, 3] {
        // The kernel's structure for the call has 120 bytes, all zero by default.
        let mut parameters = [0_u64; 15];
        // SAFETY: the kernel reads and writes one such structure, and returns a
        // new descriptor or an error.
        let ring = unsafe {
            let number = libc::syscall(libc::SYS_io_uring_setup, 2, parameters.as_mut_ptr());
            if number < 0 {
                let error = io::Error::last_os_error();
                assert!(std::env::var_os("GITHUB_ACTIONS").is_none(), "{error}");
                eprintln!("skipped: this machine makes no ring: {error}");
                return;
            }
            OwnedFd::from_raw_fd(number as libc::c_int)
        };
        refused("ring", place, ring);
    }
}

/// Node and Bun give a child such pairs as its standard streams.
#[test]
fn nameless_pairs_work_as_standard_streams() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (mut input, stdin) = UnixStream::pair().unwrap();
    let (mut output, stdout) = UnixStream::pair().unwrap();
    let (mut report, stderr) = UnixStream::pair().unwrap();
    let script = "cat; echo done >&2";
    let mut launch = Launch::program(&folders, &["/bin/sh", "-c", script]);
    launch.standard = vec![(0, stdin.into()), (1, stdout.into()), (2, stderr.into())];
    let running = launch.start();
    input.write_all(b"through the pair").unwrap();
    input.shutdown(std::net::Shutdown::Write).unwrap();
    let read = |stream: &mut UnixStream| {
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    };
    assert_eq!(read(&mut output), "through the pair");
    let report = read(&mut report);
    assert!(report.contains("local_sockets=served\n"), "{report}");
    assert!(report.ends_with("done\n"), "{report}");
    let ended = running.end();
    assert_eq!(ended.reason, "");
    assert!(ended.status.success());
}

#[test]
fn pairs_pipes_files_terminals_and_network_sockets_are_handed_over() {
    if !service_works() {
        return;
    }
    for place in [0, 3] {
        let (stream, _other) = UnixStream::pair().unwrap();
        accepted("stream pair", place, stream.into());
        let (_callers, packets) = crate::announced::channel();
        accepted("seqpacket pair", place, packets);
        let (reader, _writer) = io::pipe().unwrap();
        accepted("pipe", place, reader.into());
        accepted("file", place, tempfile::tempfile().unwrap().into());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        accepted("TCP listener", place, listener.into());
        let datagrams = UdpSocket::bind("127.0.0.1:0").unwrap();
        accepted("UDP socket", place, datagrams.into());
        // The end that a terminal's window holds. It is a terminal as well.
        match std::fs::File::options()
            .read(true)
            .write(true)
            .open("/dev/ptmx")
        {
            Ok(terminal) => accepted("terminal", place, terminal.into()),
            Err(error) => eprintln!("skipped the terminal: {error}"),
        }
    }
}

/// The launcher's own descriptors don't reach the command, so they aren't judged.
#[test]
fn the_launchers_own_channel_may_be_any_socket() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let path = folders.path("other/server");
    let listener = UnixListener::bind(&path).unwrap();
    let mut launch = Launch::program(&folders, &["/bin/true"]);
    launch.failure = Some(UnixStream::connect(&path).unwrap().into());
    launch.start().succeed();
    let mut reason = String::new();
    let mut connection = listener.accept().unwrap().0;
    connection.read_to_string(&mut reason).unwrap();
    assert_eq!(reason, "");
}
