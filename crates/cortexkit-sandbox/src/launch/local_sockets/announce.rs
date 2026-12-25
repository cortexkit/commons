//! Connections that the caller gets over its channel.
//!
//! The service doesn't connect to the socket's path. Whatever lies there by now,
//! the caller gets one end of a fresh pair, and learns who holds the other one from
//! a message that no command can send. Nothing in the connection itself comes from
//! the service, so there is nothing that a command could imitate.

use super::connect::Pending;
use super::kernel::{self, check};
use super::process_info;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::Duration;

/// How long the caller may leave its channel full.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(super) struct Channel(OwnedFd);

impl Channel {
    pub fn new(channel: OwnedFd) -> io::Result<Self> {
        let is =
            |option, value| Ok::<_, io::Error>(kernel::socket_number(&channel, option)? == value);
        if is(libc::SO_DOMAIN, libc::AF_UNIX)?
            && is(libc::SO_TYPE, libc::SOCK_SEQPACKET)?
            && kernel::other_end(&channel).is_ok()
        {
            return Ok(Self(channel));
        }
        Err(io::Error::other("not one end of a SOCK_SEQPACKET pair"))
    }

    pub fn descriptor(&self) -> &OwnedFd {
        &self.0
    }

    /// Give the caller one end of a new connection, and the program the other one
    /// in the place of its socket.
    pub fn hand_over(&self, pending: &Pending, socket: &OwnedFd, index: usize) -> Result<(), i32> {
        let refuse = |_: io::Error| libc::EPERM;
        let kind = kernel::socket_number(socket, libc::SO_TYPE).map_err(refuse)?;
        if kind != libc::SOCK_STREAM {
            return Err(libc::EPERM);
        }
        if kernel::other_end(socket).is_ok() {
            return Err(libc::EISCONN);
        }
        let thread = pending.call.thread;
        let process = process_info::of_thread(thread).map_err(refuse)?;
        let proof = kernel::open_process(process).map_err(refuse)?;
        let close_on_exec =
            process_info::closes_on_exec(thread, pending.descriptor()).map_err(refuse)?;
        let (callers, commands) = pair(does_not_block(socket).map_err(refuse)?).map_err(refuse)?;
        // From here on the process number is right: the thread that it was read for
        // has lived all the time.
        pending.still_waits()?;
        let text = format!("ck-peer/1 {index} {process}");
        let descriptors = [callers.as_raw_fd(), proof.as_raw_fd()];
        kernel::send_descriptors(&self.0, text.as_bytes(), &descriptors, PATIENCE)
            .map_err(refuse)?;
        // If this fails, both ends that this process holds close, and the caller
        // sees the end of the connection.
        pending
            .replace_descriptor(&commands, close_on_exec)
            .map_err(refuse)
    }
}

/// Whether calls on the socket return at once.
fn does_not_block(socket: &OwnedFd) -> io::Result<bool> {
    // SAFETY: this only reads the flags of a live descriptor.
    let flags = check(unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_GETFL) })?;
    Ok(flags & libc::O_NONBLOCK != 0)
}

/// Two connected stream sockets. The flag is for the second one.
fn pair(nonblocking: bool) -> io::Result<(OwnedFd, OwnedFd)> {
    use std::os::unix::net::UnixStream;

    let (first, second) = UnixStream::pair()?;
    second.set_nonblocking(nonblocking)?;
    Ok((first.into(), second.into()))
}
