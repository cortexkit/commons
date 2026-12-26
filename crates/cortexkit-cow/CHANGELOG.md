# Changelog

## Unreleased

- `start` refuses a destination that is the source, lies inside it or contains
  it, on every backend and before anything is created or removed. Until now it
  cleared the destination first, which could delete the source.
- `Rcopy` takes the local changes of a Git source over whatever diff viewer,
  text conversion or patch format the person has configured. With a viewer that
  prints nothing, the workspace silently had the committed contents.
- A captured Git patch has the real text of a file for which a text conversion
  is configured, so that it applies.
- A `start` of `Rcopy` that fails removes what it has created. A failure after
  `git worktree add` left the checkout on disk and in Git's list.

## 0.1.2

- The package carries the license text and copyright of oh-my-pi's `pi-iso`,
  from which it started (`THIRD-PARTY-NOTICES.md`, `licenses/`). It only named
  the project before. The code doesn't change.

## 0.1.1

- Build for 64-bit Linux with musl. The `FICLONE` ioctl request and the
  timestamp seconds passed to `utimensat` were typed for glibc; they now take
  the type each libc expects.

## 0.1.0 — First commons release

- First published release: copy-on-write workspace isolation (APFS, btrfs, ZFS,
  Linux reflink, Windows block clone, ProjFS, recursive copy) and change capture.
- Use published `subc-os` `DisclaimedCommand` for synchronous backend commands
  and asynchronous git diffs. Add `configure_spawn_trampoline` for process-wide
  macOS configuration; unconfigured macOS child launches now fail closed.
- Confirm child exec and kill/reap on confirmation failure, without blocking
  async runtime workers during confirmation.
- Tests use `tempfile`, and cover the trampoline rule and native clones.
- Deny unsafe code by default, with scoped native syscall/ProjFS exceptions
  and safety explanations.
