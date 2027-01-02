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

An open for writing is refused as damaged when `store.db` is missing or empty while its `-wal` still holds data. SQLite would delete the log, which can hold all that is left, and begin an empty database. So deleting only `store.db` no longer gives an empty store: to begin anew on purpose, remove its `-wal`, `-shm` and `-journal` as well. When the file system doesn't say whether these files exist, the open ends as `StoreError::Io`, and nothing was touched.

**Restoring a backup.** Use `StoreLease::restore_database`:

```rust
let lease = acquire_store_lease(&descriptor)?;
let old = lease.restore_database(&backup)?; // what was there, in damaged-store/
let store = lease.open_live(SqliteOpenOptions::default())?;
```

It puts a copy of the backup in the place of `store.db` and moves the old file together with its `-wal`, `-shm` and `-journal` into `damaged-store/<UTC time>/`, where `kept_damaged_copies` lists it. Replacing only `store.db` by hand goes wrong: SQLite can't tell that a log beside it belongs to another database, plays it into the copy, and rows of the log replace or damage those of the backup. After a failed open the log is there more often than it used to be, because the crate leaves it for a repair. Every other connection to the database must be closed, and the backup must be a whole database in one file, without a `-wal` of its own. A crash in the middle leaves the old database whole, or a small file that no program takes for a database; then restore again.

A `store.db` moved to another machine (a backup restored, a copy placed by hand) opens and takes fenced writes without its `*.lease` files. Every writer open, and `open_scratch`, reads the epoch the database's last fenced write stamped and, when it is at or above the lease's epoch, raises the lease's persisted epoch to one above it before serving. Epochs are never lowered, so a lingering older writer is still fenced out.

A store's database must be reachable through exactly one path. The lease lives beside the database, so the same `store.db` opened through a second path (a hard link in another directory, or a second mount of the same disk) takes a different lease. Two writers can then both hold one, and the fence does not stop them. The store does not detect this layout.

On Apple platforms, keep the default `DriveCacheFlush::Full` when every committed write must survive a power failure or kernel panic. Call `store.set_drive_cache_flush(DriveCacheFlush::CheckpointsOnly)` to flush the drive's write cache only at checkpoints if losing commits since the last checkpoint is acceptable but database corruption is not. Use `DriveCacheFlush::Off` only for tests or caches that can be rebuilt: it can lose recent commits, and a power failure during a checkpoint can damage the WAL-mode database. The setting applies to the opened writer only and does nothing on other platforms.

For a writable `rusqlite` 0.43 connection you open yourself to run writes or checkpoints on the same database file, call `prepare_sqlite_connection(&conn)` right after opening it to apply the store's per-connection settings (Apple drive-cache flushes, foreign keys and default busy timeout) without migrating, taking the lease or changing the journal mode; a read-only connection does not need it.

A connection to a file-backed store gives up its unused SQLite page cache after at least 30 seconds without use. One worker per process rounds deadlines up to the next 30-second tick and sleeps indefinitely when there are no pending trims. It skips busy connections; a checkout or close can wait for a trim already running on its connection. In-memory stores and connections explicitly using `cache=shared` are not trimmed. Do not enable SQLite shared cache process-wide if trimming must never wait for another connection.

A helper started by spawning or by `fork` followed by `exec` has its own worker, started only if it opens a store that needs one. Do not use or close an inherited SQLite store in the child between `fork` and `exec`.

## Repairing a damaged database

Most damage is one page of one table or index. With the feature `repair`, `repair_sqlite` builds a new database from what can still be read and told apart, says what is missing, and puts it in the damaged one's place. Nothing in this crate starts it: a program does, when it has learned from `StoreError::is_damaged` that its database is damaged and the person wants it repaired.

```rust
struct Rules;

impl RepairRules for Rules {
    fn tables(&self) -> &[TableRule] {
        &[
            TableRule { name: "messages", kind: TableKind::Judged },
            TableRule { name: "finished_jobs", kind: TableKind::Promise },
            TableRule { name: "search", kind: TableKind::Rebuilt },
        ]
    }

    fn settle(&self, tx: &Transaction<'_>, missing: &[Missing]) -> Result<Settled, RepairRefusal> {
        // Remove each chat that misses messages, or keep it with a mark.
    }
}

match repair_sqlite(&descriptor, &Rules, &mut |step| show(step))? {
    RepairEnd::Repaired(report) => {
        // Say what is missing and fill the emptied tables again. Then:
        acknowledge_repair(&descriptor, &report.kept.name)?;
    }
    RepairEnd::NotDamaged => {}
    RepairEnd::NotRepairable(refusal) => { /* offer the newest backup */ }
    RepairEnd::NoSpace { needed_bytes, free_bytes } => {}
    _ => {}
}
```

- **What the loss of a row means** is the program's to say, for every table. A `Rebuilt` table that misses anything is emptied and the program fills it again. For `Judged` tables, `settle` decides about each thing (a chat, a job) that misses something. One missing row of a `Promise` table, or doubt about one, ends the repair, and so does a `settle` that changes one, also through a foreign key or a trigger. This crate's own tables are promises. A table without a rule ends the repair, so a program's tests should call `check_rules` on a database made with all its migrations. Name the migrations in `steps`, too: damage is often found by an update, before the program could bring the database up to date, and only the steps say that a table isn't there yet. `check_rules_since` checks the databases of the older public versions.
- **Doubt removes nothing.** A row that the table still has stays. `Missing::disputed` lists it when an undamaged index contradicts it, when a page that nothing refers to any more has another version of it, or when it was read from a page that is damaged elsewhere. Only of two rows with a value that one of them may have, neither is kept, and both are listed.
- **What `Missing::exact` means.** An undamaged index over the whole table names every missing row, nothing in the file contradicts it, and no row is unconfirmed. It is as good as the index is new: when a lost write has left the table and the index old together, neither knows the newest rows. Without `exact`, more rows can be missing in the ranges, and a range can be open.
- **Give every table from which people delete a full index,** and every promise table: one that isn't partial; a `UNIQUE` constraint makes one, too. Without one, an old page that comes back brings deleted rows and old values with it, and nothing says so. With one, they are listed as disputed. When a page of another table is lost, the pages below it can look like this table's, and only an index that agrees with the table settles that. `check_rules` lists the promise tables without one. A page that no other damage explains puts a promise in doubt also with an index, and so does a damaged page of the table itself.
- **A lost page that leads to others** doesn't cost the rows below it when an index can tell them. The pages with the rows are put back when they fit into a gap of exactly one table, every full index of it names exactly their rows with the same values, and no second version of them lies around. Most tables begin with a number and a text, so often another, whole table could have such rows, too. Then one of these indexes must be unique and have different texts of at least 32 bytes together in that page. Two tables with a running number agree in every entry, and many have a row named "default"; the columns that the index doesn't hold would then be the other table's. `Repaired::put_back` names the tables and how many rows came back, and `Missing::left_out` counts the readable rows that nothing confirmed. In a `WITHOUT ROWID` table, the lost page has rows of its own, which stay missing.
- **An index confirms only its own columns.** In the others, a row that was put back can be older than the one that was lost. `Missing::unconfirmed` names these columns and rows. `settle` decides about them in a `Judged` table; a `Rebuilt` table is emptied, and a `Promise` ends the repair. So a promise table that should survive the loss of such a page needs full indexes that hold all of its columns between them. A row from before a column was added doesn't have that column, and an index that holds it then confirms nothing. When the list of free pages is damaged as well, a table with an unconfirmed column gets no page back: one that it gave up long ago, for example in a migration that made the table anew, looks the same then.
- **A database that is newer than the program** isn't damaged for that reason. A table that the program doesn't know stops the repair; for everything else implement `RepairRules::accept`, for example with `MarkedChain::check`.
- **The schema is the damaged database's own,** so the new one is as old as the damaged one was and the migrations go on from there.
- **What it needs.** The store's lease, and nobody else in the database: the program must have closed the store and every other connection to the file, readers included. Otherwise the repair ends as `files_in_use`. No other program should have the database open during a repair, such as a database browser: one that waits for SQLite's lock in the last step still has the old file afterwards. It needs space for a copy of the damaged files (none where the file system shares blocks, as on APFS or Btrfs) and for a new database. The number is an estimate; when the disk is full before the end, the repair ends as `NoSpace`, too. The damaged database then holds what it held, no copy of it stays, and the repair can run again. (In the last steps, pages from its log can have moved into the file, as at every ordinary close.) The damaged files are read several times.
- **What it leaves.** The damaged files are kept in `damaged-store/<UTC time>/` beside the database, readable by the owner only. Files that `restore_database` has replaced are there, too. They hold what a person has deleted since, so call `delete_expired_damaged_copies` now and then; it deletes copies that are older than 30 days. `kept_damaged_copies` and `delete_damaged_copy` are for a list with a button. A copy can't be deleted while a repair that was cut still needs it.
- **A crash at any point** leaves the damaged database as it was, or the next open for writing finishes the repair. That holds for every opener of this crate, `StoreLease::open_scratch` included, also without the feature `repair`. An older version that doesn't know about it and opens the store in between loses nothing: `src/damage/exchange.rs` has the order of the steps and why. When something can't be read that decides what the files are, or the database file is gone in the middle of a repair, the open ends with an error that names the folder and the kept copy, and everything stays as it is. When that error comes back at every open, `StoreLease::give_up_cut_repair` is the way on: it removes the repair's folder and leaves the database, its log and the kept copy as they are. When the exchange is dropped and nobody has written to the database since, the copy goes as well, because the database still holds all of it.
- **A finished repair is told until it is acknowledged.** The process can end before `repair_sqlite` returns, and then the emptied tables still wait to be filled. So ask `SqliteStore::finished_repair` after every open. The next `repair_sqlite` returns the same report and does nothing else. The report belongs to the repaired database, which has a mark in the table `cortexkit_repair`: when a person puts a backup in its place, the report isn't told for that one.
- **Where it works.** In a folder of its own beside the database, `store.db.cortexkit-repair/`. The first file in it says that this crate made it, for which database and for whom. An open removes only files with the names that a repair gives, and nothing that this file doesn't prove to be a repair's. It leaves alone what a later version or a program with another owner has begun. When something else has that name, the repair ends as `folder_in_the_way`. A database whose own name is so long that the file system allows no such folder opens as ever and can't be repaired.
- **Who is kept out.** From the moment a repair has marked its folder, every open by this crate ends as "in use", also one with another `(module_id, storage_namespace)` and `open_scratch` of the same file, which have another lease. An older version with another owner is refused by the owner that the database names. While the files are exchanged, SQLite's own lock keeps everybody out. On Windows, that lock has to go before the last step, and a handle beside which nobody can write takes its place: others can still open the old file for reading then, and may go on reading it after the exchange. When a program there keeps the file open in a way that doesn't allow the rename, the repair ends as `files_in_use`.
- **Where it doesn't work.** On a file system that can't replace a file in one step, such as FAT or exFAT and some network disks. A power cut there can leave no `store.db` at all. The next open then says so and names the kept copy. On Windows, a database that is reached through a link isn't repaired (`reached_by_link`).

**What a repair can't find.** The file must show the damage somewhere.

- A wrong value in a row that still reads well is found only when an index holds that column, too.
- Pages can fit in each other's place without a trace: a part of a long value that has changed places with one of another, or with a page that was freed and still has its old content.
- A last part of a long value that reads as zeros is taken for what the program wrote, unless the disk reports an error there.
- A write that never reached the disk leaves an old page that is whole. It brings back rows that were deleted since and values that were changed since, and the rows that came later are missing. An index or a page that nothing refers to shows that. A table without a full index can show nothing. A gap in another table can explain that page, and then the loss stays unseen: for a promise table only when its full index is as old as the table itself.
- A whole page of another table with similar columns that was written to the wrong place is taken for this table's when its row numbers fit there and no index disagrees.
- Damage in the last entry of the write-ahead log looks like a write that a power cut tore. The commit is gone without a word, and so is a newer version of a page that a checkpoint had already put into the database: SQLite, too, prefers the older one in the log.

**What it can only guess.** An `AUTOINCREMENT` table whose counter is lost or out of date continues one million after the largest number that is known, and `Repaired::renumbered` names it. When more rows than that were made and deleted since, a number can come back for another row. For a promise table, a lost counter ends the repair. A page that both a table and the list of free pages claim counts as missing, because it can hold rows that were deleted.

**What it refuses,** by name: text that isn't stored as UTF-8, collations and virtual table modules that a program adds to its own connections, a database with an unfinished rollback journal, a database file that is missing or empty beside its log, and a write-ahead log in which commits are lost or may be. That last one a person can decide: `RepairRefusal::lost_commits` says what is known, and once the program has passed its name to `acknowledge_lost_commits`, the repair goes on without these commits.

**Virtual tables.** The search index of an FTS5 table is made again from its content when only the index is damaged. When its settings are lost, such as its ranking, they are reported as missing in the table that ends in `_config`. An FTS5 table without content of its own that is damaged, and any damaged FTS3, FTS4 or R*Tree table, is lost as a whole: it is emptied, or ends the repair when it is a promise.

With the feature `test-support`, `repair::kit` damages a database on purpose and compares the repaired one with the original, for the tests of a program's rules.

### Commits lost in the write-ahead log

SQLite reads a `-wal` up to the first damaged entry and says nothing about the rest. After a power cut that is right: the last transaction reached the disk in part. When a whole later transaction follows the damage, commits that the store had confirmed are gone, and SQLite's next checkpoint removes the last trace of them.

A program can ask an open to look for that before SQLite opens the file:

```rust
let store = SqliteOpener::new(&descriptor).look_for_lost_commits().open()?;
if let Some(lost) = store.lost_commits() {
    // Tell the person. Afterwards:
    if let Some(name) = &lost.name {
        acknowledge_lost_commits(&descriptor, name)?;
    }
}
```

- **A loss is kept and reported** until the program acknowledges it, however often it is killed, and also when an open that doesn't look came in between. The `-wal` is copied once, to `damaged-store/<UTC time>-wal/`.
- **`refuse_lost_commits()`** looks, too, and ends with `StoreError::LostCommits` before SQLite touches anything. For a program that would do harm without its newest promises. When the person wants to go on, acknowledge the loss and open again.
- **It is evidence, not proof.** The database can still have these commits, when a checkpoint had written them before the log was damaged. With `PRAGMA synchronous = NORMAL`, with `DriveCacheFlush::CheckpointsOnly`, or on a drive that reports a flush it didn't make, a plain power cut can look the same. And damage in the very last transaction can't be told from a write that a power cut tore, so nothing reports it.
- **What it costs.** After a clean close there is no `-wal`, and the look is one question to the file system. After a crash, the part of the log that is in use is read once, as SQLite does itself: up to 10 ms for 4 MB and up to 90 ms for 200 MB on a build server. What is left of earlier rounds costs only its headers.
- **A program that uses `repair` should always ask.** A repair ends without a change when commits are lost or may be, because any of them can be a promise. The second case, `LostCommits::certain` is `false`, is often only a power cut that tore the last transaction; an open lets that pass. It looks by itself, but an open that doesn't look writes the readable part of the log into the database when it closes, and then nothing shows the loss any more. The log stays where it is when the open fails because it finds damage, and when a running store has met damage in one of its calls (or the program said so with `keep_log_at_close`).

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
- A restore tool holds `acquire_store_lease` and opens its copy with `StoreLease::open_scratch_with_removals(path, options, &handler)`, which replays the live store's journal onto the copy before it returns, and refuses a copy that is ahead of that journal. The tool then closes the copy and passes it to `restore_database`. It never changes the live journal's contents. It also reads the live database: if that has applied a removal that the journal no longer holds, because records were lost or the final one was damaged, the copy is refused (`RemovalsBehindStore`). A live database that is missing or unreadable can't be compared, so the copy is prepared from the journal alone, with a warning on stderr. A torn final line that the live database has not applied is left out, also with a warning.

### Adopting the journal

1. **Backfill.** The first `open_sqlite_with_removals` of a store creates the journal. A module that removed data before adopting has that evidence only inside its database, so it implements `RemovalsHandler::backfill` to return one `Removal` per existing tombstone. They are written in the same step that creates the journal, and replayed before the store serves.
2. **Back it up.** Add `<store dir>/removals/` to the module's `engram-catalog.json` as its own portable filetree entry, with `"capture": "after_databases"` on that entry. Don't exclude it: a dead disk would lose it, and a restore onto a new machine would bring back every removed item. The field makes Engram capture it after every database entry of the generation, so within one generation the journal is never behind the store.
3. **Restore contract.** In the module's Engram restore contract (the table of what each backed-up path holds and how a restore treats it), the row for the journal says "evidence of removal: <module>/removals, captured, replayed on open". A restore installs the newest journal it has and never one older than the restored database. A journal restored together with its database from the same generation satisfies that.

**Adoption gate.** A module may declare `"capture": "after_databases"` at any time, but must not rely on the journal's restore guarantee until every machine that backs the module up runs an Engram release that honours the field. Engram releases from 2026-10-21 on honour it. An older Engram ignores the field and captures filetree entries before page-db entries (databases Engram captures page by page), so for such a store it would capture `removals/` first, and a restore of that generation could fail with `RemovalsBehindStore`.

### Changing the owner

The journal header records the store's `(module_id, storage_namespace)` owner. That value holds no machine id, so a restore onto a new machine matches. A module that changes its owner on purpose stops every writer, clears the database's `cortexkit_owner` row, takes `acquire_store_lease` for the new descriptor, and calls `RemovalJournal::rewrite_owner(&lease, previous_module_id, previous_storage_namespace)`, which rewrites the header and keeps every record.
