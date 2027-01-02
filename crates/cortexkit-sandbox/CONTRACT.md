# Pipe-only helper contract

`start_confined_helper` starts one **trusted executable** for processing
untrusted input. It never falls back to running the input processor without
confinement. On Unix the helper runs trusted initialization outside the
sandbox, and it must call `ready_confined_helper` before accessing any
untrusted data. On Windows the sandbox applies before the first thread runs;
the same call checks the process token from the inside. In either case the
caller's stdout reader starts immediately after the consumed readiness byte.
The byte is a protocol between trusted code, not attestation of an arbitrary
executable. Program paths and arguments must be trusted, not drawn from input.

| Boundary | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Startup | x86-64/AArch64; needs `close_range` with `CLOSE_RANGE_CLOEXEC` (Linux 5.11 or compatible backport) and the existing self-confinement facilities | Seatbelt and caller-side resource monitoring; startup is refused if the caller cannot make the initial reading | x64/Arm64; requires a less privileged AppContainer (LPAC), no capabilities, child-process restriction, Win32k lockdown, and other listed launch mitigations |
| Inheritance | stdin/stdout pipes only; stderr to the null device or a third pipe; no environment variables; working directory `/` | Same; refuses when the inherited descriptor inventory cannot be bounded | Explicit handle list and the same three stream choices. Environment is limited to the OS-derived `SystemRoot` and private profile paths for `LOCALAPPDATA`, `TEMP` and `TMP`; working directory is the staged executable's digest directory. |
| Files and registry | No new file opens after readiness | No new file opens after readiness | No ambient user-file or user-hive grant; executable and OS resources explicitly accessible to LPAC remain readable. May write into its own profile folder, which is deleted afterwards. Windows object ACLs and host configuration still apply; this is not a blanket denial of every host object. |
| Network and local IPC | No new sockets | Seatbelt denies network communication; private local socket pairs within the process are possible | No network capabilities or loopback exemptions are added; access to host IPC depends on its Windows object permissions. AppContainer-local objects are not a host IPC channel. |
| Other processes | Cannot spawn, inspect, or signal another process | Cannot spawn or inspect another process through the Seatbelt policy. Some process existence and termination information remains observable. | Cannot spawn; access to process handles is restricted by AppContainer and object ACLs. This is not a private process namespace. |
| UI and executable memory | No desktop connections or new executable mappings | No desktop connections; this API does not prevent new executable anonymous memory | Win32k lockdown (including windows and clipboard); strict handle checks, no legacy fonts or extension points, no remote or low-integrity images, no dynamic code unless `allow_dynamic_code` is set |
| Memory bound | Hard virtual address-space limit, `RLIMIT_AS` | Caller samples physical footprint about every 50 ms and kills if it exceeds the budget. The helper can overshoot between samples or while the caller is unscheduled; no monitor remains if the caller is killed. | Hard job commit limit, not total address space or every kind of mapping |
| Optional CPU bound | Kernel process CPU limit rounded up to seconds | `RLIMIT_CPU` and caller-side CPU sampling about four times a second. A helper can overrun by a sampling interval or longer if the caller is unscheduled. The monitor stops if the caller is killed. | Kernel job user-mode CPU limit |
| Caller disappears | Linux parent-death signal kills the helper if the spawning thread exits, including when the caller process dies | No kernel parent-death coupling is added: the pipes close and the helper must exit on EOF or a broken pipe. A helper ignoring pipe closure can survive the caller. | Kernel closes the caller's job handle and kills the helper; the job is assigned atomically at process creation |

The three systems do not hide clocks, resource pressure, or timing side
channels. This API is not a virtual machine and does not defend against an OS
vulnerability, a privileged host, or compromise of the trusted caller or its
helper before readiness on Unix. The caller must parse and bound replies as
untrusted data, set its own wall-clock deadline, and drain piped output to
avoid deadlock. A wait deadline expiring does not kill the process; dropping
the returned object does. Treat the helper's exit as the end of the session.
An exit does not imply a successful reply; check the status and the reply.

On Linux and Windows, an allocation over the memory cap generally **fails
without terminating the helper**. A limit is reported as an end reason only if
observed to cause termination; ordinary exit status does not establish why an
allocation failed.

## Concurrent launches

On Windows, no helper handle is ever inheritable in the caller, including when
unrelated `std::process::Command` launches run concurrently. Windows inherits
the three standard handles from a private, suspended handle holder. The
holder never runs and is reaped before startup returns. Windows records the
holder as the helper's parent. The holder and the helper have separate
kill-on-close jobs assigned at creation. If Windows cannot establish those jobs,
for example because of a restrictive caller job, startup stops without running
the helper.

On Linux, close-on-exec is set atomically when the pipe and exec-status
descriptors are created. Unrelated concurrent execs do not get them unless the
caller explicitly passes them. On macOS, Rust creates the pipes before setting
close-on-exec, so an unrelated concurrent fork/exec can inherit a descriptor in
that window. The confined helper itself receives only its standard streams on
both systems: the launcher marks every other descriptor in its forked child
close-on-exec before executing the helper.

## Cancelling startup

Set `ConfinedHelperOptions::cancel` to a shared `AtomicBool` and set the flag to
`true` to stop a start in progress. Leave it set until startup returns.
Cancellation is reported as `ConfineWall::Cancelled`. It is checked between
steps and during readiness waits (normally within about 50 ms). It does not
interrupt an OS call already in progress, such as process creation, profile
registration, or an individual file operation, and does not interrupt cleanup.
A cancelled start closes the pipes, terminates and reaps any started processes,
and removes its Windows profile and temporary executable copy. A complete,
published cache entry may remain. Once startup returns the helper, the signal
no longer applies; use `kill` or drop the helper instead.

## Windows image cache

Provide a dedicated local path for `windows_cache_dir` with existing parent
directories that the caller trusts. The launcher creates the cache with a
protected current-user discretionary access control list (DACL) if needed.
It rejects a different owner, unexpected grants, reparse
points, or a cache not on a fixed local drive. The executable must be a single
standalone file with static C runtime and no adjacent DLLs or private data
requirements. It runs from a private copy, not its installed path. The caller
does not need permission to change the installed file's ACL, and that ACL is
never changed.

Copies are keyed by executable SHA-256. Only the staged file and its digest
directory receive a fixed read/execute grant to the restricted application
packages group; this is not for a secret binary. The launcher validates the
owner, ACL and digest, and keeps the file pinned against writes and deletion
while the helper runs. Keep other data out of this dedicated cache.

Each launch uses a freshly registered AppContainer profile with a random name.
Windows needs the registration to bootstrap a desktop AppContainer on supported
builds. It grants no capabilities and makes no permanent changes to the
installed program. The launcher owns an exclusive lease file inside the cache
before it registers the profile. Releasing the helper object kills and reaps
the process if needed, then deletes the profile (including its storage).

If the caller is killed, the kernel kills the job, but the profile, its contents
and registration, or an interrupted executable copy may remain. The next
launch through the same cache retries profile deletion for leases no live
launcher holds. If Windows cannot finish deletion, the lease stays for a later
retry. The library also best-effort removes unused staged images for other
digests without touching images pinned by a running helper. It keeps the
current digest for reuse to avoid repeatedly staging and scanning that image.
