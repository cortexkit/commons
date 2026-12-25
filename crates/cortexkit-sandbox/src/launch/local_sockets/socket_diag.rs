//! Asks the kernel under which names sockets were bound.
//!
//! The kernel keeps that name for as long as a socket lives, whatever becomes of
//! its file. It answers over a netlink socket (`unix_diag`), with every Unix
//! socket of this process's network namespace.

use super::kernel::{check, new_descriptor, number, poll, wait_for};
use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long the kernel may send nothing before that counts as no answer.
///
/// This isn't a limit for the whole answer, because no answer lets a connection
/// through. The command could exceed such a limit on purpose: every socket that it
/// opens makes the answer longer, and it can stop this process for a while.
const PATIENCE: Duration = Duration::from_secs(1);

/// How long the whole question may take, so that such an answer can't hold up a
/// connection without end. A kernel that is still sending does answer, so after
/// this the connection is refused.
const IN_ALL: Duration = Duration::from_secs(10);

/// The error for that, which the kernel doesn't use here.
const TOO_LONG: i32 = libc::ETIME;

/// The kernel never puts more into one piece of such an answer.
const PIECE: usize = 32 * 1024;

// From the kernel's headers `sock_diag.h`, `unix_diag.h` and `tcp_states.h`.
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const UDIAG_SHOW_NAME: u32 = 1;
const UDIAG_SHOW_VFS: u32 = 2;
const UNIX_DIAG_NAME: u16 = 0;
const UNIX_DIAG_VFS: u16 = 1;
/// Bound, but not listening: also every datagram socket without a peer.
const CLOSE: u32 = 7;
const LISTEN: u32 = 10;

/// The size of a message's header, and of the answer's fixed part after it.
const HEADER: usize = 16;

/// A socket that has a file, and the name that its program gave when it made it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Bound {
    pub file: FileNumbers,
    /// Empty if the kernel didn't send it.
    pub name: PathBuf,
}

/// How the kernel's answer names a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct FileNumbers {
    /// The low 32 bits.
    pub inode: u32,
    /// The file system's own number, as [`device`] writes it.
    pub device: u32,
}

/// The kernel's own way to write a device in 32 bits, which isn't `makedev`'s.
pub(super) fn device(major: u32, minor: u32) -> u32 {
    major << 20 | minor
}

/// Every bound socket whose file is `wanted`. `None` if the kernel doesn't answer
/// such questions. The error is this process's own trouble.
pub(super) fn bound(wanted: impl Fn(FileNumbers) -> bool) -> Result<Option<Vec<Bound>>, i32> {
    let until = Instant::now() + IN_ALL;
    collect(|| ask().and_then(|socket| receive(&socket, PATIENCE, until, &wanted)))
}

fn collect(mut answer: impl FnMut() -> Result<Answer, i32>) -> Result<Option<Vec<Bound>>, i32> {
    let mut found = Vec::new();
    // An answer during which the table changed may have left something out. What
    // was in it is true all the same.
    for _ in 0..2 {
        match unless_unanswered(answer())? {
            None => return Ok(None),
            Some(answer) => {
                found.extend(answer.found);
                if !answer.interrupted {
                    break;
                }
            }
        }
    }
    Ok(Some(found))
}

/// Tell a kernel that doesn't answer (no `unix_diag`, or a filter that closes
/// netlink) from a process that has run out of something, or of time. The second
/// must not count as the first, which lets a connection through: the command could
/// cause it. It has the same user as this process, for example, and may lower its
/// limit of open files.
fn unless_unanswered(answer: Result<Answer, i32>) -> Result<Option<Answer>, i32> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(
            errno @ (libc::EMFILE
            | libc::ENFILE
            | libc::ENOMEM
            | libc::ENOBUFS
            | libc::EBADMSG
            | TOO_LONG),
        ) => Err(errno),
        Err(_) => Ok(None),
    }
}

/// Send the question.
fn ask() -> Result<OwnedFd, i32> {
    let mut question = Vec::with_capacity(40);
    let flags = libc::NLM_F_REQUEST | libc::NLM_F_DUMP;
    // The header: length, type, flags, sequence number, sender.
    question.extend_from_slice(&40_u32.to_ne_bytes());
    question.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    question.extend_from_slice(&(flags as u16).to_ne_bytes());
    question.extend_from_slice(&[0; 8]);
    // `unix_diag_req`: family and three empty bytes, states, inode, what to show,
    // cookie. The inode and the cookie are for questions about one socket.
    question.extend_from_slice(&[libc::AF_UNIX as u8, 0, 0, 0]);
    question.extend_from_slice(&(1_u32 << LISTEN | 1 << CLOSE).to_ne_bytes());
    question.extend_from_slice(&[0; 4]);
    question.extend_from_slice(&(UDIAG_SHOW_NAME | UDIAG_SHOW_VFS).to_ne_bytes());
    question.extend_from_slice(&[0; 8]);

    // SAFETY: the first call returns a new descriptor or an error. The structure
    // has only numbers, for which zero is a value; it and `question` outlive the
    // calls, which are told their sizes.
    unsafe {
        let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC;
        let made = libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_SOCK_DIAG);
        let socket = new_descriptor(made.into()).map_err(|error| number(&error))?;
        // Address zero is the kernel. A connected socket takes nothing from others.
        let mut kernel: libc::sockaddr_nl = std::mem::zeroed();
        kernel.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        check(libc::connect(
            socket.as_raw_fd(),
            (&raw const kernel).cast(),
            size_of_val(&kernel) as libc::socklen_t,
        ))
        .map_err(|error| number(&error))?;
        let sent = libc::send(
            socket.as_raw_fd(),
            question.as_ptr().cast(),
            question.len(),
            libc::MSG_NOSIGNAL,
        );
        if sent < 0 {
            return Err(number(&io::Error::last_os_error()));
        }
        Ok(socket)
    }
}

/// Read the answer to its end.
fn receive(
    socket: &OwnedFd,
    patience: Duration,
    until: Instant,
    wanted: &impl Fn(FileNumbers) -> bool,
) -> Result<Answer, i32> {
    let mut answer = Answer::default();
    let mut bytes = vec![0_u8; PIECE];
    let mut last = Instant::now();
    while !answer.done {
        if Instant::now() >= until {
            return Err(TOO_LONG);
        }
        // Taken before the look, so that the last look comes after all the time.
        let left = patience.saturating_sub(last.elapsed());
        // SAFETY: the pointer and the length describe `bytes`. With `MSG_TRUNC` the
        // kernel returns the length that the piece had, also if it was longer.
        let length = unsafe {
            libc::recv(
                socket.as_raw_fd(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                libc::MSG_DONTWAIT | libc::MSG_TRUNC,
            )
        };
        if length >= 0 {
            let piece = bytes.get(..length as usize).ok_or(libc::EBADMSG)?;
            answer.read(piece, wanted)?;
            last = Instant::now();
            continue;
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::Interrupted => continue,
            io::ErrorKind::WouldBlock => {}
            _ => return Err(number(&error)),
        }
        if left.is_zero() {
            return Err(libc::ETIMEDOUT);
        }
        let mut ready = [wait_for(socket, libc::POLLIN)];
        poll(&mut ready, left.as_millis() as libc::c_int + 1).map_err(|error| number(&error))?;
    }
    Ok(answer)
}

/// What has been read of an answer. It comes in pieces of several messages.
#[derive(Debug, Default, PartialEq)]
struct Answer {
    found: Vec<Bound>,
    /// The kernel's table changed meanwhile, so that something may be missing.
    interrupted: bool,
    done: bool,
}

impl Answer {
    /// Fails with the kernel's error, or with `EBADMSG` if a message is cut off.
    /// The rest of such an answer is unknown, so it can't let a connection through.
    fn read(&mut self, piece: &[u8], wanted: &impl Fn(FileNumbers) -> bool) -> Result<(), i32> {
        let mut rest = piece;
        while !rest.is_empty() && !self.done {
            let length = u32_at(rest, 0)? as usize;
            let kind = u16_at(rest, 4)?;
            let flags = u16_at(rest, 6)?;
            let body = rest.get(HEADER..length).ok_or(libc::EBADMSG)?;
            rest = after(rest, length);
            self.interrupted |= flags & libc::NLM_F_DUMP_INTR as u16 != 0;
            match i32::from(kind) {
                // Both carry an error number below zero, or zero for none. Old
                // kernels end an answer without a number.
                libc::NLMSG_ERROR => failure(body)?,
                libc::NLMSG_DONE => {
                    if !body.is_empty() {
                        failure(body)?;
                    }
                    self.done = true;
                }
                _ if kind == SOCK_DIAG_BY_FAMILY => {
                    self.found
                        .extend(socket(body)?.filter(|bound| wanted(bound.file)));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn failure(body: &[u8]) -> Result<(), i32> {
    match u32_at(body, 0)? as i32 {
        errno @ ..0 => Err(errno.saturating_neg()),
        _ => Ok(()),
    }
}

/// One socket of the answer: a fixed part and then attributes, each with its
/// length and its kind before the value. `None` if it has no file.
fn socket(body: &[u8]) -> Result<Option<Bound>, i32> {
    let mut rest = body.get(HEADER..).ok_or(libc::EBADMSG)?;
    let (mut file, mut name) = (None, PathBuf::new());
    while !rest.is_empty() {
        let length = usize::from(u16_at(rest, 0)?);
        let kind = u16_at(rest, 2)? & libc::NLA_TYPE_MASK as u16;
        let value = rest.get(4..length).ok_or(libc::EBADMSG)?;
        rest = after(rest, length);
        match kind {
            UNIX_DIAG_NAME => {
                // A name that fills the whole address may come without the zero.
                let end = value.iter().position(|byte| *byte == 0);
                name = OsStr::from_bytes(&value[..end.unwrap_or(value.len())]).into();
            }
            UNIX_DIAG_VFS => {
                file = Some(FileNumbers {
                    inode: u32_at(value, 0)?,
                    device: u32_at(value, 4)?,
                });
            }
            _ => {}
        }
    }
    Ok(file.map(|file| Bound { file, name }))
}

/// What follows a part of this length. Parts start at multiples of four bytes.
fn after(bytes: &[u8], length: usize) -> &[u8] {
    bytes.get(length.next_multiple_of(4)..).unwrap_or_default()
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, i32> {
    let bytes = bytes.get(at..at + 2).ok_or(libc::EBADMSG)?;
    Ok(u16::from_ne_bytes([bytes[0], bytes[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, i32> {
    let bytes = bytes.get(at..at + 4).ok_or(libc::EBADMSG)?;
    Ok(u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixDatagram;

    const FILE: FileNumbers = FileNumbers {
        inode: 7,
        device: 0x0080_0002,
    };

    fn message(kind: u16, flags: u16, body: &[u8]) -> Vec<u8> {
        let mut bytes = ((HEADER + body.len()) as u32).to_ne_bytes().to_vec();
        bytes.extend_from_slice(&kind.to_ne_bytes());
        bytes.extend_from_slice(&flags.to_ne_bytes());
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(body);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
    }

    fn attribute(kind: u16, value: &[u8]) -> Vec<u8> {
        let mut bytes = ((4 + value.len()) as u16).to_ne_bytes().to_vec();
        bytes.extend_from_slice(&kind.to_ne_bytes());
        bytes.extend_from_slice(value);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
    }

    fn name(value: &[u8]) -> Vec<u8> {
        attribute(UNIX_DIAG_NAME, value)
    }

    fn file(numbers: FileNumbers) -> Vec<u8> {
        let mut value = numbers.inode.to_ne_bytes().to_vec();
        value.extend_from_slice(&numbers.device.to_ne_bytes());
        attribute(UNIX_DIAG_VFS, &value)
    }

    fn entry(attributes: &[Vec<u8>]) -> Vec<u8> {
        let mut body = vec![0; HEADER];
        attributes
            .iter()
            .for_each(|value| body.extend_from_slice(value));
        message(SOCK_DIAG_BY_FAMILY, libc::NLM_F_MULTI as u16, &body)
    }

    fn done() -> Vec<u8> {
        message(libc::NLMSG_DONE as u16, 0, &[0; 4])
    }

    fn failed(errno: i32) -> Vec<u8> {
        let mut body = (-errno).to_ne_bytes().to_vec();
        body.extend_from_slice(&[0; HEADER]);
        message(libc::NLMSG_ERROR as u16, 0, &body)
    }

    fn found(name: &str) -> Bound {
        Bound {
            file: FILE,
            name: name.into(),
        }
    }

    fn read(pieces: &[Vec<u8>]) -> Result<Answer, i32> {
        let mut answer = Answer::default();
        for piece in pieces {
            answer.read(piece, &|file| file == FILE)?;
        }
        Ok(answer)
    }

    #[test]
    fn an_answer_is_read_through_all_its_messages() {
        let other = FileNumbers { inode: 8, ..FILE };
        let elsewhere = FileNumbers { device: 1, ..FILE };
        let pieces = [
            [
                entry(&[name(b"/a\0"), file(FILE)]),
                entry(&[name(b"/other\0"), file(other)]),
                entry(&[name(b"/elsewhere\0"), file(elsewhere)]),
            ]
            .concat(),
            // Attributes in another order, and one that this doesn't know.
            entry(&[attribute(6, &[0]), file(FILE), name(b"/without-zero")]),
            [entry(&[name(b"relative\0"), file(FILE)]), done()].concat(),
        ];
        let expected = Answer {
            found: ["/a", "/without-zero", "relative"].map(found).into(),
            interrupted: false,
            done: true,
        };
        assert_eq!(read(&pieces), Ok(expected));
        assert!(!read(&pieces[..2]).unwrap().done);
    }

    #[test]
    fn an_attribute_that_is_missing_makes_no_name_up() {
        let pieces = [
            entry(&[]),
            entry(&[name(b"/no-file\0")]),
            entry(&[name(b"\0abstract")]),
            entry(&[file(FILE)]),
        ];
        assert_eq!(read(&pieces).unwrap().found, [found("")]);
    }

    #[test]
    fn a_message_that_is_cut_off_is_no_answer_to_rely_on() {
        let whole = entry(&[name(b"/a\0"), file(FILE)]);
        for length in 1..whole.len() {
            let cut = whole[..length].to_vec();
            assert_eq!(read(&[cut]), Err(libc::EBADMSG), "{length}");
        }
        // Here the message says a length that fits, and what is in it doesn't.
        let full = [name(b"/a\0"), file(FILE)].concat();
        for length in 1..full.len() {
            let result = read(&[entry(&[full[..length].to_vec()])]);
            // After the whole name, with or without its padding, only the file is
            // missing.
            if matches!(length, 7 | 8) {
                assert_eq!(result.unwrap().found, []);
            } else {
                assert_eq!(result, Err(libc::EBADMSG), "{length}");
            }
        }
        // A length of zero must not go round for ever.
        assert_eq!(read(&[vec![0; 32]]), Err(libc::EBADMSG));
    }

    #[test]
    fn the_kernels_errors_and_its_mark_for_a_changed_table_are_seen() {
        assert_eq!(read(&[failed(libc::ENOENT)]), Err(libc::ENOENT));
        let at_the_end = message(libc::NLMSG_DONE as u16, 0, &(-libc::ENOMEM).to_ne_bytes());
        assert_eq!(read(&[at_the_end]), Err(libc::ENOMEM));
        let empty_end = message(libc::NLMSG_DONE as u16, 0, &[]);
        assert!(read(&[empty_end]).unwrap().done);
        let interrupted = message(
            libc::NLMSG_DONE as u16,
            libc::NLM_F_DUMP_INTR as u16,
            &[0; 4],
        );
        assert!(read(&[interrupted]).unwrap().interrupted);
    }

    #[test]
    fn only_a_kernel_that_doesnt_answer_counts_as_unanswered() {
        for errno in [
            libc::ENOENT,
            libc::EPERM,
            libc::EPROTONOSUPPORT,
            libc::ETIMEDOUT,
        ] {
            assert_eq!(unless_unanswered(Err(errno)), Ok(None), "{errno}");
        }
        for errno in [
            libc::EMFILE,
            libc::ENFILE,
            libc::ENOMEM,
            libc::ENOBUFS,
            TOO_LONG,
        ] {
            assert_eq!(unless_unanswered(Err(errno)), Err(errno), "{errno}");
        }
    }

    #[test]
    fn an_interrupted_answer_is_asked_for_once_more() {
        let answer = |name, interrupted| Answer {
            found: vec![found(name)],
            interrupted,
            done: true,
        };
        for (second, name) in [(false, "/whole"), (true, "/again-interrupted")] {
            let mut answers = vec![answer("/never", false), answer(name, second)];
            answers.push(answer("/first", true));
            let sockets = collect(|| Ok(answers.pop().unwrap()));
            assert_eq!(sockets, Ok(Some(vec![found("/first"), found(name)])));
        }
        let mut answers = vec![answer("/never", false), answer("/only", false)];
        let sockets = collect(|| Ok(answers.pop().unwrap()));
        assert_eq!(sockets, Ok(Some(vec![found("/only")])));
    }

    /// One end of a pair stands for the kernel.
    #[test]
    fn silence_ends_the_wait_and_so_does_an_answer_without_end() {
        let patience = Duration::from_millis(400);
        let started = Instant::now();
        let (kernel, socket) = UnixDatagram::pair().unwrap();
        let socket = socket.into();
        let late = started + Duration::from_secs(60);
        let silent = receive(&socket, patience, late, &|_| true);
        assert_eq!(silent, Err(libc::ETIMEDOUT));
        assert!(started.elapsed() >= patience);

        // Longer than the patience in all, but never silent for so long.
        let pause = patience / 4;
        let started = Instant::now();
        let sender = std::thread::spawn(move || {
            for _ in 0..6 {
                std::thread::sleep(pause);
                kernel.send(&entry(&[name(b"/a\0"), file(FILE)])).unwrap();
            }
            kernel.send(&done()).unwrap();
        });
        let answer = receive(&socket, patience, late, &|_| true).unwrap();
        sender.join().unwrap();
        assert_eq!(answer.found.len(), 6);
        assert!(started.elapsed() > patience);

        // The kernel never falls silent, and never comes to an end.
        let (kernel, socket) = UnixDatagram::pair().unwrap();
        let sender = std::thread::spawn(move || {
            while kernel.send(&entry(&[name(b"/a\0"), file(FILE)])).is_ok() {
                std::thread::sleep(pause / 10);
            }
        });
        let started = Instant::now();
        let endless = receive(&socket.into(), patience, started + patience, &|_| true);
        assert_eq!(endless, Err(TOO_LONG));
        assert!(started.elapsed() >= patience);
        sender.join().unwrap();
    }
}
