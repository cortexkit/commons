//! Backend mechanics for CortexKit module storage: open a database from a
//! [`StorageDescriptor`], guard it with the single-writer lease, and apply
//! versioned migrations once.
//!
//! A module does NOT reinvent persistence. It receives a resolved descriptor
//! (from subc), hands it here with its ordered migrations, and gets back a
//! lease-guarded, migrated connection it runs its own domain queries against. The
//! module owns only its domain: its store trait, its schema/seed (as migrations),
//! and its queries.
//!
//! Backends are feature-gated and additive: `sqlite` today, a `postgres` feature
//! next, a `cloud` feature later. The descriptor's backend set
//! ([`cortexkit_store_types::StorageBackend`]) is open the same way, so adding a
//! backend is additive and module code never branches on which backend it got.
//!
//! The single-writer lease ([`cortexkit_lease`]) is keyed by
//! `(module_id, backend, storage_namespace)` so two modules sharing one lease root
//! never collide, and the persisted epoch is available as the fence token a
//! distributed/cloud backend's writes would compare-and-set on.
//!
//! File-backed SQLite databases also record their `(module_id, storage_namespace)`
//! owner, checked right after the lease is taken. A different owner is refused
//! even through a path alias. Read-only operations do not claim or check
//! ownership; in-memory and URI databases are exempt. Intentionally changing
//! ownership requires clearing the row in `cortexkit_owner` while all writers
//! are stopped; there is no API for it.
//! A first claim attempts a best-effort WAL checkpoint. If readers delay it, the
//! writer still opens, but hard-link aliases may not see the owner until a later
//! checkpoint copies the row into the main file. Matching-owner opens never
//! checkpoint ownership.
//!
//! A module that deletes data keeps a removals journal beside its database
//! (`<store dir>/removals/journal`) and opens with
//! [`open_sqlite_with_removals`], which replays every journaled removal the
//! database has not applied before it serves, so an older copy of the database
//! can't bring removed data back. It removes through [`SqliteStore::remove`].
//! A store that has adopted the journal refuses a plain [`open_sqlite`].

pub mod causes;
#[cfg(feature = "sqlite")]
mod damage;
#[cfg(feature = "repair")]
pub mod repair;

/// The published store cause list, in canonical JSON.
pub const CAUSES_JSON: &str = include_str!("../causes-cortexkit-store.json");

pub use cortexkit_lease::LeaseError;
pub use cortexkit_store_types::{
    postgres_database_name, sqlite_store_path, Isolation, StorageBackend, StorageDescriptor,
};

use cortexkit_causes::Cause;
use cortexkit_lease::{LeaseKey, LeaseStore};

/// An ordered schema migration: DDL and/or seed `INSERT`s applied exactly once.
///
/// Migrations are applied in ascending `version` order; each runs once and is
/// recorded, so seed data (for example a module's initial fact rows) belongs in a
/// migration body and is inserted exactly once on first creation, never re-run on
/// later opens.
///
/// To let an older program go on with a store that a newer one migrated, see
/// `MarkedChain`.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// Strictly increasing version. Applied when greater than the recorded max.
    pub version: u32,
    /// SQL executed as a batch (multiple statements allowed): DDL and/or seed rows.
    pub statements: &'static str,
}

/// What one migration run found and did.
///
/// Returned instead of `Ok(())` because two different runs used to look
/// identical from the caller's side: a run with nothing left to apply and a
/// run that skipped everything because the store's recorded version is AHEAD
/// of the binary's chain (a binary rollback, or a module that reset its
/// migration numbering). The second one is a store the binary may not be able
/// to serve, and a module that cannot serve a newer store must refuse to start
/// on it; a module whose migrations are additive may proceed. The migrator
/// does not choose between those — refusing here would turn every binary
/// rollback into a bricked store — it reports, and the caller decides.
///
/// The fleet integration gate cannot catch the store-ahead case at all: every
/// rig opens a fresh data tree, so no module there ever meets a store newer
/// than its binary. This value is the only place the condition is visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationOutcome {
    /// Migrations applied by this run.
    pub applied: u32,
    /// The namespace's recorded version after the run.
    pub recorded: u32,
    /// The highest version in the chain the binary carries (0 for an empty chain).
    pub chain_max: u32,
}

impl MigrationOutcome {
    /// The store was written by a binary carrying a longer chain than this one.
    pub fn store_ahead(&self) -> bool {
        self.recorded > self.chain_max
    }

    /// The structured cause for a newer database, only when [`Self::store_ahead`] is true.
    /// The caller still decides whether it can serve the database.
    pub fn cause(&self, module_id: &str) -> Option<Cause> {
        self.store_ahead()
            .then(|| causes::database_newer(module_id))
    }
}

/// Why a store operation failed.
///
/// Non-exhaustive: a later release may add a variant without a breaking
/// version bump, so a match needs a catch-all arm.
#[derive(Debug)]
#[non_exhaustive]
pub enum StoreError {
    /// A live writer already holds this module's store.
    Lease(LeaseError),
    /// The descriptor asked for a backend this build was not compiled with.
    UnsupportedBackend(String),
    /// A migration or schema-version operation failed (other than full storage
    /// or a damaged file, which are [`StoreError::StorageFull`] and [`StoreError::Damaged`]).
    Migration(String),
    /// A backend (database driver) operation failed.
    Backend(String),
    /// SQLite could not complete the operation because storage was full (`SQLITE_FULL`).
    /// Callers that handle [`StoreError::Backend`] as a backend failure should also handle this variant.
    StorageFull(String),
    /// SQLite reported that the database file is damaged or is not a database
    /// (`SQLITE_CORRUPT` or `SQLITE_NOTADB`, extended codes included).
    /// Callers that handle [`StoreError::Backend`] as a backend failure should also handle this variant.
    Damaged(String),
    /// Recorded schema versions could not be read safely.
    SchemaVersionsUnavailable { reason: String },
    /// An io failure preparing the store location.
    Io(std::io::Error),
    /// The database belongs to a different module or storage namespace.
    /// No application writes were performed. The opener had already taken the
    /// lease for its own `(module_id, storage_namespace)` (a different lease from
    /// the recorded owner's) and released it before returning this error.
    OwnershipMismatch {
        recorded_module_id: String,
        recorded_storage_namespace: String,
        requested_module_id: String,
        requested_storage_namespace: String,
    },
    /// A fenced (epoch-checked) write was rejected because the database has already
    /// been claimed by a newer writer. `db_epoch` (the epoch stamped in the
    /// database) is greater than `holder_epoch` (this store's lease epoch), so this
    /// writer has been superseded — for example a draining old instance attempting a
    /// late write after a replacement took the lease. The write was not applied.
    Fenced { holder_epoch: u64, db_epoch: u64 },
    /// The store's removals journal (`<store dir>/removals/journal`) cannot be
    /// read, or holds a damaged record before its final line, a sequence gap or a
    /// repeated sequence. The store refuses to serve rather than risk serving data
    /// a lost record had removed. `detail` names the file and the problem.
    RemovalsUnreadable { detail: String },
    /// The journal's newest record (`journal_seq`) is older than the last removal
    /// the database has applied (`store_seq`): the journal came from an older
    /// generation than the database.
    RemovalsBehindStore { journal_seq: u64, store_seq: u64 },
    /// The database has applied removals up to `store_seq`, but the removals
    /// journal is missing.
    RemovalsMissing { store_seq: u64 },
    /// The journal's header names a different `(module_id, storage_namespace)`
    /// owner from the store being opened.
    RemovalsOwnerMismatch {
        journal_module_id: String,
        journal_storage_namespace: String,
        expected_module_id: String,
        expected_storage_namespace: String,
    },
    /// The store has adopted the removals journal (its database has applied a
    /// removal, or a `removals/` directory sits beside it), so it must be opened
    /// with the module's replay handler. Nothing was served.
    RemovalsHandlerRequired,
    /// The database's write-ahead log holds committed transactions that SQLite
    /// no longer reads, because an entry before them is damaged, and the caller
    /// asked to stay off in that case ([`SqliteOpener::refuse_lost_commits`]).
    /// SQLite has not opened the database, and neither it nor the log was
    /// changed. Once the program has acknowledged the loss
    /// ([`acknowledge_lost_commits`]), the store opens.
    #[cfg(feature = "sqlite")]
    LostCommits(LostCommits),
}

impl StoreError {
    /// The structured cause for this error. `module_id` identifies whose database it is.
    pub fn cause(&self, module_id: &str) -> Cause {
        use causes::*;

        let definition = match self {
            Self::Damaged(_) => DATABASE_DAMAGED,
            #[cfg(feature = "sqlite")]
            Self::LostCommits(_) => DATABASE_DAMAGED,
            Self::Lease(LeaseError::Held { .. }) | Self::Fenced { .. } => DATABASE_IN_USE,
            Self::OwnershipMismatch { .. } | Self::RemovalsOwnerMismatch { .. } => DATABASE_FOREIGN,
            Self::StorageFull(_) => DISK_FULL,
            Self::RemovalsUnreadable { .. }
            | Self::RemovalsBehindStore { .. }
            | Self::RemovalsMissing { .. } => DELETIONS_UNREADABLE,
            Self::Io(error) | Self::Lease(LeaseError::Io(error)) => {
                // With a quota, the disk can have space that this account doesn't.
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
                ) {
                    DISK_FULL
                } else {
                    DATABASE_UNAVAILABLE
                }
            }
            Self::Backend(_) | Self::SchemaVersionsUnavailable { .. } | Self::Migration(_) => {
                DATABASE_UNAVAILABLE
            }
            Self::UnsupportedBackend(_) | Self::RemovalsHandlerRequired => DATABASE_INTERNAL,
        };
        make(definition, module_id)
    }

    /// Whether SQLite reported that storage was full.
    #[cfg_attr(
        feature = "sqlite",
        doc = "For a borrowed `rusqlite::Error` that has not been mapped to `StoreError`, use [`sqlite_error_is_storage_full`]."
    )]
    pub fn is_storage_full(&self) -> bool {
        matches!(self, Self::StorageFull(_))
    }

    /// Whether SQLite reported that the database file is damaged or not a database.
    #[cfg_attr(
        feature = "sqlite",
        doc = "For a borrowed `rusqlite::Error` that has not been mapped to `StoreError`, use [`sqlite_error_is_damaged`]."
    )]
    pub fn is_damaged(&self) -> bool {
        matches!(self, Self::Damaged(_))
    }

    #[cfg(feature = "sqlite")]
    fn with_backend_context(mut self, context: std::fmt::Arguments<'_>) -> Self {
        if let Self::Backend(message) | Self::StorageFull(message) | Self::Damaged(message) =
            &mut self
        {
            *message = format!("{context}: {message}");
        }
        self
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Lease(e) => write!(f, "storage lease: {e}"),
            StoreError::UnsupportedBackend(b) => write!(
                f,
                "storage backend '{b}' is not supported by this build (missing feature)"
            ),
            StoreError::Migration(m) => write!(f, "migration: {m}"),
            StoreError::Backend(m) | StoreError::StorageFull(m) | StoreError::Damaged(m) => {
                write!(f, "storage backend: {m}")
            }
            StoreError::SchemaVersionsUnavailable { reason } => {
                write!(f, "schema versions unavailable: {reason}")
            }
            StoreError::Io(e) => write!(f, "storage io: {e}"),
            StoreError::OwnershipMismatch {
                recorded_module_id,
                recorded_storage_namespace,
                requested_module_id,
                requested_storage_namespace,
            } => write!(
                f,
                "database ownership mismatch: recorded owner ({recorded_module_id:?}, \
                 {recorded_storage_namespace:?}), requested owner ({requested_module_id:?}, \
                 {requested_storage_namespace:?})"
            ),
            StoreError::Fenced {
                holder_epoch,
                db_epoch,
            } => write!(
                f,
                "fenced write rejected: this writer holds epoch {holder_epoch} but the \
                 database was claimed by a newer writer at epoch {db_epoch}"
            ),
            StoreError::RemovalsUnreadable { detail } => write!(
                f,
                "removals journal unreadable ({detail}); the store refuses to serve: restore \
                 the newest removals journal from Engram"
            ),
            StoreError::RemovalsBehindStore {
                journal_seq,
                store_seq,
            } => write!(
                f,
                "removals journal ends at record {journal_seq} but the store has applied \
                 removals up to {store_seq}: restore the removals journal from the same or a \
                 newer generation than the store"
            ),
            StoreError::RemovalsMissing { store_seq } => write!(
                f,
                "removals journal missing, but the store has applied removals up to \
                 {store_seq}: restore the newest removals journal from Engram"
            ),
            StoreError::RemovalsOwnerMismatch {
                journal_module_id,
                journal_storage_namespace,
                expected_module_id,
                expected_storage_namespace,
            } => write!(
                f,
                "removals journal belongs to ({journal_module_id:?}, \
                 {journal_storage_namespace:?}), not ({expected_module_id:?}, \
                 {expected_storage_namespace:?}): restore this store's own removals journal, \
                 or, if the module changed its owner on purpose, run \
                 RemovalJournal::rewrite_owner under acquire_store_lease"
            ),
            StoreError::RemovalsHandlerRequired => write!(
                f,
                "this store uses a removals journal: open it with open_sqlite_with_removals \
                 (or StoreLease::open_scratch_with_removals) and the module's replay handler"
            ),
            #[cfg(feature = "sqlite")]
            StoreError::LostCommits(lost) => write!(
                f,
                "the newest commits of this database can no longer be read ({}), and the store \
                 was asked not to open without them",
                lost.detail
            ),
        }
    }
}

impl std::error::Error for StoreError {}

/// The lease key for a descriptor's store: namespaced by module + backend so two
/// modules sharing a lease root cannot collide on the same namespace.
fn lease_key(descriptor: &StorageDescriptor) -> LeaseKey {
    LeaseKey::new(
        &descriptor.module_id,
        descriptor.backend.label(),
        &descriptor.storage_namespace,
    )
}

#[cfg(feature = "sqlite")]
mod sqlite_backend {
    use super::*;
    use crate::damage::{
        exchange::{self, Unsettled},
        folder, is_in_repair_folder, is_log_without_database,
        kept::{self, KeptCopy, LostCommits},
        log_without_database, restore, Places,
    };
    use std::{
        collections::BTreeMap,
        ffi::c_int,
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Condvar, Mutex, OnceLock,
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use cortexkit_lease::{protect_file, FileLeaseStore, LeaseHandle};
    use rusqlite::{
        ffi, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
    };

    mod idle_cache;
    use idle_cache::{try_lock, Scheduler, Tick, Trim, Writer};

    /// Complete SQLite's process-wide initialization before any store connection opens.
    /// Concurrent first opens can race in SQLite's mutex setup and call a null
    /// function pointer on arm64. See the [upstream bug report](https://sqlite.org/bugs/info/2026-10-20T07:33:27Z).
    /// The lock makes other store callers wait for initialization and caches failures too.
    pub(crate) fn initialize_sqlite() -> Result<(), StoreError> {
        static RESULT: OnceLock<c_int> = OnceLock::new();
        initialize_sqlite_once(&RESULT, || {
            // SAFETY: sqlite3_initialize takes no arguments and can safely be called
            // repeatedly. The OnceLock only orders initialization before our opens.
            unsafe { ffi::sqlite3_initialize() }
        })
    }

    fn initialize_sqlite_once(
        result: &OnceLock<c_int>,
        initialize: impl FnOnce() -> c_int,
    ) -> Result<(), StoreError> {
        let code = *result.get_or_init(initialize);
        if code == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(
                map_sqlite_error(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None))
                    .with_backend_context(format_args!("sqlite initialization")),
            )
        }
    }

    /// Whether a `rusqlite::Error` reports that storage was full (`SQLITE_FULL`).
    ///
    /// Gives the same answer as [`StoreError::is_storage_full`] for a borrowed
    /// `rusqlite::Error`, without consuming it or allocating a message. Both
    /// answers share this function: when a store operation maps a `rusqlite::Error`
    /// into a [`StoreError`], the resulting `StoreError` reports
    /// `is_storage_full() == sqlite_error_is_storage_full(&error)`. Extended result
    /// codes are included because SQLite errors are classified by their primary
    /// result code. Errors that carry no SQLite result code of their own (such as
    /// [`rusqlite::Error::QueryReturnedNoRows`] or value-conversion errors) return
    /// `false`.
    ///
    /// Use it on errors from your own SQL calls when you want to react to full
    /// storage and still log or return `error` afterwards. If you already hold a
    /// `StoreError`, call [`StoreError::is_storage_full`] on it directly. `error` is
    /// a `rusqlite` 0.43 error, the version this crate uses.
    pub fn sqlite_error_is_storage_full(error: &rusqlite::Error) -> bool {
        matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DiskFull)
        )
    }

    /// Whether a `rusqlite::Error` reports that the database file is damaged or is
    /// not a database (`SQLITE_CORRUPT` or `SQLITE_NOTADB`, extended codes included).
    ///
    /// Gives the same answer as [`StoreError::is_damaged`] for a borrowed
    /// `rusqlite::Error`, without consuming it or allocating a message. Both
    /// answers share this function: when a store operation maps a `rusqlite::Error`
    /// into a [`StoreError`], the resulting `StoreError` reports
    /// `is_damaged() == sqlite_error_is_damaged(&error)`. Extended result codes such
    /// as `SQLITE_CORRUPT_VTAB` and `SQLITE_CORRUPT_INDEX` are included because
    /// SQLite errors are classified by their primary result code. Errors that carry
    /// no SQLite result code of their own (such as [`rusqlite::Error::QueryReturnedNoRows`]
    /// or value-conversion errors) return `false`.
    ///
    /// Use it on errors from your own SQL calls when you want to react to damage and
    /// still log or return `error` afterwards, instead of matching error message
    /// texts. If you already hold a `StoreError`, call [`StoreError::is_damaged`] on
    /// it directly. `error` is a `rusqlite` 0.43 error, the version this crate uses.
    pub fn sqlite_error_is_damaged(error: &rusqlite::Error) -> bool {
        matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
        )
    }

    /// The structured cause for a borrowed SQLite error from the given module's database.
    /// Uses SQLite's primary result code, not the driver's message.
    pub fn sqlite_error_cause(error: &rusqlite::Error, module_id: &str) -> Cause {
        use causes::*;

        let definition = if sqlite_error_is_storage_full(error) {
            DISK_FULL
        } else if sqlite_error_is_damaged(error) {
            DATABASE_DAMAGED
        } else if matches!(
            error.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            DATABASE_IN_USE
        } else {
            DATABASE_UNAVAILABLE
        };
        make(definition, module_id)
    }

    // `map_sqlite_error` builds `StoreError` from the two predicates above, so the
    // `StoreError` methods and `sqlite_error_is_*` share one classification.
    pub(crate) fn map_sqlite_error(error: rusqlite::Error) -> StoreError {
        if sqlite_error_is_storage_full(&error) {
            StoreError::StorageFull(error.to_string())
        } else if sqlite_error_is_damaged(&error) {
            StoreError::Damaged(error.to_string())
        } else {
            StoreError::Backend(error.to_string())
        }
    }

    /// Full storage and a damaged file during a migration surface as
    /// `StorageFull` and `Damaged` so callers can tell them apart from bad
    /// migration SQL, keeping the migration context in their text. Every other
    /// failure stays `Migration`.
    fn map_migration_error(
        error: rusqlite::Error,
        context: Option<std::fmt::Arguments<'_>>,
    ) -> StoreError {
        match map_sqlite_error(error) {
            StoreError::StorageFull(message) => StoreError::StorageFull(match context {
                Some(context) => format!("{context}: {message}"),
                None => format!("migration: {message}"),
            }),
            StoreError::Damaged(message) => StoreError::Damaged(match context {
                Some(context) => format!("{context}: {message}"),
                None => format!("migration: {message}"),
            }),
            StoreError::Backend(message) => StoreError::Migration(match context {
                Some(context) => format!("{context}: {message}"),
                None => message,
            }),
            other => other,
        }
    }

    #[cfg(test)]
    mod initialization_tests {
        use super::*;

        #[test]
        fn sqlite_initialization_caches_success_and_failure() {
            for code in [ffi::SQLITE_OK, ffi::SQLITE_NOMEM] {
                let result = OnceLock::new();
                let mut calls = 0;
                let first = initialize_sqlite_once(&result, || {
                    calls += 1;
                    code
                });
                let second = initialize_sqlite_once(&result, || {
                    calls += 1;
                    ffi::SQLITE_MISUSE
                });

                assert_eq!(calls, 1, "initializer must not run again");
                match (first, second) {
                    (Ok(()), Ok(())) if code == ffi::SQLITE_OK => {}
                    (Err(StoreError::Backend(first)), Err(StoreError::Backend(second)))
                        if code == ffi::SQLITE_NOMEM =>
                    {
                        assert!(first.starts_with("sqlite initialization:"));
                        assert_eq!(first, second);
                    }
                    outcomes => panic!("unexpected results for SQLite code {code}: {outcomes:?}"),
                }
            }
        }
    }

    #[cfg(test)]
    mod error_mapping_tests {
        use super::*;

        fn sqlite_error(code: c_int) -> rusqlite::Error {
            rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)
        }

        #[test]
        fn corrupt_and_notadb_primary_and_extended_codes_map_to_damaged() {
            for code in [
                ffi::SQLITE_CORRUPT,
                ffi::SQLITE_CORRUPT_VTAB,
                ffi::SQLITE_CORRUPT_SEQUENCE,
                ffi::SQLITE_CORRUPT_INDEX,
                ffi::SQLITE_NOTADB,
            ] {
                let error = map_sqlite_error(sqlite_error(code));
                let StoreError::Damaged(message) = &error else {
                    panic!("code {code} must map to Damaged, got {error:?}");
                };
                assert!(error.is_damaged());
                assert!(!error.is_storage_full());
                assert_eq!(error.to_string(), format!("storage backend: {message}"));

                let contextual = error.with_backend_context(format_args!("reading store"));
                assert!(contextual.is_damaged());
                assert!(
                    contextual
                        .to_string()
                        .starts_with("storage backend: reading store: "),
                    "{contextual}"
                );
            }
        }

        #[test]
        fn migration_mapping_singles_out_full_and_damaged() {
            let full = map_migration_error(sqlite_error(ffi::SQLITE_FULL), None);
            assert!(full.is_storage_full());
            assert!(full.to_string().contains("migration"), "{full}");

            for code in [
                ffi::SQLITE_CORRUPT,
                ffi::SQLITE_CORRUPT_VTAB,
                ffi::SQLITE_NOTADB,
            ] {
                let damaged = map_migration_error(
                    sqlite_error(code),
                    Some(format_args!("namespace 'ns' migration 3")),
                );
                assert!(damaged.is_damaged());
                assert!(damaged.to_string().contains("migration"), "{damaged}");
            }

            let bad_sql = map_migration_error(
                sqlite_error(ffi::SQLITE_ERROR),
                Some(format_args!("namespace 'ns' migration 3")),
            );
            assert!(
                matches!(&bad_sql, StoreError::Migration(message)
                    if message.starts_with("namespace 'ns' migration 3:")),
                "{bad_sql:?}"
            );
            assert!(!bad_sql.is_storage_full());
            assert!(!bad_sql.is_damaged());

            let plain = map_migration_error(sqlite_error(ffi::SQLITE_ERROR), None);
            assert!(
                matches!(&plain, StoreError::Migration(message)
                    if message == &sqlite_error(ffi::SQLITE_ERROR).to_string()),
                "{plain:?}"
            );
        }
    }

    mod marked;
    mod removals;
    pub use marked::{HarmlessStep, MarkedChain, MarkedOutcome};
    pub use removals::{
        open_sqlite_with_removals, Removal, RemovalJournal, RemovalRecord, RemovalsHandler,
    };

    /// Decides whether `open_sqlite` creates and narrows the store's directory:
    /// only when the store's file sits in a directory of its own.
    ///
    /// Not for an in-memory database or a SQLite URI, whose "parent" is not a
    /// directory on disk, and not for a bare file name or a path with no
    /// parent: their directory is the process's working directory, which
    /// belongs to whoever started the process, so changing its mode would
    /// reach far beyond the store.
    pub(crate) fn owns_store_dir(path: &str, parent: &Path) -> bool {
        let no_own_dir = parent.as_os_str().is_empty() || parent == Path::new(".");
        !(is_memory_or_uri(path) || no_own_dir)
    }

    /// True for an in-memory database or a SQLite URI. Neither names a file
    /// on disk under this exact string, so there is no file or directory to
    /// create or protect. On Windows such a string is not even a valid file
    /// name (`:` and `?`), so treating it as a path fails outright.
    pub(crate) fn is_memory_or_uri(path: &str) -> bool {
        path == ":memory:" || path.is_empty() || path.starts_with("file:")
    }

    /// A URI can name a disk file, so only SQLite's memory forms skip file leases.
    pub(crate) fn is_memory(path: &str) -> bool {
        if path.is_empty() || path == ":memory:" {
            return true;
        }
        let Some(filename) = uri_filename(path) else {
            return false;
        };
        filename.is_empty()
            || filename == b":memory:"
            || uri_parameter(path, b"mode").as_deref() == Some(b"memory")
    }

    /// Whether other connections of this process reach the in-memory database
    /// `path` by its name. SQLite gives every connection to an empty name its own
    /// temporary database, whatever `cache` says.
    fn is_shared_memory(path: &str) -> bool {
        is_memory(path)
            && uri_filename(path).is_some_and(|filename| !filename.is_empty())
            && uri_parameter(path, b"cache").as_deref() == Some(b"shared")
    }

    /// The file name in a SQLite URI, or `None` for any other path.
    fn uri_filename(path: &str) -> Option<Vec<u8>> {
        let uri = path.strip_prefix("file:")?;
        let mut filename = uri.split(['?', '#']).next().unwrap_or_default();
        // `//` starts a host name, empty or `localhost`, up to the next slash.
        if let Some(rest) = filename.strip_prefix("//") {
            filename = rest.find('/').map_or("", |slash| &rest[slash..]);
        }
        Some(decode_uri_component(filename))
    }

    /// The file on disk that `path` names: the file name inside a SQLite URI, or
    /// `path` itself.
    pub(crate) fn database_file(path: &str) -> PathBuf {
        let Some(filename) = uri_filename(path) else {
            return PathBuf::from(path);
        };
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_vec(filename))
        }
        #[cfg(not(unix))]
        {
            let filename = String::from_utf8_lossy(&filename);
            // In a URI, a drive follows a slash: `file:/C:/store.db`.
            let drive = filename
                .strip_prefix('/')
                .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
            PathBuf::from(drive.unwrap_or(&filename))
        }
    }

    fn uri_parameter(path: &str, name: &[u8]) -> Option<Vec<u8>> {
        let uri = path.strip_prefix("file:")?.split('#').next()?;
        uri.split_once('?')?
            .1
            .split('&')
            .filter_map(|parameter| {
                let (key, value) = parameter.split_once('=')?;
                (decode_uri_component(key) == name).then(|| decode_uri_component(value))
            })
            .next_back()
    }

    fn decode_uri_component(value: &str) -> Vec<u8> {
        let bytes = value.as_bytes();
        let mut decoded = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let (Some(high), Some(low)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                ) {
                    let byte = (high * 16 + low) as u8;
                    // SQLite ignores the rest of this component after an encoded NUL.
                    if byte == 0 {
                        break;
                    }
                    decoded.push(byte);
                    i += 3;
                    continue;
                }
            }
            decoded.push(bytes[i]);
            i += 1;
        }
        decoded
    }

    struct MemoryLeases {
        epoch: u64,
        held: Vec<LeaseKey>,
    }

    static MEMORY_LEASES: Mutex<MemoryLeases> = Mutex::new(MemoryLeases {
        epoch: 0,
        held: Vec::new(),
    });

    /// Private databases do not contend. Shared-cache memory databases retain
    /// descriptor-keyed exclusivity, but their lease state never reaches disk.
    #[derive(Debug)]
    struct MemoryLease {
        key: LeaseKey,
        epoch: Mutex<u64>,
        shared: bool,
    }

    impl MemoryLease {
        fn acquire(key: LeaseKey, shared: bool) -> Result<Self, LeaseError> {
            let mut leases = MEMORY_LEASES.lock().unwrap_or_else(|p| p.into_inner());
            if shared && leases.held.contains(&key) {
                return Err(LeaseError::Held { key });
            }
            // Find out whether there is a next epoch before marking the key as
            // held, so that a refusal doesn't keep it held.
            let epoch = leases.epoch.checked_add(1).ok_or_else(|| {
                LeaseError::Io(std::io::Error::other(
                    "the epoch of in-memory leases is at its largest value and cannot be increased",
                ))
            })?;
            leases.epoch = epoch;
            if shared {
                leases.held.push(key.clone());
            }
            Ok(Self {
                key,
                epoch: Mutex::new(epoch),
                shared,
            })
        }
    }

    impl LeaseHandle for MemoryLease {
        fn key(&self) -> &LeaseKey {
            &self.key
        }

        fn epoch(&self) -> u64 {
            *self.epoch.lock().unwrap_or_else(|p| p.into_inner())
        }

        fn raise_epoch(&self, at_least: u64) -> Result<u64, LeaseError> {
            let mut epoch = self.epoch.lock().unwrap_or_else(|p| p.into_inner());
            *epoch = (*epoch).max(at_least);
            let mut leases = MEMORY_LEASES.lock().unwrap_or_else(|p| p.into_inner());
            leases.epoch = leases.epoch.max(*epoch);
            Ok(*epoch)
        }
    }

    impl Drop for MemoryLease {
        fn drop(&mut self) {
            if self.shared {
                let mut leases = MEMORY_LEASES.lock().unwrap_or_else(|p| p.into_inner());
                leases.held.retain(|key| key != &self.key);
            }
        }
    }

    /// How SQLite flushes the drive's write cache on Apple platforms.
    ///
    /// The guarantees below assume the store's default SQLite sync settings
    /// and a drive that honors flush requests.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    #[non_exhaustive]
    pub enum DriveCacheFlush {
        /// Flush on commits and checkpoints. No committed transactions are lost
        /// on power failure or kernel panic.
        #[default]
        Full,
        /// Use plain fsync on commits and flush the drive's cache at checkpoints.
        /// A power failure or kernel panic may lose commits since the last
        /// checkpoint, but will not corrupt the database.
        CheckpointsOnly,
        /// Use plain fsync on commits and checkpoints. A power failure or kernel
        /// panic may lose recent commits, and a power failure during a checkpoint
        /// can damage the WAL-mode database. Use only for rebuildable caches or tests.
        Off,
    }

    #[cfg(target_vendor = "apple")]
    fn apply_drive_cache_flush(conn: &Connection, mode: DriveCacheFlush) -> rusqlite::Result<()> {
        let (commits, checkpoints) = match mode {
            DriveCacheFlush::Full => (true, true),
            DriveCacheFlush::CheckpointsOnly => (false, true),
            DriveCacheFlush::Off => (false, false),
        };
        conn.pragma_update(None, "fullfsync", commits)?;
        conn.pragma_update(None, "checkpoint_fullfsync", checkpoints)
    }

    /// Options for [`open_sqlite_with`].
    #[derive(Debug, Clone, Copy)]
    pub struct SqliteOpenOptions {
        /// Maximum simultaneous pooled readers. Must be at least one; defaults to 4.
        pub read_pool_size: usize,
        /// SQLite lock timeout on both writer and readers, and the maximum wait
        /// for a pooled reader. Defaults to 5 seconds.
        pub busy_timeout: Duration,
    }

    impl Default for SqliteOpenOptions {
        fn default() -> Self {
            Self {
                read_pool_size: 4,
                busy_timeout: Duration::from_secs(5),
            }
        }
    }

    type ReaderInit = Arc<dyn Fn(&mut Connection) -> rusqlite::Result<()> + Send + Sync>;

    struct IdleReader {
        conn: Connection,
        last_used: Instant,
        order: u64,
        trimmed: bool,
    }

    #[derive(Default)]
    struct ReaderState {
        idle: Vec<IdleReader>,
        returned: u64,
        armed: bool,
        trimming: bool,
        // Includes connections being opened, so concurrent lazy opens stay bounded.
        total: usize,
        // Unlike total, this stays set if the last usable reader is discarded.
        has_opened_reader: bool,
        init: Option<ReaderInit>,
    }

    struct ReadPool {
        path: String,
        options: SqliteOpenOptions,
        cache: Arc<ReaderCache>,
    }

    struct ReaderCache {
        state: Mutex<ReaderState>,
        available: Condvar,
        closing: AtomicBool,
        scheduler: Option<Arc<Scheduler>>,
    }

    impl ReadPool {
        fn new(
            path: String,
            options: SqliteOpenOptions,
            scheduler: Option<&Arc<Scheduler>>,
        ) -> Self {
            Self {
                path,
                options,
                cache: Arc::new(ReaderCache {
                    state: Mutex::new(ReaderState::default()),
                    available: Condvar::new(),
                    closing: AtomicBool::new(false),
                    scheduler: scheduler.cloned(),
                }),
            }
        }

        fn set_init(&self, init: ReaderInit) -> Result<(), StoreError> {
            let mut state = self.cache.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.init.is_some() {
                return Err(StoreError::Backend(
                    "sqlite read pool already has an initializer".into(),
                ));
            }
            if state.total > 0 || state.has_opened_reader {
                return Err(StoreError::Backend(
                    "sqlite read pool initializer must be set before opening readers".into(),
                ));
            }
            state.init = Some(init);
            Ok(())
        }

        fn acquire(&self) -> Result<PooledReader<'_>, StoreError> {
            initialize_sqlite()?;
            let started = Instant::now();
            let mut state = self.cache.state.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if let Some(reader) = state.idle.pop() {
                    return Ok(PooledReader {
                        pool: self,
                        conn: Some(reader.conn),
                    });
                }
                // Don't open another connection just because an idle one is
                // momentarily with the worker.
                if !state.trimming && state.total < self.options.read_pool_size {
                    state.total += 1;
                    let init = state.init.clone();
                    drop(state);
                    let mut reader = PooledReader {
                        pool: self,
                        conn: None,
                    };
                    let opened = (|| {
                        let mut conn = Connection::open_with_flags(
                            &self.path,
                            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
                        )?;
                        conn.busy_timeout(self.options.busy_timeout)?;
                        conn.pragma_update(None, "query_only", true)?;
                        if let Some(init) = init {
                            init(&mut conn)?;
                        }
                        Ok::<_, rusqlite::Error>(conn)
                    })();
                    reader.conn = Some(opened.map_err(|error| {
                        map_sqlite_error(error)
                            .with_backend_context(format_args!("sqlite read pool open"))
                    })?);
                    return Ok(reader);
                }
                let remaining = self.options.busy_timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(StoreError::Backend(format!(
                        "sqlite read pool exhausted ({} readers): timed out after {:?}",
                        self.options.read_pool_size, self.options.busy_timeout
                    )));
                }
                (state, _) = self
                    .cache
                    .available
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|p| p.into_inner());
            }
        }
    }

    impl Drop for ReadPool {
        fn drop(&mut self) {
            self.cache.closing.store(true, Ordering::Release);
            let mut state = self.cache.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(scheduler) = self.cache.scheduler.as_ref().filter(|_| state.armed) {
                scheduler.cancel(&self.cache);
            }
            // A worker already in SQLite returns its reader before the writer
            // checkpoints. A worker that only has a reference can't delay close.
            while state.trimming {
                state = self
                    .cache
                    .available
                    .wait(state)
                    .unwrap_or_else(|p| p.into_inner());
            }
            let readers = std::mem::take(&mut state.idle);
            drop(state);
            drop(readers);
        }
    }

    struct PooledReader<'a> {
        pool: &'a ReadPool,
        conn: Option<Connection>,
    }

    impl Drop for PooledReader<'_> {
        fn drop(&mut self) {
            let conn = self.conn.take();
            let reusable = conn.as_ref().is_some_and(Connection::is_autocommit);
            let cache = &self.pool.cache;
            let mut state = cache.state.lock().unwrap_or_else(|p| p.into_inner());
            state.has_opened_reader |= conn.is_some();
            // Do not reuse a connection if a failed rollback left a transaction open.
            // An unsuccessful open also releases its reserved slot.
            if reusable {
                let last_used = Instant::now();
                state.returned += 1;
                let order = state.returned;
                state.idle.push(IdleReader {
                    conn: conn.expect("reusable reader"),
                    last_used,
                    order,
                    trimmed: false,
                });
                if let Some(scheduler) = cache.scheduler.as_ref().filter(|_| !state.armed) {
                    state.armed = true;
                    scheduler.arm(cache, last_used);
                }
            } else {
                state.total -= 1;
            }
            cache.available.notify_one();
        }
    }

    impl Trim for ReaderCache {
        fn try_trim(&self, tick: Tick) -> Option<Instant> {
            let Some(mut state) = try_lock(&self.state) else {
                return Some(tick.retry_at);
            };
            while !self.closing.load(Ordering::Acquire) {
                // The idle vector is still sorted by last use. Checked-out
                // readers will arm a timer when they're returned, if needed.
                let Some(index) = state.idle.iter().position(|reader| !reader.trimmed) else {
                    state.armed = false;
                    return None;
                };
                let due = state.idle[index].last_used + tick.idle_after;
                if due > tick.now {
                    return Some(due);
                }
                state.trimming = true;
                let mut reader = state.idle.remove(index);
                drop(state);

                idle_cache::release(&reader.conn);
                reader.trimmed = true;

                state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                let index = state.idle.partition_point(|idle| idle.order < reader.order);
                // Trimming isn't a use: never promote a cold connection.
                state.idle.insert(index, reader);
                state.trimming = false;
                self.available.notify_one();
            }
            None
        }
    }

    // In-memory reads share the writer. Restore its query_only setting even if
    // the read closure panics, so later with_conn writes retain their behavior.
    struct QueryOnlyGuard<'a> {
        conn: &'a Connection,
        previous: bool,
    }

    impl Drop for QueryOnlyGuard<'_> {
        fn drop(&mut self) {
            let _ = self.conn.pragma_update(None, "query_only", self.previous);
        }
    }

    fn read_transaction<T>(
        conn: &Connection,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, StoreError> {
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Deferred)
            .map_err(map_sqlite_error)?;
        let out = f(&tx).map_err(map_sqlite_error)?;
        tx.commit().map_err(map_sqlite_error)?;
        Ok(out)
    }

    /// A lease-guarded sqlite store. Holds the single-writer lease for its lifetime,
    /// serializes writer access via [`SqliteStore::with_conn`], and offers opt-in
    /// pooled read-only snapshots via [`SqliteStore::with_read`].
    pub struct SqliteStore {
        // Read-only connections must close before the writer so SQLite can remove
        // its WAL and shared-memory files when the final connection closes.
        readers: Option<ReadPool>,
        conn: Writer,
        epoch: u64,
        // Where [`SqliteStore::remove`] appends, set only by
        // `open_sqlite_with_removals`. Locked after `conn`, never before.
        removals: Option<Mutex<removals::JournalWriter>>,
        lost_commits: Option<LostCommits>,
        // Where the report of a finished repair is. Only a program with the
        // feature can read it.
        #[cfg_attr(not(feature = "repair"), allow(dead_code))]
        pub(crate) repaired: Option<Places>,
        // Closing leaves the files as they are instead of writing the log into
        // the main file.
        keeps_log: bool,
        // The same, once a running store has met damage. Set while calls share
        // the store, so it can't be the plain flag above.
        damage_met: AtomicBool,
        // The held lease releases on drop; kept last so it remains held through
        // the writer's checkpoint and close. Shared because a scratch store opened
        // through `StoreLease::open_scratch` keeps the maintenance lease held until
        // both it and the `StoreLease` are gone.
        _lease: Arc<dyn LeaseHandle>,
    }

    /// Ends whatever transaction is open, including one that a raw `SAVEPOINT` began.
    fn roll_back_open(conn: &Connection) {
        if !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK");
        }
    }

    /// Lends the writer to one closure. When the closure fails or panics, a
    /// transaction that it began and left open is rolled back while the store is
    /// still locked. Otherwise the next closure would write inside that
    /// transaction, and nobody would ever commit it.
    struct LentWriter<'a> {
        conn: &'a mut Connection,
        // False also for a transaction from an earlier call, which this one must
        // not end.
        roll_back: bool,
    }

    impl<'a> LentWriter<'a> {
        fn new(conn: &'a mut Connection) -> Self {
            let roll_back = conn.is_autocommit();
            Self { conn, roll_back }
        }

        fn finish<T>(mut self, result: rusqlite::Result<T>) -> Result<T, StoreError> {
            self.roll_back &= result.is_err();
            result.map_err(map_sqlite_error)
        }
    }

    impl Drop for LentWriter<'_> {
        fn drop(&mut self) {
            if self.roll_back {
                roll_back_open(self.conn);
            }
        }
    }

    impl Drop for SqliteStore {
        fn drop(&mut self) {
            // A checked-out reader borrows the store, so only idle connections can
            // remain here. Close them before checkpointing through the writer.
            drop(self.readers.take());

            let conn = self.conn.take();
            // SQLite rolls an open transaction back while it closes the connection,
            // and by then the module's rollback hook may be freed already: calling it
            // ends the process. So end the transaction before the close.
            roll_back_open(&conn);
            if self.keeps_log {
                return;
            }
            if *self.damage_met.get_mut() {
                keep_log(&conn);
                return;
            }
            // This is best-effort: a busy or failed checkpoint must never panic
            // during destruction. Closing the writer still gives SQLite its normal
            // opportunity to checkpoint and remove the sidecar files.
            let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                row.get::<_, i64>(0)
            });
        }
    }

    impl SqliteStore {
        /// The fence epoch of the held lease (strictly greater than any superseded
        /// writer's). A distributed backend would carry this on every write.
        ///
        /// Also greater than the fence epoch the database carried when it was
        /// opened: an open that finds a database stamped at or above the lease's
        /// epoch (one restored or copied without its lease files) raises the
        /// lease to one above it first, and is refused when there is none. See
        /// [`open_sqlite`].
        pub fn epoch(&self) -> u64 {
            self.epoch
        }

        /// The newest commits of this database that can no longer be read, if the
        /// open was asked to look for them ([`SqliteOpener::look_for_lost_commits`]).
        /// `None` when there are none, when nothing shows them, and after every
        /// other open.
        ///
        /// Something the store had confirmed as written may be missing. SQLite
        /// itself says nothing about it. Every such open reports the loss until
        /// the program calls [`acknowledge_lost_commits`](crate::acknowledge_lost_commits).
        pub fn lost_commits(&self) -> Option<&LostCommits> {
            self.lost_commits.as_ref()
        }

        /// Closes a store whose open failed. After damage, the files stay as they
        /// are, see [`keep_log`].
        fn fail_open(mut self, error: StoreError) -> StoreError {
            if error.is_damaged() {
                self.keep_log();
            }
            error
        }

        /// Leave the files as they are when this store closes, instead of writing
        /// the log into the database.
        ///
        /// The store does that by itself once one of its calls has ended with
        /// [`StoreError::Damaged`]: a repair needs the log as it was. Call this for
        /// damage that only the program can see, for example in the answer of
        /// `PRAGMA integrity_check` or because it turned an SQLite error into one
        /// of its own. Calls go on working. The next open reads the log as after a
        /// power failure.
        pub fn keep_log_at_close(&self) {
            self.damage_met.store(true, Ordering::Relaxed);
        }

        pub(crate) fn note_damage<T>(
            &self,
            result: Result<T, StoreError>,
        ) -> Result<T, StoreError> {
            if result.as_ref().is_err_and(StoreError::is_damaged) {
                self.keep_log_at_close();
            }
            result
        }

        fn keep_log(&mut self) {
            self.keeps_log = true;
            keep_log(&self.conn.lock());
        }

        /// Construct a store over an already-open connection at a chosen epoch,
        /// WITHOUT acquiring the lease. Test-only: it exists to reconstruct the
        /// two-handles-one-database state of a lease handover (an old draining writer
        /// and its replacement at different epochs), which the live lease's OS lock
        /// would otherwise make impossible to set up. Not for production — real opens
        /// go through `open_sqlite`, which holds the single-writer lease.
        #[cfg(test)]
        pub(crate) fn for_test(conn: Connection, epoch: u64) -> Self {
            #[derive(Debug)]
            struct NoLease(cortexkit_lease::LeaseKey);
            impl LeaseHandle for NoLease {
                fn epoch(&self) -> u64 {
                    0
                }
                fn key(&self) -> &cortexkit_lease::LeaseKey {
                    &self.0
                }
            }
            SqliteStore {
                readers: None,
                conn: Writer::new(conn, None),
                epoch,
                removals: None,
                lost_commits: None,
                repaired: None,
                keeps_log: false,
                damage_met: Default::default(),
                _lease: Arc::new(NoLease(cortexkit_lease::LeaseKey::new(
                    "test", "sqlite", "test",
                ))),
            }
        }

        /// Run a closure against the connection under the store mutex. The module's
        /// domain trait implementation calls this for every query/transaction.
        ///
        /// The mutex is held while `f` runs. Do everything through the connection
        /// `f` receives: calling this store's other methods inside `f` can wait
        /// for that same mutex forever. The same holds for [`Self::with_conn_mut`]
        /// and [`Self::with_conn_fenced`].
        ///
        /// When `f` returns an error or panics, a transaction that it began and
        /// left open is rolled back, here and in [`Self::with_conn_mut`].
        /// After `Ok`, an open transaction stays open for a later call, which has
        /// to end it: what is still open when the store closes is lost.
        pub fn with_conn<T>(
            &self,
            f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
        ) -> Result<T, StoreError> {
            let mut guard = self.conn.lock();
            let writer = LentWriter::new(&mut guard);
            let result = f(writer.conn);
            self.note_damage(writer.finish(result))
        }

        /// Set up the writer connection under the store mutex when mutable access
        /// is needed, for example to install hooks, authorizers, or user-defined
        /// functions. Hooks stay on the writer for the store's lifetime unless
        /// explicitly replaced or removed.
        ///
        /// For ordinary queries and writes, use [`Self::with_conn`] or
        /// [`Self::with_conn_fenced`].
        pub fn with_conn_mut<T>(
            &self,
            f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
        ) -> Result<T, StoreError> {
            let mut guard = self.conn.lock();
            let writer = LentWriter::new(&mut guard);
            let result = f(writer.conn);
            self.note_damage(writer.finish(result))
        }

        /// Set how the writer flushes the drive's write cache on Apple platforms.
        ///
        /// Pooled readers are unaffected. The setting is not saved in the
        /// database; each new store opens in [`DriveCacheFlush::Full`] on Apple
        /// platforms. On other platforms this method does nothing and returns `Ok(())`.
        pub fn set_drive_cache_flush(&self, mode: DriveCacheFlush) -> Result<(), StoreError> {
            #[cfg(target_vendor = "apple")]
            {
                self.with_conn(|conn| apply_drive_cache_flush(conn, mode))
            }
            #[cfg(not(target_vendor = "apple"))]
            {
                let _ = mode;
                Ok(())
            }
        }

        /// Register setup for pooled read connections, once and before the pool
        /// starts opening readers. Each reader runs `init` after its busy timeout
        /// and `query_only` setting are applied and before its first use. Multiple
        /// readers can initialize concurrently. An error from `init` fails the
        /// reader open and is returned by [`Self::with_read`].
        ///
        /// Stores whose reads share the writer (private in-memory databases, see
        /// [`Self::with_read`]) have no read pool, so this returns `Ok(())` without
        /// storing or running `init`.
        pub fn set_reader_init(
            &self,
            init: impl Fn(&mut Connection) -> rusqlite::Result<()> + Send + Sync + 'static,
        ) -> Result<(), StoreError> {
            if let Some(pool) = &self.readers {
                pool.set_init(Arc::new(init))?;
            }
            Ok(())
        }

        /// Run a closure in one read-only, DEFERRED transaction: all its statements
        /// see one consistent snapshot. Success commits; errors or panics roll back.
        ///
        /// File stores use a bounded pool, opened lazily on first use after the
        /// writer exists (and any migrations the caller has already run). If all
        /// readers are busy, this waits up to the configured busy timeout, then
        /// returns an error naming the read pool; it never falls back to the writer.
        /// Writes through a reader fail. Reads neither take the epoch fence nor
        /// create its table or run migrations.
        ///
        /// Readers see only committed data. To read your own uncommitted writes,
        /// query the transaction or connection that your write closure already
        /// received. Do not call [`Self::with_conn`] or this method inside that
        /// closure: it already holds the writer, so the call can wait forever, and
        /// no busy timeout ends the wait. A read started after a commit returns
        /// sees that commit. Long reads keep old WAL
        /// frames alive and hold back checkpoints, so keep read closures short.
        ///
        /// For a private in-memory database (`:memory:`, an empty path, a memory
        /// `file:` URI without `cache=shared`, or one without a file name) and for every `file::memory:`
        /// descriptor, a separate connection cannot see the same private database.
        /// These reads instead hold the existing writer mutex, still using a
        /// read-only transaction. They cannot run beside a writer on that store.
        pub fn with_read<T>(
            &self,
            f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
        ) -> Result<T, StoreError> {
            self.note_damage(self.read(f))
        }

        fn read<T>(
            &self,
            f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
        ) -> Result<T, StoreError> {
            if let Some(pool) = &self.readers {
                let reader = pool.acquire()?;
                read_transaction(reader.conn.as_ref().expect("pooled connection"), f)
            } else {
                let conn = self.conn.lock();
                let previous = conn
                    .pragma_query_value(None, "query_only", |row| row.get(0))
                    .map_err(map_sqlite_error)?;
                conn.pragma_update(None, "query_only", true)
                    .map_err(map_sqlite_error)?;
                let _query_only = QueryOnlyGuard {
                    conn: &conn,
                    previous,
                };
                read_transaction(&conn, f)
            }
        }

        /// Run a closure inside an epoch-FENCED write transaction: the write is
        /// rejected ([`StoreError::Fenced`]) if a newer writer has taken over the
        /// database, otherwise it commits atomically.
        ///
        /// Use this instead of [`with_conn`](SqliteStore::with_conn) for a durable write that must NOT be
        /// applied by a superseded writer — for example a credential vault's
        /// token-rotation commit, where a draining old instance must never clobber a
        /// fresh token its replacement already wrote. The OS advisory lock already
        /// prevents two *live* lease holders, but during a lease handover an old
        /// instance can briefly still hold an open connection after releasing the
        /// lock; the persisted epoch fence rejects its late writes at the database
        /// layer (the lock alone cannot).
        ///
        /// Mechanism: an IMMEDIATE transaction reads the database's stored fence
        /// epoch and, if it is greater than this store's lease epoch, rejects without
        /// applying `f` (a newer writer owns the database). Otherwise it claims the
        /// database for this epoch and runs `f`, committing atomically. Returning an
        /// error from `f` rolls the transaction back.
        ///
        /// Additive and opt-in: the fence table is created lazily on the first fenced
        /// write, so existing [`with_conn`](SqliteStore::with_conn)-only stores have a byte-identical
        /// database and are unaffected. A store mixes both paths freely.
        pub fn with_conn_fenced<T>(
            &self,
            f: impl FnOnce(&rusqlite::Transaction) -> rusqlite::Result<T>,
        ) -> Result<T, StoreError> {
            self.note_damage(self.write_fenced(f))
        }

        fn write_fenced<T>(
            &self,
            f: impl FnOnce(&rusqlite::Transaction) -> rusqlite::Result<T>,
        ) -> Result<T, StoreError> {
            let mut guard = self.conn.lock();
            let tx = guard
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(map_sqlite_error)?;

            // On a refusal the transaction rolls back on drop, without applying `f`.
            claim_fence(&tx, self.epoch)?;

            let out = f(&tx).map_err(map_sqlite_error)?;
            tx.commit().map_err(map_sqlite_error)?;
            Ok(out)
        }

        /// Apply a `namespace`'s migration chain to this store's database, once.
        ///
        /// Applied migrations are tracked per `(namespace, version)`, so a module
        /// that owns several domains in one database registers an INDEPENDENT chain
        /// per domain (`migrate("work_graph", ..)`, `migrate("hires", ..)`): each
        /// domain's history is separate, and adding a domain later never re-runs or
        /// entangles another's migrations. A single-domain module just calls this
        /// once. Idempotent: only un-applied versions in this namespace run.
        ///
        /// Read [`MigrationOutcome::store_ahead`] on the result: a module that
        /// cannot serve a store newer than its chain refuses startup on it,
        /// naming both versions.
        pub fn migrate(
            &self,
            namespace: &str,
            migrations: &[Migration],
        ) -> Result<MigrationOutcome, StoreError> {
            let mut guard = self.conn.lock();
            self.note_damage(run_migrations(&mut guard, namespace, migrations, None))
        }

        /// Like [`Self::migrate`], for a chain that says which of its steps an
        /// older program can go on with.
        ///
        /// The highest step that it can't go on with is written into the store
        /// in the transaction of that step. Check
        /// [`MarkedOutcome::can_serve`] on the result: a program that opens a
        /// store with steps it doesn't know may use it only when it knows the
        /// step that the store asks for.
        ///
        /// The README says which steps may be marked and what the first version
        /// with marks has to do.
        pub fn migrate_marked(
            &self,
            namespace: &str,
            chain: MarkedChain<'_>,
        ) -> Result<MarkedOutcome, StoreError> {
            chain.validate()?;
            let mut guard = self.conn.lock();
            let ran = self.note_damage(run_migrations(
                &mut guard,
                namespace,
                chain.migrations(),
                Some(chain),
            ))?;
            let mut outcome = self.note_damage(chain.check(&guard, namespace))?;
            outcome.migrated.applied = ran.applied;
            Ok(outcome)
        }
    }

    /// Open a module's sqlite store from its descriptor: acquire the single-writer
    /// lease and open the file with durable pragmas. Migrations are applied
    /// separately via [`SqliteStore::migrate`], so a multi-domain module can apply
    /// several independent per-domain chains into its one database.
    ///
    /// On Apple platforms, SQLite requests a flush of the drive's write cache
    /// when syncing commits and WAL checkpoints.
    ///
    /// In-memory and temporary databases (`:memory:`, an empty path, or a memory
    /// `file:` URI) use an in-process lease and create no lease file or directory.
    /// Private memory databases may open concurrently with the same descriptor:
    /// each connection owns a separate database. Shared-cache memory URIs retain
    /// descriptor-keyed single-writer exclusivity within this process, released
    /// when the last handle drops. A `file:` URI naming a disk database still
    /// takes the existing file lease; URI syntax alone does not mean memory.
    ///
    /// For a disk database, the lease is acquired BEFORE the file is opened, so a
    /// second live writer is rejected (`StoreError::Lease`) without SQLite ever opening the database: the
    /// database file and its `-wal` and `-shm` siblings are not read, created or
    /// written by the refused opener.
    ///
    /// The recorded owner is checked right after the lease is taken. An opener
    /// with a different `(module_id, storage_namespace)` derives a different lease
    /// key, so its own lease succeeds; the owner check then refuses it
    /// (`StoreError::OwnershipMismatch`) and its lease is released before the
    /// error returns. That opener's lease file is left behind in the store's
    /// directory (created on first use, epoch bumped on later ones), as every
    /// lease file is; it is never deleted, since removing a lock file other
    /// processes may have open would let two of them hold "the" lock at once.
    ///
    /// The lease lives next to the database file (its parent directory), DERIVED
    /// from the descriptor's path rather than passed in. This makes the
    /// one-lease-per-database invariant structural: two distinct database paths get
    /// distinct leases (correct isolation), and the same database path gets one
    /// lease (the single-writer guarantee). A caller cannot accidentally point a
    /// shared lease directory at several distinct databases (which would falsely
    /// make them contend) or split one database across lease directories (which
    /// would break single-writer). [`acquire_store_lease`] takes this same lease
    /// for maintenance without opening the database.
    ///
    /// The database's stored fence epoch is read at the same point as the owner.
    /// When it is at or above the lease's epoch, as for a `store.db` restored or
    /// copied to a directory without its `*.lease` files, the lease's persisted
    /// epoch is raised to one above it before the store is returned, so fenced
    /// writes succeed and later opens continue above it. An epoch is never
    /// lowered. If the lease cannot be raised, the open is refused with
    /// [`StoreError::Lease`]. A database that has never taken a fenced write is
    /// not written to by this check.
    ///
    /// When the database file is missing or empty while its `-wal` still holds
    /// data, the open is refused as damaged ([`StoreError::is_damaged`]). SQLite
    /// would delete the log, which can hold all that is left, and begin an empty
    /// database. Restore a backup, or move the log away to begin anew. When the
    /// file system doesn't say whether these files exist, the open ends as
    /// [`StoreError::Io`], and nothing was touched.
    pub fn open_sqlite(descriptor: &StorageDescriptor) -> Result<SqliteStore, StoreError> {
        initialize_sqlite()?;
        open_sqlite_with(descriptor, SqliteOpenOptions::default())
    }

    /// Apply a store writer's per-connection settings to a `rusqlite::Connection`
    /// that the caller opened itself.
    ///
    /// SQLite keeps these settings on each connection, not in the database file, so
    /// a second connection does not inherit the store writer's settings even when it
    /// points at a store already opened with [`open_sqlite`] (for example
    /// `busy_timeout` starts at 0 and, on Apple platforms, `fullfsync` and
    /// `checkpoint_fullfsync` start off). Call this right after opening a writable
    /// connection of your own to a store's database file — for example a second
    /// connection that writes or runs WAL checkpoints beside the store — and before
    /// starting any transaction (`PRAGMA foreign_keys` is ignored inside a
    /// transaction). A read-only connection does not need it: it makes no writes
    /// and cannot run checkpoints.
    ///
    /// It sets:
    /// - `busy_timeout` to `SqliteOpenOptions::default().busy_timeout` (5 seconds),
    ///   so brief lock contention with another connection waits instead of failing
    ///   at once. Call `Connection::busy_timeout` afterwards to choose a different
    ///   timeout (and to match a store opened with a non-default one).
    /// - `foreign_keys` to `ON`, matching the store's writer.
    /// - `secure_delete` to `FAST`, matching the store's writer: deleted content is
    ///   overwritten with zeros on every page that the deletion writes anyway. A
    ///   page that becomes free as a whole keeps its old bytes until it is reused
    ///   or given back to the file system.
    /// - On Apple platforms only, `fullfsync` and `checkpoint_fullfsync` to `ON`
    ///   ([`DriveCacheFlush::Full`]): plain fsync does not flush the drive's write
    ///   cache there, so without these flags a power cut during a checkpoint can
    ///   corrupt the database. On other platforms both pragmas are left unchanged.
    ///
    /// It does not migrate, create tables, claim or check `cortexkit_owner` or a
    /// fence epoch, replay a removals journal, take or release the store's
    /// single-writer lease, checkpoint, or change `journal_mode` (a rollback-journal
    /// database stays in rollback mode and a WAL database stays in WAL). SQLite's
    /// own locks still serialize writers; coordinating with the lease holder stays
    /// the caller's job.
    ///
    /// `Connection` is `rusqlite::Connection` from `rusqlite` 0.43, the version this
    /// crate uses (`rusqlite` is not re-exported). Failures are reported as
    /// [`StoreError`] values, like other store operations.
    pub fn prepare_sqlite_connection(conn: &Connection) -> Result<(), StoreError> {
        initialize_sqlite()?;
        conn.busy_timeout(SqliteOpenOptions::default().busy_timeout)
            .map_err(map_sqlite_error)?;
        #[cfg(target_vendor = "apple")]
        {
            // Must run before this connection's first write: on Apple platforms
            // plain fsync leaves the drive's write cache unflushed.
            apply_drive_cache_flush(conn, DriveCacheFlush::default()).map_err(map_sqlite_error)?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(map_sqlite_error)?;
        // SQLite otherwise only marks deleted bytes as free, so what a person deleted
        // could still be read in the file and in every copy of it. FAST clears them
        // wherever the page is written anyway, and so costs no extra writes.
        conn.pragma_update(None, "secure_delete", "FAST")
            .map_err(map_sqlite_error)?;
        Ok(())
    }

    /// Like [`open_sqlite`], with a configurable read pool size and busy timeout.
    /// Reader connections are opened only by [`SqliteStore::with_read`], never by
    /// this function or by migrations. A zero pool size is rejected.
    pub fn open_sqlite_with(
        descriptor: &StorageDescriptor,
        options: SqliteOpenOptions,
    ) -> Result<SqliteStore, StoreError> {
        initialize_sqlite()?;
        // Both checks run before anything touches the disk, so a descriptor or
        // option this build cannot serve never creates a directory or a lease.
        sqlite_path(descriptor)?;
        check_options(&options)?;

        let (path, lease) = take_store_lease(descriptor)?;
        open_live_under_lease(
            path,
            descriptor,
            options,
            Arc::from(lease),
            OnLostCommits::DontLook,
        )
    }

    /// Opens a store with more choices than [`open_sqlite_with`].
    ///
    /// ```no_run
    /// # use cortexkit_store::{SqliteOpener, StorageDescriptor, StoreError};
    /// # fn open(descriptor: &StorageDescriptor) -> Result<(), StoreError> {
    /// let store = SqliteOpener::new(descriptor).refuse_lost_commits().open()?;
    /// # Ok(())
    /// # }
    /// ```
    #[derive(Clone, Copy)]
    #[must_use]
    pub struct SqliteOpener<'a> {
        descriptor: &'a StorageDescriptor,
        options: SqliteOpenOptions,
        on_lost_commits: OnLostCommits,
        removals: Option<&'a dyn RemovalsHandler>,
    }

    impl<'a> SqliteOpener<'a> {
        /// Opens as [`open_sqlite`] does, until told otherwise.
        pub fn new(descriptor: &'a StorageDescriptor) -> Self {
            Self {
                descriptor,
                options: SqliteOpenOptions::default(),
                on_lost_commits: OnLostCommits::DontLook,
                removals: None,
            }
        }

        /// The read pool's size and the busy timeout.
        pub fn options(mut self, options: SqliteOpenOptions) -> Self {
            self.options = options;
            self
        }

        /// Open a store that keeps a removals journal, as
        /// [`open_sqlite_with_removals`] does.
        pub fn removals(mut self, handler: &'a dyn RemovalsHandler) -> Self {
            self.removals = Some(handler);
            self
        }

        /// Look for commits that can no longer be read, before SQLite opens the
        /// database, and say so in [`SqliteStore::lost_commits`].
        ///
        /// SQLite says nothing about commits that lie behind damage in the
        /// write-ahead log; it opens the database without them, and its next
        /// checkpoint removes the last trace. This keeps a copy of the log and a
        /// record of the loss, and every open with this choice reports the loss
        /// until the program calls
        /// [`acknowledge_lost_commits`](crate::acknowledge_lost_commits). The
        /// README says what the look costs.
        ///
        /// A program that uses the feature `repair` should always ask for this: a
        /// repair can only refuse because of lost commits that something still
        /// shows.
        pub fn look_for_lost_commits(mut self) -> Self {
            if self.on_lost_commits == OnLostCommits::DontLook {
                self.on_lost_commits = OnLostCommits::Report;
            }
            self
        }

        /// Look for commits that can no longer be read, as
        /// [`look_for_lost_commits`](Self::look_for_lost_commits) does, and don't
        /// open the store when there are any.
        ///
        /// For a program that would do harm without its newest promises. The open
        /// ends with [`StoreError::LostCommits`] before SQLite touches anything. A
        /// plain power cut can look the same on a drive that reports a flush it
        /// didn't make, so such a program needs a way for the person to go on:
        /// [`acknowledge_lost_commits`](crate::acknowledge_lost_commits), after
        /// which the store opens.
        pub fn refuse_lost_commits(mut self) -> Self {
            self.on_lost_commits = OnLostCommits::Refuse;
            self
        }

        /// Take the lease and open the store.
        pub fn open(self) -> Result<SqliteStore, StoreError> {
            if let Some(handler) = self.removals {
                return removals::open_with_removals(
                    self.descriptor,
                    self.options,
                    handler,
                    self.on_lost_commits,
                );
            }
            initialize_sqlite()?;
            sqlite_path(self.descriptor)?;
            check_options(&self.options)?;
            let (path, lease) = take_store_lease(self.descriptor)?;
            open_live_under_lease(
                path,
                self.descriptor,
                self.options,
                Arc::from(lease),
                self.on_lost_commits,
            )
        }
    }

    /// Whether an open looks for commits in the write-ahead log that SQLite no
    /// longer reads, and what it does when it finds some.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum OnLostCommits {
        DontLook,
        Report,
        Refuse,
    }

    /// The file on disk that a descriptor's database is, or `None` for a database
    /// in memory.
    pub(crate) fn store_file(
        descriptor: &StorageDescriptor,
    ) -> Result<Option<PathBuf>, StoreError> {
        let path = sqlite_path(descriptor)?;
        if is_memory(&path) {
            return Ok(None);
        }
        Ok(Some(database_file(&path)))
    }

    /// Finish or drop a repair of this database that a crash cut. The caller
    /// holds the lease and is about to open the database for writing. Refused
    /// while a program with another name repairs the file (its lease is another
    /// one), and while another connection keeps a cut repair from being finished.
    ///
    /// Returns the finished repair whose report the program hasn't acknowledged, if
    /// there is one. It can be about another database than the one that is in its
    /// place now.
    fn settle_unfinished_repair(
        places: &Places,
        owner: &StorageDescriptor,
        wait: Duration,
    ) -> Result<Option<exchange::Finished>, StoreError> {
        exchange::settle(places, &folder::Owner::of(owner), wait)
            .map_err(|error| unsettled(owner, error))
    }

    fn unsettled(owner: &StorageDescriptor, error: Unsettled) -> StoreError {
        match error {
            Unsettled::InUse => StoreError::Lease(LeaseError::Held {
                key: lease_key(owner),
            }),
            Unsettled::Damaged(detail) => StoreError::Damaged(detail),
            Unsettled::Failed(error) => StoreError::Io(error),
        }
    }

    /// Look for lost commits in the `-wal`, if the caller has asked for it.
    fn find_lost_commits(
        places: &Places,
        rule: OnLostCommits,
    ) -> Result<Option<LostCommits>, StoreError> {
        if rule == OnLostCommits::DontLook {
            return Ok(None);
        }
        match (kept::look(places), rule) {
            (Some(lost), OnLostCommits::Refuse) if lost.certain => {
                Err(StoreError::LostCommits(lost))
            }
            (lost, _) => Ok(lost),
        }
    }

    /// Make closing `conn` leave the `-wal` as it is. Without this, SQLite writes
    /// what it can read of the log into the main file and removes the log when the
    /// last connection closes. After an open that found damage, a repair needs
    /// both files as they were: commits that SQLite doesn't read may lie in the
    /// log, and nothing else shows them.
    fn keep_log(conn: &Connection) {
        let _ = conn.set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        );
    }

    fn open_live_under_lease(
        path: String,
        descriptor: &StorageDescriptor,
        options: SqliteOpenOptions,
        lease: Arc<dyn LeaseHandle>,
        on_lost_commits: OnLostCommits,
    ) -> Result<SqliteStore, StoreError> {
        // A store that has adopted the removals journal must replay it before
        // serving, which needs the module's handler. The directory check runs
        // before SQLite opens, so a forgotten handler never creates or touches
        // the database; `open_under_lease` then checks the database itself.
        removals::refuse_if_journal_dir(&path)?;
        open_under_lease(
            path,
            descriptor,
            options,
            lease,
            AppliedRemovals::Refuse,
            u64::MAX,
            on_lost_commits,
        )
    }

    /// Whether [`open_under_lease`] refuses a database that has applied a
    /// journaled removal: plain opens do, opens that replay the journal don't.
    #[derive(Debug, Clone, Copy)]
    enum AppliedRemovals {
        Refuse,
        Allow,
    }

    /// The largest epoch a scratch copy may raise the live store's lease to. Real
    /// epochs count writer opens and never come near it; SQLite even stores the
    /// ones above it as negative numbers. A damaged copy that carries one must
    /// not use up the live store's epochs: the raise would stay after the copy is
    /// thrown away, and the live store could never be opened again.
    const LARGEST_SCRATCH_EPOCH: u64 = i64::MAX as u64;

    /// The SQLite file path a descriptor names, or `UnsupportedBackend` for a
    /// descriptor of any other backend.
    fn sqlite_path(descriptor: &StorageDescriptor) -> Result<String, StoreError> {
        match &descriptor.backend {
            StorageBackend::Sqlite { path } => Ok(path.clone()),
            other => Err(StoreError::UnsupportedBackend(other.label().to_string())),
        }
    }

    /// Read each namespace's highest recorded migration version without opening a store.
    ///
    /// Returns `None` if the database file is missing, or `Some` with an empty map
    /// if it has no `cortexkit_schema_version` table (or no recorded versions).
    /// Only SQLite filesystem paths are supported, not SQLite URIs or in-memory
    /// databases. Other backends return [`StoreError::UnsupportedBackend`].
    ///
    /// The database is opened read-only, never with create. Existing WAL shared
    /// memory is requested read-only. One short read transaction sees committed
    /// versions, including WAL commits, while a lease holder continues writing.
    /// No lease, epoch, fence, ownership, migration, removals replay, data deletion, or
    /// checkpoint is performed. SQLite read locks are nonblocking; contention
    /// and unreadable or invalid data return an error, never an empty map.
    ///
    /// It is safe to call from a process that already has the store open. This
    /// function never opens a plain file handle on the database or its sidecars:
    /// closing one would drop that process's SQLite advisory locks. Only SQLite
    /// opens those files; filesystem prechecks use metadata alone.
    ///
    /// The database must have an existing `-wal` and initialized `-shm` file at
    /// the precheck; otherwise this returns [`StoreError::SchemaVersionsUnavailable`]
    /// without opening SQLite. A cleanly closed store therefore reports unavailable,
    /// and rollback-journal databases without these sidecars are not read. Normal
    /// store opens enable WAL. With no running holder, take the lease and open
    /// normally instead. SQLite checks readability during its read-only open.
    /// This function never creates the database, directories, lease, or journal.
    /// There is one sidecar race: if a writer closes and removes WAL sidecars
    /// between the precheck and the open, SQLite may create its own `-wal`/`-shm`
    /// sidecars. A subsequent normal store open handles those files.
    ///
    /// This is a snapshot, not a compatibility decision or a reservation: the
    /// running holder may advance versions immediately afterward. Re-check after
    /// taking the lease and before migrating. Removals may still need replay at
    /// that later open; this function does not validate the journal or ownership.
    pub fn read_schema_versions(
        descriptor: &StorageDescriptor,
    ) -> Result<Option<BTreeMap<String, u64>>, StoreError> {
        initialize_sqlite()?;
        let path = sqlite_path(descriptor)?;
        let unavailable = |reason: String| StoreError::SchemaVersionsUnavailable { reason };
        if path.starts_with("file:") || path == ":memory:" {
            return Err(unavailable(
                "expected a SQLite filesystem path, not a URI or in-memory database".into(),
            ));
        }
        let path = match std::fs::canonicalize(&path) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unavailable(format!("database path: {error}"))),
        };
        if std::fs::metadata(&path)
            .map_err(|error| unavailable(format!("database metadata: {error}")))?
            .len()
            < 512
        {
            // SQLite can discard a WAL beside a main file too small to contain
            // even one page. Inspection must not erase that possible recovery data.
            let mut wal = path.as_os_str().to_os_string();
            wal.push("-wal");
            match std::fs::metadata(wal) {
                Ok(_) => {
                    return Err(unavailable(
                        "truncated database with an existing WAL".into(),
                    ))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(unavailable(format!("WAL metadata: {error}"))),
            }
        }
        let is_pending = exchange::is_pending(&path)
            .map_err(|error| unavailable(format!("the folder of a repair: {error}")))?;
        if is_pending {
            return Err(unavailable(
                "a repair of this database was cut; its next open for writing finishes it".into(),
            ));
        }
        // Metadata cannot distinguish a closed WAL database from rollback mode.
        // Require both sidecars before SQLite can create any on a read-only open.
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let metadata = std::fs::metadata(&sidecar).map_err(|error| {
                unavailable(format!(
                    "no usable existing {suffix} file (no shared memory may be present): {error}"
                ))
            })?;
            // An empty WAL is valid after a checkpoint, but SQLite needs at
            // least one complete shared-memory region for its WAL index.
            let minimum_len = if suffix == "-wal" { 0 } else { 32768 };
            if !metadata.is_file() || metadata.len() < minimum_len {
                return Err(unavailable(format!(
                    "no usable existing {suffix} file (no shared memory may be present)"
                )));
            }
        }
        let path = path
            .to_str()
            .ok_or_else(|| unavailable("database path is not UTF-8".into()))?;
        // Request existing shared memory read-only. Unlike immutable=1, this
        // still reads committed WAL frames rather than ignoring a live writer.
        let uri = read_only_uri(path, "&readonly_shm=1");
        let read = || -> rusqlite::Result<BTreeMap<String, u64>> {
            let mut conn = Connection::open_with_flags(
                uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
            )?;
            conn.set_db_config(
                rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
                true,
            )?;
            conn.pragma_update(None, "temp_store", "MEMORY")?;
            conn.busy_timeout(Duration::ZERO)?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema \
                 WHERE name = 'cortexkit_schema_version')",
                [],
                |row| row.get(0),
            )?;
            let mut versions = BTreeMap::new();
            if exists {
                let mut stmt = tx.prepare(
                    "SELECT namespace, MAX(version) FROM cortexkit_schema_version GROUP BY namespace",
                )?;
                for row in stmt.query_map([], |row| {
                    let namespace = row.get::<_, String>(0)?;
                    let version = row.get::<_, i64>(1)?;
                    let version = u64::try_from(version)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, version))?;
                    Ok((namespace, version))
                })? {
                    let (namespace, version) = row?;
                    versions.insert(namespace, version);
                }
            }
            tx.commit()?;
            Ok(versions)
        };
        read().map(Some).map_err(|error| {
            unavailable(format!("{error}; read-only WAL access requires usable existing shared memory; no shared memory may be present"))
        })
    }

    /// A URI that opens the file at `path` read-only. `parameters` is appended to
    /// the query as is, for example `&immutable=1`.
    fn read_only_uri(path: &str, parameters: &str) -> String {
        let mut uri = String::from("file:");
        for byte in path.bytes() {
            if byte.is_ascii_alphanumeric() || b"/:-_.".contains(&byte) {
                uri.push(char::from(byte));
            } else {
                use std::fmt::Write;
                write!(uri, "%{byte:02X}").expect("writing to a String");
            }
        }
        uri.push_str("?mode=ro");
        uri.push_str(parameters);
        uri
    }

    /// The directory a SQLite file lives in; `.` for a path with no parent.
    fn parent_dir(path: &str) -> PathBuf {
        Path::new(path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// A database file's path, resolved against the working directory. A store
    /// opens its readers and its removals journal by path long after its writer.
    /// If the process has changed its working directory by then, a relative path
    /// would lead them to another store. An in-memory database or a SQLite URI
    /// is returned as it is.
    fn absolute_file_path(path: String) -> Result<String, StoreError> {
        if is_memory_or_uri(&path) {
            return Ok(path);
        }
        let path = std::path::absolute(path).map_err(StoreError::Io)?;
        path.into_os_string().into_string().map_err(|path| {
            StoreError::Backend(format!(
                "database path {} is not valid UTF-8",
                Path::new(&path).display()
            ))
        })
    }

    fn check_options(options: &SqliteOpenOptions) -> Result<(), StoreError> {
        if options.read_pool_size == 0 {
            return Err(StoreError::Backend(
                "sqlite read pool size must be at least one".into(),
            ));
        }
        Ok(())
    }

    /// Create the directory a store file lives in. When the file has a directory
    /// of its own, it is created (or narrowed) owner-only; see [`owns_store_dir`].
    fn prepare_store_dir(path: &str, parent: &Path) -> Result<(), StoreError> {
        if owns_store_dir(path, parent) {
            cortexkit_lease::create_private_dir(parent).map_err(StoreError::Io)
        } else {
            std::fs::create_dir_all(parent).map_err(StoreError::Io)
        }
    }

    /// Prepare a store's directory and take its single-writer lease, without
    /// opening the database. Returns the database path, made absolute for a file,
    /// with the held lease.
    ///
    /// This is the only place the lease's location and key are derived from a
    /// descriptor. [`open_sqlite_with`] and [`acquire_store_lease`] both go
    /// through it, so a maintenance tool and the module itself always contend on
    /// the same lease for the same database.
    pub(crate) fn take_store_lease(
        descriptor: &StorageDescriptor,
    ) -> Result<(String, Box<dyn LeaseHandle>), StoreError> {
        let path = sqlite_path(descriptor)?;
        if is_memory(&path) {
            let lease = MemoryLease::acquire(lease_key(descriptor), is_shared_memory(&path))
                .map_err(StoreError::Lease)?;
            return Ok((path, Box::new(lease)));
        }
        let parent = parent_dir(&path);
        // With the path as given: a bare file name says that its directory, the
        // working directory, isn't the store's own.
        prepare_store_dir(&path, &parent)?;
        let path = absolute_file_path(path)?;
        let lease = FileLeaseStore::new(&parent)
            .acquire(&lease_key(descriptor))
            .map_err(StoreError::Lease)?;
        Ok((path, lease))
    }

    /// Open the SQLite file at `path` for a caller that already holds `lease`:
    /// claim or check `owner` as the file's recorded owner, apply the durable
    /// pragmas and owner-only file modes, and return the store holding `lease`.
    ///
    /// On any error the connection closes before `lease` is dropped (locals drop
    /// before parameters), so a refused opener never holds the lease while its
    /// connection is still open.
    ///
    /// With [`AppliedRemovals::Refuse`], a database that has applied a journaled
    /// removal is refused with [`StoreError::RemovalsHandlerRequired`]. That
    /// check reads the database right after the owner check, before WAL is
    /// enabled, so it leaves the connection in the same state the owner check
    /// alone would.
    ///
    /// `largest_epoch` is the highest epoch `lease` may be raised to.
    fn open_under_lease(
        path: String,
        owner: &StorageDescriptor,
        options: SqliteOpenOptions,
        lease: Arc<dyn LeaseHandle>,
        applied_removals: AppliedRemovals,
        largest_epoch: u64,
        on_lost_commits: OnLostCommits,
    ) -> Result<SqliteStore, StoreError> {
        initialize_sqlite()?;
        let mut lost_commits = None;
        let mut finished = None;
        if !is_memory(&path) {
            let places = Places::of(&database_file(&path)).map_err(StoreError::Io)?;
            let settled = settle_unfinished_repair(&places, owner, options.busy_timeout)?;
            if is_log_without_database(&places).map_err(StoreError::Io)? {
                return Err(StoreError::Damaged(log_without_database(&places)));
            }
            lost_commits = find_lost_commits(&places, on_lost_commits)?;
            finished = settled.map(|finished| (finished, places));
        }
        let mut conn = Connection::open(&path).map_err(map_sqlite_error)?;
        let epoch = prepare_writer(
            &mut conn,
            &path,
            owner,
            options,
            lease.as_ref(),
            applied_removals,
            largest_epoch,
        )
        .inspect_err(|error| {
            if error.is_damaged() {
                keep_log(&conn);
            }
        })?;

        let mut repaired = None;
        if let Some((finished, places)) = finished {
            if finished.is_about(&conn) {
                repaired = Some(places);
            } else {
                exchange::retire(&places);
            }
        }

        // Another connection can't see a private memory database. A named one with
        // a shared cache can be reached by its name, so its readers stay pooled.
        let reads_use_writer =
            (is_memory(&path) && !is_shared_memory(&path)) || path.starts_with("file::memory:?");
        let scheduler =
            if is_memory(&path) || uri_parameter(&path, b"cache").as_deref() == Some(b"shared") {
                None
            } else {
                Scheduler::global()
            };
        let mut store = SqliteStore {
            readers: if reads_use_writer {
                None
            } else {
                Some(ReadPool::new(path, options, scheduler))
            },
            conn: Writer::new(conn, scheduler),
            epoch,
            removals: None,
            lost_commits,
            repaired,
            keeps_log: false,
            damage_met: Default::default(),
            _lease: lease,
        };
        // The log is all that shows the loss.
        if matches!(&store.lost_commits, Some(lost) if lost.name.is_none()) {
            store.keep_log();
        }
        Ok(store)
    }

    /// Everything [`open_under_lease`] does with its open connection. Returns the
    /// epoch that the store writes with.
    fn prepare_writer(
        conn: &mut Connection,
        path: &str,
        owner: &StorageDescriptor,
        options: SqliteOpenOptions,
        lease: &dyn LeaseHandle,
        applied_removals: AppliedRemovals,
        largest_epoch: u64,
    ) -> Result<u64, StoreError> {
        // Before `claim_owner` makes this connection's first write, so Apple full
        // sync is active for that write too. The library's own opens go through
        // `prepare_sqlite_connection` so its settings cannot drift from theirs.
        prepare_sqlite_connection(conn)?;
        // Replace the helper's default timeout with this store's configured one
        // before any statement can wait on a lock.
        conn.busy_timeout(options.busy_timeout)
            .map_err(map_sqlite_error)?;
        if !is_memory_or_uri(path) {
            claim_owner(conn, owner)?;
        }
        if let AppliedRemovals::Refuse = applied_removals {
            // Catches a database restored without its `removals/` directory,
            // which the directory check cannot see. A URI has no recorded owner,
            // but the database it names can hold applied removals all the same.
            let applied = removals::read_applied_seq(conn).map_err(map_sqlite_error)?;
            if applied > 0 {
                return Err(StoreError::RemovalsHandlerRequired);
            }
        }
        // Beside the owner check and before WAL is enabled, so an open refused
        // here leaves a rollback-journal database in its own journal mode.
        let epoch = raise_lease_past_fence(conn, path, lease, largest_epoch)?;

        // WAL permits concurrent readers; `prepare_sqlite_connection` already
        // enabled foreign keys on this connection.
        enable_wal(conn, options.busy_timeout).map_err(map_sqlite_error)?;

        // Owner-only, decided here rather than left to the caller's umask.
        //
        // SQLite sets no mode of its own, so without this the shipped default is
        // world-readable `0644` — measured across every module store on a real
        // deployment. A crate that already decides WAL mode, busy timeout and
        // foreign keys has taken responsibility for how this file behaves on
        // disk; leaving permissions to callers means the decision is made by the
        // ambient umask, which is to say not made at all.
        //
        // The WAL and SHM siblings are the half that gets missed. Recently
        // committed rows live in the WAL until a checkpoint, so protecting only
        // the database file leaves the NEWEST data permissive while the database
        // itself reads as correct — and on real hosts the WAL is routinely
        // larger than the database.
        //
        // Ordering: after the pragma that ENABLES WAL, so the sibling files
        // exist to be protected on a first open rather than being created
        // unprotected immediately afterwards.
        //
        // A group-readable store is not a configuration this crate supports: it
        // hands out an exclusive single-writer lease, so an out-of-band reader
        // is already outside the contract. That need is a read replica or an
        // export operation, not a looser file mode.
        if !is_memory_or_uri(path) {
            for suffix in ["", "-wal", "-shm"] {
                protect_file(Path::new(&format!("{path}{suffix}")))
                    .map_err(|e| StoreError::Backend(e.to_string()))?;
            }
        }
        Ok(epoch)
    }

    /// The epoch a store opened over `conn` writes with: the lease's epoch,
    /// raised first to one above the database's stored fence epoch when the
    /// database already carries an epoch at or above the lease's.
    ///
    /// On one machine the lease epoch only grows, so it is always above any
    /// epoch it stamped into the database. A database that arrives WITHOUT its
    /// lease files (a backup restored onto a new machine, a copy placed by hand,
    /// a deleted lease file) meets a fresh lease starting at 1 while the
    /// database still carries the old fence epoch; without the raise, every
    /// fenced write would be refused until that many restarts had passed.
    ///
    /// Refuses the open with [`StoreError::Lease`] when a raise is needed and the
    /// lease cannot do it or would end up above `largest_epoch`, rather than serving a store whose fenced writes would
    /// all fail. A database with no fence table reads as epoch 0 and is not
    /// written to.
    fn raise_lease_past_fence(
        conn: &Connection,
        path: &str,
        lease: &dyn LeaseHandle,
        largest_epoch: u64,
    ) -> Result<u64, StoreError> {
        let fence = read_fence_epoch(conn).map_err(map_sqlite_error)?;
        let epoch = lease.epoch();
        if fence < epoch {
            return Ok(epoch);
        }
        // Raising is safe. The caller holds the EXCLUSIVE lease, so no other
        // live writer holds any epoch of this lease, and the raised value is
        // persisted before the store serves, so the next holder starts above it.
        // Fencing still does its job: a lingering older writer on this machine
        // carries an epoch at or below the stored fence epoch, which is below the
        // raised one, so its fenced writes stay refused once this store stamps
        // the database. A raised epoch can only fence more writers, never fewer.
        let above = fence.checked_add(1).filter(|above| *above <= largest_epoch);
        let Some(above) = above else {
            return Err(StoreError::Lease(LeaseError::Io(std::io::Error::other(
                format!(
                    "database {path:?} carries fence epoch {fence}, which is or is too close to \
                     the largest there is, so the lease can't be raised past it"
                ),
            ))));
        };
        lease.raise_epoch(above).map_err(|error| match error {
            LeaseError::Io(io) => StoreError::Lease(LeaseError::Io(std::io::Error::new(
                io.kind(),
                format!(
                    "database {path:?} carries fence epoch {fence}, at or above this \
                         lease's epoch {epoch}, and the lease could not be raised past it: {io}"
                ),
            ))),
            other => StoreError::Lease(other),
        })
    }

    /// The epoch fence check of every fenced write ([`SqliteStore::with_conn_fenced`]
    /// and [`SqliteStore::remove`]), run inside the write's own IMMEDIATE
    /// transaction `tx` by a store holding lease epoch `epoch`.
    ///
    /// Creates the fence table if it is absent and reads the database's fence
    /// epoch. When that is above `epoch`, a newer writer owns the database: the
    /// write is refused with [`StoreError::Fenced`] and nothing is written (the
    /// caller drops `tx`, which rolls back). Otherwise, when `epoch` is higher,
    /// it is stamped as the database's fence epoch, which fences every older
    /// writer once `tx` commits. The IMMEDIATE transaction holds SQLite's write
    /// lock from this check to the commit, so no other process can stamp a
    /// higher epoch in between.
    fn claim_fence(tx: &Transaction<'_>, epoch: u64) -> Result<(), StoreError> {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS cortexkit_fence (\
                 id INTEGER PRIMARY KEY CHECK (id = 0), \
                 epoch INTEGER NOT NULL)",
        )
        .map_err(map_sqlite_error)?;

        // COALESCE over the (at most one) fence row yields 0 when unclaimed.
        let db_epoch: u64 = tx
            .query_row(
                "SELECT COALESCE((SELECT epoch FROM cortexkit_fence WHERE id = 0), 0)",
                [],
                |r| r.get::<_, i64>(0).map(|v| v as u64),
            )
            .map_err(map_sqlite_error)?;

        if db_epoch > epoch {
            return Err(StoreError::Fenced {
                holder_epoch: epoch,
                db_epoch,
            });
        }
        if epoch > db_epoch {
            tx.execute(
                "INSERT INTO cortexkit_fence (id, epoch) VALUES (0, ?1) \
                 ON CONFLICT(id) DO UPDATE SET epoch = excluded.epoch",
                rusqlite::params![epoch as i64],
            )
            .map_err(map_sqlite_error)?;
        }
        Ok(())
    }

    /// The epoch stamped by the last fenced write, or 0 when the database has
    /// never taken one. Reads only: the fence table is not created here.
    fn read_fence_epoch(conn: &Connection) -> rusqlite::Result<u64> {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type = 'table' AND name = 'cortexkit_fence')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(0);
        }
        conn.query_row(
            "SELECT COALESCE((SELECT epoch FROM cortexkit_fence WHERE id = 0), 0)",
            [],
            |row| row.get::<_, i64>(0).map(|v| v as u64),
        )
    }

    /// A store's single-writer lease, held WITHOUT the store's database open.
    ///
    /// For maintenance that must keep the module's own writer out while it works
    /// on the store from outside, for example restoring a backup: while this guard
    /// is held, [`open_sqlite`] for the same descriptor is refused with
    /// [`StoreError::Lease`], exactly as if a live writer held the store.
    ///
    /// Dropping the guard releases the lease, unless a scratch store opened
    /// through [`StoreLease::open_scratch`] is still alive: each scratch store
    /// shares the lease and keeps it held until it is dropped too. That way a
    /// scratch connection that is still open can never be writing to a file the
    /// module has meanwhile reopened as its live store.
    #[derive(Debug)]
    pub struct StoreLease {
        descriptor: StorageDescriptor,
        live_path: String,
        lease: Arc<dyn LeaseHandle>,
    }

    /// Take a store's single-writer lease without opening its database.
    ///
    /// The lease is the one [`open_sqlite`] takes for `descriptor`: same
    /// directory (the database file's parent), same key, derived by the same
    /// code. Like `open_sqlite`, it first creates the store's directory if it is
    /// missing (owner-only when the store has a directory of its own). It does
    /// not open SQLite, does not read or write `cortexkit_owner`, and does not
    /// create or touch the database file or its `-wal` and `-shm` siblings.
    /// In-memory descriptors instead get the same disk-free in-process handle
    /// as [`open_sqlite`], exclusive only for shared-cache memory URIs.
    ///
    /// For a disk database, a successful acquire creates the lease file if
    /// it is missing and increments the epoch persisted in it; that new epoch is
    /// [`StoreLease::epoch`].
    ///
    /// A refused acquire (`StoreError::Lease`, because a live writer or another
    /// `StoreLease` holds the store) writes nothing to the lease file: the epoch
    /// is only incremented after the OS lock is won. It creates no file either,
    /// because a held lease's file and directory already exist. Its only possible
    /// change is to permissions, which are reapplied on every attempt before the
    /// lock is tried:
    /// - on Unix, the lease file is reset to mode 0600 and the store's directory
    ///   narrowed to owner-only only if something loosened them since the holder
    ///   took the lease; that changes their ctime, not their contents or mtime;
    /// - on Windows, the lease file's owner-only access list is rewritten on every
    ///   attempt, which updates its change time but not its contents or last-write
    ///   time.
    ///
    /// Only SQLite descriptors are supported; any other backend is refused with
    /// [`StoreError::UnsupportedBackend`] before anything touches the disk.
    pub fn acquire_store_lease(descriptor: &StorageDescriptor) -> Result<StoreLease, StoreError> {
        let (live_path, lease) = take_store_lease(descriptor)?;
        Ok(StoreLease {
            descriptor: descriptor.clone(),
            live_path,
            lease: Arc::from(lease),
        })
    }

    impl StoreLease {
        /// The fence epoch this acquire persisted: strictly greater than any
        /// earlier holder's, live writers included. A scratch store opened
        /// through [`StoreLease::open_scratch`] over a database stamped at or
        /// above it raises it, and this then reports the raised value.
        pub fn epoch(&self) -> u64 {
            self.lease.epoch()
        }

        /// Open this lease's live store for writing, keeping the lease held.
        ///
        /// Use this after checking a store under the lease (for example after
        /// restoring a backup) to start writing without letting another writer
        /// take the lease between the check and the open. The returned store
        /// keeps the lease until it is dropped.
        ///
        /// This uses the lease's own store path. A relative one was resolved when
        /// the lease was taken, so the process may have changed its working
        /// directory since.
        ///
        /// Applies the same checks and SQLite settings as [`open_sqlite_with`],
        /// including refusing a store that requires a removals handler.
        pub fn open_live(self, options: SqliteOpenOptions) -> Result<SqliteStore, StoreError> {
            initialize_sqlite()?;
            check_options(&options)?;
            open_live_under_lease(
                self.live_path,
                &self.descriptor,
                options,
                self.lease,
                OnLostCommits::DontLook,
            )
        }

        /// Put a copy of the database file `backup` in the place of the store's
        /// database, and keep the old one.
        ///
        /// Restoring by hand goes wrong easily: when only `store.db` is replaced,
        /// SQLite plays the old database's write-ahead log into the backup. This
        /// moves the old file together with its `-wal`, `-shm` and `-journal` into
        /// `damaged-store/` beside it, where
        /// [`kept_damaged_copies`](crate::kept_damaged_copies) lists them. Returns
        /// that entry, or `None` when there was no database and no log. `backup`
        /// stays as it is, and the disk needs space for a second one.
        ///
        /// Every other connection to the database must be closed. Ends as
        /// [`StoreError::Lease`] when SQLite says that one has it open, also in
        /// another program. That can't be told of a database that is damaged so that
        /// SQLite can't open it.
        ///
        /// `backup` must be a whole database in one file. Refused with
        /// [`StoreError::Backend`] when it isn't a database, or when a `-wal` or a
        /// `-journal` beside it still holds something. What is in it isn't checked:
        /// its owner, its version and whether it is damaged are for
        /// [`open_live`](Self::open_live) to say, or before that for
        /// [`open_scratch`](Self::open_scratch) on a copy. The same goes for a
        /// removals journal, see
        /// [`open_scratch_with_removals`](Self::open_scratch_with_removals).
        ///
        /// After any other error, the old files are as they were, or the error says
        /// where they are. When the process or the power ends in the middle, the old
        /// database is still whole, or the next open ends as
        /// [`StoreError::Damaged`] and the backup can be restored again. A repair of
        /// the old database that was cut, or whose report nobody has acknowledged,
        /// ends with this.
        pub fn restore_database(
            &self,
            backup: impl AsRef<Path>,
        ) -> Result<Option<KeptCopy>, StoreError> {
            initialize_sqlite()?;
            let backup = backup.as_ref();
            if is_memory(&self.live_path) {
                return Err(StoreError::Backend(
                    "a backup can't take the place of a database in memory".into(),
                ));
            }
            let live = database_file(&self.live_path);
            let same = |live: &str, backup: &str| names_same_file(backup, live);
            if matches!((live.to_str(), backup.to_str()), (Some(live), Some(backup)) if same(live, backup))
            {
                return Err(StoreError::Backend(format!(
                    "{} is the live store's database",
                    backup.display()
                )));
            }
            restore::restore(&self.descriptor, &live, backup)
        }

        /// Give up a repair of this store that was cut and can't be finished.
        ///
        /// An open for writing finishes such a repair. When it can't, for example
        /// because the disk fails each time, it ends with an error that names this
        /// function, and so does every later one. This removes the repair's folder
        /// (`store.db.cortexkit-repair/`) with the new database in it. The database
        /// and its log stay exactly as they are, mostly the damaged ones, and so
        /// does the kept copy, if it was complete.
        ///
        /// Returns whether there was such a repair. One that has finished and only
        /// waits for its acknowledgement isn't given up, nor is one of another
        /// owner.
        ///
        /// Ends as [`StoreError::Damaged`], and changes nothing, where the next open
        /// would do harm: the database file is gone, so that an empty one would be
        /// begun, or the damaged database's log may lie beside the repaired one.
        /// [`restore_database`](Self::restore_database) is the way on then.
        pub fn give_up_cut_repair(&self) -> Result<bool, StoreError> {
            if is_memory(&self.live_path) {
                return Ok(false);
            }
            let places = Places::of(&database_file(&self.live_path)).map_err(StoreError::Io)?;
            exchange::give_up(&places, &folder::Owner::of(&self.descriptor))
                .map_err(|error| unsettled(&self.descriptor, error))
        }

        /// Open a SQLite database at `path`, a different file from the live store,
        /// for preparing a replacement while the live store is held: for example a
        /// temporary copy of a backup that a restore tool migrates and verifies
        /// before moving it into place.
        ///
        /// This is also supported for a second live database belonging to the same
        /// module and sharing the store's lock: two files open and written under one
        /// lease. To keep both open at once, call `open_scratch` before
        /// [`StoreLease::open_live`] (which consumes this guard); both stores hold
        /// the shared lease until both are dropped.
        ///
        /// The database gets the same treatment as [`open_sqlite_with`] gives a live
        /// store: busy timeout, WAL, foreign keys, owner-only file modes (and an
        /// owner-only directory when it has one of its own), and a read pool sized
        /// by `options`. Its owner is claimed or checked against this lease's
        /// descriptor, so a copy recorded for another module or namespace is refused
        /// with [`StoreError::OwnershipMismatch`] before it can be placed where this
        /// store's module would then refuse to open it.
        ///
        /// It takes no second lease: the returned store shares this one and carries
        /// its epoch, and the lease stays held until both are dropped. It opens the
        /// live store's database only for reading, to see whether it has applied
        /// removals, so nothing is claimed or written there. Like
        /// [`open_sqlite`], it raises the shared lease's epoch past the scratch
        /// database's fence epoch when that is at or above it, so fenced writes on
        /// a copy from another machine succeed. A copy whose fence epoch no real
        /// store reaches (`i64::MAX` or more, from damaged data) is refused with
        /// [`StoreError::Lease`] and leaves the lease as it was.
        ///
        /// Refused with [`StoreError::Backend`] when `path` is not valid UTF-8, is an
        /// in-memory database or a SQLite URI, or names the live store's database
        /// (the same path, or the same file reached through a symlink, or on Unix
        /// through a hard link). Drop the scratch store before moving its file into
        /// place, so that its connection closes; dropping a store attempts to
        /// checkpoint its WAL into the main file and SQLite removes the `-wal` and
        /// `-shm` when the last connection closes cleanly.
        ///
        /// Refused the same way when `path` is in the folder of a repair
        /// (`store.db.cortexkit-repair/`), and with [`StoreError::Lease`] while a
        /// repair of that database runs.
        ///
        /// Refused with [`StoreError::RemovalsHandlerRequired`] when the live store
        /// has a `removals/` directory or the copy has applied a removal: such a
        /// copy must go through [`StoreLease::open_scratch_with_removals`], which
        /// replays the live journal onto it.
        ///
        /// Refused with [`StoreError::RemovalsBehindStore`] when the live database
        /// has applied removals but its `removals/` directory is gone: the copy
        /// could bring the removed data back.
        pub fn open_scratch(
            &self,
            path: impl AsRef<Path>,
            options: SqliteOpenOptions,
        ) -> Result<SqliteStore, StoreError> {
            initialize_sqlite()?;
            let path = self.scratch_path(path.as_ref(), &options)?;
            // The live store's journal decides, as in `open_sqlite_with`: a copy
            // prepared without the handler would be placed with resurrected rows.
            removals::refuse_if_journal_dir(&self.live_path)?;
            // The directory may have been lost, which only the live database can
            // show. One that can't be read gives no warning here, since most
            // stores opened this way never had a journal.
            removals::refuse_if_live_is_ahead(&self.live_path, 0)?;
            self.open_scratch_at(path, options, AppliedRemovals::Refuse)
        }

        /// Validates a scratch path for [`StoreLease::open_scratch`] and
        /// [`StoreLease::open_scratch_with_removals`]: valid UTF-8, a file path,
        /// not the live store's database. Also checks `options`.
        fn scratch_path(
            &self,
            path: &Path,
            options: &SqliteOpenOptions,
        ) -> Result<String, StoreError> {
            let path = path.to_str().map(str::to_owned).ok_or_else(|| {
                StoreError::Backend(format!(
                    "scratch database path {} is not valid UTF-8",
                    path.display()
                ))
            })?;
            check_options(options)?;
            if is_memory_or_uri(&path) {
                return Err(StoreError::Backend(format!(
                    "scratch database {path:?} must be a file path, not an in-memory \
                     database or a SQLite URI"
                )));
            }
            if is_in_repair_folder(Path::new(&path)) {
                return Err(StoreError::Backend(format!(
                    "scratch database {path:?} is in a folder that belongs to a repair"
                )));
            }
            if names_same_file(&path, &self.live_path) {
                return Err(StoreError::Backend(format!(
                    "scratch database {path:?} is the live store's database {:?}",
                    self.live_path
                )));
            }
            Ok(path)
        }

        /// Opens a validated scratch path under this lease.
        fn open_scratch_at(
            &self,
            path: String,
            options: SqliteOpenOptions,
            applied_removals: AppliedRemovals,
        ) -> Result<SqliteStore, StoreError> {
            prepare_store_dir(&path, &parent_dir(&path))?;
            open_under_lease(
                absolute_file_path(path)?,
                &self.descriptor,
                options,
                Arc::clone(&self.lease),
                applied_removals,
                LARGEST_SCRATCH_EPOCH,
                OnLostCommits::DontLook,
            )
        }
    }

    /// Whether two SQLite paths name the same file: the same string, the same
    /// resolved location (through symlinks), or on Unix the same inode (through a
    /// hard link). A path that does not exist yet is compared by its resolved
    /// directory and file name.
    fn names_same_file(a: &str, b: &str) -> bool {
        if a == b {
            return true;
        }
        let (a, b) = (Path::new(a), Path::new(b));
        #[cfg(unix)]
        if let (Ok(a), Ok(b)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            use std::os::unix::fs::MetadataExt;
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
        fn resolve(path: &Path) -> Option<PathBuf> {
            if let Ok(resolved) = std::fs::canonicalize(path) {
                return Some(resolved);
            }
            let dir = match path.parent() {
                Some(dir) if !dir.as_os_str().is_empty() => dir,
                _ => Path::new("."),
            };
            Some(std::fs::canonicalize(dir).ok()?.join(path.file_name()?))
        }
        matches!((resolve(a), resolve(b)), (Some(a), Some(b)) if a == b)
    }

    /// Switch to WAL, retrying while another connection briefly holds a lock.
    ///
    /// Leaving rollback-journal mode needs an exclusive lock, and when another
    /// connection holds a write lock SQLite reports busy at once instead of
    /// running the busy handler, to avoid a deadlock. That happens on a fresh
    /// database when a second opener under another owner is still inside its
    /// claim transaction, about to be refused: without a retry, the opener that
    /// rightly won the claim would fail to start. Retries stop at the caller's
    /// busy timeout.
    fn enable_wal(conn: &Connection, busy_timeout: Duration) -> rusqlite::Result<()> {
        let started = Instant::now();
        loop {
            match conn.pragma_update(None, "journal_mode", "WAL") {
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if matches!(
                        error.code,
                        rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                    ) && started.elapsed() < busy_timeout =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result,
            }
        }
    }

    /// The recorded `(module_id, storage_namespace)` owner, or `None` when the
    /// database has never been claimed.
    pub(crate) fn read_owner(conn: &Connection) -> rusqlite::Result<Option<(String, String)>> {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type = 'table' AND name = 'cortexkit_owner')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        conn.query_row(
            "SELECT module_id, storage_namespace FROM cortexkit_owner WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
    }

    fn check_owner(
        (module_id, storage_namespace): (String, String),
        descriptor: &StorageDescriptor,
    ) -> Result<(), StoreError> {
        if module_id != descriptor.module_id || storage_namespace != descriptor.storage_namespace {
            return Err(StoreError::OwnershipMismatch {
                recorded_module_id: module_id,
                recorded_storage_namespace: storage_namespace,
                requested_module_id: descriptor.module_id.clone(),
                requested_storage_namespace: descriptor.storage_namespace.clone(),
            });
        }
        Ok(())
    }

    fn claim_owner(
        conn: &mut Connection,
        descriptor: &StorageDescriptor,
    ) -> Result<(), StoreError> {
        // Almost every open finds an owner already recorded. Check that with a plain
        // read first, so it never waits for the write lock. An opener under another
        // namespace holds a lease of its own and gets this far even while the owner
        // is writing; behind a busy writer it would otherwise time out as a backend
        // error instead of reporting the ownership mismatch.
        if let Some(recorded) = read_owner(conn).map_err(map_sqlite_error)? {
            return check_owner(recorded, descriptor);
        }
        // No owner yet. Serialize the first claim with every other writer open, not
        // just openers whose descriptors happen to share a lease key, and look again
        // inside the transaction, since another opener may have claimed it meanwhile.
        // IMMEDIATE takes SQLite's write lock when the transaction begins, so the
        // second look and the insert are one atomic step: of two openers under
        // different namespaces racing on an unowned database (each holding its own
        // lease), the second to get the lock sees the first one's row and is
        // refused. The single-row primary key would reject a second insert anyway.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        if let Some(recorded) = read_owner(&tx).map_err(map_sqlite_error)? {
            check_owner(recorded, descriptor)?;
            return tx.commit().map_err(map_sqlite_error);
        } else {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS cortexkit_owner (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                module_id TEXT NOT NULL,
                storage_namespace TEXT NOT NULL
             );",
            )
            .map_err(map_sqlite_error)?;
            tx.execute(
                "INSERT INTO cortexkit_owner (id, module_id, storage_namespace) VALUES (1, ?1, ?2)",
                rusqlite::params![descriptor.module_id, descriptor.storage_namespace],
            )
            .map_err(map_sqlite_error)?;
        }
        tx.commit().map_err(map_sqlite_error)?;

        // Publish a first claim in the main file when possible, since a hard-link
        // alias has a different WAL file name. A pinned read snapshot can delay
        // this checkpoint; it must not prevent the owning writer from starting.
        let checkpoint: rusqlite::Result<(i64, i64, i64)> =
            conn.query_row("PRAGMA wal_checkpoint(FULL)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            });
        match checkpoint {
            Ok((0, frames, checkpointed)) if frames == checkpointed => {}
            Ok((busy, frames, checkpointed)) => eprintln!(
                "warning: SQLite owner ({:?}, {:?}) was recorded, but its first checkpoint \
                 was busy or incomplete (busy={busy}, frames={frames}, checkpointed={checkpointed}); \
                 continuing writer open, hard-link aliases may not see ownership until the next checkpoint",
                descriptor.module_id, descriptor.storage_namespace,
            ),
            Err(error) => eprintln!(
                "warning: SQLite owner ({:?}, {:?}) was recorded, but its first checkpoint \
                 failed ({error}); continuing writer open, hard-link aliases may not see ownership \
                 until the next checkpoint",
                descriptor.module_id, descriptor.storage_namespace,
            ),
        }
        Ok(())
    }

    /// Apply un-applied migrations for one `namespace` in ascending version order,
    /// each in its own transaction together with its version record, so a migration
    /// and the record that it ran commit atomically (a crash mid-migration leaves
    /// it un-recorded and it re-runs cleanly next open).
    ///
    /// Applied migrations are keyed by `(namespace, version)`, so independent
    /// domain chains in one database never collide or re-run each other.
    ///
    /// Deliberate policy: a binary OLDER than the store it opens is not
    /// refused here — migrations at or below the recorded version are skipped
    /// and the run returns `Ok`. Refusing would turn every binary rollback
    /// into a bricked store, and rollbacks are a supported recovery path. What
    /// the run does NOT do is hide that it skipped: the returned
    /// [`MigrationOutcome`] reports the recorded version against the chain's
    /// highest, and the caller — who knows whether its migrations are
    /// additive — decides whether to serve. The supervisor-side comparison
    /// of a module's manifest-declared `store_schema_version` against the
    /// store is still consumed by nothing; this value is the module-side
    /// half of that job.
    pub(crate) fn run_migrations(
        conn: &mut Connection,
        namespace: &str,
        migrations: &[Migration],
        marks: Option<MarkedChain<'_>>,
    ) -> Result<MigrationOutcome, StoreError> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS cortexkit_schema_version (\
                 namespace TEXT NOT NULL, \
                 version INTEGER NOT NULL, \
                 applied_at_unix INTEGER NOT NULL, \
                 PRIMARY KEY (namespace, version)\
             )",
        )
        .map_err(|e| map_migration_error(e, None))?;

        let current: u32 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM cortexkit_schema_version WHERE namespace = ?1",
                rusqlite::params![namespace],
                |r| r.get(0),
            )
            .map_err(|e| map_migration_error(e, None))?;

        let mut ordered: Vec<&Migration> = migrations.iter().collect();
        ordered.sort_by_key(|m| m.version);
        let chain_max = ordered.last().map_or(0, |m| m.version);
        let mut applied = 0u32;
        if let Some(chain) = marks.filter(|_| current <= chain_max) {
            marked::write(conn, namespace, chain.needed_up_to(current))
                .map_err(|e| map_migration_error(e, None))?;
        }

        for m in ordered {
            if m.version <= current {
                continue;
            }
            let tx = conn.transaction().map_err(|e| {
                map_migration_error(
                    e,
                    Some(format_args!(
                        "namespace '{namespace}' migration {}",
                        m.version
                    )),
                )
            })?;
            tx.execute_batch(m.statements).map_err(|e| {
                map_migration_error(
                    e,
                    Some(format_args!(
                        "namespace '{namespace}' migration {}",
                        m.version
                    )),
                )
            })?;
            tx.execute(
                "INSERT INTO cortexkit_schema_version (namespace, version, applied_at_unix) \
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![namespace, m.version, now_unix()],
            )
            .and_then(|_| marked::step_applied(&tx, namespace, m.version, marks))
            .map_err(|e| {
                map_migration_error(
                    e,
                    Some(format_args!(
                        "namespace '{namespace}' migration {}",
                        m.version
                    )),
                )
            })?;
            tx.commit().map_err(|e| {
                map_migration_error(
                    e,
                    Some(format_args!(
                        "namespace '{namespace}' migration {}",
                        m.version
                    )),
                )
            })?;
            applied += 1;
        }
        Ok(MigrationOutcome {
            applied,
            recorded: current.max(chain_max),
            chain_max,
        })
    }

    fn now_unix() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    #[cfg(test)]
    mod ownership_read_tests {
        use super::*;

        #[test]
        fn readonly_handles_with_another_identity_never_claim_or_refuse_ownership() {
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
            let root = std::env::temp_dir().join(format!(
                "cortexkit-store-read-owner-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let _cleanup = Cleanup(root.clone());
            std::fs::create_dir_all(&root).unwrap();
            let path = root.join("store.db").to_string_lossy().into_owned();
            let legacy = Connection::open(&path).unwrap();
            legacy
                .execute_batch("CREATE TABLE points (value INTEGER); INSERT INTO points VALUES (9)")
                .unwrap();
            drop(legacy);

            let descriptor = StorageDescriptor {
                module_id: "owner-module".into(),
                storage_namespace: "owner-space".into(),
                isolation: Isolation::Module,
                backend: StorageBackend::Sqlite { path: path.clone() },
            };
            let mut readers = Vec::new();
            for pooled in [false, true] {
                let conn =
                    Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
                let mut reader = SqliteStore::for_test(conn, 0);
                assert_ne!(reader._lease.key(), &lease_key(&descriptor));
                if pooled {
                    reader.readers = Some(ReadPool::new(
                        path.clone(),
                        SqliteOpenOptions::default(),
                        None,
                    ));
                }
                assert_eq!(
                    reader
                        .with_read(|tx| tx.query_row(
                            "SELECT count(*) FROM sqlite_schema WHERE name = 'cortexkit_owner'",
                            [],
                            |row| row.get::<_, i64>(0)
                        ))
                        .unwrap(),
                    0
                );
                readers.push(reader);
            }
            let writer = open_sqlite(&descriptor).unwrap();
            for reader in &readers {
                assert_eq!(
                    reader
                        .with_read(|tx| tx
                            .query_row("SELECT value FROM points", [], |row| row.get::<_, i64>(0)))
                        .unwrap(),
                    9
                );
                assert_eq!(
                    reader
                        .with_read(|tx| tx.query_row(
                            "SELECT module_id, storage_namespace FROM cortexkit_owner WHERE id = 1",
                            [],
                            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        ))
                        .unwrap(),
                    (
                        descriptor.module_id.clone(),
                        descriptor.storage_namespace.clone()
                    )
                );
            }
            drop(writer);
            drop(readers);
        }
    }

    /// A `store.db` that arrives without the lease files it was written under,
    /// on another machine or after the lease files were lost, must open and take
    /// fenced writes at once, not after as many restarts as its stored fence
    /// epoch. The persisted lease epoch is observed by opening again or through
    /// `acquire_store_lease`, never by reading a `*.lease` file, which Windows
    /// refuses while the lease is locked.
    #[cfg(test)]
    mod fence_raise_tests {
        use super::*;

        const KV: &[Migration] = &[Migration {
            version: 1,
            statements: "CREATE TABLE kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);",
        }];

        /// A fresh, unique directory, removed when the guard drops.
        struct TempDir(PathBuf);

        impl TempDir {
            fn new(label: &str) -> Self {
                use std::sync::atomic::{AtomicU64, Ordering};
                static NEXT: AtomicU64 = AtomicU64::new(0);
                let dir = std::env::temp_dir().join(format!(
                    "cortexkit-store-fence-{label}-{}-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                std::fs::create_dir_all(&dir).unwrap();
                Self(dir)
            }

            fn db(&self, name: &str) -> PathBuf {
                self.0.join(name)
            }
        }

        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn descriptor(db: &Path) -> StorageDescriptor {
            StorageDescriptor {
                module_id: "fence-module".into(),
                storage_namespace: "main".into(),
                isolation: Isolation::Module,
                backend: StorageBackend::Sqlite {
                    path: db.to_string_lossy().into_owned(),
                },
            }
        }

        fn fenced_put(store: &SqliteStore, key: &str) -> Result<(), StoreError> {
            store.with_conn_fenced(|tx| {
                tx.execute(
                    "INSERT INTO kv (k, v) VALUES (?1, 'v') \
                     ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                    [key],
                )
                .map(|_| ())
            })
        }

        /// The fence epoch stored in a closed database file.
        fn stored_fence(db: &Path) -> u64 {
            read_fence_epoch(&Connection::open(db).unwrap()).unwrap()
        }

        fn lease_files(dir: &Path) -> Vec<PathBuf> {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "lease"))
                .collect()
        }

        /// Write a store the normal way, opening it `opens` times with a fenced
        /// write each time, so its stored fence epoch ends at `opens`. Returns
        /// the closed database's path.
        fn store_fenced_at(dir: &TempDir, opens: u64) -> PathBuf {
            let db = dir.db("store.db");
            for open in 1..=opens {
                let store = open_sqlite(&descriptor(&db)).unwrap();
                assert_eq!(store.epoch(), open);
                store.migrate("kv", KV).unwrap();
                fenced_put(&store, "old").unwrap();
            }
            assert_eq!(stored_fence(&db), opens);
            db
        }

        /// Copy only the database file into a fresh directory with no lease
        /// files, as a backup restored onto another machine arrives.
        fn copy_without_leases(from: &Path, to: &TempDir, name: &str) -> PathBuf {
            let copy = to.db(name);
            std::fs::copy(from, &copy).unwrap();
            assert!(lease_files(&to.0).is_empty());
            copy
        }

        /// The promise: a copy carrying fence epoch 3 opens at epoch 4, takes
        /// fenced writes, and the raised epoch is persisted, so the next
        /// acquisition is at 5. Without the raise, the first fenced write is
        /// refused with `Fenced { holder_epoch: 1, db_epoch: 3 }`.
        #[test]
        fn a_store_copied_without_its_lease_files_opens_and_writes() {
            let old = TempDir::new("old-machine");
            let original = store_fenced_at(&old, 3);
            let new = TempDir::new("new-machine");
            let copy = copy_without_leases(&original, &new, "store.db");

            let store = open_sqlite(&descriptor(&copy)).unwrap();
            match fenced_put(&store, "new") {
                Ok(()) => {}
                Err(error) => panic!("a fenced write on the copy was refused: {error:?}"),
            }
            assert_eq!(store.epoch(), 4, "one above the copy's fence epoch");
            drop(store);
            assert_eq!(stored_fence(&copy), 4);

            // Reopening alone cannot prove persistence: it would raise again
            // from the stored fence epoch. Taking the lease without opening the
            // database shows what the lease file holds.
            let next = acquire_store_lease(&descriptor(&copy)).unwrap();
            assert_eq!(next.epoch(), 5, "the raised epoch was persisted");
            drop(next);
            let reopened = open_sqlite(&descriptor(&copy)).unwrap();
            assert_eq!(reopened.epoch(), 6);
            fenced_put(&reopened, "again").unwrap();
        }

        /// Raising does not weaken the fence: once the raised store has
        /// written, a writer still holding the old machine's last epoch, or the
        /// epoch the fresh lease started at, is refused.
        #[test]
        fn after_a_raise_an_older_writer_is_still_fenced() {
            let old = TempDir::new("old-writer");
            let original = store_fenced_at(&old, 3);
            let new = TempDir::new("raised");
            let copy = copy_without_leases(&original, &new, "store.db");

            let store = open_sqlite(&descriptor(&copy)).unwrap();
            assert_eq!(store.epoch(), 4);
            fenced_put(&store, "new").unwrap();

            for stale_epoch in [3, 1] {
                let stale = SqliteStore::for_test(Connection::open(&copy).unwrap(), stale_epoch);
                match fenced_put(&stale, "new") {
                    Err(StoreError::Fenced {
                        holder_epoch,
                        db_epoch,
                    }) => assert_eq!((holder_epoch, db_epoch), (stale_epoch, 4)),
                    other => {
                        panic!("a writer at epoch {stale_epoch} must be fenced, got {other:?}")
                    }
                }
            }
        }

        /// A scratch store shares its `StoreLease`'s lease, so a scratch copy
        /// carrying a higher fence epoch raises that shared lease: the scratch
        /// takes fenced writes, the guard reports the raised epoch, and the
        /// module's next open of the live store continues above it.
        #[test]
        fn a_scratch_copy_with_a_higher_fence_epoch_takes_fenced_writes() {
            let old = TempDir::new("scratch-source");
            let original = store_fenced_at(&old, 3);
            let new = TempDir::new("scratch");
            let live = descriptor(&new.db("store.db"));
            let copy = copy_without_leases(&original, &new, "restore.db");

            let lease = acquire_store_lease(&live).unwrap();
            assert_eq!(lease.epoch(), 1);
            let scratch = lease
                .open_scratch(&copy, SqliteOpenOptions::default())
                .unwrap();
            assert_eq!(scratch.epoch(), 4);
            assert_eq!(lease.epoch(), 4, "the shared lease was raised");
            match fenced_put(&scratch, "restored") {
                Ok(()) => {}
                Err(error) => panic!("a fenced write on the scratch copy was refused: {error}"),
            }
            drop(scratch);
            drop(lease);
            assert_eq!(stored_fence(&copy), 4);

            let next = acquire_store_lease(&live).unwrap();
            assert_eq!(next.epoch(), 5, "the raise was persisted");
            drop(next);
            let reopened = open_sqlite(&live).unwrap();
            assert_eq!(reopened.epoch(), 6);
        }

        /// Same machine, lease files lost: the reopened store takes fenced
        /// writes, and the raise is persisted by the open itself. Persistence is
        /// checked through `acquire_store_lease` after the store closes, which
        /// bumps the lease file's epoch without opening the database.
        #[test]
        fn a_store_whose_lease_files_were_deleted_reopens_and_writes() {
            let dir = TempDir::new("lost-lease");
            let db = store_fenced_at(&dir, 3);
            let leases = lease_files(&dir.0);
            assert!(!leases.is_empty());
            for lease in leases {
                std::fs::remove_file(lease).unwrap();
            }

            let store = open_sqlite(&descriptor(&db)).unwrap();
            assert_eq!(store.epoch(), 4);
            match fenced_put(&store, "after-loss") {
                Ok(()) => {}
                Err(error) => panic!("a fenced write after losing the lease was refused: {error}"),
            }
            drop(store);

            let next = acquire_store_lease(&descriptor(&db)).unwrap();
            assert_eq!(next.epoch(), 5, "the open persisted its raised epoch");
            drop(next);
            let reopened = open_sqlite(&descriptor(&db)).unwrap();
            assert!(reopened.epoch() > 5);
            fenced_put(&reopened, "again").unwrap();
        }

        /// No epoch is above the largest one, so a database that carries it is
        /// refused, and the refusal does not use up the lease's own epochs.
        #[test]
        fn a_database_at_the_largest_fence_epoch_is_refused() {
            let dir = TempDir::new("largest");
            let db = store_fenced_at(&dir, 1);
            Connection::open(&db)
                .unwrap()
                .execute("UPDATE cortexkit_fence SET epoch = ?1", [u64::MAX as i64])
                .unwrap();
            assert_eq!(stored_fence(&db), u64::MAX);

            match open_sqlite(&descriptor(&db)) {
                Err(StoreError::Lease(LeaseError::Io(error))) => {
                    let message = error.to_string();
                    assert!(message.contains("the largest there is"), "{message}");
                }
                Err(other) => panic!("expected a lease error, got {other}"),
                Ok(store) => panic!("epoch {} was handed out twice", store.epoch()),
            }
            let next = acquire_store_lease(&descriptor(&db)).unwrap();
            assert_eq!(next.epoch(), 3);
        }

        /// A lease implementation that cannot raise its epoch makes the open
        /// fail with a clear error instead of returning a store whose fenced
        /// writes would all be refused. The same lease opens a database that
        /// needs no raise.
        #[test]
        fn a_lease_that_cannot_raise_refuses_the_open() {
            #[derive(Debug)]
            struct FixedLease(LeaseKey);
            impl LeaseHandle for FixedLease {
                fn epoch(&self) -> u64 {
                    1
                }
                fn key(&self) -> &LeaseKey {
                    &self.0
                }
            }
            let fixed = || -> Arc<dyn LeaseHandle> {
                Arc::new(FixedLease(LeaseKey::new("fence-module", "sqlite", "main")))
            };

            let old = TempDir::new("fixed-source");
            let original = store_fenced_at(&old, 3);
            let new = TempDir::new("fixed");
            let copy = copy_without_leases(&original, &new, "store.db");
            let path = copy.to_string_lossy().into_owned();
            match open_under_lease(
                path,
                &descriptor(&copy),
                SqliteOpenOptions::default(),
                fixed(),
                AppliedRemovals::Refuse,
                u64::MAX,
                OnLostCommits::DontLook,
            ) {
                Err(StoreError::Lease(LeaseError::Io(error))) => {
                    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
                    let message = error.to_string();
                    assert!(message.contains("fence epoch 3"), "{message}");
                }
                Err(other) => panic!("expected an unsupported lease error, got {other}"),
                Ok(_) => panic!("a lease that cannot raise must refuse the open"),
            }

            let fresh = new.db("fresh.db");
            let store = open_under_lease(
                fresh.to_string_lossy().into_owned(),
                &descriptor(&fresh),
                SqliteOpenOptions::default(),
                fixed(),
                AppliedRemovals::Refuse,
                u64::MAX,
                OnLostCommits::DontLook,
            )
            .unwrap();
            assert_eq!(store.epoch(), 1);
        }
    }
}

#[cfg(feature = "sqlite")]
pub use damage::kept::{
    acknowledge_lost_commits, delete_damaged_copy, delete_expired_damaged_copies,
    kept_damaged_copies, KeptCopy, KeptKind, LostCommits,
};
#[cfg(feature = "sqlite")]
pub use sqlite_backend::{
    acquire_store_lease, open_sqlite, open_sqlite_with, open_sqlite_with_removals,
    prepare_sqlite_connection, read_schema_versions, sqlite_error_cause, sqlite_error_is_damaged,
    sqlite_error_is_storage_full, DriveCacheFlush, HarmlessStep, MarkedChain, MarkedOutcome,
    Removal, RemovalJournal, RemovalRecord, RemovalsHandler, SqliteOpenOptions, SqliteOpener,
    SqliteStore, StoreLease,
};

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[test]
    fn store_uses_sqlite_with_the_wal_reset_fix() {
        let (root, descriptor) = tmp();
        let store = open_sqlite(&descriptor).expect("open store");
        let version: String = store
            .with_conn(|conn| conn.query_row("SELECT sqlite_version()", [], |row| row.get(0)))
            .expect("query the store's SQLite version");
        drop(store);
        let _ = std::fs::remove_dir_all(&root);

        let parts = version
            .split('.')
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()
            .expect("numeric SQLite version components");
        assert!(
            parts.as_slice() >= &[3, 51, 3],
            "SQLite {version} predates the WAL-reset fix in 3.51.3"
        );
    }

    /// The database file AND its WAL sibling are owner-only on disk after
    /// `open_sqlite`, including a database that already exists permissively.
    ///
    /// Two properties, asserted separately because they fail independently.
    /// SQLite sets no mode, so without this the shipped default is `0644`.
    /// And the WAL is the half that gets missed: recently committed rows live
    /// there until a checkpoint, so protecting only the database leaves the
    /// NEWEST data readable while the database file itself looks correct.
    ///
    /// Asserts the mode ON DISK rather than that `open_sqlite` returned Ok — a
    /// hardening step that silently did nothing would still return Ok.
    ///
    /// The scenario is REOPENING an already-deployed store, which is the only
    /// shape in which the WAL assertion means anything. A first open cannot
    /// exercise it: SQLite creates a fresh WAL inheriting the database's mode,
    /// so by then the database is already `0600` and the WAL follows for free.
    /// A permissive WAL only exists because a PREVIOUS process wrote one under
    /// the old umask — exactly the state every deployed machine is in.
    ///
    /// Mutation-proved, both suffixes independently: dropping `""` fails the
    /// database assertion, dropping `"-wal"` fails the WAL assertion, and
    /// neither is carried by the other. An earlier version of this test used a
    /// first open and the `"-wal"` mutation SURVIVED it — the assertion was
    /// there, it just could not fail.
    #[cfg(unix)]
    #[test]
    fn reopening_a_permissive_store_protects_the_database_and_its_wal() {
        use std::os::unix::fs::PermissionsExt;

        let (root, descriptor) = tmp();
        let StorageBackend::Sqlite { path } = &descriptor.backend else {
            panic!("sqlite descriptor");
        };
        let path = std::path::PathBuf::from(path);
        let wal = std::path::PathBuf::from(format!("{}-wal", path.display()));

        // First open: create a real database, then close it.
        {
            let store = open_sqlite(&descriptor).expect("first open");
            store
                .migrate(
                    "perm",
                    &[Migration {
                        version: 1,
                        statements: "CREATE TABLE t (k TEXT);",
                    }],
                )
                .expect("migrate");
        }

        // A clean close checkpoints and REMOVES the WAL, so one has to be put
        // back deliberately. That is not artificial: a WAL surviving on disk is
        // precisely what an unclean shutdown leaves behind, and it is the only
        // state in which a permissive WAL can be waiting at open time.
        std::fs::write(&wal, b"").expect("leave a WAL behind");

        // Reproduce the deployed state: both files permissive, as every store
        // created before this hardening actually is on disk.
        for file in [&path, &wal] {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644))
                .expect("set permissive mode");
        }

        let store = open_sqlite(&descriptor).expect("reopen");

        let mode = |p: &std::path::Path| {
            std::fs::metadata(p)
                .unwrap_or_else(|error| panic!("stat {}: {error}", p.display()))
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(
            mode(&path),
            0o600,
            "the database stayed group/world readable on reopen"
        );
        assert_eq!(
            mode(&wal),
            0o600,
            "the WAL stayed group/world readable while the database looked correct"
        );

        drop(store);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    fn dir_mode(dir: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::symlink_metadata(dir)
            .unwrap_or_else(|error| panic!("stat {}: {error}", dir.display()))
            .permissions()
            .mode()
            & 0o777
    }

    #[cfg(unix)]
    fn descriptor_at(db: &std::path::Path) -> StorageDescriptor {
        StorageDescriptor {
            module_id: "test-module".into(),
            storage_namespace: "main".into(),
            isolation: Isolation::Module,
            backend: StorageBackend::Sqlite {
                path: db.to_string_lossy().into_owned(),
            },
        }
    }

    /// Every directory the first open creates is owner-only, not only the
    /// store's own: a missing `data/module` pair made by `create_dir_all` would
    /// leave `data` at 0755.
    #[cfg(unix)]
    #[test]
    fn a_fresh_store_creates_its_directories_owner_only() {
        let (root, _) = tmp();
        let module_dir = root.join("data").join("module");
        let store = open_sqlite(&descriptor_at(&module_dir.join("store.db"))).expect("open");
        assert_eq!(
            dir_mode(&root.join("data")),
            0o700,
            "a created parent was left group/world accessible"
        );
        assert_eq!(
            dir_mode(&module_dir),
            0o700,
            "the store directory was created group/world accessible"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn opening_store_respects_an_explicit_deny_on_creating_files() {
        use std::{io::ErrorKind, process::Command};

        let (root, descriptor) = tmp();
        cortexkit_lease::create_private_dir(&root).expect("create the fixture directory");
        let output = Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .expect("read the current account SID");
        assert!(output.status.success(), "whoami: {output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        let (_, sid) = text.trim().rsplit_once(',').expect("account and SID");
        let sid = sid.trim_matches('"');
        assert!(sid.starts_with("S-1-"), "expected a SID: {text}");
        // A numeric SID avoids localized account names. WD is Write Data on
        // files, but Create Files (FILE_ADD_FILE) on the directory itself.
        let output = Command::new("icacls")
            .arg(&root)
            .args(["/deny", &format!("*{sid}:(WD)")])
            .output()
            .expect("deny creating files for the current account");
        assert!(output.status.success(), "icacls: {output:?}");
        let probe = root.join("probe");
        assert_eq!(
            std::fs::write(&probe, b"before").unwrap_err().kind(),
            ErrorKind::PermissionDenied,
            "the fixture must prevent creating files before opening the store"
        );

        let result = open_sqlite(&descriptor);
        let child_access = std::fs::write(&probe, b"after");
        let db_created = root.join("store.db").exists();
        let open_result = result.map(drop);
        std::fs::remove_dir_all(&root).expect("remove fixture");

        assert!(
            matches!(&open_result, Err(StoreError::Lease(cortexkit_lease::LeaseError::Io(err)))
                if err.kind() == ErrorKind::PermissionDenied),
            "store open must fail to create its lease, got {open_result:?}"
        );
        assert_eq!(
            child_access.unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert!(!db_created);
    }

    /// A store directory an older build left at 0755 is tightened on open, and
    /// the directory above it, which the store does not own, is not touched.
    #[cfg(unix)]
    #[test]
    fn reopening_tightens_the_store_directory_but_not_its_parent() {
        use std::os::unix::fs::PermissionsExt;
        let (root, _) = tmp();
        let module_dir = root.join("module");
        std::fs::create_dir_all(&module_dir).expect("mkdir");
        for dir in [&root, &module_dir] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        let store = open_sqlite(&descriptor_at(&module_dir.join("store.db"))).expect("open");
        assert_eq!(
            dir_mode(&module_dir),
            0o700,
            "an existing 0755 store directory stayed open"
        );
        assert_eq!(
            dir_mode(&root),
            0o755,
            "a directory above the store was changed"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A store directory whose mode can't be changed (here, one carrying the
    /// user-immutable flag, which refuses chmod) is reported, not treated as a
    /// failure: the files inside are owner-only regardless.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_directory_that_cannot_be_narrowed_is_not_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let (root, _) = tmp();
        let module_dir = root.join("module");
        std::fs::create_dir_all(&module_dir).expect("mkdir");
        std::fs::set_permissions(&module_dir, std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        let flag = |op: &str| {
            std::process::Command::new("chflags")
                .args([op, module_dir.to_str().expect("utf-8 path")])
                .status()
                .expect("chflags")
                .success()
        };
        assert!(flag("uchg"), "could not set the immutable flag");
        let result = cortexkit_lease::create_private_dir(&module_dir);
        let narrowed = dir_mode(&module_dir);
        assert!(flag("nouchg"), "could not clear the immutable flag");
        assert_eq!(
            narrowed, 0o755,
            "the immutable flag did not block the chmod, so this test proves nothing"
        );
        assert!(
            result.is_ok(),
            "a failed narrowing was returned as an error: {:?}",
            result.err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// An in-memory store opens: it has no directory, and the directory step
    /// must not try to inspect or change one.
    #[test]
    fn an_in_memory_store_opens() {
        for path in [":memory:", "file::memory:", "file::memory:?cache=shared"] {
            let store = open_sqlite(&StorageDescriptor {
                module_id: "test-module".into(),
                storage_namespace: "memory".into(),
                isolation: Isolation::Module,
                backend: StorageBackend::Sqlite { path: path.into() },
            })
            .expect("in-memory open");
            store
                .with_conn(|conn| {
                    conn.execute_batch("CREATE TABLE memory_values (v INTEGER); INSERT INTO memory_values VALUES (10)")
                })
                .unwrap();
            let value: i64 = store
                .with_read(|conn| {
                    assert!(!conn.is_autocommit());
                    conn.query_row("SELECT v FROM memory_values", [], |row| row.get(0))
                })
                .unwrap();
            assert_eq!(value, 10, "{path}");
            assert!(store
                .with_read(|conn| conn.execute("UPDATE memory_values SET v = 99", []))
                .is_err());
            let value: i64 = store
                .with_read(|conn| {
                    conn.query_row("SELECT v FROM memory_values", [], |row| row.get(0))
                })
                .unwrap();
            assert_eq!(value, 10);
            store
                .with_conn(|conn| conn.execute("UPDATE memory_values SET v = 20", []))
                .expect("memory read restores writable writer");
        }
    }

    /// Only a store with a directory of its own gets it narrowed; the working
    /// directory behind a bare file name, an in-memory database and a URI are
    /// never touched.
    #[test]
    fn only_a_real_store_directory_is_narrowed() {
        use sqlite_backend::owns_store_dir;
        use std::path::Path;
        let parent = |p: &str| {
            Path::new(p)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
        };
        assert!(!owns_store_dir(":memory:", &parent(":memory:")));
        assert!(!owns_store_dir("store.db", &parent("store.db")));
        assert!(!owns_store_dir("./store.db", &parent("./store.db")));
        assert!(!owns_store_dir(
            "file:/x/store.db?mode=rwc",
            &parent("file:/x/store.db?mode=rwc")
        ));
        assert!(owns_store_dir(
            "/data/module/store.db",
            &parent("/data/module/store.db")
        ));
        assert!(owns_store_dir(
            "data/module/store.db",
            &parent("data/module/store.db")
        ));
    }

    /// When the store directory is a symlink, the store still opens and the
    /// symlink's target keeps its mode: permissions are never set through a link.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_store_directory_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let (root, _) = tmp();
        let target = root.join("target");
        std::fs::create_dir_all(&target).expect("mkdir");
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let link = root.join("link");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let store =
            open_sqlite(&descriptor_at(&link.join("store.db"))).expect("open through a symlink");
        assert_eq!(dir_mode(&target), 0o755, "the symlink's target was changed");
        drop(store);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A unique temp root + a descriptor whose sqlite file lives under it. The
    /// lease is derived from the db path (its parent), so no separate lease dir.
    fn tmp() -> (std::path::PathBuf, StorageDescriptor) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        // Per-call atomic counter (not a clock) guarantees a unique dir even when
        // tests run in parallel and the clock resolution is coarse.
        let root = std::env::temp_dir().join(format!(
            "cortexkit-store-{}-{}-{}",
            std::process::id(),
            now_nanos(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let db = root.join("store.db");
        let descriptor = StorageDescriptor {
            module_id: "test-module".into(),
            storage_namespace: "main".into(),
            isolation: Isolation::Module,
            backend: StorageBackend::Sqlite {
                path: db.to_string_lossy().into_owned(),
            },
        };
        (root, descriptor)
    }

    fn now_nanos() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }

    fn insert_shutdown_rows(store: &SqliteStore, names: &[&str]) {
        store
            .with_conn(|conn| {
                conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS shutdown_rows (name TEXT PRIMARY KEY);",
                )?;
                for name in names {
                    conn.execute("INSERT INTO shutdown_rows (name) VALUES (?1)", [name])?;
                }
                Ok(())
            })
            .expect("write shutdown rows");
    }

    fn shutdown_rows(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<String>> {
        let mut statement = conn.prepare("SELECT name FROM shutdown_rows ORDER BY name")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    }

    fn assert_wal_sidecars_removed(path: &std::path::Path) {
        assert!(path.is_file(), "main database file remains at rest");
        for suffix in ["-wal", "-shm"] {
            let sidecar = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
            assert!(
                !sidecar.exists(),
                "SQLite sidecar remained after store drop: {}",
                sidecar.display()
            );
        }
    }

    fn assert_rows_in_main_file(path: &std::path::Path, expected: &[&str]) {
        let conn = rusqlite::Connection::open(path).expect("reopen main database file");
        assert_eq!(
            shutdown_rows(&conn).expect("read rows from reopened main file"),
            expected,
            "reopened main database contains every committed row"
        );
    }

    #[test]
    fn dropping_store_with_read_pool_removes_wal_and_shm() {
        let (root, descriptor) = tmp();
        let path = std::path::PathBuf::from(sqlite_path(&descriptor));
        let store = open_sqlite_with(&descriptor, SqliteOpenOptions::default()).expect("open");
        insert_shutdown_rows(&store, &["one", "two", "three"]);
        let rows = store
            .with_read(shutdown_rows)
            .expect("read all committed rows through the pool");
        assert_eq!(rows, ["one", "three", "two"]);

        drop(store);

        assert_wal_sidecars_removed(&path);
        assert_rows_in_main_file(&path, &["one", "three", "two"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dropping_store_without_read_pool_removes_wal_and_shm() {
        let (root, descriptor) = tmp();
        let path = std::path::PathBuf::from(sqlite_path(&descriptor));
        std::fs::create_dir_all(&root).expect("create database directory");
        let conn = rusqlite::Connection::open(&path).expect("open file database");
        conn.pragma_update(None, "journal_mode", "WAL")
            .expect("enable WAL");
        let store = SqliteStore::for_test(conn, 1);
        insert_shutdown_rows(&store, &["alpha", "beta"]);

        drop(store);

        assert_wal_sidecars_removed(&path);
        assert_rows_in_main_file(&path, &["alpha", "beta"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restoring_closed_database_does_not_replay_later_wal_rows() {
        let (root, descriptor) = tmp();
        let path = std::path::PathBuf::from(sqlite_path(&descriptor));
        let backup = root.join("backup.db");

        {
            let store = open_sqlite(&descriptor).expect("open initial database");
            insert_shutdown_rows(&store, &["backup"]);
            assert_eq!(
                store
                    .with_read(shutdown_rows)
                    .expect("read backup rows through the pool"),
                ["backup"]
            );
        }
        assert_wal_sidecars_removed(&path);
        std::fs::copy(&path, &backup).expect("copy self-contained database backup");

        {
            let store = open_sqlite(&descriptor).expect("reopen database");
            insert_shutdown_rows(&store, &["later"]);
            assert_eq!(
                store
                    .with_read(shutdown_rows)
                    .expect("read later rows through the pool"),
                ["backup", "later"]
            );
        }
        assert_wal_sidecars_removed(&path);

        std::fs::remove_file(&path).expect("remove later database before restore");
        std::fs::rename(&backup, &path).expect("restore saved main database file");
        let store = open_sqlite(&descriptor).expect("open restored database");
        let rows = store
            .with_conn(shutdown_rows)
            .expect("read restored database rows");
        assert_eq!(rows, ["backup"]);
        drop(store);

        assert_wal_sidecars_removed(&path);
        let _ = std::fs::remove_dir_all(&root);
    }

    const M1: &[Migration] = &[Migration {
        version: 1,
        statements: "CREATE TABLE facts (id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
                     INSERT INTO facts (id, name) VALUES (1, 'seed-a'), (2, 'seed-b');",
    }];

    #[test]
    fn open_runs_migrations_and_seeds_once() {
        let (root, d) = tmp();
        {
            let store = open_sqlite(&d).expect("open");
            store.migrate("facts", M1).expect("migrate");
            let n: i64 = store
                .with_conn(|c| c.query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0)))
                .expect("count");
            assert_eq!(n, 2, "seed rows inserted");
            assert_eq!(store.epoch(), 1);
        }
        // Reopen: migration must NOT re-run (no duplicate seed rows), epoch bumps.
        {
            let store = open_sqlite(&d).expect("reopen");
            store.migrate("facts", M1).expect("migrate again");
            let n: i64 = store
                .with_conn(|c| c.query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0)))
                .expect("count");
            assert_eq!(n, 2, "seed not re-inserted on reopen (run-once)");
            assert_eq!(store.epoch(), 2, "lease epoch is monotonic across opens");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn second_live_writer_is_rejected() {
        let (root, d) = tmp();
        let _held = open_sqlite(&d).expect("first open");
        match open_sqlite(&d) {
            Err(StoreError::Lease(_)) => {}
            Err(e) => panic!("expected Lease(Held), got {e}"),
            Ok(_) => panic!("expected Lease(Held), got a second open"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn distinct_databases_do_not_falsely_contend() {
        // The footgun the first consumer hit: two DISTINCT databases must not
        // contend on one lease. Because the lease is derived from the db path, two
        // descriptors with different paths get different leases and both open while
        // live, even with the same module_id/namespace.
        let (root_a, a) = tmp();
        let (root_b, b) = tmp();
        let held_a = open_sqlite(&a).expect("open a");
        let held_b = open_sqlite(&b).expect("open b - distinct db, must not contend with a");
        drop((held_a, held_b));
        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    #[test]
    fn later_migration_applies_on_top_of_earlier() {
        let (root, d) = tmp();
        {
            let s = open_sqlite(&d).expect("v1");
            s.migrate("facts", M1).expect("v1 migrate");
        }
        const M2: &[Migration] = &[
            Migration {
                version: 1,
                statements: "CREATE TABLE facts (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
            },
            Migration {
                version: 2,
                statements: "ALTER TABLE facts ADD COLUMN weight REAL NOT NULL DEFAULT 0;",
            },
        ];
        let store = open_sqlite(&d).expect("v2");
        store.migrate("facts", M2).expect("v2 migrate");
        // The v2 column exists and v1 did not re-run (table already present).
        let ok: i64 = store
            .with_conn(|c| {
                c.query_row("SELECT COUNT(*) FROM facts WHERE weight = 0", [], |r| {
                    r.get(0)
                })
            })
            .expect("weight column queryable");
        assert_eq!(ok, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A binary whose chain is SHORTER than the store's recorded version (a
    /// rollback, or a module that reset its numbering) must not read as a
    /// no-op: the outcome says the store is ahead and by how much, and the
    /// caller decides whether it can serve. Before this value existed the two
    /// runs returned the same `Ok(())`, and a v1 store under a reset chain
    /// started a daemon that could answer nothing.
    #[test]
    fn store_ahead_of_chain_is_reported_with_a_cause() {
        let (root, d) = tmp();
        {
            let s = open_sqlite(&d).expect("newer binary");
            const NEWER: &[Migration] = &[
                Migration {
                    version: 1,
                    statements: "CREATE TABLE facts (id INTEGER PRIMARY KEY, name TEXT NOT NULL);",
                },
                Migration {
                    version: 9,
                    statements: "CREATE TABLE later (id INTEGER PRIMARY KEY);",
                },
            ];
            let outcome = s.migrate("facts", NEWER).expect("newer migrate");
            assert_eq!(outcome.applied, 2);
            assert_eq!(outcome.recorded, 9);
            assert!(!outcome.store_ahead(), "a store at its chain is not ahead");
            assert_eq!(outcome.cause(&d.module_id), None);
        }
        // The older (or reset) binary: chain max 1 against a store at 9.
        let store = open_sqlite(&d).expect("older binary");
        let outcome = store
            .migrate("facts", M1)
            .expect("older migrate is Ok by policy");
        assert_eq!(
            outcome,
            MigrationOutcome {
                applied: 0,
                recorded: 9,
                chain_max: 1
            }
        );
        assert!(
            outcome.store_ahead(),
            "the skip must be visible to the caller"
        );
        assert_eq!(
            outcome.cause(&d.module_id),
            Some(causes::database_newer(&d.module_id))
        );
        // And nothing was applied or re-applied: M1's seed rows are still exactly two.
        let n: i64 = store
            .with_conn(|c| c.query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0)))
            .expect("count");
        assert_eq!(
            n, 0,
            "the newer chain's table was created empty; the older chain seeded nothing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn independent_namespace_chains_in_one_database() {
        // A multi-domain module (one database, several domains) registers an
        // independent migration chain per domain. Each chain's history is separate:
        // adding the second domain later does not re-run or entangle the first.
        let (root, d) = tmp();
        const WORK_GRAPH: &[Migration] = &[Migration {
            version: 1,
            statements: "CREATE TABLE wg_nodes (id INTEGER PRIMARY KEY);",
        }];
        const HIRES: &[Migration] = &[Migration {
            version: 1,
            statements: "CREATE TABLE hires (id INTEGER PRIMARY KEY);",
        }];
        let store = open_sqlite(&d).expect("open");
        // Both domains use version 1, but distinct namespaces -> both run.
        store.migrate("work_graph", WORK_GRAPH).expect("work_graph");
        store.migrate("hires", HIRES).expect("hires");
        // Re-applying is a no-op per namespace; same version across namespaces did
        // not collide (both tables exist).
        store
            .migrate("work_graph", WORK_GRAPH)
            .expect("work_graph again");
        let tables: i64 = store
            .with_conn(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('wg_nodes','hires')",
                    [],
                    |r| r.get(0),
                )
            })
            .expect("count tables");
        assert_eq!(
            tables, 2,
            "both domains' tables exist; version 1 did not collide across namespaces"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unsupported_backend_is_rejected() {
        let d = StorageDescriptor {
            module_id: "m".into(),
            storage_namespace: "n".into(),
            isolation: Isolation::Module,
            backend: StorageBackend::Postgres {
                dsn: "postgres://x".into(),
                database: "y".into(),
            },
        };
        match open_sqlite(&d) {
            Err(StoreError::UnsupportedBackend(b)) => assert_eq!(b, "postgres"),
            Err(e) => panic!("expected UnsupportedBackend, got {e}"),
            Ok(_) => panic!("expected UnsupportedBackend, got an open store"),
        }
    }

    const FENCE_SCHEMA: &[Migration] = &[Migration {
        version: 1,
        statements: "CREATE TABLE kv (k TEXT PRIMARY KEY, v TEXT NOT NULL);",
    }];

    #[test]
    fn fenced_write_commits_and_persists() {
        let (root, d) = tmp();
        let store = open_sqlite(&d).expect("open");
        store.migrate("kv", FENCE_SCHEMA).expect("migrate");
        store
            .with_conn_fenced(|tx| {
                tx.execute("INSERT INTO kv (k, v) VALUES ('a', '1')", [])?;
                Ok(())
            })
            .expect("fenced write");
        let v: String = store
            .with_conn(|c| c.query_row("SELECT v FROM kv WHERE k = 'a'", [], |r| r.get(0)))
            .expect("read back");
        assert_eq!(v, "1");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fenced_write_reports_storage_full_at_commit() {
        let conn = rusqlite::Connection::open_in_memory().expect("open in-memory database");
        let store = SqliteStore::for_test(conn, 1);
        store
            .with_conn_fenced(|tx| {
                tx.execute_batch(
                    "CREATE VIRTUAL TABLE docs USING fts5(body, content='', columnsize=0)",
                )
            })
            .expect("create FTS table and initialize fence");
        store
            .with_conn(|conn| {
                let pages: u32 = conn.pragma_query_value(None, "page_count", |row| row.get(0))?;
                let limit: u32 =
                    conn.pragma_update_and_check(None, "max_page_count", pages, |row| row.get(0))?;
                assert_eq!(limit, pages, "database must not be allowed to grow");
                Ok(())
            })
            .expect("limit database to its current size");

        // A contentless FTS5 table buffers the index for this insert until COMMIT.
        let text: String = (0..4096).map(|i| format!("term{i:04} ")).collect();
        let error = store
            .with_conn_fenced(|tx| {
                tx.execute("INSERT INTO docs (rowid, body) VALUES (1, ?1)", [&text])
                    .expect("the insert itself must succeed");
                Ok(())
            })
            .expect_err("committing the index must exceed the page limit");

        let StoreError::StorageFull(message) = &error else {
            panic!("expected StorageFull, got {error:?}");
        };
        assert!(error.is_storage_full());
        assert_eq!(error.to_string(), format!("storage backend: {message}"));
    }

    #[test]
    fn fenced_write_rolls_back_on_error() {
        let (root, d) = tmp();
        let store = open_sqlite(&d).expect("open");
        store.migrate("kv", FENCE_SCHEMA).expect("migrate");
        let r: Result<(), StoreError> = store.with_conn_fenced(|tx| {
            tx.execute("INSERT INTO kv (k, v) VALUES ('a', '1')", [])?;
            // Force the closure to fail AFTER a write: the transaction must roll back.
            tx.query_row("SELECT * FROM does_not_exist", [], |_| Ok(()))?;
            Ok(())
        });
        assert!(
            matches!(r, Err(StoreError::Backend(_))),
            "closure error surfaces"
        );
        let n: i64 = store
            .with_conn(|c| c.query_row("SELECT COUNT(*) FROM kv", [], |r| r.get(0)))
            .expect("count");
        assert_eq!(n, 0, "the failed fenced write rolled back");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn superseded_writer_is_fenced_out_after_handover() {
        // The lease-handover race the credential vault must survive: an OLD store
        // instance (lower lease epoch) that still holds an open connection after a
        // NEW instance took over must NOT clobber the database. The live OS lock
        // prevents two simultaneous LEASE holders, so this models the in-memory state
        // of the race directly: two handles on one db file at epochs 2 (replacement)
        // and 1 (draining old) — exactly what the persisted epoch fence must catch
        // and the lock alone cannot.
        let (root, d) = tmp();
        let path = sqlite_path(&d);

        // First, a real open migrates the schema (epoch 1, released on drop).
        open_sqlite(&d)
            .expect("seed schema")
            .migrate("kv", FENCE_SCHEMA)
            .expect("migrate");

        let new = SqliteStore::for_test(rusqlite::Connection::open(&path).unwrap(), 2);
        new.with_conn_fenced(|tx| {
            tx.execute("INSERT INTO kv (k, v) VALUES ('owner', 'new')", [])
                .map(|_| ())
        })
        .expect("replacement claims the db at epoch 2");

        let stale = SqliteStore::for_test(rusqlite::Connection::open(&path).unwrap(), 1);
        match stale.with_conn_fenced(|tx| {
            tx.execute("UPDATE kv SET v = 'clobbered' WHERE k = 'owner'", [])
                .map(|_| ())
        }) {
            Err(StoreError::Fenced {
                holder_epoch,
                db_epoch,
            }) => {
                assert_eq!(holder_epoch, 1);
                assert_eq!(db_epoch, 2);
            }
            other => panic!("expected Fenced, got {other:?}"),
        }

        let v: String = new
            .with_conn(|c| c.query_row("SELECT v FROM kv WHERE k = 'owner'", [], |r| r.get(0)))
            .expect("read");
        assert_eq!(v, "new", "stale writer was fenced out, no clobber");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn equal_epoch_writer_is_not_fenced() {
        // A writer at the SAME epoch the db is already claimed at (its own prior
        // fenced write) is allowed — the fence rejects only a STRICTLY newer claim.
        let (root, d) = tmp();
        let path = sqlite_path(&d);
        open_sqlite(&d)
            .expect("seed")
            .migrate("kv", FENCE_SCHEMA)
            .expect("migrate");
        let s = SqliteStore::for_test(rusqlite::Connection::open(&path).unwrap(), 5);
        s.with_conn_fenced(|tx| {
            tx.execute("INSERT INTO kv (k, v) VALUES ('a', '1')", [])
                .map(|_| ())
        })
        .expect("claims at 5");
        s.with_conn_fenced(|tx| {
            tx.execute("INSERT INTO kv (k, v) VALUES ('b', '2')", [])
                .map(|_| ())
        })
        .expect("same epoch 5 still writes");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn sqlite_path(d: &StorageDescriptor) -> String {
        match &d.backend {
            StorageBackend::Sqlite { path } => path.clone(),
            _ => unreachable!(),
        }
    }
}
