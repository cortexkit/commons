//! Carries out one `connect` of the command.
//!
//! The service never lets the call itself go on. Between its look and the
//! kernel's, another thread of the program could exchange the address in memory
//! or the socket behind the number. So the service connects a copy of the socket
//! to a copy of the address, and the program gets the kernel's answer.

use super::announce::Channel;
use super::kernel::{self, Call, Listener};
use super::lookup::{self, Place};
use super::moved_sockets::MovedSockets;
use super::process_info;
use super::session_sockets::SessionSockets;
use crate::profile::SocketPlaces;
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::sync::Arc;

/// The longest address that the kernel takes.
const LONGEST: usize = size_of::<libc::sockaddr_storage>();

/// What decides about a connection, the same for all of them.
#[derive(Debug)]
pub(super) struct Rules {
    pub places: SocketPlaces,
    /// Closed even if they lie in a listed folder by now.
    pub session: SessionSockets,
    pub moved: MovedSockets,
    pub channel: Option<Channel>,
    /// The kernel refuses abstract sockets that the command hasn't made. The
    /// service has the same restriction, so it holds for its connections too.
    pub abstract_scoped: bool,
}

/// A call that gets an answer whatever happens: without one it would never end.
pub(super) struct Pending {
    listener: Arc<Listener>,
    pub call: Call,
    answered: bool,
}

impl Pending {
    pub fn new(listener: Arc<Listener>, call: Call) -> Self {
        Self {
            listener,
            call,
            answered: false,
        }
    }

    pub fn carry_out(mut self, rules: &Rules) {
        let result = connect(&self, rules);
        self.listener.answer(self.call.id, result);
        self.answered = true;
    }

    /// The descriptor number in the call.
    pub fn descriptor(&self) -> RawFd {
        self.call.arguments[0] as RawFd
    }

    /// Fails if the calling thread has gone. Its number could belong to another
    /// one by now.
    pub fn still_waits(&self) -> Result<(), i32> {
        if self.listener.is_valid(self.call.id) {
            Ok(())
        } else {
            Err(libc::EPERM)
        }
    }

    pub fn replace_descriptor(&self, new: &OwnedFd, close_on_exec: bool) -> std::io::Result<()> {
        self.listener
            .replace_descriptor(self.call.id, self.descriptor(), new, close_on_exec)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.answered {
            self.listener.answer(self.call.id, Err(libc::EPERM));
        }
    }
}

fn connect(pending: &Pending, rules: &Rules) -> Result<(), i32> {
    let refuse = |_| libc::EPERM;
    let thread = pending.call.thread;
    // The kernel reads this argument as a signed number of 32 bits.
    let length = usize::try_from(pending.call.arguments[2] as i32).map_err(|_| libc::EINVAL)?;
    let mut address = [0; LONGEST];
    let address = address.get_mut(..length).ok_or(libc::EINVAL)?;
    kernel::read_memory(thread, pending.call.arguments[1], address).map_err(refuse)?;
    pending.still_waits()?;
    // The kernel's own answers for a descriptor that isn't open or is no socket.
    let refuse_or = |answer| {
        move |error: std::io::Error| match error.raw_os_error() {
            Some(errno) if errno == answer => answer,
            _ => libc::EPERM,
        }
    };
    let socket = process_info::copy_descriptor(thread, pending.descriptor())
        .map_err(refuse_or(libc::EBADF))?;
    pending.still_waits()?;
    match kernel::socket_number(&socket, libc::SO_DOMAIN).map_err(refuse_or(libc::ENOTSOCK))? {
        libc::AF_UNIX => connect_local(pending, rules, &socket, address),
        _ => kernel::connect(&socket, address),
    }
}

fn connect_local(
    pending: &Pending,
    rules: &Rules,
    socket: &OwnedFd,
    address: &[u8],
) -> Result<(), i32> {
    let name = match address {
        [first, second, name @ ..]
            if u16::from_ne_bytes([*first, *second]) == libc::AF_UNIX as u16 =>
        {
            name
        }
        // The kernel refuses it, or ends a datagram socket's connection.
        _ => return kernel::connect(socket, address),
    };
    match name.first() {
        // Refused by the kernel as too short.
        None => return kernel::connect(socket, address),
        Some(0) if rules.abstract_scoped => return kernel::connect(socket, address),
        Some(0) => return Err(libc::EPERM),
        Some(_) => {}
    }
    let end = name.iter().position(|byte| *byte == 0);
    let path = process_info::path_for(pending.call.thread, &name[..end.unwrap_or(name.len())]);
    match lookup::find(&rules.places, &rules.session, &rules.moved, &path)? {
        // By this path the kernel finds the file that was compared with the list,
        // whatever lies at the other path by now.
        Place::Listed(file) => {
            let mut address = (libc::AF_UNIX as u16).to_ne_bytes().to_vec();
            address.extend_from_slice(lookup::path_to(&file).as_os_str().as_bytes());
            address.push(0);
            kernel::connect(socket, &address)
        }
        Place::Announced(index) => {
            let channel = rules.channel.as_ref().ok_or(libc::EPERM)?;
            channel.hand_over(pending, socket, index)
        }
    }
}

/// Kernels before 6.12 can't tell the command's own abstract sockets from others.
#[cfg(test)]
#[test]
fn an_abstract_name_is_refused_where_the_kernel_doesnt_limit_it() {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    let name = format!("ck-abstract-{}", std::process::id());
    let _listener =
        UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap()).unwrap();
    let mut address = (libc::AF_UNIX as u16).to_ne_bytes().to_vec();
    address.push(0);
    address.extend_from_slice(name.as_bytes());
    // An abstract name needs no question to the kernel about the call, so any
    // descriptor does as the listener.
    let nothing = std::fs::File::open("/dev/null").unwrap();
    let call = Call {
        id: 0,
        thread: 0,
        arch: 0,
        number: 0,
        arguments: [0; 6],
    };
    let pending = Pending::new(Arc::new(Listener(nothing.into())), call);
    for (abstract_scoped, expected) in [(false, Err(libc::EPERM)), (true, Ok(()))] {
        let rules = Rules {
            places: SocketPlaces::default(),
            session: SessionSockets::default(),
            moved: MovedSockets::default(),
            channel: None,
            abstract_scoped,
        };
        // SAFETY: the call returns a new descriptor or an error.
        let socket = unsafe {
            let made = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
            kernel::new_descriptor(made.into()).unwrap()
        };
        let answer = connect_local(&pending, &rules, &socket, &address);
        assert_eq!(answer, expected);
    }
}

/// The number of a thread that has ended can belong to another program's thread by
/// now. Its memory and descriptors have nothing to do with the call.
#[cfg(test)]
#[test]
fn a_call_that_nobody_waits_for_connects_nothing() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let mut address = (libc::AF_INET as u16).to_ne_bytes().to_vec();
    address.extend_from_slice(&port.to_be_bytes());
    address.extend_from_slice(&[127, 0, 0, 1]);
    address.resize(size_of::<libc::sockaddr_in>(), 0);
    // SAFETY: the calls return a new descriptor or an error, and a thread's number.
    let (socket, thread) = unsafe {
        let made = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        (kernel::new_descriptor(made.into()).unwrap(), libc::gettid())
    };
    let descriptor = std::os::fd::AsRawFd::as_raw_fd(&socket);
    let call = Call {
        id: 0,
        thread,
        arch: 0,
        number: 0,
        arguments: [
            descriptor as u64,
            address.as_ptr() as u64,
            address.len() as u64,
            0,
            0,
            0,
        ],
    };
    let rules = Rules {
        places: SocketPlaces::default(),
        session: SessionSockets::default(),
        moved: MovedSockets::default(),
        channel: None,
        abstract_scoped: true,
    };
    // The kernel knows of no call here, as after the thread's end.
    let nothing = std::fs::File::open("/dev/null").unwrap();
    let pending = Pending::new(Arc::new(Listener(nothing.into())), call);
    assert_eq!(connect(&pending, &rules), Err(libc::EPERM));
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
