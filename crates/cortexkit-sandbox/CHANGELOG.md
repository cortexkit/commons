# Changelog

## 0.3.19

- `ConfinedHelperOptions::readable` names up to eight trusted folders that a confined helper may
  read after readiness, and load libraries from. It opens nothing else: no writing, no starting
  of programs, no network. On Windows an access entry stays on each folder, for a capability that
  only helpers started for that folder get. Without the option nothing changes.

## 0.3.18

- On Windows, programs started alongside a confined helper no longer inherit
  its pipes. The helper uses standard input, output, and error as before.
- You can cancel a helper start, including while waiting for it to confirm
  confinement. Cancellation is reported separately from a confinement failure.

## 0.3.17

- Add the optional v2 `delete` rule on macOS and Linux. It protects directory entries from deletion,
  moves and replacement without making file contents read-only. Linux reports the number and the
  first path of the entries that the rule refused.
- Where Linux can't tell that a filesystem compares names byte for byte, protection also matches
  another case or Unicode normalization of a name, and exceptions match only the exact name.
- On Linux kernels before 5.19, and where the kernel lets no program look at another, the command
  runs without the rule, and the launcher reports it as not applied.

## 0.3.16

- Add a pipe-only helper launcher with a readiness check, native confinement,
  and resource limits on Linux, macOS, and Windows. The profile launcher and
  existing self-confinement API are unchanged.

## 0.3.15

- Add one-way self-confinement for helpers that read untrusted documents through already open
  descriptors, and an inventory function to audit those descriptors before entering confinement.
- Fix compilation of the Linux session-socket detector against musl.

## 0.3.14

- Add the opt-in v2 rule `allow_ps`: on macOS, `/bin/ps` runs without the sandbox. macOS starts no
  setuid program inside one, so until now no command could look at the list of processes. Exactly
  this program and no other; off by default. A launcher from before this version refuses a profile
  that names the rule.

## 0.3.13

- Programs with this crate start again on Linux systems with a glibc older than 2.28. Version
  0.3.12 called `statx` through the C library, which has it only since then. On a kernel without
  that call (before 4.11) the rule works as on one that doesn't name the mount.

## 0.3.12

- On Linux without bubblewrap, `local_sockets` now also refuses a socket that the command has
  linked or moved into a listed folder, if its server bound it outside the list. The kernel keeps
  the name under which a socket was bound, and the launcher's service asks for it (`unix_diag`)
  before the command starts and at every connection. Until now such a socket, a key agent's in
  `/tmp` for example, stayed closed only if it lay below `/run/user/<uid>` at the launch. The
  README lists what stays open, above all servers in another network namespace. On a kernel without
  `unix_diag` such a socket is refused only if it lay below `/run/user/<uid>` at the launch, as
  before.
- A server that bound its socket in a folder that has since been renamed or removed is refused too,
  even if the socket lies in a listed folder. List the socket itself to allow it.

## 0.3.11

- Add the optional v2 rule `local_sockets` for Linux without bubblewrap. There a command could
  connect to every local socket of its user, and so have the user's systemd start any program
  outside the sandbox. With the rule it reaches only sockets in the listed folders, and those that
  are listed themselves; sockets of the user's session stay closed even if the command moves them
  into a listed folder. The launcher then keeps its process number and starts a service, which
  starts the command and carries out its connections; it ends with the command's status. Where the
  computer lets no process look at another one, the command can't make Unix sockets at all. The new
  event `LaunchEvent::LocalSockets` says which of the two applies, and `app_launch` is no longer
  reported as unenforced unless the list has a session bus in it. Without the rule, and with other
  backends, launches are unchanged.
- The rule `local_sockets` covers what the command connects to itself. The launcher therefore also
  looks at what the caller hands over. It refuses the launch if a standard stream or a kept
  descriptor is a Unix socket that isn't connected, a Unix datagram socket, a connection to a Unix
  socket with a name, or an `io_uring` ring. Nameless pairs, pipes, files, terminals and network
  sockets are handed over as before. A program outside the sandbox that the command can talk to can
  still pass it an open connection.
- Add the optional v2 rule `announced_sockets`, for a server that decides by the program that
  connects. The caller gets such connections over a channel of its own, each with the number and a
  pidfd of the process that asked.
- Older launchers refuse an envelope that contains one of the two rules.

## 0.3.10

- On Linux, a command no longer reaches the kernel's key memory. Every program of a user can read
  the keys there, also from a user namespace or a session keyring of its own, and programs keep
  secrets in it. `keyctl`, `add_key` and `request_key` answer "Operation not permitted" now, for
  32-bit programs as well, with bubblewrap and without it. A launch is refused if the kernel
  doesn't take the filter. A program that keeps its tickets there (Kerberos with `KEYRING:`) has to
  use a file instead.

## 0.3.9

- On Linux 6.12 and newer, a file can be renamed or linked into another folder
  again (`git mv file folder/` answered "Invalid cross-device link"). The
  Landlock layer that limits signals and abstract sockets had refused it.

## 0.3.8

- Work on Linux 5.13 to 6.1 (Landlock ABI 1 and 2: Debian 12, Ubuntu 22.04 with
  its first kernel). Until now every launch with an allow-list for writing was
  refused there with `landlock_unavailable`, also under bubblewrap. What those
  versions can't stop, truncating a file by name without write access, a system
  call filter now refuses, so the write allow-list holds as on newer kernels.
  Side effects on these kernels only: `truncate(2)` and `O_RDONLY | O_TRUNC` are
  refused inside the writable folders too, `openat2` and `io_uring` answer
  `ENOSYS`, and on ABI 1 a move between two folders answers `EXDEV`.
- `NativeSupport::required_landlock_abi` and `LandlockReport::required_abi` are
  now 1.

## 0.3.7

- On Linux, set bubblewrap up once more if it ended without having started
  anything. This happens when another program replaces or deletes a file of the
  profile after the launcher has planned its mount and before bubblewrap has
  made it. Until now the command failed with `rule_rejected`. The launcher tries
  again only if its setup pipe closed without a message, bubblewrap ended with
  its own error code 1, and bubblewrap's status report says that it never
  started the launcher inside the sandbox.
- The second try checks every path again. A file that is gone counts as absent;
  a required one still fails. The launch is refused if a name has become a link
  or a folder, or if the second plan would show or open anything that the first
  one didn't. `before_bubblewrap` still runs once, and `on_inner_failure` only
  after the last try. bubblewrap's own message about the first try stays on
  stderr.

## 0.3.6

- Report `bubblewrap_too_old` when the installed bubblewrap doesn't know
  `--disable-userns` (before 0.8.0: Ubuntu 22.04, Debian 11, RHEL 9), and take
  the way without bubblewrap where the profile allows it. Until now every launch
  on such a computer failed with `rule_rejected`. A profile that refuses the
  fallback, or turns the network off, still refuses, now with this reason.

## 0.3.5

- Add the optional v2 rule `user_owned_files`: under bubblewrap, the target sees
  a read-only copy of each listed root file that belongs to its own user. In the
  user namespace root's files belong to nobody, and programs such as OpenSSH
  refuse a configuration file with such an owner. A file that is hidden by
  another rule, or that isn't a small file only root can write, is skipped and
  reported in the new event `LaunchEvent::UserOwnedFilesSkipped`; the launch
  continues. Direct Landlock and Seatbelt ignore the rule. Plans and serialized
  rules without it are unchanged. Older launchers refuse an envelope that
  contains it.

## 0.3.4

- Enforce the v2 rule `deny_app_launch` on Linux when bubblewrap applies the
  mount policy. The session bus and the user's systemd sockets are hidden, also
  when they are created after launch, and Landlock ABI 6 denies abstract Unix
  sockets outside the target. The report lists `app_launch` only if a part is
  missing, and names that part. A session bus that `DBUS_SESSION_BUS_ADDRESS`
  places elsewhere is hidden if it exists at launch, and its place is reported.
  Direct Landlock still doesn't enforce the rule. Plans without the rule are
  unchanged.
- Refuse a profile that sets `deny_app_launch` and lists one of the hidden
  sockets in `linux_mounts.allowed_sockets`.

## 0.3.3

- Add the opt-in v2 rule `deny_app_launch`: on macOS the target can't open apps,
  files or links through the system, or send Apple events. Linux reports it as
  unenforced (`app_launch`). Older launchers refuse an envelope that contains it.
- On Linux, report `user_namespaces_blocked` for every way bubblewrap says that
  this computer refuses user namespaces: the wording of the Ubuntu and Debian
  packages, a used-up namespace limit, and AppArmor, which blocks them by
  default on Ubuntu since 24.04. Before, these were reported as
  `rule_rejected`, so a caller that allows the Landlock fallback refused to
  start instead of using it.

## 0.3.2

- Add an opt-in v2 launch envelope without changing `SandboxProfile` or v1
  rendering. Seatbelt supports nested Unix socket scopes, exact loopback TCP
  exceptions (including with networking off), and exact read-only files. V2
  also applies configured loopback TCP denies in relaxed Seatbelt profiles.
- On Linux, require a bubblewrap read-only bind for v2 read-only files and
  report unsupported socket and loopback controls. Existing Linux socket
  mount exceptions and Windows behavior are unchanged.
- Expose a validated v2 Seatbelt preview through `test-support`.

## 0.3.1

- Add phase-aware launcher hooks for status reports, pre-snapshot preparation,
  post-apply checks, and process-local failure diagnostics and exit codes.
  The launcher refuses noncanonical mount-only assertions prepared by a hook
  instead of rewriting them to a different path.
  The existing launcher CLI and reason-only failure pipe are unchanged.
- Let callers own failure reporting and deny checks, retain close-on-exec
  launcher descriptors, and handle an inner failure with its raw wait status.
  Caller-owned reporting distinguishes a setup refusal from an early
  bubblewrap exit without sending a reason code.
- Monitor bubblewrap exit alongside setup acknowledgement, so a descriptor
  left open by a descendant does not stall the supervisor after the child exits.
- Apply no-search mounts at the outermost hard-masked ancestor when an existing
  mask would otherwise hide the requested no-search directory.
- Add `probe_native` for native backend, Landlock ABI, and signal-scope support.
- Add an opt-in `test-support` feature to render Seatbelt and bubblewrap plans
  and trace Landlock rules without applying confinement.
- Check the target's descriptors directly instead of using Bash redirections, which can expose Bash's own saved descriptor.

## 0.3.0

- Add `enforce_macos_read_allow_list` for Seatbelt profiles that opt into
  denying reads outside their grants and the runtime's startup paths.
- Add repeatable `--keep-fd` arguments to pass named descriptors to the target
  on macOS and Linux. Unnamed descriptors still close before launch.

## 0.2.0

- Add an opt-in network-off choice to `SandboxProfile`. Seatbelt denies network
  operations on macOS, and bubblewrap uses a private network namespace on Linux.
  Launch is refused with `network_off_unenforceable` if the Linux backend cannot
  isolate the network. Omitted choices leave networking as the caller has it.
- `probe(&Path)` and `Availability` now exist on macOS and Linux as well as
  Windows. On Unix the probe launches the given launcher with a minimal profile
  for each network choice, waits at most five seconds per launch, and reports
  internet off as available only when the platform can enforce it.

## 0.1.0

- First release. A caller describes a confinement profile (read and write
  rules, network, mount policy) and the crate applies it natively: Seatbelt on
  macOS, bubblewrap or direct Landlock on Linux. Nothing runs unconfined, and a
  profile that cannot be applied is refused with a reason code, including
  `target_exec_failed` when the confined program itself cannot start.
