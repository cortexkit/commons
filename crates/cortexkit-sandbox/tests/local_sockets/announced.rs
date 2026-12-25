//! Connections that the caller gets over its channel.

use crate::launch::{exists, service_works, soon, told, Folders, Launch, Server};
use cortexkit_sandbox::AnnouncedSockets;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

/// The caller's end and the launcher's.
pub fn channel() -> (OwnedFd, OwnedFd) {
    let mut ends = [-1; 2];
    let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
    // SAFETY: the call writes two new descriptors into `ends`.
    unsafe {
        assert_eq!(
            libc::socketpair(libc::AF_UNIX, kind, 0, ends.as_mut_ptr()),
            0
        );
        (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]))
    }
}

pub fn announce(launch: &mut Launch, channel: OwnedFd, paths: Vec<PathBuf>) {
    launch.rules.announced_sockets = Some(AnnouncedSockets::new(paths, channel.as_raw_fd()));
    launch.channel = Some(channel);
}

/// One message with its descriptors. `None` if nobody can send any more.
pub fn receive(channel: &OwnedFd) -> Option<(String, Vec<File>)> {
    assert!(ready(channel, 20_000), "no message");
    let mut text = [0_u8; 256];
    let mut part = libc::iovec {
        iov_base: text.as_mut_ptr().cast(),
        iov_len: text.len(),
    };
    let mut control = [0_u64; 32];
    // SAFETY: the message describes `text` and `control`, which outlive the call.
    // Every number after a header of this type is a descriptor that is new here.
    unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = size_of_val(&control) as _;
        let length = libc::recvmsg(channel.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC);
        if length <= 0 {
            return None;
        }
        let mut files = Vec::new();
        let header = libc::CMSG_FIRSTHDR(&message);
        if !header.is_null() {
            assert_eq!((*header).cmsg_type, libc::SCM_RIGHTS);
            let size = (*header).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
            let numbers = libc::CMSG_DATA(header).cast::<RawFd>();
            for index in 0..size / size_of::<RawFd>() {
                files.push(File::from_raw_fd(numbers.add(index).read_unaligned()));
            }
        }
        let text = String::from_utf8(text[..length as usize].to_vec()).unwrap();
        Some((text, files))
    }
}

fn ready(descriptor: &impl AsRawFd, patience: i32) -> bool {
    let mut one = libc::pollfd {
        fd: descriptor.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: the pointer and the count describe `one`.
    unsafe { libc::poll(&mut one, 1, patience) == 1 }
}

#[test]
fn the_caller_gets_the_connection_and_the_process_that_asked() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (callers, channel) = channel();
    let real = Server::at(&folders.path("other/told"));
    let mut launch = Launch::step(&folders, "announced");
    let paths = vec![folders.path("other/missing"), folders.path("other/told")];
    announce(&mut launch, channel, paths);
    let running = launch.start();
    let command: u32 = told(&folders.path("command")).parse().unwrap();
    // The step connects once for each way that a descriptor can be, from its
    // first thread and from another one.
    let mut proofs = Vec::new();
    for round in 0..8 {
        let (text, files) = receive(&callers).unwrap();
        assert_eq!(text, format!("ck-peer/1 1 {command}"));
        let [mut connection, proof]: [File; 2] = files.try_into().unwrap();
        // Nothing comes before what the program writes.
        let mut hello = [0; 7];
        connection.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, format!("hello {round}").as_bytes());
        connection.write_all(b"answer").unwrap();
        assert!(!ready(&proof, 0), "the process has ended already");
        proofs.push(proof);
    }
    std::fs::write(folders.path("release"), b"").unwrap();
    running.succeed();
    for proof in proofs {
        assert!(ready(&proof, 5000), "the pidfd is another process's");
    }
    assert!(receive(&callers).is_none());
    assert_eq!(real.count(), 0, "the service connected to the path");
}

/// Whatever the command does with the names, the channel tells only about the
/// announced path, and what the command writes comes from a connection.
#[test]
fn another_name_or_another_socket_changes_nothing() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (callers, channel) = channel();
    let told_path = folders.path("listed/told");
    let real = Server::at(&told_path);
    let mut launch = Launch::step(&folders, "rename-announced");
    announce(&mut launch, channel, vec![told_path]);
    let running = launch.start();
    // First to the path itself, though it also lies in a listed folder. Then the
    // step connects by a hard link and after a rename, and at last to the path at
    // which it has put a listener of its own.
    for _ in 0..2 {
        let (text, files) = receive(&callers).unwrap();
        assert!(text.starts_with("ck-peer/1 0 "), "{text}");
        assert_eq!(files.len(), 2);
    }
    assert!(receive(&callers).is_none());
    running.succeed();
    assert_eq!(real.count(), 2, "the hard link and the new name");
}

#[test]
fn a_closed_or_a_full_channel_refuses_and_holds_nothing_up() {
    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let _listed = Server::at(&folders.path("listed/open"));
    let _told = Server::at(&folders.path("other/told"));
    for state in ["closed", "full"] {
        let (callers, channel) = channel();
        if state == "full" {
            // SAFETY: the pointer and the length describe one byte.
            let send = || unsafe {
                let byte = b"x".as_ptr().cast();
                libc::send(channel.as_raw_fd(), byte, 1, libc::MSG_DONTWAIT)
            };
            while send() == 1 {}
        }
        let mut callers = Some(callers);
        if state == "closed" {
            callers = None;
        }
        let mut launch = Launch::step(&folders, "announced-refused").with("CK_CHANNEL", state);
        announce(&mut launch, channel, vec![folders.path("other/told")]);
        launch.start().succeed();
        drop(callers);
    }
}

#[test]
fn only_the_service_holds_the_channel() {
    use std::os::unix::fs::MetadataExt;

    if !service_works() {
        return;
    }
    let folders = Folders::new();
    let (callers, channel) = channel();
    let file = File::from(channel.try_clone().unwrap());
    let inode = file.metadata().unwrap().ino();
    drop(file);
    let mut launch =
        Launch::step(&folders, "look-for-channel").with("CK_CHANNEL", &format!("socket:[{inode}]"));
    announce(&mut launch, channel, vec![folders.path("other/told")]);
    let mut running = launch.start_after(|command| {
        command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    });
    let service: libc::pid_t = told(&folders.path("service")).parse().unwrap();
    let launcher = running.child.id() as libc::pid_t;
    // The launcher stands still here, so its end can't be what closes the channel.
    // SAFETY: both processes belong to this launch, and neither has been waited for.
    unsafe {
        assert_eq!(libc::kill(launcher, libc::SIGSTOP), 0);
        assert!(!ready(&callers, 100), "the service has closed the channel");
        assert_eq!(libc::kill(service, libc::SIGKILL), 0);
        let closed = ready(&callers, 5000);
        assert_eq!(libc::kill(launcher, libc::SIGCONT), 0);
        assert!(closed, "another process than the service holds the channel");
    }
    running.child.wait().unwrap();
    soon("the end of the service", || !exists(service));
}

#[test]
fn a_rule_that_cant_work_refuses_the_launch() {
    let folders = Folders::new();
    let launch = || Launch::program(&folders, &["/bin/echo", "started"]);
    let paths = vec![folders.path("other/told")];

    let (_callers, end) = channel();
    let mut alone = launch();
    announce(&mut alone, end, paths.clone());
    alone.rules.local_sockets = None;
    alone.start().refuse("profile_invalid");

    // Not a channel at all.
    let mut other = launch();
    let listener = UnixListener::bind(folders.path("listener")).unwrap();
    announce(&mut other, listener.into(), paths.clone());
    other.start().refuse("rule_rejected");

    // A descriptor that the launcher uses for something else, or that is closed.
    for number in [1, 1000] {
        let mut wrong = launch();
        wrong.rules.announced_sockets = Some(AnnouncedSockets::new(paths.clone(), number));
        wrong.start().refuse("profile_invalid");
    }
    let (_callers, end) = channel();
    let mut twice = launch();
    let number = end.as_raw_fd();
    twice.kept = Some(end);
    twice.rules.announced_sockets = Some(AnnouncedSockets::new(paths, number));
    twice.start().refuse("profile_invalid");
}
