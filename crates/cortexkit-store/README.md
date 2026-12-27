# cortexkit-store

> [!WARNING]
> **Alpha.** cortexkit-store is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

SQLite module storage: opening databases, applying versioned migrations, and holding a single-writer lease.

Add to `Cargo.toml`:

```toml
[dependencies]
cortexkit-store = "0.5.9"
```

The crate re-exports `StorageDescriptor`. See the [crate source](src/lib.rs) for opening and reading storage.

File-backed writer opens take the single-writer lease first, then record a `(module_id, storage_namespace)` owner in `cortexkit_owner`; a different owner is refused with `StoreError::OwnershipMismatch`. A second opener of a held store is refused with `StoreError::Lease` before SQLite opens the database. Read-only operations do not claim or check ownership; in-memory databases and SQLite URIs are exempt. An intentional ownership change requires stopping all writers and clearing the owner row; there is no transfer API.

Maintenance tools that must keep a module's writer out without opening its database (a backup restore, for example) call `acquire_store_lease(&descriptor)`. It takes the same lease `open_sqlite` takes and returns a `StoreLease` guard that releases it on drop. While it is held, `StoreLease::open_scratch(path, options)` opens a separate database file, such as a copy to be migrated and verified before it replaces the live one, with the store's usual pragmas and file modes and without a second lease.

A `store.db` moved to another machine (a backup restored, a copy placed by hand) opens and takes fenced writes without its `*.lease` files. Every writer open, and `open_scratch`, reads the epoch the database's last fenced write stamped and, when it is at or above the lease's epoch, raises the lease's persisted epoch to one above it before serving. Epochs are never lowered, so a lingering older writer is still fenced out.

A store's database must be reachable through exactly one path. The lease lives beside the database, so the same `store.db` opened through a second path (a hard link in another directory, or a second mount of the same disk) takes a different lease. Two writers can then both hold one, and the fence does not stop them. The store does not detect this layout.

On Apple platforms, keep the default `DriveCacheFlush::Full` when every committed write must survive a power failure or kernel panic. Call `store.set_drive_cache_flush(DriveCacheFlush::CheckpointsOnly)` to flush the drive's write cache only at checkpoints if losing commits since the last checkpoint is acceptable but database corruption is not. Use `DriveCacheFlush::Off` only for tests or caches that can be rebuilt: it can lose recent commits, and a power failure during a checkpoint can damage the WAL-mode database. The setting applies to the opened writer only and does nothing on other platforms.

For a writable `rusqlite` 0.43 connection you open yourself to run writes or checkpoints on the same database file, call `prepare_sqlite_connection(&conn)` right after opening it to apply the store's per-connection settings (Apple drive-cache flushes, foreign keys and default busy timeout) without migrating, taking the lease or changing the journal mode; a read-only connection does not need it.

## Stores that an older program can still use

An update that is taken back puts an older program in front of a database that a newer one migrated. A program that refuses every such database makes `ck` put an old copy back: everything since the update is lost, and what was waiting then can happen a second time. Most steps don't call for that. `migrate_marked` lets the newer program say so in the database.

```rust
const HARMLESS: &[HarmlessStep] = &[HarmlessStep {
    version: 45,
    because: "a new table; an older program doesn't read it, and a missing row means no answer yet",
}];
const CHAIN: MarkedChain = MarkedChain::new(MIGRATIONS, HARMLESS);

let outcome = store.migrate_marked("answers", CHAIN)?;
if !outcome.can_serve() {
    // Refuse, as for every database that is too new. `outcome.cause(module_id)` says why.
}
```

- **What is stored.** The table `cortexkit_schema_needed (namespace TEXT PRIMARY KEY, version INTEGER NOT NULL)` holds the highest step that a program has to know, per chain. It changes in the transaction of the step. A program may use the database when its own last step is at least that number. Without a number, or with an unreadable one, it refuses. A module that runs its migrations itself can write and read this table by these rules.
- **A step that isn't named counts as needed.** Name one as harmless only when all of this is true, and write down why:
  - The older program's statements still work, and nothing that the step or the newer program writes misleads it. One row with a value that it doesn't know mustn't fail a whole list.
  - The older program may act as if the step weren't there. A new table that holds something back (a block, a removed permission, a deletion) is needed, although it's only a new table.
  - The newer program copes with rows that the older one wrote after the step. The step doesn't run again, so its new columns are empty there, and a conversion that it made is missing.
- **Data can change without a step.** When a newer program begins to write something that an older one would misread, add a step for it. `SELECT 1` is enough as its statement.
- **A new chain** is unknown to older programs, so they can't refuse it. If they couldn't live with it, add a needed step to a chain that they know.
- **The first version with marks** has to raise the needed step once, with an empty step if there's nothing else to migrate. The version before it refuses every newer database, and somebody can update from there to a later version directly. Only a release whose number is higher than that old version's makes `ck` take the copy that this undo needs.
- **A chain can begin later than at step 1.** What came before it counts as needed. So a module can run its oldest steps in its own way, and use one marked chain for the rest, for `check` and for the manifest's number.
- **Never name a step afterwards** that was already released as needed. The number would go down.
- **For the release,** `MarkedChain::needed()` is the number for `stores` in `release-manifest.json`. With several chains in one database, take their sum. Let the release script call it, so nobody types it. Before a release, open a database of the new version with the released program.
- **For a self-check,** `MarkedChain::check(&connection, namespace)` answers the same question on a read-only connection.

## Removals journal

A module's tombstones live inside `store.db`, so an older copy of the database (an Engram restore, a hand-placed export, Time Machine, a new machine) would bring deleted data back. A module that deletes data keeps the evidence of each removal outside the database, in `<store dir>/removals/journal` (directory mode 0700, file mode 0600), and every open replays the records the database has not applied yet before it serves.

- Open with `open_sqlite_with_removals(&descriptor, options, &handler)`. `handler` implements `RemovalsHandler::replay(&Transaction, &RemovalRecord)`, which erases a record's ids. It must touch the database only and be idempotent; cleanup outside the database goes through the module's own receipts and retries.
- Remove with `store.remove(kind, ids, erase)`. The record is appended and synced first; `erase` then runs in the transaction that records the removal as applied. `kind` is the module's own word ("session", "transcript"); one record may carry many ids.
- Records are never compacted: an older generation can come back at any time.
- The open refuses to serve when the journal is damaged (`RemovalsUnreadable`), ends before the database's applied removals (`RemovalsBehindStore`), is missing while the database has applied removals (`RemovalsMissing`), or names another owner (`RemovalsOwnerMismatch`). A torn final line, left by a crash during an append, is dropped: its erase never ran.
- Once a store has a `removals/` directory or has applied a removal, a plain `open_sqlite` or `StoreLease::open_scratch` is refused with `RemovalsHandlerRequired`, also when the path is a SQLite URI (`file:store.db`).
- A restore tool holds `acquire_store_lease` and opens its copy with `StoreLease::open_scratch_with_removals(path, options, &handler)`, which replays the live store's journal onto the copy before it returns, and refuses a copy that is ahead of that journal. It never changes the live journal's contents. It also reads the live database: if that has applied a removal that the journal no longer holds, because records were lost or the final one was damaged, the copy is refused (`RemovalsBehindStore`). A live database that is missing or unreadable can't be compared, so the copy is prepared from the journal alone, with a warning on stderr. A torn final line that the live database has not applied is left out, also with a warning.

### Adopting the journal

1. **Backfill.** The first `open_sqlite_with_removals` of a store creates the journal. A module that removed data before adopting has that evidence only inside its database, so it implements `RemovalsHandler::backfill` to return one `Removal` per existing tombstone. They are written in the same step that creates the journal, and replayed before the store serves.
2. **Back it up.** Add `<store dir>/removals/` to the module's `engram-catalog.json` as its own portable filetree entry, with `"capture": "after_databases"` on that entry. Don't exclude it: a dead disk would lose it, and a restore onto a new machine would bring back every removed item. The field makes Engram capture it after every database entry of the generation, so within one generation the journal is never behind the store.
3. **Restore contract.** In the module's Engram restore contract (the table of what each backed-up path holds and how a restore treats it), the row for the journal says "evidence of removal: <module>/removals, captured, replayed on open". A restore installs the newest journal it has and never one older than the restored database. A journal restored together with its database from the same generation satisfies that.

**Adoption gate.** A module may declare `"capture": "after_databases"` at any time, but must not rely on the journal's restore guarantee until every machine that backs the module up runs an Engram release that honours the field. Engram releases from 2026-10-21 on honour it. An older Engram ignores the field and captures filetree entries before page-db entries (databases Engram captures page by page), so for such a store it would capture `removals/` first, and a restore of that generation could fail with `RemovalsBehindStore`.

### Changing the owner

The journal header records the store's `(module_id, storage_namespace)` owner. That value holds no machine id, so a restore onto a new machine matches. A module that changes its owner on purpose stops every writer, clears the database's `cortexkit_owner` row, takes `acquire_store_lease` for the new descriptor, and calls `RemovalJournal::rewrite_owner(&lease, previous_module_id, previous_storage_namespace)`, which rewrites the header and keeps every record.
