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
supports v2 (0.3.2 or newer). A malformed v2 envelope is rejected without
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
- `deny_app_launch` stops the target from opening an app, a file or a link
  through macOS and from sending Apple events. What macOS starts on request
  doesn't inherit the target's sandbox, so set it unless the target needs
  `open`.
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
  Direct Landlock enforces none of the rule and reports `app_launch` alone.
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
  exceptions. It does not impose Unix connect-time or loopback port rules.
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
cannot subtract nested denies from existing broad grants, and does not mediate
Unix socket connections. The downgrade reports and skips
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

Windows callers can build the library, but cannot confine targets: `probe`
reports `windows_runs_as_you` for both network choices. Release packaging
should not ship the Cargo target's fail-closed platform stub.
