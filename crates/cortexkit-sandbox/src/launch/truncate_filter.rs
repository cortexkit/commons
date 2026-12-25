//! Stops truncation by name where Landlock can't.
//!
//! Before ABI 3, Landlock checks opening a file for writing, but not
//! `truncate(2)`, nor an open that truncates without asking for write access.
//! A program could empty any file of its user that way, wherever it lies. This
//! seccomp filter refuses both. It can't see which file is meant, so it refuses
//! them inside the writable folders as well; `ftruncate` and the usual
//! `O_WRONLY | O_TRUNC` need a writable descriptor, which Landlock does check,
//! and go on working.

use super::system_calls::{argument, jump, statement, ARCH, NATIVE_ARCH, NR};

fn program() -> Vec<libc::sock_filter> {
    let load = |offset| statement(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset);
    let answer = |value| statement(libc::BPF_RET | libc::BPF_K, value);
    let refuse = |errno: i32| answer(libc::SECCOMP_RET_ERRNO | errno as u32);
    // Skips the next instruction unless the loaded value is `value`.
    let only_if = |value| jump(libc::BPF_JEQ, value, 0, 1);

    // Another architecture's calls (32-bit programs) have other numbers.
    let mut filter = vec![
        load(ARCH),
        jump(libc::BPF_JEQ, NATIVE_ARCH, 1, 0),
        refuse(libc::ENOSYS),
        load(NR),
    ];
    // The x32 calls use the same architecture value with this bit set.
    #[cfg(target_arch = "x86_64")]
    filter.extend([jump(libc::BPF_JGE, 0x4000_0000, 0, 1), refuse(libc::ENOSYS)]);
    filter.extend([
        only_if(libc::SYS_truncate as u32),
        refuse(libc::EACCES),
        // Their flags lie in memory, where a filter can't read them. Callers
        // fall back to `openat` and ordinary reads and writes.
        only_if(libc::SYS_openat2 as u32),
        refuse(libc::ENOSYS),
        // Opens a file by number instead of by name. Only root may.
        only_if(libc::SYS_open_by_handle_at as u32),
        refuse(libc::EPERM),
        only_if(libc::SYS_io_uring_setup as u32),
        refuse(libc::ENOSYS),
    ]);
    let opens = [
        #[cfg(target_arch = "x86_64")]
        (libc::SYS_open, 1),
        (libc::SYS_openat, 2),
    ];
    for (call, flags) in opens {
        let truncate = libc::O_TRUNC as u32;
        // Access mode 3 asks for neither reading nor writing, and truncates.
        let neither = truncate | libc::O_ACCMODE as u32;
        filter.extend([
            jump(libc::BPF_JEQ, call as u32, 0, 7),
            load(argument(flags)),
            statement(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, neither),
            only_if(truncate | libc::O_RDONLY as u32),
            refuse(libc::EACCES),
            only_if(neither),
            refuse(libc::EACCES),
            answer(libc::SECCOMP_RET_ALLOW),
        ]);
    }
    filter.push(answer(libc::SECCOMP_RET_ALLOW));
    filter
}

/// Install the filter for this thread and every program it starts.
pub(super) fn install() -> Result<(), String> {
    super::system_calls::install(program())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::system_calls;

    fn answer(arch: u32, call: u32, arguments: [u32; 6]) -> u32 {
        system_calls::tests::answer(&program(), arch, call, arguments)
    }

    fn refused(errno: i32) -> u32 {
        libc::SECCOMP_RET_ERRNO | errno as u32
    }

    #[test]
    fn a_call_of_another_architecture_is_refused_whatever_its_number() {
        const I386: u32 = 0x4000_0003;
        const ARM: u32 = 0x4000_0028;
        for arch in [I386, ARM, 0] {
            for call in [0, 5, libc::SYS_read as u32, libc::SYS_truncate as u32] {
                assert_eq!(answer(arch, call, [0; 6]), refused(libc::ENOSYS));
            }
        }
        #[cfg(target_arch = "x86_64")]
        for call in [libc::SYS_read, libc::SYS_open, libc::SYS_truncate] {
            let x32 = 0x4000_0000 | call as u32;
            assert_eq!(answer(NATIVE_ARCH, x32, [0; 6]), refused(libc::ENOSYS));
        }
    }

    #[test]
    fn an_open_is_refused_only_when_it_truncates_without_write_access() {
        let open = |flags: i32| {
            let mut arguments = [0; 6];
            arguments[2] = flags as u32;
            answer(NATIVE_ARCH, libc::SYS_openat as u32, arguments)
        };
        let other = libc::O_CREAT | libc::O_CLOEXEC | libc::O_NOFOLLOW;
        for flags in [libc::O_RDONLY, libc::O_ACCMODE] {
            assert_eq!(open(flags | libc::O_TRUNC), refused(libc::EACCES));
            assert_eq!(open(flags | libc::O_TRUNC | other), refused(libc::EACCES));
            assert_eq!(open(flags | other), libc::SECCOMP_RET_ALLOW);
        }
        // Landlock checks these two itself.
        for flags in [libc::O_WRONLY, libc::O_RDWR] {
            assert_eq!(open(flags | libc::O_TRUNC), libc::SECCOMP_RET_ALLOW);
        }
        for call in [libc::SYS_ftruncate, libc::SYS_read, libc::SYS_unlinkat] {
            let arguments = [libc::O_TRUNC as u32; 6];
            assert_eq!(
                answer(NATIVE_ARCH, call as u32, arguments),
                libc::SECCOMP_RET_ALLOW
            );
        }
    }
}
