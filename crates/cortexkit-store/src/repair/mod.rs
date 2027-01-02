//! Builds a new database from what can still be read of a damaged one, and says
//! what is missing.
//!
//! [`repair_sqlite`] is the whole of it. A program calls it when it knows from a
//! [`StoreError`] that its database is damaged ([`StoreError::is_damaged`]);
//! nothing in this crate calls it. Most damage is one page of one table or
//! index. What the loss of a row means, only the program knows, so it brings
//! [`RepairRules`]: what can be made again is emptied and made again, things such
//! as a chat are judged one by one by the program, and where others rely on a
//! row, one missing row ends the repair without a change.
//!
//! The README describes the steps, what a repair costs and what it can't find.

mod check;
mod compare;
mod copy;
#[cfg(feature = "test-support")]
pub mod kit;
mod leaves;
mod pages;
mod rebuild;
mod record;
mod report;
mod rules;
mod run;
mod schema;
mod steps;
mod tree;

use std::borrow::Cow;

use rusqlite::{types::Value, Connection, Transaction};

use crate::{
    damage::{exchange::Note, files, folder, Places},
    sqlite_backend::store_file,
    LeaseError, SqliteStore, StorageDescriptor, StoreError,
};

pub use crate::damage::kept::{
    acknowledge_lost_commits, delete_damaged_copy, delete_expired_damaged_copies,
    kept_damaged_copies, KeptCopy, KeptKind, LostCommits,
};
pub use rules::{check_rules, check_rules_since, RuleGaps};
pub use steps::Steps;

/// What a missing row of a table means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// Can be made again. If anything of it is missing, the whole table is
    /// emptied, because a table with holes would be taken for a complete one.
    Rebuilt,
    /// Belongs to a thing of the program (a chat, a job). The program decides
    /// about each thing in [`RepairRules::settle`]. A row that an index
    /// contradicts is among them ([`Missing::disputed`]).
    Judged,
    /// Something others rely on, for example that a job has already run. One
    /// missing row, or doubt about one, ends the repair.
    Promise,
}

/// What the loss of rows of one table means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRule {
    /// The table's name. For a virtual table such as an FTS5 search index, its
    /// own name; the tables that SQLite keeps for it need no rule.
    pub name: &'static str,
    /// What a missing row means.
    pub kind: TableKind,
}

/// What a program says about its tables.
///
/// [`check_rules`] tells a program's tests which tables have no rule yet.
pub trait RepairRules {
    /// A rule for every table of the database, except for SQLite's own and those
    /// of this crate (`cortexkit_owner`, `cortexkit_schema_version` and so on),
    /// which are promises. A table without a rule ends the repair, and so does a
    /// rule for a [`TableKind::Promise`] table that doesn't exist, unless
    /// [`steps`](Self::steps) say that the database is too old to have it, or
    /// that a later step has removed it.
    fn tables(&self) -> &[TableRule];

    /// The migrations that make the database, one entry for each namespace.
    ///
    /// Damage is often found by an update, before the program could bring the
    /// database up to date. The tables that its later steps make aren't there
    /// yet, and only the steps tell that from a loss. Without them, such a
    /// database can't be repaired as soon as one of these tables is a promise.
    /// The repaired database has the same version as the damaged one.
    ///
    /// Then [`settle`](Self::settle) can also meet an older database, without
    /// the tables and columns of later steps.
    fn steps(&self) -> &[Steps<'_>] {
        &[]
    }

    /// Whether this version of the program can use the database. Called once,
    /// when this crate's own tables are in the new database and before the
    /// program's rows are, with everything else still empty.
    ///
    /// A database that is newer than the program isn't damaged for that reason,
    /// and its rules may not be known here, so it must be refused:
    /// [`MarkedChain::check`](crate::MarkedChain::check) answers that for a
    /// program with marked migrations. By default every database is accepted,
    /// and only an unknown table stops a newer one.
    fn accept(&self, _new: &Connection) -> Result<(), RepairRefusal> {
        Ok(())
    }

    /// Removes or keeps the things that miss rows of [`TableKind::Judged`]
    /// tables. Called once, when at least one such table misses something or has
    /// rows in dispute or unconfirmed ones, inside the new database's transaction: everything readable
    /// is in it, its indexes and triggers exist, and foreign keys are enforced.
    /// `missing` holds the judged tables only.
    ///
    /// Rows of other tables can still refer to a missing row. A reference that
    /// is declared as a foreign key and leads nowhere afterwards ends the repair.
    ///
    /// It may not change a promise table, also not through a foreign key or a
    /// trigger: that ends the repair as [`refusal::PROMISE_CHANGED`]. What it
    /// leads to in an emptied table is removed again.
    ///
    /// An `Err` ends the repair without a change.
    fn settle(&self, tx: &Transaction<'_>, missing: &[Missing]) -> Result<Settled, RepairRefusal>;
}

/// Row numbers from `first` to `last`, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RowRange {
    /// `None` when no row before the damage was read, so that nothing says where
    /// the missing rows begin.
    pub first: Option<i64>,
    /// `None` when no row behind the damage was read.
    pub last: Option<i64>,
}

impl RowRange {
    /// Whether the row with this number may be missing.
    pub fn contains(&self, row: i64) -> bool {
        self.first.is_none_or(|first| first <= row) && self.last.is_none_or(|last| row <= last)
    }
}

/// A part of a `WITHOUT ROWID` table, which has a key instead of row numbers:
/// everything between two rows that could be read.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct KeyRange {
    /// The key columns of the last row before the damage.
    pub after: Option<Vec<(String, Value)>>,
    /// The key columns of the first row behind it.
    pub before: Option<Vec<(String, Value)>>,
}

/// A row that the table no longer has and that an index still knows.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct KnownRow {
    /// Its row number; `None` in a `WITHOUT ROWID` table.
    pub row_number: Option<i64>,
    /// The columns that the table's indexes hold, or all of them when the row was
    /// left out although it could be read. A value longer than 64 KiB, a text that
    /// isn't valid UTF-8 and the value of an expression are left out.
    pub columns: Vec<(String, Value)>,
}

impl KnownRow {
    /// The value of a column, if an index held it.
    pub fn column(&self, name: &str) -> Option<&Value> {
        self.columns
            .iter()
            .find(|(column, _)| column.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }
}

/// A row that the table still has and that something contradicts: an undamaged
/// index doesn't have it, or has it with other values; a page that nothing refers
/// to any more has another version of it; or it was read from a damaged page. Nothing
/// says which is right. The row stays as the table has it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DisputedRow {
    /// Its row number; `None` in a `WITHOUT ROWID` table.
    pub row_number: Option<i64>,
    /// Its columns as the table has them. A value longer than 64 KiB is left out.
    pub table: Vec<(String, Value)>,
    /// The columns that the indexes hold, as they have them. `None` when an index
    /// doesn't have the row at all, or when no index contradicts it.
    pub index: Option<Vec<(String, Value)>>,
    /// The row as a page has it that nothing refers to any more. It can be a newer
    /// version that was lost, or an older one.
    pub unreferenced: Option<Vec<(String, Value)>>,
    /// The row was read from a page that is damaged elsewhere, so a value of it can
    /// be damaged as well.
    pub on_damaged_page: bool,
}

/// What is missing of one table, and what is in dispute.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Missing {
    /// The table's name.
    pub table: String,
    /// Where rows are missing. Not every number in a range was in use, unless
    /// [`Missing::exact`] is set. Every missing row is in one of the ranges.
    pub ranges: Vec<RowRange>,
    /// The same for a `WITHOUT ROWID` table.
    pub key_ranges: Vec<KeyRange>,
    /// The missing rows that an index still knows, and rows that were left out
    /// because two of them had a value that only one may have.
    pub rows: Vec<KnownRow>,
    /// Rows that are still there although something contradicts them.
    pub disputed: Vec<DisputedRow>,
    /// How many readable rows were left out: they are on pages that nothing refers
    /// to any more, and no undamaged index over the whole table confirms that these
    /// rows belong here. They are in the kept copy, and in the ranges.
    pub left_out: u64,
    /// Rows that are back although no page led to them, with values that nothing
    /// confirms.
    pub unconfirmed: Option<Unconfirmed>,
    /// An undamaged index over the whole table says that `rows` names every
    /// missing row, nothing in the file contradicts it, and no row is
    /// [`unconfirmed`](Missing::unconfirmed). That is as good as the
    /// index is new: a row that was lost from the table and the index together, when
    /// writes of the same commit never reached the disk, isn't known to it.
    pub exact: bool,
}

/// Rows that were found on pages to which nothing leads any more, and put back
/// because an undamaged index names exactly these rows. The index confirms its own
/// columns only. In the others, a row can be older than the one that was lost: the
/// page can be a version of it from before the last change.
///
/// In a [`TableKind::Judged`] table, these rows are there, and the program decides
/// what they are worth. A [`TableKind::Rebuilt`] table with such rows is emptied, and a
/// [`TableKind::Promise`] table ends the repair. Undamaged indexes that hold all
/// columns of a table between them leave no row unconfirmed.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Unconfirmed {
    /// The columns that no undamaged index over the whole table holds.
    pub columns: Vec<String>,
    /// Where these rows are. Every row that the table has in one of these ranges is
    /// one of them.
    pub ranges: Vec<RowRange>,
    /// The same for a `WITHOUT ROWID` table.
    pub key_spans: Vec<KeySpan>,
}

/// The rows of a `WITHOUT ROWID` table from one key to another, both included.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct KeySpan {
    /// The key columns of the first row.
    pub first: Vec<(String, Value)>,
    /// The key columns of the last row.
    pub last: Vec<(String, Value)>,
}

/// What [`RepairRules::settle`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Settled {
    /// The things that were removed, by whatever name the program gives them.
    pub removed: Vec<String>,
    /// The things that miss something and were kept.
    pub kept: Vec<String>,
}

impl Settled {
    /// With the things that were removed and those that were kept.
    pub fn new(removed: Vec<String>, kept: Vec<String>) -> Self {
        Self { removed, kept }
    }
}

/// The codes of a [`RepairRefusal`] that this crate gives. The set is open: a
/// later version may add one, and a program gives its own from
/// [`RepairRules::settle`].
pub mod refusal {
    /// Another process has the store open.
    pub const FILES_IN_USE: &str = "files_in_use";
    /// Something that isn't from a repair has the name of the folder in which a
    /// repair works, or it is from a repair that another module or namespace
    /// began.
    pub const FOLDER_IN_THE_WAY: &str = "folder_in_the_way";
    /// The files changed while they were copied or repaired, so something writes
    /// to them without the store's lease.
    pub const FILES_CHANGED: &str = "files_changed";
    /// The table of tables, the first page or the format can't be read.
    pub const SCHEMA_UNREADABLE: &str = "schema_unreadable";
    /// A statement that made a table, an index, a view or a trigger can't be run
    /// again.
    pub const SCHEMA_UNUSABLE: &str = "schema_unusable";
    /// The text encoding isn't UTF-8.
    pub const UNKNOWN_ENCODING: &str = "unknown_encoding";
    /// A column is compared by a collation that isn't SQLite's own.
    pub const UNKNOWN_COLLATION: &str = "unknown_collation";
    /// A virtual table of a module whose tables this crate doesn't know.
    pub const UNKNOWN_MODULE: &str = "unknown_module";
    /// A table without a rule.
    pub const UNKNOWN_TABLE: &str = "unknown_table";
    /// A promise table that doesn't exist.
    pub const MISSING_TABLE: &str = "missing_table";
    /// The database file is missing or empty, and its write-ahead log or the note
    /// of a repair that was cut is still there. The detail names the files. SQLite
    /// would begin an empty database, so nothing has opened it.
    pub const DATABASE_MISSING: &str = "database_missing";
    /// On Windows: the path of the database is a link. The new database would
    /// replace the link.
    pub const REACHED_BY_LINK: &str = "reached_by_link";
    /// The database belongs to another module or namespace.
    pub const FOREIGN_DATABASE: &str = "foreign_database";
    /// A promise table misses a row.
    pub const PROMISE_MISSING: &str = "promise_missing";
    /// Nothing proves that a promise table is complete and right.
    pub const PROMISE_IN_DOUBT: &str = "promise_in_doubt";
    /// What the program did about the judged tables has changed a promise table,
    /// for example through a foreign key or a trigger.
    pub const PROMISE_CHANGED: &str = "promise_changed";
    /// The write-ahead log lost commits or may have lost some, and any of them can
    /// be a promise. See [`RepairRefusal::lost_commits`](super::RepairRefusal::lost_commits).
    pub const COMMITS_LOST: &str = "commits_lost";
    /// The database has a rollback journal that hasn't been played back.
    pub const UNFINISHED_TRANSACTION: &str = "unfinished_transaction";
    /// SQLite reports damage of a judged table that can't be tied to rows.
    pub const TABLE_IN_DOUBT: &str = "table_in_doubt";
    /// More rows are missing than can be listed.
    pub const TOO_MUCH_MISSING: &str = "too_much_missing";
    /// A foreign key of the new database leads nowhere.
    pub const FOREIGN_KEY_BROKEN: &str = "foreign_key_broken";
    /// SQLite's check of the new database found something.
    pub const CHECK_FAILED: &str = "check_failed";
}

/// Why a database can't be repaired. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RepairRefusal {
    /// A machine code: one of [`refusal`], or a program's own.
    pub code: Cow<'static, str>,
    /// The table, if it is about one.
    pub table: Option<String>,
    /// Technical detail in English, for a log.
    pub detail: String,
    /// With [`refusal::COMMITS_LOST`]: what is known about the lost commits. Once
    /// the person wants to go on without them, [`acknowledge_lost_commits`] with
    /// its name, and the repair no longer ends for this reason. `None` when the
    /// disk can't read the log, which nobody can decide away.
    pub lost_commits: Option<Box<LostCommits>>,
}

impl RepairRefusal {
    /// A refusal, for example from [`RepairRules::settle`].
    pub fn new(
        code: impl Into<Cow<'static, str>>,
        table: Option<&str>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            table: table.map(str::to_owned),
            detail: detail.into(),
            lost_commits: None,
        }
    }
}

impl std::fmt::Display for RepairRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.table {
            Some(table) => write!(f, "{} ({table}): {}", self.code, self.detail),
            None => write!(f, "{}: {}", self.code, self.detail),
        }
    }
}

impl std::error::Error for RepairRefusal {}

/// Rows of one table that were found on pages to which nothing leads any more,
/// because a page above them is damaged.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PutBack {
    /// The table's name.
    pub table: String,
    /// How many rows came back.
    pub rows: u64,
}

/// A finished repair. The new database is in place.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Repaired {
    /// The damaged files, kept beside the database.
    pub kept: KeptCopy,
    /// What was missing, for every table that missed something.
    pub missing: Vec<Missing>,
    /// The [`TableKind::Rebuilt`] tables that were emptied because something of
    /// them was missing. The program fills them again.
    pub emptied: Vec<String>,
    /// FTS5 tables whose search index was made again from their content.
    /// Nothing of them is lost for that reason.
    pub reindexed: Vec<String>,
    /// AUTOINCREMENT tables whose counter was lost or out of date. Each continues
    /// one million after the largest number that is known. When more rows than
    /// that were made and deleted since, a number can come back for another row.
    pub renumbered: Vec<String>,
    /// Rows that were put back although no page led to them. An undamaged index
    /// names each of them with the values that it holds, and nothing else could hold
    /// them. Values that no index holds can be old: [`Missing::unconfirmed`] names
    /// these rows.
    pub put_back: Vec<PutBack>,
    /// What [`RepairRules::settle`] did; `None` when no judged table missed
    /// anything.
    pub settled: Option<Settled>,
}

/// How a repair ended.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RepairEnd {
    /// The database is healthy; nothing was done. This says that its structure is
    /// sound, not that it has the tables that the rules name.
    NotDamaged,
    /// The database was damaged and is replaced. Every later repair returns the
    /// same report and does nothing until the program has called
    /// [`acknowledge_repair`].
    Repaired(Repaired),
    /// The damaged database is as it was.
    NotRepairable(RepairRefusal),
    /// The disk is too full for the copy and the new database, or was full before
    /// the repair had ended. The damaged database is as it was.
    NoSpace {
        /// What the repair needs, as an estimate: SQLite doesn't say how large
        /// a database will be, or how much its temporary files take. It can be
        /// too low.
        needed_bytes: u64,
        /// What the disk has.
        free_bytes: u64,
    },
}

/// What a repair is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepairPhase {
    /// Copies the damaged files.
    Copying,
    /// Looks for the damage.
    Checking,
    /// Reads the rows into the new database.
    Reading,
    /// Makes the indexes and compares them with the damaged database's.
    Indexing,
    /// Makes search indexes, views and triggers, and lets the program decide
    /// about what misses something.
    Settling,
    /// Checks the new database as a whole.
    Verifying,
    /// Puts the new database in place.
    Exchanging,
}

/// Where a repair is, for a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RepairStep {
    /// What it is doing.
    pub phase: RepairPhase,
    /// Bytes done, except for table counts in the per-table `Checking` pass
    /// and completed work items in `Settling`.
    pub done_bytes: u64,
    /// Total in the same units as `done_bytes`; 0 when unknown or unnecessary.
    /// The tree survey in `Checking` counts claimed page bytes against the
    /// database size. `Settling` counts table judgments, virtual tables,
    /// promise checks before and after the part's decisions, and milestones
    /// around those decisions and finalizing the database.
    pub total_bytes: u64,
}

/// Build a new database from everything that can still be read of a damaged one
/// and put it in its place.
///
/// The damaged files are copied first and only their copy is read; the copy is
/// kept ([`kept_damaged_copies`]). They stay as they are until the new database
/// is complete and checked, so every end but [`RepairEnd::Repaired`] leaves
/// everything as it was. When the process ends in between, the next open of the
/// store finishes the exchange or removes what is left of the repair.
///
/// A finished repair is told until the program acknowledges it
/// ([`acknowledge_repair`]): by this function, which then does nothing else, and
/// by [`SqliteStore::finished_repair`]. So a program hears what it has to make
/// again also when it was killed in the middle.
///
/// Takes the store's lease for the whole time, so the program must not have the
/// store open. It must have closed every other connection to the database, too:
/// while there is one, also a reader or one of another program, the repair ends
/// as [`refusal::FILES_IN_USE`]. `progress` is called at the beginning of each
/// phase and at most a few times a second during file copying, the tree survey,
/// and row copying. During `Settling` it also reports immediately before and
/// after the part's decision. A check by SQLite or the making of one index is a
/// single statement, which says nothing until it ends.
///
/// An `Err` is a failure of the disk or of the call itself, for example a
/// descriptor of a database in memory. The damaged database is as it was then,
/// too, with one exception: the new database has taken its place, and the disk
/// didn't confirm it. The `Err` says so, and the next open or repair of the store
/// goes on there and then tells the report.
pub fn repair_sqlite(
    descriptor: &StorageDescriptor,
    rules: &dyn RepairRules,
    progress: &mut dyn FnMut(RepairStep),
) -> Result<RepairEnd, StoreError> {
    run::repair(descriptor, rules, progress)
}

/// Say that the program has done what the report of a finished repair asks for:
/// it has told the person and filled the emptied tables again. `name` is the
/// name of [`Repaired::kept`]. Returns whether there was the report of this
/// repair; acknowledging it twice does no harm.
///
/// The kept copy stays. The store may be open.
pub fn acknowledge_repair(descriptor: &StorageDescriptor, name: &str) -> Result<bool, StoreError> {
    let Some(path) = store_file(descriptor)? else {
        return Ok(false);
    };
    let places = Places::of(&path).map_err(StoreError::Io)?;
    let is_this = || -> std::io::Result<bool> {
        Ok(
            folder::marked(&places)? == Some(folder::Owner::of(descriptor))
                && match Note::read(&places.finished_note())? {
                    Some(note) => note.kept == name,
                    // Nothing says any more which repair it was, except the report.
                    None => {
                        files::exists(&places.finished_note())?
                            && report::read(&places.report())?.kept.name == name
                    }
                },
        )
    };
    if !is_this().map_err(StoreError::Io)? {
        return Ok(false);
    }
    let lock = folder::Lock::take(&places)
        .map_err(StoreError::Io)?
        .map_err(|folder::InUse| {
            StoreError::Lease(LeaseError::Held {
                key: crate::lease_key(descriptor),
            })
        })?;
    let is_this = is_this().map_err(StoreError::Io)?;
    if is_this {
        folder::remove_notes(&places).map_err(StoreError::Io)?;
        folder::clear(&places, lock);
    }
    Ok(is_this)
}

impl SqliteStore {
    /// The report of a repair that has finished and that the program hasn't
    /// acknowledged yet ([`acknowledge_repair`]), as it was when the store was
    /// opened.
    ///
    /// Ask after every open. The process can have ended after the damaged
    /// database was replaced and before [`repair_sqlite`] could say so, and the
    /// open itself can have finished the repair. The tables in
    /// [`Repaired::emptied`] then still wait to be filled.
    ///
    /// `None` as well when a person has put another database in the place of the
    /// repaired one since, such as a backup: the report isn't about that one.
    ///
    /// An `Err` when the report can't be read. That there is one is said by the
    /// error; what is missing isn't known then, so every table that can be made
    /// again should be.
    pub fn finished_repair(&self) -> Result<Option<Repaired>, StoreError> {
        let Some(places) = &self.repaired else {
            return Ok(None);
        };
        let read = || match files::exists(&places.finished_note())? {
            true => report::read(&places.report()).map(Some),
            false => Ok(None),
        };
        read().map_err(StoreError::Io)
    }
}
