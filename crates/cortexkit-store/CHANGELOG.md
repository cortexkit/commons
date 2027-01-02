# Changelog

## 0.5.21

- A connection that nobody has used for 30 seconds gives its page cache back (up to 2 MB each). One thread per
  process sees to it and sleeps while nothing is due. Nothing else changes: reads reuse the most recently used
  connection, and connections open only as needed.

## 0.5.20

- A repair also works for a database that the program would still have to bring up to date: somebody meets damage and
  updates, and the new version repairs the database before its own steps could run. Until now the repair refused with
  `missing_table` if a later step makes a table that is a promise. The program hands over its migrations with the new
  `RepairRules::steps`. A missing promise table is then excused if the steps up to the recorded version leave a database
  without it, too. The repaired database keeps its version, and the steps run at the next start.
- `check_rules_since` does for the database after each public step what `check_rules` does for the newest one.
  `RuleGaps::no_steps` says that the rules name no steps.

## 0.5.19

- A repair takes at most 128 MiB for the pages of the new database instead of
  256 MiB, so that it also fits a computer with little memory.

## 0.5.18

- Repairs keep more of the private rebuild in memory, so a part rebuilding a
  large SQLite database can do fewer disk writes. Parts can also show counted
  progress while the repair surveys the file and settles missing rows.

## 0.5.17

- A store that has met damage while it ran leaves its files as they are when it closes. Until now it still wrote the log
  into the damaged database, which could take away what a repair needs. It notices damage in every call that ends with
  `StoreError::Damaged`; for damage that only the program sees, such as in `PRAGMA integrity_check`, there is
  `SqliteStore::keep_log_at_close`.

## 0.5.16

- New feature `repair`: `repair::repair_sqlite` builds a new database from what can still be read of a damaged one,
  says what is missing and puts it in place. The program says what a missing row of each table means and
  decides about the things that miss something. The damaged files are kept in `damaged-store/` beside the database.
  Every later repair and `SqliteStore::finished_repair` return the report until the program calls `acknowledge_repair`.
- `SqliteOpener` opens a store with more choices. `look_for_lost_commits` says when the newest commits can no longer be
  read, because an entry of the write-ahead log before them is damaged: `SqliteStore::lost_commits`. SQLite says nothing
  about it. The log is kept in `damaged-store/`, and every such open reports the loss until the program calls
  `acknowledge_lost_commits`. `refuse_lost_commits` makes the open end with the new error `StoreError::LostCommits`
  instead. The other openers don't look.
- `StoreLease::restore_database` puts a backup in the place of a database and moves the old one with its `-wal`, `-shm`
  and `-journal` into `damaged-store/`. Replacing only `store.db` lets SQLite play the old log into the backup.
- `StoreLease::give_up_cut_repair` gives up a repair that a crash cut and that no open can finish.
- `kept_damaged_copies`, `delete_damaged_copy` and `delete_expired_damaged_copies` manage what is in `damaged-store/`.
- An open for writing is refused as damaged when the database file is missing or empty while its write-ahead log still
  holds data. SQLite deleted that log and began an empty database. A reset has to remove `store.db-wal` together with
  `store.db` now, and a restore has to move both away first, as `StoreLease::restore_database` does.
- An open that fails because the database is damaged no longer writes the write-ahead log into it and no longer removes
  the log, which a repair needs.
- An open for writing finishes a repair that a crash cut, or removes what is left of it, also without the feature
  `repair`. It touches only what a repair of this crate has marked, and costs one question to the file system when there
  is nothing. `read_schema_versions` reports such a database as unavailable.

## 0.5.15

- A closure of `with_conn` or `with_conn_mut` that fails or panics after a raw `BEGIN` or `SAVEPOINT` no longer leaves its
  transaction open. Later writes went into that transaction and were lost when the store closed.
- Closing a store ends an open transaction first. With a rollback hook installed, the process could crash there.

## 0.5.14

- `SqliteStore::migrate_marked` says in `MarkedOutcome::migrated.applied` how many steps this run made. It always said 0.

## 0.5.13

- `SqliteStore::migrate_marked` takes a `MarkedChain`, which names the steps that an
  older program can go on with. The database then says which step a program has to
  know, and an older program that knows it opens the database instead of refusing it.
  `MarkedChain::check` asks the same on a read-only connection, and
  `MarkedChain::needed` is the number for a release's manifest. `migrate` stays as it is.

## 0.5.12

- `StoreError::cause` says `disk_full` also when the account's quota on the disk is used up.

## 0.5.11

- `StoreError::cause`, `sqlite_error_cause` and `MigrationOutcome::cause` give
  callers facts they can explain in the person's language, without changing
  existing errors or migration outcomes. The package ships the store's list as
  `causes-cortexkit-store.json`.

## 0.5.10

- Text that a module deletes no longer stays readable in its database file and in
  copies of it. A store, and `prepare_sqlite_connection`, set `secure_delete` to
  `FAST`: SQLite clears deleted content on every page that it writes anyway, which
  costs no extra writes. A page that becomes free as a whole keeps its old bytes
  until it is reused or given back to the file system.

## 0.5.9

- `StoreLease::open_scratch_with_removals` no longer changes the live removals
  journal. It asks the live database which removals it has applied, and refuses
  the copy with `StoreError::RemovalsBehindStore` if the journal no longer holds
  them all, because its last record was damaged or because records or the whole
  file were lost: before, the copy could bring removed data back.
  `StoreLease::open_scratch` refuses such a copy too. A live database that is
  missing or unreadable doesn't stop the restore, but gives a warning on stderr.
- `RemovalJournal::rewrite_owner` keeps a torn final line instead of leaving it
  out, so the next open can still tell whether that removal took effect.
- `SqliteStore::with_read` sees the data of a named private in-memory database
  such as `file:name?mode=memory`. Its reads now share the writer, as for
  `:memory:`, and a reader initializer does not run for it.
- The same holds for a SQLite URI without a file name, such as
  `file:?cache=shared`, which SQLite never shares between connections. Two stores
  can now have such a database open with the same descriptor.
- A database whose stored fence epoch is `u64::MAX` is refused with
  `StoreError::Lease` instead of opening with an epoch another writer may hold.
- A store opened by a relative path stays with its own files when the process
  changes its working directory. Before, `SqliteStore::remove` could write to the
  removals journal of a store in the new directory, and `with_read` could read
  that store. This also holds for `StoreLease` and its copies. Such a path is
  refused if the working directory's name isn't valid UTF-8.
- Opening a store that keeps a removals journal through a SQLite URI, such as
  `file:store.db`, is refused with `StoreError::RemovalsHandlerRequired`, as it
  already was for the plain path. Before, an older copy of the database could
  serve removed data this way. A `StoreLease` for a URI finds that store's journal
  too.
- A copy whose stored fence epoch no real store reaches (`i64::MAX` or more,
  from damaged data) is refused by `StoreLease::open_scratch` and
  `open_scratch_with_removals` with `StoreError::Lease`. Before, opening it could
  use up the epochs of the live store, which then never opened again. In-memory
  stores also refuse to open instead of repeating the largest epoch.
- The documentation of `SqliteStore::with_read` no longer advises calling
  `with_conn` inside a write transaction, which waits forever. To read your own
  uncommitted writes, query the transaction your closure received.
- On Unix, `open_sqlite_with_removals` can create the journal for a bare
  database name such as `store.db`.

## 0.5.8

- Add `prepare_sqlite_connection(&Connection)` for a writable `rusqlite` 0.43
  connection the caller opened itself to a store's database file. It applies the
  per-connection settings store writers get (`busy_timeout` of 5 seconds,
  `foreign_keys = ON`, and on Apple platforms `fullfsync` and
  `checkpoint_fullfsync` for `DriveCacheFlush::Full`) without migrating, taking
  a lease or changing the journal mode, and store writer opens now apply those
  settings through it. Read-only connections do not need it.
- Add `sqlite_error_is_storage_full(&rusqlite::Error)` and
  `sqlite_error_is_damaged(&rusqlite::Error)` so callers with their own SQLite
  errors can classify a borrowed error with the same rules as
  `StoreError::is_storage_full()` and `StoreError::is_damaged()` (`SQLITE_FULL`;
  `SQLITE_CORRUPT` and `SQLITE_NOTADB` with extended codes) instead of matching
  message texts. Store error mapping uses the same two functions.

## 0.5.7

- Report SQLite damage or a non-database file (`SQLITE_CORRUPT` and
  `SQLITE_NOTADB`, including extended result codes) as `StoreError::Damaged`
  instead of `StoreError::Backend`. It has the same display text as `Backend`,
  and `is_damaged()` tells it apart. Callers that handle `Backend` as a backend
  failure should handle `Damaged` too.
- Report a full store or a damaged file during `migrate`, including its
  schema-version table bookkeeping, as `StoreError::StorageFull` or
  `StoreError::Damaged` with a message that still names the migration, instead of
  `StoreError::Migration`. Other migration failures still return
  `StoreError::Migration`.
- Re-export `LeaseError` from the crate root so callers can name the payload
  type of `StoreError::Lease` without depending on `cortexkit-lease` directly.
- Document that `StoreLease::open_scratch` can also open a second live database
  of the same module under the store's one lease.

## 0.5.6

- Add `StoreLease::open_live` to open a live SQLite writer after checking a
  store under its lease, without releasing or reacquiring the lease.

## 0.5.5

- Add `SqliteStore::set_drive_cache_flush` to choose full drive-cache flushes on
  commits and checkpoints (the default), only at checkpoints, or neither on
  Apple platforms. The setting is per writer and is a no-op on other platforms.

## 0.5.4

- Flush the drive's write cache on SQLite writer commits and WAL checkpoints on
  Apple platforms. Pooled readers and other platforms keep their previous behavior.

## 0.5.3

- Serialize SQLite initialization before opening connections to prevent a race
  during concurrent first opens. If initialization fails, all opens return
  the initialization error.

## 0.5.2

- Report SQLite `SQLITE_FULL` as `StoreError::StorageFull`, with the same
  display text as `StoreError::Backend`. Use `is_storage_full()` to distinguish
  a full store from other backend failures.

## 0.5.1

- Add `SqliteStore::with_conn_mut` for writer setup and
  `SqliteStore::set_reader_init` for setup of each pooled reader. Hook setters
  such as `commit_hook`, `rollback_hook`, and `authorizer` now require
  `&mut Connection` in `rusqlite` 0.43. Reader setup is a no-op for in-memory
  stores, which share the writer for reads.

## 0.5.0

- Upgrade to `rusqlite` 0.43 with bundled SQLite 3.54.1, which includes
  SQLite's WAL-reset fix (first released in 3.51.3).
- Breaking: store callbacks and removals handlers that use `rusqlite` types
  now use the 0.43 types. Update any direct `rusqlite` dependency to match.

## 0.4.5

- Require `cortexkit-lease` 0.1.10 so opening a store on Windows does not grant
  write access on an existing directory where the owner has denied it.

## 0.4.4

- Fix a process losing its SQLite locks when it called `read_schema_versions`
  while it already had the store open. Plain file handles used by the prechecks
  dropped SQLite's process-wide advisory locks when closed, including the
  shared-memory lifetime lock; another process could then truncate the mapped
  shared memory and crash the store holder. Prechecks now use metadata only,
  and only SQLite opens the database and its WAL/shared-memory sidecars.
- Require existing WAL and initialized shared-memory sidecars for schema-version
  inspection. Closed stores still report `SchemaVersionsUnavailable` without
  creating sidecars; rollback-journal databases without sidecars now also report
  unavailable, because metadata alone cannot distinguish them from closed WAL
  stores. Normal store opens enable WAL. The public API is unchanged.

## 0.4.3

- Stop creating lease files or directories for in-memory and temporary SQLite
  databases (`:memory:`, an empty path, or a memory `file:` URI). They now use
  in-process lease handles with fence epochs, so fenced writes keep working.
  Private memory databases with the same descriptor may open concurrently:
  each connection has its own database. Shared-cache memory URIs retain
  descriptor-keyed single-writer exclusivity within the process until the last
  lease handle is dropped.
- Disk-backed `file:` URIs still take the existing file lease derived from the
  URI string's parent directory; URI syntax alone does not exempt a disk store.
  Removals behavior is unchanged: memory/URI stores cannot adopt a removals
  journal, and `remove` on a plain store returns `RemovalsHandlerRequired`
  without writing a journal.

## 0.4.2

- Add `read_schema_versions` to inspect recorded namespace versions without
  taking the lease, replaying removals, migrating, or creating a database,
  lease, or journal.
  Reads include committed WAL data while a live holder continues writing.
  Unavailable read-only shared memory is reported as an error, not as an empty
  or potentially stale version map. Callers must re-check after taking the
  lease and before migrating. SQLite may create WAL sidecars if a writer closes
  and removes them between the sidecar precheck and the read-only open.

## 0.4.1

- Fix: a superseded writer could leave a removal in the journal that no
  current writer decided. A superseded writer is an older process still
  running after a newer one took a higher lease epoch and made a fenced write.
  `SqliteStore::remove` appended the record before checking anything about the
  fence, and its erase was not fenced at all, so such a writer journaled the
  record and every later open replayed it.
- `SqliteStore::remove` is now a fenced write, like
  `SqliteStore::with_conn_fenced`, and both run the same check. Inside the
  IMMEDIATE transaction it already took, and before appending the record, it
  reads the database's fence epoch. When that is above the store's lease epoch
  it refuses with `StoreError::Fenced`, and nothing is appended or erased.
  Otherwise it stamps the store's epoch as the fence epoch, creating the
  `cortexkit_fence` table if it is absent, so a newer writer's removal also
  fences older writers. The transaction holds SQLite's write lock from the
  check through the append to the erase's commit, so no other process can stamp
  a higher epoch in between: a record reaches the journal only when its erase
  will pass the fence.
- Behaviour change: a database whose module removes data now carries a
  `cortexkit_fence` row, even if it never called `with_conn_fenced`. The
  journal format and replay at open are unchanged.

## 0.4.0

- Add a removals journal, so an older copy of `store.db` (a backup restore, a
  hand-placed export, a new machine) can no longer serve data a module removed.
  Each removal is recorded in `<store dir>/removals/journal` (directory 0700,
  file 0600), append-only JSON lines with a header naming the store's owner and
  CRC-32C-checked records numbered 1, 2, 3, ….
- `open_sqlite_with_removals(descriptor, options, handler)` opens like
  `open_sqlite_with`, then replays every record newer than the database's
  `applied_removal_seq` through `RemovalsHandler::replay`, one transaction each,
  before serving. Its first open of a store creates the journal, with one record
  per tombstone `RemovalsHandler::backfill` returns.
- `SqliteStore::remove(kind, ids, erase)` appends and syncs the record, then runs
  `erase` in the transaction that advances `applied_removal_seq`. A torn final
  line left by a crash during the append is dropped on the next open; a damaged
  record anywhere else, a sequence gap or a repeated sequence refuses.
  `SqliteStore::applied_removal_seq` reports the database's applied sequence.
- `StoreLease::open_scratch_with_removals(path, options, handler)` replays the
  live store's journal onto a scratch copy before returning, and refuses a copy
  ahead of that journal. `RemovalJournal::rewrite_owner` rewrites the journal's
  owner for a module that changes its owner on purpose; `RemovalJournal::path`
  names the journal file.
- Add `StoreError::RemovalsUnreadable`, `RemovalsBehindStore`, `RemovalsMissing`,
  `RemovalsOwnerMismatch` and `RemovalsHandlerRequired`. These break downstream
  exhaustive matches, hence the minor version bump.
- Breaking: `StoreError` is now `#[non_exhaustive]`, so a match on it needs a
  catch-all arm. Later releases can then add a variant without another breaking
  bump.
- Behaviour change: `open_sqlite` and `StoreLease::open_scratch` now refuse a
  store with a `removals/` directory beside its database, or whose database has
  applied a removal, with `StoreError::RemovalsHandlerRequired`. A store that
  never adopted the journal opens exactly as before. The directory check runs
  after the lease is taken and before SQLite opens.
- New dependency: `serde_json` (with the `sqlite` feature), to read the journal.
- The README now states that a store's database must be reachable through
  exactly one path: a second path (a hard link, a second mount) takes a
  different lease, and the fence does not stop two writers holding one each.

## 0.3.3

- A `store.db` that arrives without its `*.lease` files (a backup restored onto
  another machine, a copy placed by hand, lease files deleted) now opens and
  takes fenced writes at once. Previously a fresh lease started at epoch 1
  while the database still carried the old fence epoch N, so every
  `with_conn_fenced` write was refused with `StoreError::Fenced` until N
  restarts had passed.
- `open_sqlite`, `open_sqlite_with` and `StoreLease::open_scratch` read the
  database's fence epoch beside the owner check, before WAL is enabled. When it
  is at or above the lease's epoch, the lease's persisted epoch is raised to
  one above it (through `LeaseHandle::raise_epoch`, written and synced under
  the held exclusive lock) and the store uses it. Epochs are never lowered, so
  an older writer is still fenced out. For `open_scratch` the raise applies to
  the shared lease, so `StoreLease::epoch` then reports the raised value.
- If a raise is needed and the lease implementation cannot raise, the open is
  refused with `StoreError::Lease` (an `Unsupported` I/O error naming the
  database and both epochs) instead of serving a store whose fenced writes
  would all fail.
- A database that has never taken a fenced write is not changed: the check
  only reads, and the fence table is still created by the first fenced write.
- Requires `cortexkit-lease` 0.1.4. A patch release: no public API changed.

## 0.3.2

- `open_sqlite` now takes the single-writer lease before it opens the
  database, as its documentation always said. Previously it opened SQLite and
  checked the recorded owner first, so a second opener of a held store read the
  live database (and could create or write its `-wal` and `-shm`) before being
  refused. A refused same-owner opener now never opens SQLite.
- An opener under a different `(module_id, storage_namespace)` derives a
  different lease key, so it now takes its own lease, is refused by the owner
  check with `StoreError::OwnershipMismatch`, and releases that lease before
  returning. Its lease file stays in the store's directory, as lease files
  always do; before this release such an opener created no lease file.
- Add `acquire_store_lease(&StorageDescriptor) -> Result<StoreLease, StoreError>`:
  takes the same lease as `open_sqlite` (same directory and key, derived by the
  same code) without opening SQLite, writing `cortexkit_owner` or touching the
  database files, so a maintenance tool such as a restore can keep the module's
  writer out. `StoreLease` releases on drop and exposes `epoch()`. A refused
  acquire never changes the persisted epoch or creates a file; it can only
  reapply owner-only permissions (see the function's documentation).
- Add `StoreLease::open_scratch(path, options)`: opens a different database
  file, such as a temporary copy being prepared to replace the live store, with
  the same pragmas and file modes, checking its owner against the lease's
  descriptor. It takes no second lease and never opens the live database; the
  lease stays held until the guard and every scratch store are dropped.
- A patch release: the new API is additive, and the reordering is a safety fix
  that existing `0.3` dependents should pick up with `cargo update`.
- Fix two documentation links to `with_conn` that did not resolve.

## 0.3.1

- Close pooled read-only connections before checkpointing and closing the SQLite
  writer. Previously, the writer closed first, leaving `-wal` and `-shm` beside
  the main database; restoring a saved `store.db` could then replay those newer
  WAL frames and silently undo the restore or mix database states.

## 0.3.0

- File-backed SQLite writer opens now claim a persistent
  `(module_id, storage_namespace)` owner in `cortexkit_owner` inside an immediate
  transaction, before taking a lease. Different owners are refused even through
  symlinks or hard links; databases without an owner are claimed on their next
  writer open, and matching owners can reopen normally.
- Checkpoint the owner row only on its first claim, on a best-effort basis. A
  busy, incomplete or failed checkpoint emits a warning without refusing startup;
  a hard-link alias may not see the new owner until the next checkpoint. Opens
  for an already-recorded owner do not checkpoint, preserving restart availability
  with active read snapshots and the lease error for competing matching writers.
- Add `StoreError::OwnershipMismatch`, reporting the recorded and requested
  owners. `StoreError` is not `#[non_exhaustive]`, so this is a breaking change
  for downstream exhaustive matches and requires the minor version bump.
- Read-only operations do not claim or check ownership. In-memory and SQLite URI
  databases remain exempt. Intentionally assigning a file to a new owner requires
  clearing its `cortexkit_owner` row with all writers stopped; no ownership-reset
  API is provided.
- An open whose owner is already recorded only reads it, without SQLite's write
  lock, so a second same-owner process reaches the lease refusal even while the
  live writer is mid-transaction. A first owner claim checkpoints the row into
  the main file on a best-effort basis: a busy checkpoint logs a warning instead
  of failing startup.
- On a fresh database, the opener that wins the owner claim retries its switch to
  WAL, within the busy timeout, while a refused opener finishes its transaction,
  so the rightful owner does not fail to start.

## 0.2.4

- On Windows, store files and the store's own directory are now owner-only:
  only the user running the program can open them, as with mode 0600 and
  0700 on Unix.
- In-memory databases and SQLite URIs are no longer treated as file paths
  when protecting files. They name no file on disk, and on Windows their
  `:` and `?` made the open fail.

## 0.2.3

- Add opt-in `SqliteStore::with_read` for committed, consistent read-only snapshots
  without waiting on the writer mutex for file-backed WAL stores. Readers are
  opened lazily in a bounded pool (default: four); exhaustion returns a pool error
  after the busy timeout. In-memory stores use the existing writer mutex instead.
- Add `open_sqlite_with` and `SqliteOpenOptions` to configure the reader limit and
  the shared writer/reader busy timeout. Existing writer, migration, lease, and
  fence behavior remains unchanged.
