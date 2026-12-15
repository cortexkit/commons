# Changelog

## 0.1.0

- First release. A caller describes a confinement profile (read and write
  rules, network, mount policy) and the crate applies it natively: Seatbelt on
  macOS, bubblewrap or direct Landlock on Linux. Nothing runs unconfined, and a
  profile that cannot be applied is refused with a reason code, including
  `target_exec_failed` when the confined program itself cannot start.
