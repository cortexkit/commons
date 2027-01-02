# cortexkit-sandbox

Native process confinement for macOS (Seatbelt) and Linux (bubblewrap and
Landlock). The library is usable from a dedicated launcher process; it is not
an in-process sandbox for the application calling that launcher.

```text
ck-sandbox-launch --profile-fd <fd> [--failure-fd <fd>] [--keep-fd <fd>]... -- <program> <args...>
```

Serialize a `SandboxProfile` as JSON and pass it in an inherited descriptor.
The standalone program does not accept paths to profile files or inline JSON.
Embedders can opt into a private `--profile-file` form with `run_launcher`,
and supply the subcommand prefix used to re-enter their executable through
bubblewrap. Both descriptors must be distinct from each other and from stdio.
For additional rules, explicitly serialize a v2 envelope as described below;
existing v1 writers and `SandboxProfile` are unchanged.

The target inherits the caller's stdio, environment, and process group, but
not the profile, failure channel, or other inherited descriptors by default.
Repeat `--keep-fd N` (or `--keep-fd=N`) before `--` to pass open descriptors
to the target at their original numbers on macOS or Linux. The caller must
make those descriptors inheritable into the launcher. Duplicate, closed,
stdio, profile, and failure descriptors are refused with `profile_invalid`.
Only pass descriptors the target is trusted to use: a preopened file or
connected socket can provide access the sandbox otherwise denies. Launchers
older than 0.3.0 reject `--keep-fd` as an unknown argument.

On a launch
failure, the launcher writes one `FailureReason` code and a newline to the
failure channel if supplied, and exits 78. On successful exec the failure
channel closes empty, before the target exits. A target exiting 78 is therefore
not itself a launch failure.

On Linux another program can replace or delete a file of the profile while
bubblewrap is mounting it, and bubblewrap then gives up. If it has started
nothing, neither the target nor the launcher inside the sandbox, the launcher
checks all paths again and tries once more. A file that is gone counts as
absent, unless the profile requires it. A name that has become a link or a
folder refuses the launch, and so does anything else that would give the target
more than the first try did. bubblewrap's message about the first try stays on
stderr even if the second one succeeds.

The launcher does not log the command line or
environment. `die_with_parent` opts into bubblewrap's corresponding flag;
no backend creates a PID namespace or a new process group.

The `--failure-fd` pipe reports these reason codes:

- `profile_invalid` or `profile_version_mismatch`: the launcher could not
  accept the supplied profile or launch arguments.
- `bubblewrap_missing`, `bubblewrap_too_old` (before 0.8.0),
  `user_namespaces_blocked`, or `landlock_unavailable`: a required backend could
  not run.
- `network_off_unenforceable`: the Linux backend cannot provide the requested
  network isolation. The target did not start.
- `rule_rejected` or `deny_check_failed`: sandbox setup or verification failed.
- `target_exec_failed`: confinement applied, but the OS could not execute the
  target, for example because the program was missing or not executable. This
  is a target launch error, not a sandbox application error.

## Confining an already running helper

In a dedicated helper that accepts untrusted input, load the parser and open
its input and output first. Use `open_files()` to inventory descriptors by
number, kind, and writability, and close anything the parser should not have.
Keep the descriptor table stable while applying confinement. Then call
`confine_self_to_open_files()` **before reading any untrusted bytes**. If it
returns an error, report it and exit without processing input: some of the
restrictions may already be in force. A successful call cannot be undone.

Open files and pipes can still be read, written, sought, or closed as their
type and access mode permit. Memory allocation, clocks, randomness, threads,
and panic output still work, but a backtrace cannot open files to look up
symbols. No path grants are added, and the helper cannot launch other
programs or make new network connections. This does not revoke capabilities
in mappings or descriptors the caller deliberately keeps.

- **Linux:** x86-64 and AArch64, Linux 4.18 or later, with glibc or musl. The
  call refuses more than one live thread; new threads inherit its seccomp allow
  list and Landlock filesystem restrictions, where Landlock is enabled. Seccomp
  returns `EPERM` on refusal except for `clone3`, which returns `ENOSYS` so glibc
  falls back to `clone` with checked thread flags. Path-taking calls, `recvmsg`/`recvmmsg`,
  resource-limit changes, new network sockets, and requests to add executable
  memory are refused.
- **macOS:** Seatbelt confines the whole process. Close all sockets first, or
  the call returns `InheritedSocket`: an inherited Unix socket could otherwise
  receive a new descriptor. A network socket can be allocated but cannot connect,
  bind, send, or receive network traffic; private local socket pairs can still
  communicate within the process. Seatbelt does not stop a soft resource limit
  from being raised within its hard limit, or impose executable anonymous-memory
  restrictions on arbitrary binaries.
  Process existence and termination remain observable, and already-owned child
  processes can still be waited for.
  If the process is already sandboxed and macOS refuses to install the profile,
  the call returns an error; it never assumes the previous profile is sufficient.
- **Windows:** `confine_self_to_open_files()` returns `NotAvailable` and
  `open_files()` is unsupported. Use `start_confined_helper` instead.

## Starting a confined helper

Use `start_confined_helper` and `ready_confined_helper` together to run a
shipped executable on Linux, macOS, or Windows. This is separate from the
profile launcher. Give it an absolute program path and a memory limit. The
helper calls `ready_confined_helper()` before reading stdin or writing stdout;
on Linux it must also call before spawning threads. On any readiness error,
the helper must exit without processing input.

```rust,no_run
use cortexkit_sandbox::{start_confined_helper, ConfinedHelperOptions};
use std::{io::Write, path::Path, time::{Duration, Instant}};

# fn example(program: &Path, cache: &Path, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
let mut options = ConfinedHelperOptions::new((512_u64 * 1024 * 1024).try_into()?);
options.windows_cache_dir = Some(cache.to_owned());
let mut helper = start_confined_helper(program, &[], &options)?;
let mut input = helper.stdin.take().unwrap();
input.write_all(bytes)?;
drop(input); // EOF for the helper
// Read the response before waiting; drain pipes concurrently for large transfers.
std::io::copy(&mut helper.stdout, &mut std::io::sink())?;
let exit = helper.wait(Instant::now() + Duration::from_secs(5))?;
# Ok(())
# }
```

The call does not return the pipes until it has consumed the readiness byte.
With a missing, invalid, or late readiness byte it kills the child and returns
the failed launch step. The helper is trusted at startup: its binary, dynamic
loader configuration and arguments must be controlled by the caller. Send
untrusted input only on the returned stdin pipe. Do not write to stdout before
the readiness call. If stderr is captured, do not fill its pipe during startup.

Leave `options.readable` empty for the default filesystem policy. To load
installed data or libraries after readiness, name up to eight absolute, real
directory paths that other accounts cannot write. The grant is read-only and
does not permit starting another program. Windows leaves a per-directory
capability ACE behind, so use folders that contain no secrets.

See the [helper contract](CONTRACT.md) for what the platforms do and do not close,
what survives a killed caller, and the Windows executable cache requirements.

## Embedding the launcher

`run_launcher_with` accepts the same descriptor-backed arguments as
`run_launcher`, plus a `LaunchPhase` and `LaunchHooks`. Call it with `Outer`
initially and with `Inner` when bubblewrap re-enters the executable. The
re-entered process constructs its own hooks; no callback state is carried across.

- `report` receives ordered backend, fallback, mount, Landlock, and signal-scope
  events instead of the standalone launcher's stderr reports.
- `before_bubblewrap` sees the canonical mount policy after a successful
  bubblewrap probe and before the mount snapshot. It can prepare files, but
  cannot edit the selected policy. It runs once, even if bubblewrap has to be
  set up a second time.
- `after_apply` runs in the confined process after the library's deny checks,
  if enabled, and before target exec. Callers that select `DenyChecks::Caller`
  must verify every applicable path listed in `AppliedChecks` themselves; all
  native rules are still applied. The default `after_apply` does nothing, so
  overriding only `deny_checks` with `DenyChecks::Caller` leaves the assertions
  unchecked. A refusal never causes an unconfined launch or fallback.
- `on_failure` receives the original diagnostic only in the failing process
  and chooses the exit code to return. On an inner failure or early exit, Outer
  instead calls `on_inner_failure` with the raw child status and whether Inner
  reported a refusal, with or without a reason code depending on the delivery
  mode. The public failure pipe still carries only reason codes.

Select `ReasonDelivery::FailureFd` to require `--failure-fd`, or
`ReasonDelivery::Caller` to forbid it and report failures through hooks. Use
the same mode on re-entry. `caller_fds` stay open for the current launcher's
hooks only and close on exec, unlike `--keep-fd` descriptors for the target.

Enable the off-by-default `test-support` feature to render Seatbelt policies
on macOS or Linux and, on Linux, inspect bubblewrap argument plans and Landlock
rule traces. These use the launcher renderers without starting a target. The
Landlock trace takes a directory inventory for the direct deny-list read split.

## Profile and backends

- `profile` exports the versioned model, its path canonicalization and
  validation helpers, and the Linux read-grant splitting utility. A profile
  must use `SANDBOX_PROFILE_VERSION`; other versions are refused, not migrated.
- `reads: allow_list` on Linux limits reads to `read_allow` and explicit
  exceptions. On Seatbelt it limits **writes** to the write allowlist; reads
  remain open except where explicitly denied unless the profile sets
  `"enforce_macos_read_allow_list": true`. The option requires
  `reads: allow_list`. It changes behavior only on macOS; Windows validation
  rejects it, and older launchers reject the unknown field. When enabled,
  Seatbelt grants `read_allow` directories recursively and files by exact
  path. A vanished `read_allow_listed` entry never widens the grant to a parent.
  The launcher also grants named system startup paths, the target executable,
  and its shebang interpreter, if any. Other executables, libraries and files
  the target uses must be granted by the profile if they fall outside those
  paths. Only the first word of the shebang line is granted: a script starting
  `#!/usr/bin/env python3` gets `env` but not `python3`, so the exec fails
  inside the sandbox; name the real interpreter in the shebang or add it to
  `read_allow`. Libraries outside `/usr/lib` and `/System`, such as Homebrew
  libraries or a bundle's `@rpath` frameworks, need read grants too.
  A target may not be able to resolve its current working directory (`getcwd`)
  if it is outside the read allowlist. Set the working directory inside a
  readable root if the target needs to resolve it.
- `reads: deny_list` leaves reads open outside the configured denies.
  In a bubblewrap launch, put path controls into `linux_mounts`: the mount
  policy supplies their enforcement, and Landlock adds signal scoping if
  requested. Direct Landlock splits read grants around the deny paths. Its
  Linux `list_directories` exception grants recursive directory listings for
  the named writable roots without granting reads of their file contents.
- `network: off` opts into network isolation. Seatbelt denies network
  operations, including connects and binds, unless explicitly excepted below.
  On macOS that also covers local
  Unix-domain sockets, such as the system log and the DNS resolver, so a target
  that needs a local service socket cannot use `off`; descriptors it inherits
  (stdio, pipes, a socketpair) keep working. On Linux, bubblewrap isolates the
  target in a network namespace with only its own loopback; filesystem Unix
  sockets still follow the mount policy. Omitting `network` (or setting it to
  `inherit`) keeps the caller's network access, subject to the rest of the
  profile.
- `deny_writes_to_read_denied`, `deny_process_inspection`,
  `deny_authorization_services`, `case_insensitive_nested_write_denies`, and
  `socket_scope` are Seatbelt controls. `scope_signals` also applies on Landlock
  kernels that support signal scope. `readable_names_in` is matched by name on
  Seatbelt and snapshotted at launch on Linux.
- On Linux, no profile opens the kernel's key memory: `keyctl`, `add_key` and
  `request_key` always answer "Operation not permitted". Every program of a
  user can read the keys there, and no path rule and no namespace stands in
  between. A launch whose filter the kernel refuses ends with `rule_rejected`.
- `must_be_denied_after_apply` is an assertion, not a way to install denies.
  A path that is still readable (or whose denial cannot be verified) prevents
  exec with `deny_check_failed`. `denied_when_mounts_apply` is the same check
  for paths protected specifically by bubblewrap. Mount masks such as
  `no_search_dirs` belong in `linux_mounts` and must be requested separately.

### Optional v2 rules

Use `SandboxOptionalRules::default()` and serialize `rules.with_profile(&profile)`
to the same profile descriptor or private profile file. It writes the named
JSON envelope `{"v":2,"profile":{...},"rules":{...}}`, with the original
`"v":1` inside `profile`. Use only after every launcher reading the envelope
supports v2 (0.3.2 or newer) and the rules in it, because an older launcher
refuses a rule that it doesn't know. A malformed v2 envelope is rejected without
retrying it as v1. The `test-support` feature exposes
`test_support::render_seatbelt_v2(&profile, &rules, &exec_reads)` to validate
and render without launching a target or installing any policy.

For example, given an existing `SandboxProfile` and a temporary directory
containing the caller's listener and read-only input:

```rust,ignore
let mut rules = cortexkit_sandbox::SandboxOptionalRules::default();
rules.nested_socket_scopes.push(cortexkit_sandbox::NestedSocketScope::new(
    directory.clone(),
    "call-",
    "endpoint.sock",
    vec![directory.join("call-own/endpoint.sock")],
));
rules.loopback_tcp_connect_allow.push(4200);
rules.read_only_files.push(directory.join("input.txt"));
let bytes = serde_json::to_vec(&rules.with_profile(&profile))?;
```

- Seatbelt denies Unix connections to `call-*/endpoint.sock` under the
  directory, except the exact socket listed in the scope. Every allowed
  endpoint must already exist as a Unix socket when the launcher validates
  the v2 profile. `*` does not cross a slash. A legacy `socket_scope`, exact
  `socket_deny`, and `network: off` still deny connections independently.
  Overlapping nested scope patterns are refused.
- Seatbelt allows outbound TCP to the named loopback port, even with
  `network: off`; other network operations remain subject to the base profile.
  A port cannot be zero or appear on both loopback lists. A v2 envelope also
  makes `loopback_tcp_connect_deny` effective with `reads: deny_list`, even
  when the optional rules object is empty. Serializing the v1 profile alone
  retains its existing behavior.
- Seatbelt grants exact read access and denies writes to `input.txt`, even
  beneath enclosing path rules. Each `read_only_files` entry must already
  exist as a regular file, not a symlink. The exception does not make
  neighboring files readable.
- `delete` (since 0.3.16) protects names, not contents. Set it to a `DeleteRule` with `within`
  listing protected folders. It refuses to delete or move names in those
  folders, or replace them with a rename, with `EPERM`. The protected folders
  and their ancestors can't be removed or moved either. Names strictly below
  `allow` directories are exempt, as are immediate dot-prefixed entries of
  `hidden_in` directories and everything beneath those entries. `deny` closes
  exceptions again, including moves of parents that would move denied names.
  All paths are absolute; links in the profile are resolved at launch. If a
  `deny` entry itself is a symlink, the link's name is also protected. An empty
  `within` list or an omitted rule does nothing.

  This does not grant writes or relax any existing deny. You can still create
  a file, move an exempt entry to an unused name, and read, write or **empty an
  existing file by truncating it**, when the rest of the profile permits it.
  It protects against commands that act deliberately as well as by mistake,
  provided all the participating programs run inside the sandbox. It doesn't
  protect against a program outside the sandbox moving folders at the same
  time.

  Seatbelt enforces the rule without a separate service. On Linux, with or
  without bubblewrap, a service under the same Landlock policy handles the
  calls `unlink`, `unlinkat`, `rmdir`, `rename`, `renameat` and `renameat2` in
  its own process. The service starts the target as its child, and the launcher
  forwards the target's exit status or signal. Signal the process group, not
  just the launcher, to reach the target.
  The service resolves paths from the calling thread's directory or
  descriptor, never resumes the original call, and refuses magic-link
  traversals instead of guessing the caller's context. It also refuses paths
  it can't reliably name or requests from a process whose credentials have
  changed. An identifiable mount is required, but the filesystem need not
  support bytewise lookup. On filesystems with known bytewise lookup, including
  Btrfs, the service compares names exactly. Elsewhere, including directories
  whose lookup mode can't be checked, `within` and `deny` also match case and
  Unicode normalization variants. The comparison decomposes Unicode (NFD),
  then uppercases and lowercases it; names that aren't UTF-8 ignore ASCII case
  only. `allow` and the directory in `hidden_in` always require exact
  spelling. The service refuses changes to directory casefold flags while the
  rule is active. A symlink loop can be indistinguishable from a refused magic
  link and return `EPERM`. The profile must permit reading `/proc` when the
  service is used.

  Under the Linux rule the command can't change its root or join or create a
  namespace, manipulate mounts, reopen a file by handle, retrieve another
  process's file descriptors with `pidfd_getfd`, use `io_uring`, or remove a
  Btrfs subvolume by ioctl. These checks cover native and supported compatibility
  syscall ABIs. The launcher reports `LaunchEvent::DeleteProtection`; it is
  false on Linux when the kernel's `ptrace_scope` setting is 2 or 3 or when
  the kernel lacks killable seccomp notification waits (introduced in 5.19).
  Without those waits, a handled signal could restart a syscall while the
  service is still changing the filesystem. In either case the target still
  runs and the backend report lists `delete` as unenforced, so the caller can
  decide how to proceed. Where enforced, the Linux launcher
  reports `LaunchEvent::DeleteRefusals` at command exit if the rule blocked
  any named entries. This report does not write to the pre-exec failure or
  announced-sockets descriptors. Seatbelt does not report individual refusals. Windows
  accepts the profile type but cannot apply this rule or confine a target.
- `deny_app_launch` stops the target from opening an app, a file or a link
  through macOS and from sending Apple events. What macOS starts on request
  doesn't inherit the target's sandbox, so set it unless the target needs
  `open`.
- `allow_ps` lets `/bin/ps` run without the sandbox on macOS. It's a setuid
  program, and macOS starts none of those inside a sandbox, so scripts that look
  for a process fail without it. `ps` starts nothing and writes only to its own
  streams, but it shows the arguments of every process and the environment of
  the user's own. A sandboxed program can read both without `ps`, too, so keep
  secrets out of them. No other program gets this exception. Off by default;
  Linux ignores it.
- On Linux, `deny_app_launch` stops the target from asking the user's session
  services to start a program, which wouldn't inherit the sandbox either. It
  needs `linux_mounts` and working bubblewrap:
  - In `/run/user/<uid>`, and in the folder that `XDG_RUNTIME_DIR` names for the
    launcher, the target can't see `bus`, `systemd` or `dbus-1`, even if they
    are created after launch. Commands such as `systemctl --user` and
    `gsettings` therefore can't reach their service.
  - Everything else that is in the folder at launch stays available, such as
    Wayland, audio and agent sockets. The folder itself is private to the
    target: it doesn't see entries added later, and what it creates there never
    reaches the host. Other users' folders in `/run/user` are hidden.
  - A connection to an abstract Unix socket outside the target is refused.
    This needs Landlock ABI 6 (Linux 6.12) or `network: off`.
  - The system bus stays reachable. `timedatectl`, `resolvectl`, `nmcli` and
    host name lookups for local containers use it, and starting a unit through
    it needs administrator authorization by default. To hide it too, add
    `/run/dbus/system_bus_socket` to `linux_mounts.read_masks`.
    A read mask hides a socket that exists at launch, not one created or
    replaced later.
  - If the launcher's `DBUS_SESSION_BUS_ADDRESS` places the session bus
    elsewhere, the socket that exists there at launch is hidden too.
  - A profile that also lists one of the hidden sockets in
    `linux_mounts.allowed_sockets` is refused.

  If part of the rule can't be enforced, the report contains `app_launch` and
  what is missing. `app_launch_abstract_sockets` means that the kernel can't
  refuse abstract sockets. `app_launch_runtime_dir:<path>` means that sockets
  created there later aren't hidden, because the folder doesn't exist, isn't
  owned by the user with mode 0700, or is itself a writable root of the profile.
  `app_launch_linked_socket:<path>` means the same for the target of a link, and
  `app_launch_session_bus:<path>` for the place in `DBUS_SESSION_BUS_ADDRESS`.
  `app_launch_session_bus` without a path means that this variable contains an
  address that isn't a Unix socket or can't be read.
  Direct Landlock enforces none of the rule and reports `app_launch` alone,
  unless `local_sockets` is set and its list has no session bus in it. The rule is
  then closed for what the target connects to itself, under the condition that no
  program outside the sandbox hands it a connection; see below.
- `local_sockets` limits which local sockets a target reaches on Linux **without
  bubblewrap**. Landlock can't refuse a connection by the path of the socket, so
  without the rule the target can ask the user's systemd to start any program
  outside the sandbox. With the rule, it connects to a Unix socket only if the
  socket lies below one of the listed folders or is a listed socket itself.
  Every other Unix connection that it tries answers "Operation not permitted". With
  an empty list it can connect to no socket that has a path.
  - The rule covers what the target connects to itself. A program outside the sandbox
    that the target can already talk to, through a listed socket or a pair from the
    caller, can hand it an open connection to anything. That isn't stopped. So list
    only servers that don't do this for whoever asks.
  - What the caller hands over is checked. The launch ends with `rule_rejected` if a
    standard stream or a `--keep-fd` descriptor is a Unix socket that isn't connected,
    a Unix datagram socket, a connection to a Unix socket with a path or an abstract
    name (also a listed one), or an `io_uring` ring, or if it can't be checked.
    Nameless connected pairs, as Node and Bun make them for a child, stay allowed, and
    so do pipes, files, terminals and network sockets.
  - Each entry must be an absolute path without `..` to an existing folder or
    socket; otherwise the launch ends with `rule_rejected`. Links in it are
    resolved once, at the launch.
  - Abstract sockets are closed, except the target's own on Landlock ABI 6 (Linux
    6.12) and newer. Unix datagram sockets and `io_uring` aren't available, because
    they reach a socket without `connect`. Stream and seqpacket pairs and all other
    network connections work as before.
  - The target runs as a grandchild of the launcher, which ends with its exit
    status or signal. Between them stays a service that carries out the target's
    `connect` calls. It has no access to the caller's descriptors, and it goes on
    until the last program that the target has left behind has ended. A server sees
    this service as the other end (`SO_PEERCRED`).
  - A signal to the launcher's process alone doesn't reach the target. Signal the
    process group.
  - A program that forbids others to look at its memory (`PR_SET_DUMPABLE` 0, or an
    executable file without read permission) gets no connection at all, and neither
    does one that a debugger or sandbox of its own keeps from its ancestors. A
    program that needs a seccomp listener of its own can't get one.
    So a launch with this rule inside another one with it ends with `rule_rejected`.
    Leave the rule out there: the outer launch's service decides for the inner target too.
  - Every socket that lies below `/run/user/<uid>` at the launch and isn't listed stays
    closed, also if the target links or moves it into a listed folder. The launch
    ends with `rule_rejected` if that folder can't be looked through, has more than
    1,024 sockets, or has folders in it more than 7 deep. Mounts that a user's
    program provides there (FUSE) are left out unless the list leads into them:
    nothing can be moved out of them.
  - A socket that the target links or moves into a listed folder stays closed if it
    was bound outside the list. The kernel keeps the name under which a server bound
    its socket, and the service asks for it at every connection (`unix_diag`). It
    also asks once before the target starts, because the target could later replace
    the folder of that name with a link into the list. A listed socket itself may
    have been bound under any name. If a folder in the bound name no longer exists,
    the name counts as outside the list.
  - Some ways stay open. The target still reaches another program's socket that it has
    moved into a listed folder if
    - the server bound a relative name, or one below `/proc`;
    - the server runs in another network namespace, as in most containers;
    - the server started outside the list after the launch, and the target has moved
      its socket and put a link into the list in the place of its folder;
    - an earlier target has done that before this launch;
    - the kernel has no `unix_diag`, or sends nothing for a second.

    An answer that takes longer than ten seconds in all refuses the connection, and so
    does a service that has no descriptor left for the question. At the launch, both
    end it with `rule_rejected`.

    A listed server can also pass connections on to others. So don't list a folder
    that the target may write to, unless it is needed.
  - A socket below `/run/user/<uid>` isn't among the remembered ones of the session
    if it is created there after the launch, or if an earlier target has already
    moved it away. Then only its bound name counts, as for any other socket.
  - `LaunchEvent::LocalSockets { served }` says how the rule applies. `served` is
    false where Yama's `ptrace_scope` is 2 or 3 and no process may look at another:
    then no service is started, the target keeps the launcher's process number, and
    it can't make a Unix socket at all but a connected pair.
  - Some calls behave differently from the kernel's own. A `connect` that a signal
    interrupts can end with `EINTR`, or with `EISCONN` when it is repeated, although the
    socket is connected. At most 256 connections are made at once, so slow ones hold up
    later ones. 32-bit x86 programs that use the old `socketcall` can't open any socket.
    Absolute paths are looked up as the launcher sees them, not in a mount namespace
    that the target makes.
  - Before Linux 6.9 the profile must allow reading `/proc`, or the launch ends with
    `rule_rejected`.
  - With bubblewrap the mounts decide which sockets are there. There, and on macOS
    and Windows, the launcher ignores the list.
- `announced_sockets` is for a server that decides by the program that connects.
  It names paths and one end of a `SOCK_SEQPACKET` pair, `channel`: a descriptor
  that the launcher inherits, distinct from all others. It needs `local_sockets`,
  but its paths needn't be in that list, nor exist at the launch.
  - Nobody connects to these paths. When the target does, the service makes a pair
    of stream sockets, puts one end in the place of the target's descriptor, and
    sends one message over the channel: `ck-peer/1 <index in paths> <process
    number>`, with two descriptors, the other end of the pair and a pidfd of the
    process that connects. The number means that process as long as the pidfd says
    that it lives.
  - Only the service holds the channel, so no target can send such a message. The
    caller sees the end of the channel when the last program has ended, or at once
    if the rule doesn't apply.
  - The caller has 5 seconds to make room in the channel. If it doesn't, or has
    closed it, the target's call answers "Operation not permitted", as it does for
    sockets of another type than stream. Without a file at the path it answers "No
    such file or directory".
  - Options and copies of the target's old socket don't carry over to the new one.
    Its number, `O_NONBLOCK` and close-on-exec do.
  - The same server can still be reached under another, listed name. That is an
    ordinary connection, from the service's process, and a server that judges
    programs must refuse those.
  - The message names a process, not a program. A process can connect, pass the
    descriptor on to a child and then become a trusted program, with the same number
    and the same pidfd. Or it starts a trusted program under `ptrace` or with
    `LD_PRELOAD`. Every check of the other end's process has this limit.
  - The profile must allow reading `/proc`, or the launch ends with `rule_rejected`.
- `user_owned_files` is for programs that refuse a file whose owner is neither
  root nor the user. Under bubblewrap root's files belong to nobody, so OpenSSH,
  for example, stops at the files that `/etc/ssh/ssh_config` includes. The target
  sees each listed file read-only at its own path, with the same text and the user
  as owner. The copy is made when the sandbox starts, so later changes of the real
  file don't reach it. At most 64 files of at most 64 KiB are shown. List the
  resolved path if the file is reached through a link.

  A file that can't be shown this way doesn't stop the launch: the target sees
  its path as if it had not been listed. The launcher reports it in
  `LaunchEvent::UserOwnedFilesSkipped`, separate from the protections that could
  not be enforced, as one of these reasons and the path:
  - `user_owned_file_masked`: another rule hides the path or denies reading it.
  - `user_owned_file_not_canonical`: the path is relative, contains a link or is
    spelled differently from the resolved path.
  - `user_owned_file_not_regular`, `user_owned_file_not_root_owned` or
    `user_owned_file_writable_by_others` (by the group or by everyone).
  - `user_owned_file_too_large` or `user_owned_file_over_limit`.
  - `user_owned_file_unreadable`: also if the file is missing or contains more
    text than its size says.

  Direct Landlock and Seatbelt ignore the list and report nothing, because root
  is a normal owner there.
- Linux retains `linux_mounts.allowed_sockets` for exact socket mount
  exceptions. There it does not impose Unix connect-time or loopback port rules.
  Unsupported requests are reported, and a loopback allow does not reopen
  the isolated network. To use `read_only_files` on Linux, supply
  `linux_mounts` and run with working bubblewrap. The read-only bind protects
  the exact file even in a writable directory. Beneath a private tree in
  `data_policy.deny`, it restores only the listed file; neighboring files
  remain hidden. A hard mask (for example `linux_mounts.read_masks`) still
  takes precedence: the launcher refuses rather than bypass the mask or run
  with direct or fallback Landlock alone. Windows confinement support is
  unchanged.

On Linux, omitting `linux_mounts` selects direct Landlock. If it is present,
`landlock_fallback: refuse` (the default) rejects launch when bubblewrap is
missing or user namespaces are refused. `landlock_fallback: degrade` opts into
direct Landlock in those two cases. It reports mount-only rules not enforced:
file and directory masks (including credential-prefix and no-search mounts),
read-only binds and their writable exceptions, socket controls, and private
store masks. Mount aliases and host socket restorations do not apply without
mounts. Direct Landlock retains mandatory fallback write denies where possible,
cannot subtract nested denies from existing broad grants, and mediates Unix
socket connections only with the optional rule `local_sockets`. The downgrade reports and skips
`denied_when_mounts_apply`, never `must_be_denied_after_apply`.
`network: off` requires `linux_mounts` and working bubblewrap; it never falls
back to direct Landlock, even when `landlock_fallback: degrade` is requested.

On Linux the `landlock` module also exposes native application and secure
path-opening helpers for embedders supplying their own policy. Applying native
rules is irreversible in the launcher. Always stop on an application error.

On macOS and Linux, `probe` runs the supplied launcher with minimal profiles
and reports availability for both network choices. It does not cache results
or validate the caller's actual profile.
`probe_native` instead reports the preferred native backend, applicable
Landlock ABI versions, and signal-scope support without running a caller target.

The profile launcher is not supported on Windows: `probe` reports
`windows_runs_as_you` for both network choices. This does not probe the
separate pipe-only helper API. Release packaging should not ship the profile
launcher's fail-closed Windows stub.
