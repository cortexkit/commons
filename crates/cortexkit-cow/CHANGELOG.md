# Changelog

## 0.1.3

- `start` refuses a destination that is the source, lies inside it or contains
  it, on every backend and before anything is created or removed. Until now it
  cleared the destination first, which could delete the source.
- On Linux that includes a folder of the source that is mounted at a second
  path. If the mounts can't settle it, for example with two exports of one file
  server, `start` refuses to replace something that exists.
- On Windows `start` clears the path that it has checked. A destination such as
  `link\..\project`, where `link` leads elsewhere, could name the source to
  Windows and another folder to the check.
- While one `start` creates a workspace, another one for the same path is
  refused, also in another process. Two at once could delete the workspace that
  the first had just returned. A file `.<name>.cortexkit-cow-start` lies beside
  the destination for as long as the call takes.
- `Rcopy` can start again where a killed process has left a checkout behind. Git
  still listed the old one and refused the new one. A locked checkout stays, and
  so does the folder with the source's own repository: `start` refuses both.
- `Rcopy` takes the local changes of a Git source over whatever diff viewer,
  text conversion or patch format the person has configured. With a viewer that
  prints nothing, the workspace silently had the committed contents.
- A captured Git patch has the real text of a file for which a text conversion
  is configured, and three lines of context whatever `diff.context` says, so
  that it applies.
- `diff` of a tree without Git reports a file that became executable or stopped
  being so, and writes the mode of a new or removed script into the patch.
- A `start` of `Rcopy` that fails removes what it has created. A failure after
  `git worktree add` left the checkout on disk and in Git's list.
- `diff` of a tree without Git compares the bytes of files with the same size.
  An edit in the same second as the copy that kept the length was missed, and an
  unchanged file with another time counted as modified. Every such file is read.
- `diff` of a tree without Git shows a symlink as the path it holds, with mode
  120000. It showed the content of the linked file, or failed if there was none.
  A file that became a link, or the reverse, counts as removed and added.
- To write a patch, `diff` of a tree without Git reads a binary file only up to
  its first 8 KiB. Two binary files of the same size are still compared first,
  up to the first difference, and in full if they are equal.
- `diff` of a Git workspace runs up to four Git calls at the same time for its
  untracked files. The answer keeps the order of the paths.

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
