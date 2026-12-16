# Changelog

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
