//! What the system call filters of a Linux launch share.
//!
//! A filter holds for the thread that installs it and for everything it starts.
//! Several filters add up: a call goes through only if every one of them lets it.

use std::os::fd::{FromRawFd, OwnedFd, RawFd};

#[cfg(target_arch = "x86_64")]
pub(crate) const NATIVE_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
pub(crate) const NATIVE_ARCH: u32 = 0xC000_00B7;
/// Calls have other numbers on every processor, and a filter with the wrong ones would let
/// through what it has to refuse. So there is none, and [`install`] says so.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) const NATIVE_ARCH: u32 = 0;

/// Offsets in the kernel's `struct seccomp_data`.
pub(crate) const NR: u32 = 0;
pub(crate) const ARCH: u32 = 4;

/// The low half of a system call argument; both supported platforms are
/// little-endian, and open flags fit into it.
pub(crate) const fn argument(index: u32) -> u32 {
    16 + 8 * index
}

pub(crate) fn statement(code: u32, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code: code as u16,
        jt: 0,
        jf: 0,
        k,
    }
}

pub(crate) fn jump(test: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter {
        code: (libc::BPF_JMP | test | libc::BPF_K) as u16,
        jt,
        jf,
        k,
    }
}

/// Install a filter for this thread and every program it starts.
pub(crate) fn install(filter: Vec<libc::sock_filter>) -> Result<(), String> {
    install_with(filter, |program| {
        // `prctl` reads whole registers, so its arguments must have that width.
        let mode = libc::SECCOMP_MODE_FILTER as libc::c_ulong;
        // SAFETY: this only changes this thread; the kernel copies the filter,
        // which outlives the call.
        unsafe { libc::prctl(libc::PR_SET_SECCOMP, mode, program) }.into()
    })
    .map(drop)
    .map_err(|error| error.to_string())
}

/// Install a filter as [`install`] does, and return the descriptor on which the
/// kernel reports the calls that the filter answers with `SECCOMP_RET_USER_NOTIF`.
/// Whoever holds it decides about them, so it must not reach the program. A
/// thread can have only one filter with such a descriptor.
pub(super) fn install_with_listener(filter: Vec<libc::sock_filter>) -> Result<OwnedFd, String> {
    install_with_listener_flags(filter, 0).map_err(|error| error.to_string())
}

pub(super) fn install_with_listener_flags(
    filter: Vec<libc::sock_filter>,
    extra_flags: libc::c_ulong,
) -> std::io::Result<OwnedFd> {
    let listener = install_with(filter, |program| {
        let mode = libc::SECCOMP_SET_MODE_FILTER as libc::c_ulong;
        let flags = libc::SECCOMP_FILTER_FLAG_NEW_LISTENER | extra_flags;
        // SAFETY: as in `install`; `prctl` has no way to ask for the descriptor.
        unsafe { libc::syscall(libc::SYS_seccomp, mode, flags, program) }
    })?;
    // SAFETY: the kernel returned a new descriptor that nobody else owns. It is
    // close-on-exec.
    Ok(unsafe { OwnedFd::from_raw_fd(listener as RawFd) })
}

fn install_with(
    mut filter: Vec<libc::sock_filter>,
    install: impl FnOnce(*const libc::sock_fprog) -> libc::c_long,
) -> std::io::Result<libc::c_long> {
    if NATIVE_ARCH == 0 {
        return Err(std::io::Error::other(
            "no system call filter for this processor",
        ));
    }
    let program = libc::sock_fprog {
        len: filter.len() as libc::c_ushort,
        filter: filter.as_mut_ptr(),
    };
    set_no_new_privs()?;
    let answer = install(&program);
    if answer >= 0 {
        return Ok(answer);
    }
    Err(std::io::Error::last_os_error())
}

pub(crate) fn set_no_new_privs() -> std::io::Result<()> {
    let (one, zero): (libc::c_ulong, libc::c_ulong) = (1, 0);
    // SAFETY: this only changes this thread, and only takes rights away.
    let result = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, one, zero, zero, zero) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What the filter answers to this call, computed here. Making the call
    /// itself would tell less: a machine with a filter of its own can end the
    /// program for some of them.
    pub(crate) fn answer(
        filter: &[libc::sock_filter],
        arch: u32,
        call: u32,
        arguments: [u32; 6],
    ) -> u32 {
        answer_wide(filter, arch, call, arguments.map(u64::from))
    }

    pub(crate) fn answer_wide(
        filter: &[libc::sock_filter],
        arch: u32,
        call: u32,
        arguments: [u64; 6],
    ) -> u32 {
        const RETURN: u32 = libc::BPF_RET | libc::BPF_K;
        const LOAD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
        const AND: u32 = libc::BPF_ALU | libc::BPF_AND | libc::BPF_K;
        const EQUAL: u32 = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
        const AT_LEAST: u32 = libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K;
        let read = |offset: u32| match offset {
            NR => call,
            ARCH => arch,
            _ => (arguments[(offset as usize - 16) / 8] >> ((offset & 4) * 8)) as u32,
        };
        let (mut at, mut value) = (0, 0);
        loop {
            let step = filter[at];
            at += 1;
            let holds = match u32::from(step.code) {
                RETURN => return step.k,
                LOAD => {
                    value = read(step.k);
                    continue;
                }
                AND => {
                    value &= step.k;
                    continue;
                }
                EQUAL => value == step.k,
                AT_LEAST => value >= step.k,
                other => panic!("unknown instruction {other:#x}"),
            };
            at += usize::from(if holds { step.jt } else { step.jf });
        }
    }
}
