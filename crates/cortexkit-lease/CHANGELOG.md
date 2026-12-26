# Changelog

## 0.1.16

- Taking a file lease no longer empties the file before it writes the new epoch,
  so an interruption in between can't restart the epochs at 1.
- A lease file now always has the same length: the epoch is padded with spaces.
  A full disk can no longer cut the new epoch short and leave a smaller one than
  before. Older versions can still read the file, and an older file is padded the
  first time its lease is taken.
- An exclusive acquire of a lease whose epoch is already `u64::MAX` is refused
  with `LeaseError::Io` instead of handing out the same epoch again.

## 0.1.15

- Add `FileLeaseStore::any_held`, which tells whether somebody holds a lease in
  a directory exclusively. It asks the operating system and takes no lock, so
  asking never makes a module that starts meanwhile miss its lease. The lock
  itself is unchanged.

## 0.1.14

- On Windows, `durable_replace` waits up to a second for a program that has the
  destination open, instead of failing at once. If the file stays open, the
  error is the same as before, and the old file is unchanged.

## 0.1.13

- Builds for 32-bit Android (`armv7-linux-androideabi`). No behavior changed.

## 0.1.12

- On Windows, tightening an existing folder preserves the current user's access
  to files that inherit permissions, without widening the user's access to the
  folder itself.

## 0.1.11

- Add `verify_private_handle`, `create_private_file_at`,
  `create_private_dir_at`, and `remove_at`. Check permissions and create or
  remove entries relative to an open directory without resolving its path
  again. The creation helpers refuse existing entries; removal does not follow
  links or traverse non-empty directories.

## 0.1.10

- On Windows, `create_private_dir` preserves existing denies and the current
  user's grants, makes retained inherited entries explicit, and removes grants
  to other principals without changing ownership. It needs `WRITE_DAC` to
  change the access list and leaves the list unchanged if it cannot open the
  directory with that right. If no grant applies to the user, it adds an
  inheritable full-control grant for that user after the retained denies.
  Newly created directories still get a protected, inheritable current-user
  DACL.

## 0.1.9

- `FileLeaseStore::remove_if_free` removes a lease file by name without a key or
  a blocking lock. Use it only after deleting the guarded resource and its data:
  removing the lease file resets the fence epoch.

## 0.1.8

- Exclusive file lease holders can remove the lease file once its guarded
  resource and data have been deleted. Removal resets the persisted fence epoch.
- Shared and exclusive acquisition now recheck file identity after locking and
  retry a bounded number of times if the path changed. This keeps an acquirer
  that opened the file before removal from holding a lease on a detached file.
  Windows removal uses POSIX delete semantics to unlink while other handles
  remain open, and returns the OS error where those semantics are unavailable.

## 0.1.7

- Windows private-file and directory operations now support paths beyond
  `MAX_PATH`, including permission verification and restoring inheritance.
  Direct Win32 calls (also durable replacement, directory syncing, and the
  test-support security helpers) use normalized absolute verbatim paths, with
  UNC support. Already-verbatim and device paths are preserved, diagnostics
  retain the caller's path, and Unix behavior is unchanged.

## 0.1.6

- On Windows, `verify_private` now requires a protected DACL and returns
  `NotPrivate::Unprotected` when permissions can be inherited from the parent.
  A caller found that an unprotected, user-only DACL was accepted even though a
  later parent permission change could propagate broader access into the entry.
  Entries created or protected by `create_private_dir`, `create_private_file`,
  `protect_file`, or `protect_dir_only` already have protected DACLs and are
  unaffected. Unix behavior is unchanged because mode bits are not inherited.

## 0.1.5

- Add `verify_private` and `NotPrivate` to check ownership and owner-only
  permissions without following a symlink or reparse point. Refusals identify
  the offending SID (with well-known account aliases where available) or Unix
  principal, without potentially slow domain lookups.
- Add `reset_to_inherited` so a backup tool can restore normal Windows DACL
  inheritance, optionally recursively, without traversing reparse points or
  changing ownership. On Unix it checks existence but leaves modes unchanged:
  Unix has no permission inheritance, and the caller applies captured mode bits.
- Add `create_private_file` to create a new read/write file with owner-only
  security from the instant it exists, refusing existing entries.
- Add `protect_dir_only` to tighten an existing directory without changing
  existing children's ACLs or Unix modes. Unlike `create_private_dir`, the
  Windows operation does not propagate ACL changes into existing contents.
- When protecting Windows files and directories, assign the current token user's
  SID as owner only if ownership differs, including with an elevated token whose
  default owner may be Administrators. Entries already owned by the user need
  only READ_CONTROL and WRITE_DAC, as before. New files and directories receive
  the user's SID explicitly in their creation descriptor.
- Keep existing-directory tightening failures in `create_private_dir` diagnostic
  only, as in 0.1.4; callers needing proof use `verify_private`. `protect_file` and
  `protect_dir_only` return protection and ownership-setting failures.

## 0.1.4

- Add `LeaseHandle::raise_epoch(at_least)`: raises a held exclusive lease's
  epoch to at least `at_least`, persists and syncs it through the held lock,
  and returns the resulting epoch. It never lowers an epoch, works through a
  shared `Arc<dyn LeaseHandle>`, and refuses on a shared (reader) handle. For a
  writer whose fence token is behind a token already stamped in the data it
  guards, such as a database restored without its lease files.
- Additive: the new trait method has a default that returns `LeaseError::Io`
  with `io::ErrorKind::Unsupported`, so existing `LeaseHandle` implementors
  still compile and callers can tell that the raise did not happen.

## 0.1.3

- Add `durable_replace` and `sync_dir` helpers for durable local filesystem updates on Unix and Windows.

## 0.1.2

- Add an opt-in, Windows-only `test-support` module for native ACL observations,
  assertions and disposable broad-ACL fixtures. The feature is off by default.
- Windows files and directories are now owner-only, using protected DACLs that
  grant only the current process user full control. New directories pass these
  permissions on to their children; reparse points are never adjusted.
- Narrowing existing Windows directories also replaces broad inherited ACLs on
  existing descendants, while preserving protected child DACLs.
