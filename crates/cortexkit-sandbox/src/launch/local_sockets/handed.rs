//! Checks what the caller hands to the command.
//!
//! The filter and the service decide about sockets that the command makes and
//! connects itself. An open descriptor from the caller can lead past both. Only
//! what the command really gets is looked at, not the launcher's own channels.

use super::kernel::{check, other_end, socket_number};
use std::io;
use std::os::fd::RawFd;
use std::path::Path;

/// Refuse a launch in which the command could reach a socket outside the list
/// through its standard streams or a kept descriptor.
pub(super) fn check_all(kept: &[RawFd]) -> Result<(), String> {
    [0, 1, 2]
        .iter()
        .chain(kept)
        .try_for_each(|descriptor| check_one(*descriptor))
}

pub(super) fn check_no_rings(kept: &[RawFd]) -> Result<(), String> {
    [0, 1, 2]
        .iter()
        .chain(kept)
        .try_for_each(|&descriptor| match is_ring(descriptor) {
            Ok(false) => Ok(()),
            Ok(true) => Err(format!("descriptor {descriptor} is an io_uring ring")),
            Err(error) if error.kind() == io::ErrorKind::NotFound && descriptor < 3 => Ok(()),
            Err(error) => Err(format!("descriptor {descriptor} can't be checked: {error}")),
        })
}

fn check_one(descriptor: RawFd) -> Result<(), String> {
    match reason(descriptor) {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(format!("descriptor {descriptor} is {why}")),
        Err(error) => Err(format!("descriptor {descriptor} can't be checked: {error}")),
    }
}

/// Why the command must not get this descriptor, if it must not.
fn reason(descriptor: RawFd) -> io::Result<Option<&'static str>> {
    let family = match socket_number(&descriptor, libc::SO_DOMAIN) {
        Ok(family) => family,
        Err(error) if error.raw_os_error() == Some(libc::ENOTSOCK) => {
            return Ok(is_ring(descriptor)?
                .then_some("an io_uring ring, which can connect without a system call"));
        }
        // One that only names a file has no use as a socket or ring, whatever the
        // file is, and the kernel answers as if it were closed.
        Err(error) if error.raw_os_error() == Some(libc::EBADF) && names_file(descriptor)? => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if family != libc::AF_UNIX {
        return Ok(None);
    }
    let kind = socket_number(&descriptor, libc::SO_TYPE)?;
    if kind != libc::SOCK_STREAM && kind != libc::SOCK_SEQPACKET {
        return Ok(Some(
            "a Unix datagram socket, which can send to any other one",
        ));
    }
    match other_end(&descriptor) {
        // Nothing but the family: the other end has no name, as in a pair.
        Ok(length) if length <= size_of::<libc::sa_family_t>() => Ok(None),
        Ok(_) => Ok(Some(
            "connected to a Unix socket with a name, which the list doesn't decide about",
        )),
        Err(error) if error.raw_os_error() == Some(libc::ENOTCONN) => Ok(Some(
            "a Unix socket that isn't connected, so the command could connect it",
        )),
        Err(error) => Err(error),
    }
}

/// Whether the descriptor was opened with `O_PATH`.
fn names_file(descriptor: RawFd) -> io::Result<bool> {
    // SAFETY: this only reads the flags of a descriptor.
    let flags = check(unsafe { libc::fcntl(descriptor, libc::F_GETFL) })?;
    Ok(flags & libc::O_PATH != 0)
}

/// No system call says that a descriptor is a ring without trying to use it. A
/// file can't have this name, because the kernel shows files by their whole path.
fn is_ring(descriptor: RawFd) -> io::Result<bool> {
    let name = std::fs::read_link(format!("/proc/self/fd/{descriptor}"))?;
    Ok(name == Path::new("anon_inode:[io_uring]"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram, UnixListener, UnixStream};

    fn socket(kind: libc::c_int) -> OwnedFd {
        // SAFETY: the call returns a new descriptor, which is checked.
        unsafe {
            let socket = libc::socket(libc::AF_UNIX, kind | libc::SOCK_CLOEXEC, 0);
            assert!(socket >= 0);
            OwnedFd::from_raw_fd(socket)
        }
    }

    #[test]
    fn a_descriptor_that_leads_past_the_list_is_refused_with_its_number_and_reason() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("server");
        let server = UnixListener::bind(&path).unwrap();
        let name = format!("ck-handed-{}", std::process::id());
        let address = SocketAddr::from_abstract_name(name).unwrap();
        let hidden = UnixListener::bind_addr(&address).unwrap();
        let (datagrams, _other) = UnixDatagram::pair().unwrap();

        let loose = "a Unix socket that isn't connected, so the command could connect it";
        let datagram = "a Unix datagram socket, which can send to any other one";
        let named = "connected to a Unix socket with a name, which the list doesn't decide about";
        for (descriptor, why) in [
            (socket(libc::SOCK_STREAM), loose),
            (socket(libc::SOCK_SEQPACKET), loose),
            (server.try_clone().unwrap().into(), loose),
            (socket(libc::SOCK_DGRAM), datagram),
            (datagrams.into(), datagram),
            (UnixStream::connect(&path).unwrap().into(), named),
            (UnixStream::connect_addr(&address).unwrap().into(), named),
        ] {
            let number = descriptor.as_raw_fd();
            assert_eq!(
                check_all(&[number]).unwrap_err(),
                format!("descriptor {number} is {why}")
            );
        }
        // What the server holds of such a connection has a nameless other end.
        check_all(&[server.accept().unwrap().0.as_raw_fd()]).unwrap();
        check_all(&[hidden.accept().unwrap().0.as_raw_fd()]).unwrap();
        let closed = check_all(&[libc::c_int::MAX]).unwrap_err();
        assert!(closed.contains("can't be checked"), "{closed}");
    }

    #[test]
    fn a_pair_a_file_and_a_network_socket_are_allowed() {
        let directory = tempfile::tempdir().unwrap();
        let (pair, other) = UnixStream::pair().unwrap();
        check_all(&[pair.as_raw_fd()]).unwrap();
        drop(other);
        let place = std::fs::File::options()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(directory.path())
            .unwrap();
        let network = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let (reader, writer) = io::pipe().unwrap();
        check_all(&[
            pair.as_raw_fd(),
            place.as_raw_fd(),
            network.as_raw_fd(),
            reader.as_raw_fd(),
            writer.as_raw_fd(),
        ])
        .unwrap();
    }
}
