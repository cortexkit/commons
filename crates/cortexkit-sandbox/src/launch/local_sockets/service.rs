//! The process between the launcher and the command that carries out the
//! command's `connect` calls.
//!
//! It is an ancestor of every program of the command. Only so may it read their
//! memory and copy their sockets where Yama restricts that to descendants. As
//! the child subreaper it stays one when a program's parent ends.

use super::connect::{Pending, Rules};
use super::delete::Deletes;
use super::delete_pool::Pool;
use super::filter;
use super::kernel::{self, check, new_descriptor, wait_for, Listener};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// How many calls are carried out at once. More wait.
const AT_ONCE: usize = 256;
/// Enough for a path and an address, and little enough for that many threads.
const STACK: usize = 256 * 1024;

pub(super) struct Service {
    listener: Arc<Listener>,
    rules: Option<Arc<Rules>>,
    deletes: Option<Arc<Deletes>>,
    /// Readable when a child has ended.
    children: OwnedFd,
    slots: Arc<Slots>,
    receiver_failed: Arc<AtomicBool>,
    command: libc::pid_t,
    /// Takes the command's wait status. Gone once it has.
    status: Option<OwnedFd>,
}

/// Readable when a call has been carried out.
#[derive(Debug)]
struct Slots {
    used: AtomicUsize,
    freed: OwnedFd,
}

struct Slot(Arc<Slots>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.used.fetch_sub(1, Ordering::AcqRel);
        self.0.wake();
    }
}

impl Slots {
    fn wake(&self) {
        let one = 1_u64;
        // SAFETY: an event descriptor takes one number of eight bytes. If the
        // counter saturates it has already woken its reader.
        unsafe { libc::write(self.freed.as_raw_fd(), (&raw const one).cast(), 8) };
    }
}

/// Descriptors that the service makes before it starts the command.
pub(super) struct Wakers {
    children: OwnedFd,
    freed: OwnedFd,
}

impl Wakers {
    /// `SIGCHLD` must be blocked already.
    pub fn new() -> io::Result<Self> {
        // SAFETY: the set is initialized by `sigemptyset`, and both calls return
        // a new descriptor.
        unsafe {
            let mut signals = std::mem::zeroed();
            libc::sigemptyset(&mut signals);
            libc::sigaddset(&mut signals, libc::SIGCHLD);
            let flags = libc::SFD_CLOEXEC | libc::SFD_NONBLOCK;
            Ok(Self {
                children: new_descriptor(libc::signalfd(-1, &signals, flags).into())?,
                freed: new_descriptor(
                    libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK).into(),
                )?,
            })
        }
    }

    pub fn descriptors(&self) -> [&OwnedFd; 2] {
        [&self.children, &self.freed]
    }
}

impl Service {
    pub fn new(
        listener: OwnedFd,
        rules: Option<Rules>,
        deletes: Option<Deletes>,
        wakers: Wakers,
        command: libc::pid_t,
        status: OwnedFd,
    ) -> Self {
        Self {
            listener: Arc::new(Listener(listener)),
            rules: rules.map(Arc::new),
            deletes: deletes.map(Arc::new),
            children: wakers.children,
            slots: Arc::new(Slots {
                used: AtomicUsize::new(0),
                freed: wakers.freed,
            }),
            receiver_failed: Arc::new(AtomicBool::new(false)),
            command,
            status: Some(status),
        }
    }

    /// Answer calls until no process has the filter any more. A program that the
    /// command leaves behind keeps its network that way.
    pub fn run(mut self) -> io::Result<()> {
        if self.deletes.is_some() {
            self.dispatch()?;
        }
        loop {
            // Only this thread takes a slot, so the number can't grow meanwhile.
            let full = self.slots.used.load(Ordering::Acquire) >= AT_ONCE;
            let calls = if full || self.deletes.is_some() {
                0
            } else {
                libc::POLLIN
            };
            let mut ready = [
                wait_for(&self.listener.0, calls),
                wait_for(&self.children, libc::POLLIN),
                wait_for(&self.slots.freed, libc::POLLIN),
            ];
            kernel::poll(&mut ready, -1)?;
            let [calls, children, freed] = ready.map(|descriptor| descriptor.revents);
            if children != 0 {
                empty(&self.children);
                self.reap()?;
            }
            if freed != 0 {
                empty(&self.slots.freed);
                if self.receiver_failed.load(Ordering::Acquire) {
                    // Report before the service exits; a worker could still
                    // be in uninterruptible filesystem I/O as we shut down.
                    self.tell_launcher(crate::SANDBOX_UNAVAILABLE_EXIT_CODE << 8);
                    return Err(io::Error::other("seccomp notification receiver stopped"));
                }
            }
            if calls & libc::POLLIN != 0 {
                self.take_call()?;
            } else if calls != 0 {
                // The command had the filter, so it has ended.
                return self.report_end();
            }
        }
    }

    fn take_call(&self) -> io::Result<()> {
        let Some(call) = self.listener.receive()? else {
            return Ok(());
        };
        let pending = Pending::new(self.listener.clone(), call);
        self.slots.used.fetch_add(1, Ordering::AcqRel);
        let slot = Slot(self.slots.clone());
        let rules = self
            .rules
            .clone()
            .expect("socket-only service has socket rules");
        // Without a thread the closure is dropped, and the call is refused with it.
        let _ = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || {
                let _slot = slot;
                pending.carry_out(&rules);
            });
        Ok(())
    }

    /// Keep receipt off the wait-status thread. A queued notification can
    /// disappear between poll and ioctl, and the next receive may then sleep.
    /// Deletes and connects also get separate worker limits: a filesystem
    /// that doesn't answer must not consume any of the connection slots.
    fn dispatch(&self) -> io::Result<()> {
        let listener = self.listener.clone();
        let deletes = self.deletes.clone().expect("delete dispatcher has rules");
        let rules = self.rules.clone();
        let sockets = self.slots.clone();
        let failed = self.receiver_failed.clone();
        listener.prefer_current_cpu();
        let pool = Pool::new(listener.clone(), deletes, AT_ONCE, STACK);
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || loop {
                let call = match listener.receive() {
                    Ok(Some(call)) => call,
                    Ok(None) => continue,
                    Err(_) => {
                        failed.store(true, Ordering::Release);
                        sockets.wake();
                        return;
                    }
                };
                if let Some(remove) = filter::remove(call) {
                    if !pool.enqueue(call, remove) {
                        listener.answer(call.id, Err(libc::EAGAIN));
                    }
                } else if let Some(rules) = &rules {
                    if sockets.used.load(Ordering::Acquire) >= AT_ONCE {
                        listener.answer(call.id, Err(libc::EAGAIN));
                        continue;
                    }
                    let pending = Pending::new(listener.clone(), call);
                    sockets.used.fetch_add(1, Ordering::AcqRel);
                    let slot = Slot(sockets.clone());
                    let rules = rules.clone();
                    let _ = std::thread::Builder::new()
                        .stack_size(STACK)
                        .spawn(move || {
                            let _slot = slot;
                            pending.carry_out(&rules);
                        });
                } else {
                    listener.answer(call.id, Err(libc::EPERM));
                }
            })
            .map(drop)
    }

    /// Clear away every child that has ended. Until then, older kernels count it
    /// among those that have the filter.
    fn reap(&mut self) -> io::Result<()> {
        loop {
            let mut status = 0;
            // SAFETY: the kernel writes one number into `status`.
            let child = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if child <= 0 {
                return Ok(());
            }
            if child == self.command {
                self.tell_launcher(status);
            }
        }
    }

    fn report_end(mut self) -> io::Result<()> {
        if self.status.is_some() {
            let status = wait_for_end(self.command)?;
            self.tell_launcher(status);
        }
        Ok(())
    }

    fn tell_launcher(&mut self, status: libc::c_int) {
        if let Some(launcher) = self.status.take() {
            tell(&launcher, status);
            if let Some(deletes) = &self.deletes {
                let mut launcher = std::fs::File::from(launcher);
                let (count, first) = deletes.report();
                let _ = launcher.write_all(&count.to_ne_bytes());
                if let Some(first) = first {
                    let _ = launcher.write_all(first.as_os_str().as_bytes());
                }
            }
        }
    }
}

/// Pass a wait status on. A launcher that has been killed doesn't take it.
pub(super) fn tell(launcher: &OwnedFd, status: libc::c_int) {
    let bytes = status.to_ne_bytes();
    // SAFETY: the pointer and the length describe `bytes`. So few bytes go into a
    // pipe in one piece.
    unsafe { libc::write(launcher.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
}

/// Wait until this child has ended, and return its wait status.
pub(super) fn wait_for_end(child: libc::pid_t) -> io::Result<libc::c_int> {
    let mut status = 0;
    loop {
        // SAFETY: the kernel writes one number into `status`.
        match check(unsafe { libc::waitpid(child, &mut status, 0) }) {
            Ok(_) => return Ok(status),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Read a descriptor that only wakes until it has nothing more.
fn empty(waker: &OwnedFd) {
    let mut bytes = [0_u8; size_of::<libc::signalfd_siginfo>()];
    // SAFETY: the pointer and the length describe `bytes`, and the descriptor
    // doesn't block.
    while unsafe { libc::read(waker.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len()) } > 0 {}
}
