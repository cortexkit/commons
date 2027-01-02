//! The kernel's interfaces that the service needs and `std` doesn't have.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

pub(super) fn check(answer: libc::c_int) -> io::Result<libc::c_int> {
    if answer < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(answer)
}

/// Take over a descriptor that a call has just returned.
///
/// # Safety
/// `answer` must come from a call that returns a new descriptor or an error.
pub(super) unsafe fn new_descriptor(answer: libc::c_long) -> io::Result<OwnedFd> {
    if answer < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller says that the descriptor is new, so nobody else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(answer as RawFd) })
}

/// The numbers of the requests on a listener: direction, size of the argument,
/// `!` for seccomp, and the position in the kernel's list.
const fn request(direction: u32, size: usize, position: u32) -> u32 {
    direction << 30 | (size as u32) << 16 | (b'!' as u32) << 8 | position
}
const WRITE: u32 = 1;
const READ_WRITE: u32 = 3;
const RECEIVE: u32 = request(READ_WRITE, size_of::<libc::seccomp_notif>(), 0);
const ANSWER: u32 = request(READ_WRITE, size_of::<libc::seccomp_notif_resp>(), 1);
const IS_VALID: u32 = request(WRITE, size_of::<u64>(), 2);
const ADD_DESCRIPTOR: u32 = request(WRITE, size_of::<libc::seccomp_notif_addfd>(), 3);
const SET_FLAGS: u32 = request(WRITE, size_of::<u64>(), 4);

/// Room for a structure that a later kernel may have made longer.
#[repr(C)]
struct Room<T> {
    value: T,
    spare: [u64; 32],
}

/// One system call that waits for its answer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Call {
    pub id: u64,
    /// The calling thread, as this process sees its number.
    pub thread: libc::pid_t,
    pub arch: u32,
    pub number: u32,
    pub arguments: [u64; 6],
}

/// The end of a filter on which the kernel reports calls and takes the answers.
#[derive(Debug)]
pub(super) struct Listener(pub OwnedFd);

impl Listener {
    /// Ask Linux to prefer the same CPU when handing off and replying. Older
    /// kernels ignore this optimization; notification semantics are unchanged.
    pub fn prefer_current_cpu(&self) {
        const SYNC_WAKE_UP: libc::c_ulong = 1;
        // SAFETY: this ioctl takes the flag value, not a pointer.
        let _ = unsafe { libc::ioctl(self.0.as_raw_fd(), SET_FLAGS as _, SYNC_WAKE_UP) };
    }

    fn request<T>(&self, number: u32, argument: &mut T) -> io::Result<libc::c_int> {
        // SAFETY: every request here reads or writes the structure whose size is
        // in its number, and callers pass that structure, or a longer one.
        check(unsafe { libc::ioctl(self.0.as_raw_fd(), number as _, argument as *mut T) })
    }

    /// `None` if the call has gone in the meantime.
    pub fn receive(&self) -> io::Result<Option<Call>> {
        // SAFETY: the structure has only numbers, for which zero is a value. The
        // kernel demands zeros.
        let mut room: Room<libc::seccomp_notif> = unsafe { std::mem::zeroed() };
        match self.request(RECEIVE, &mut room) {
            Ok(_) => Ok(Some(Call {
                id: room.value.id,
                thread: room.value.pid as libc::pid_t,
                arch: room.value.data.arch,
                number: room.value.data.nr as u32,
                arguments: room.value.data.args,
            })),
            Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::EINTR)) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Answer with success, or with this error number. A call that has gone
    /// needs no answer, so that is no failure.
    pub fn answer(&self, id: u64, result: Result<(), i32>) {
        // SAFETY: as in `receive`. No flag is set: above all not the one that
        // lets the call go on, because the program could have exchanged its
        // address or its socket since this process looked at them.
        let mut room: Room<libc::seccomp_notif_resp> = unsafe { std::mem::zeroed() };
        room.value.id = id;
        room.value.error = result.err().map_or(0, |errno| -errno);
        let _ = self.request(ANSWER, &mut room);
    }

    /// Whether the call still waits. If so, its thread has lived since it was
    /// reported, and what was read under its number until now belongs to it.
    pub fn is_valid(&self, id: u64) -> bool {
        self.request(IS_VALID, &mut { id }).is_ok()
    }

    /// Put `new` in the place of the calling program's descriptor `number`.
    pub fn replace_descriptor(
        &self,
        id: u64,
        number: RawFd,
        new: &OwnedFd,
        close_on_exec: bool,
    ) -> io::Result<()> {
        let mut change = libc::seccomp_notif_addfd {
            id,
            flags: libc::SECCOMP_ADDFD_FLAG_SETFD as u32,
            srcfd: new.as_raw_fd() as u32,
            newfd: number as u32,
            newfd_flags: if close_on_exec {
                libc::O_CLOEXEC as u32
            } else {
                0
            },
        };
        self.request(ADD_DESCRIPTOR, &mut change).map(drop)
    }
}

/// `PIDFD_THREAD`, since Linux 6.9.
const THREAD: libc::c_uint = libc::O_EXCL as libc::c_uint;

fn open_pid(number: libc::pid_t, flags: libc::c_uint) -> io::Result<OwnedFd> {
    // SAFETY: the call takes two numbers and returns a new descriptor.
    unsafe { new_descriptor(libc::syscall(libc::SYS_pidfd_open, number, flags)) }
}

/// A descriptor for a whole process.
pub(super) fn open_process(process: libc::pid_t) -> io::Result<OwnedFd> {
    open_pid(process, 0)
}

/// A descriptor for one thread. Older kernels have none.
pub(super) fn open_thread(thread: libc::pid_t) -> io::Result<OwnedFd> {
    open_pid(thread, THREAD)
}

/// A copy of descriptor `number` of that process. Both mean the same open file.
pub(super) fn copy_descriptor(process: &OwnedFd, number: RawFd) -> io::Result<OwnedFd> {
    let process = process.as_raw_fd();
    // SAFETY: the call takes three numbers and returns a new descriptor.
    unsafe { new_descriptor(libc::syscall(libc::SYS_pidfd_getfd, process, number, 0)) }
}

/// Fill `bytes` from the memory of that thread, or fail.
pub(super) fn read_memory(thread: libc::pid_t, from: u64, bytes: &mut [u8]) -> io::Result<()> {
    if read_memory_part(thread, from, bytes)? != bytes.len() {
        return Err(io::Error::from_raw_os_error(libc::EFAULT));
    }
    Ok(())
}

pub(super) fn read_memory_part(
    thread: libc::pid_t,
    from: u64,
    bytes: &mut [u8],
) -> io::Result<usize> {
    if bytes.is_empty() {
        return Ok(0);
    }
    let local = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: from as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // SAFETY: `local` describes `bytes`, which nobody else uses during the call.
    // The kernel checks `remote`; it is never used as a pointer here.
    let read = unsafe { libc::process_vm_readv(thread, &local, 1, &remote, 1, 0) };
    if read < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(read as usize)
}

/// A socket option that is a number.
pub(super) fn socket_number(socket: &impl AsRawFd, option: libc::c_int) -> io::Result<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut length = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: the kernel writes at most `length` bytes into `value`.
    check(unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            option,
            (&raw mut value).cast(),
            &mut length,
        )
    })?;
    Ok(value)
}

/// `connect` to an address that is already in the kernel's form.
pub(super) fn connect(socket: &OwnedFd, address: &[u8]) -> Result<(), i32> {
    // SAFETY: the kernel copies `address`, whose length it is told, and reads
    // no field beyond that length.
    let answer = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            address.as_ptr().cast(),
            address.len() as libc::socklen_t,
        )
    };
    check(answer).map(drop).map_err(|error| number(&error))
}

/// The length of the address of the socket's other end, if it has one.
pub(super) fn other_end(socket: &impl AsRawFd) -> io::Result<usize> {
    let mut address = [0_u8; 128];
    let mut length = address.len() as libc::socklen_t;
    // SAFETY: the kernel writes at most `length` bytes into `address`.
    check(unsafe {
        libc::getpeername(socket.as_raw_fd(), address.as_mut_ptr().cast(), &mut length)
    })?;
    Ok(length as usize)
}

/// The number of an error; one that has none counts as refused.
pub(super) fn number(error: &io::Error) -> i32 {
    error.raw_os_error().unwrap_or(libc::EPERM)
}

/// Send one message with these descriptors, waiting at most this long until the
/// other side has room for it.
pub(super) fn send_descriptors(
    socket: &OwnedFd,
    text: &[u8],
    descriptors: &[RawFd],
    patience: Duration,
) -> io::Result<()> {
    let size = size_of_val(descriptors) as u32;
    let mut part = libc::iovec {
        iov_base: text.as_ptr().cast_mut().cast(),
        iov_len: text.len(),
    };
    // Numbers of eight bytes have the alignment that a control message needs.
    // SAFETY: `CMSG_SPACE` only computes a size.
    let mut control = vec![0_u64; unsafe { libc::CMSG_SPACE(size) }.div_ceil(8) as usize];
    // SAFETY: the structure has only numbers and pointers, for which zero is a
    // value.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(&control[..]) as _;
    // SAFETY: `control` has room for one header and all descriptors, so the
    // first header exists and its data ends inside. `descriptors` is as long as
    // the copy.
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size) as _;
        std::ptr::copy_nonoverlapping(
            descriptors.as_ptr().cast::<u8>(),
            libc::CMSG_DATA(header),
            size as usize,
        );
        message.msg_controllen = libc::CMSG_SPACE(size) as _;
    }
    let deadline = Instant::now() + patience;
    loop {
        // SAFETY: `message` points to `part` and `control`, which outlive the
        // call, and the kernel only reads them.
        let sent = unsafe {
            libc::sendmsg(
                socket.as_raw_fd(),
                &message,
                libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
            )
        };
        if sent >= 0 {
            return if sent as usize == text.len() {
                Ok(())
            } else {
                Err(io::ErrorKind::WriteZero.into())
            };
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::Interrupted => continue,
            io::ErrorKind::WouldBlock => {}
            _ => return Err(error),
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let mut ready = [wait_for(socket, libc::POLLOUT)];
        poll(&mut ready, left.as_millis() as libc::c_int + 1)?;
    }
}

/// Receive the one descriptor that [`send_descriptors`] sent. `None` if the other
/// end was closed instead.
pub(super) fn receive_descriptor(socket: &OwnedFd) -> io::Result<Option<OwnedFd>> {
    let mut text = [0_u8; 1];
    let mut part = libc::iovec {
        iov_base: text.as_mut_ptr().cast(),
        iov_len: text.len(),
    };
    let mut control = [0_u64; 8];
    // SAFETY: as in `send_descriptors`.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(&control) as _;
    // SAFETY: `message` points to `part` and `control`, which outlive the call,
    // and tells the kernel their sizes.
    let received =
        unsafe { libc::recvmsg(socket.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) };
    if received < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel has written the headers that `CMSG_FIRSTHDR` finds. A
    // header of this type and length is followed by one descriptor, which is new
    // in this process.
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null()
            || (*header).cmsg_type != libc::SCM_RIGHTS
            || (*header).cmsg_len as usize != libc::CMSG_LEN(size_of::<RawFd>() as u32) as usize
        {
            return Ok(None);
        }
        let descriptor = libc::CMSG_DATA(header).cast::<RawFd>().read_unaligned();
        Ok(Some(OwnedFd::from_raw_fd(descriptor)))
    }
}

pub(super) fn wait_for(descriptor: &OwnedFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd: descriptor.as_raw_fd(),
        events,
        revents: 0,
    }
}

/// Wait until one of them is ready, or for this many milliseconds; -1 waits
/// without end.
pub(super) fn poll(descriptors: &mut [libc::pollfd], patience: libc::c_int) -> io::Result<()> {
    let count = descriptors.len() as libc::nfds_t;
    // SAFETY: the pointer and the count describe `descriptors`.
    match check(unsafe { libc::poll(descriptors.as_mut_ptr(), count, patience) }) {
        Err(error) if error.kind() != io::ErrorKind::Interrupted => Err(error),
        _ => Ok(()),
    }
}
