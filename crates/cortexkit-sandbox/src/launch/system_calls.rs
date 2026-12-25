//! What the system call filters of a Linux launch share.
//!
//! A filter holds for the thread that installs it and for everything it starts.
//! Several filters add up: a call goes through only if every one of them lets it.

#[cfg(target_arch = "x86_64")]
pub(super) const NATIVE_ARCH: u32 = 0xC000_003E;
#[cfg(target_arch = "aarch64")]
pub(super) const NATIVE_ARCH: u32 = 0xC000_00B7;
/// Calls have other numbers on every processor, and a filter with the wrong ones would let
/// through what it has to refuse. So there is none, and [`install`] says so.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(super) const NATIVE_ARCH: u32 = 0;

/// Offsets in the kernel's `struct seccomp_data`.
pub(super) const NR: u32 = 0;
pub(super) const ARCH: u32 = 4;

/// The low half of a system call argument; both supported platforms are
/// little-endian, and open flags fit into it.
pub(super) const fn argument(index: u32) -> u32 {
    16 + 8 * index
}

pub(super) fn statement(code: u32, k: u32) -> libc::sock_filter {
    libc::sock_filter {
        code: code as u16,
        jt: 0,
        jf: 0,
        k,
    }
}

pub(super) fn jump(test: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
    libc::sock_filter {
        code: (libc::BPF_JMP | test | libc::BPF_K) as u16,
        jt,
        jf,
        k,
    }
}

/// Install a filter for this thread and every program it starts.
pub(super) fn install(mut filter: Vec<libc::sock_filter>) -> Result<(), String> {
    if NATIVE_ARCH == 0 {
        return Err("no system call filter for this processor".into());
    }
    let program = libc::sock_fprog {
        len: filter.len() as libc::c_ushort,
        filter: filter.as_mut_ptr(),
    };
    // `prctl` reads whole registers, so its arguments must have that width.
    let (one, zero): (libc::c_ulong, libc::c_ulong) = (1, 0);
    // SAFETY: both calls only change this thread; the kernel copies the filter,
    // which outlives the call.
    let installed = unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, one, zero, zero, zero) == 0
            && libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER as libc::c_ulong,
                &program as *const libc::sock_fprog,
            ) == 0
    };
    if installed {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(test)]
pub(super) mod tests {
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
        const RETURN: u32 = libc::BPF_RET | libc::BPF_K;
        const LOAD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
        const AND: u32 = libc::BPF_ALU | libc::BPF_AND | libc::BPF_K;
        const EQUAL: u32 = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
        const AT_LEAST: u32 = libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K;
        let read = |offset: u32| match offset {
            NR => call,
            ARCH => arch,
            _ => arguments[(offset as usize - 16) / 8],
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
