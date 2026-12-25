//! Keeps a command away from the kernel's key memory.
//!
//! Linux keeps one keyring for each user, and every program of that user can read what
//! lies in it, whatever its folders, its user namespace or its session look like. Programs
//! keep keys there, CortexKit's vault on a server among them. A system call filter is the
//! only thing that separates a command from it, so the three calls that lead there answer
//! "not permitted".

use super::system_calls::{jump, statement, ARCH, NR};

/// The value with which the kernel names the calls of a kind of program, and its numbers for
/// `add_key`, `request_key` and `keyctl`. A processor also runs the older kind, with numbers
/// of its own, and those programs reach the same keyring.
#[cfg(target_arch = "x86_64")]
const KINDS: [(u32, [u32; 3]); 2] = [
    (super::system_calls::NATIVE_ARCH, [248, 249, 250]),
    (0x4000_0003, [286, 287, 288]),
];
#[cfg(target_arch = "aarch64")]
const KINDS: [(u32, [u32; 3]); 2] = [
    (super::system_calls::NATIVE_ARCH, [217, 218, 219]),
    (0x4000_0028, [309, 310, 311]),
];
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const KINDS: [(u32, [u32; 3]); 0] = [];

/// The x32 calls carry the value of the ordinary ones, and this bit in the number.
const X32: u32 = 0x4000_0000;

fn program() -> Vec<libc::sock_filter> {
    let load = |offset| statement(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset);
    let answer = |value| statement(libc::BPF_RET | libc::BPF_K, value);
    let refuse = answer(libc::SECCOMP_RET_ERRNO | libc::EPERM as u32);

    let mut filter = vec![load(ARCH)];
    for (kind, calls) in KINDS {
        let mut block = vec![
            load(NR),
            statement(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, !X32),
        ];
        for call in calls {
            block.extend([jump(libc::BPF_JEQ, call, 0, 1), refuse]);
        }
        block.push(answer(libc::SECCOMP_RET_ALLOW));
        // Another kind of program skips the block.
        filter.push(jump(libc::BPF_JEQ, kind, 0, block.len() as u8));
        filter.extend(block);
    }
    // No other kind runs on these processors.
    filter.push(refuse);
    filter
}

/// Close the key memory for this thread and every program it starts.
pub(super) fn install() -> Result<(), String> {
    super::system_calls::install(program())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::system_calls::{self, NATIVE_ARCH};

    const REFUSED: u32 = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;

    fn answer(kind: u32, call: u32) -> u32 {
        system_calls::tests::answer(&program(), kind, call, [0; 6])
    }

    #[test]
    fn the_key_memory_is_closed_for_every_kind_of_program_and_nothing_else_is() {
        let ordinary = [libc::SYS_add_key, libc::SYS_request_key, libc::SYS_keyctl];
        for call in ordinary {
            assert_eq!(answer(NATIVE_ARCH, call as u32), REFUSED);
        }
        let older = KINDS[1].0;
        for (kind, calls) in KINDS {
            assert_eq!(calls.map(|call| answer(kind, call)), [REFUSED; 3]);
            let numbers = (0..1024).filter(|call| !calls.contains(call));
            for call in numbers {
                let allowed = libc::SECCOMP_RET_ALLOW;
                assert_eq!(answer(kind, call), allowed, "kind {kind:#x}, call {call}");
            }
        }
        // The numbers as the kernel's own tables have them. The loop above takes them from
        // the table that it checks, and would not notice a wrong one.
        #[cfg(target_arch = "x86_64")]
        let known = [
            (0xC000_003E, [248, 249, 250]),
            (0x4000_0003, [286, 287, 288]),
        ];
        #[cfg(target_arch = "aarch64")]
        let known = [
            (0xC000_00B7, [217, 218, 219]),
            (0x4000_0028, [309, 310, 311]),
        ];
        for (kind, calls) in known {
            for call in calls {
                assert_eq!(answer(kind, call), REFUSED, "kind {kind:#x}, call {call}");
            }
        }
        // The number of one kind means something else for the other one.
        assert_eq!(
            answer(older, libc::SYS_keyctl as u32),
            libc::SECCOMP_RET_ALLOW
        );
        for kind in [0, 1, 0xC000_0015] {
            assert_eq!(
                answer(kind, libc::SYS_read as u32),
                REFUSED,
                "kind {kind:#x}"
            );
        }
        #[cfg(target_arch = "x86_64")]
        for call in ordinary {
            assert_eq!(answer(NATIVE_ARCH, X32 | call as u32), REFUSED);
        }
    }
}
