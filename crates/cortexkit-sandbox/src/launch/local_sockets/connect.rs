//! Carries out one `connect` of the command.
//!
//! The service never lets the call itself go on. Between its look and the
//! kernel's, another thread of the program could exchange the address in memory
//! or the socket behind the number. So the service connects a copy of the socket
//! to a copy of the address, and the program gets the kernel's answer.

use super::announce::Channel;
use super::kernel::{self, Call, Listener};
use super::lookup::{self, Place};
use super::process_info;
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
    let socket = process_info::copy_descriptor(thread, pending.descriptor()).map_err(refuse)?;
    pending.still_waits()?;
    match kernel::socket_number(&socket, libc::SO_DOMAIN).map_err(refuse)? {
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
    match lookup::find(&rules.places, &path)? {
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
