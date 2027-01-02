//! Builds the new database: rows, indexes, what is missing, what the program
//! decides about it, and the check of the whole.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};

use rusqlite::{
    config::DbConfig,
    ffi,
    types::{ToSqlOutput, Value, ValueRef},
    Connection, ErrorCode, OpenFlags, OptionalExtension,
};

use super::{
    check::Checker,
    compare,
    leaves::{self, within, KeyGap},
    pages::Pages,
    record::{self, Record},
    refusal,
    run::{Progress, Stop},
    schema::{self, quoted, Index, Module, Role, Schema, Table, Virtual},
    steps,
    tree::{row_of, Affinity, LeafRow, Orphan, OrphanRow, Shape, Step, Survey},
    DisputedRow, KeyRange, KnownRow, Missing, PutBack, RepairPhase, RepairRefusal, RepairRules,
    RowRange, Settled, TableKind, Unconfirmed,
};
use crate::damage::{
    exchange::MARK_TABLE,
    files::{Hasher, Source},
    points,
};

/// How far a lost AUTOINCREMENT counter moves behind the largest number that is
/// known. A number that somebody has seen must not come back for another row.
const COUNTER_GAP: i64 = 1_000_000;

/// What a repair knows about one table of the damaged database.
#[derive(Default)]
pub(super) struct Found {
    /// Something of the tree couldn't be read, whether or not a row is missing.
    pub(super) touched: bool,
    /// Some of that is on a leaf whose other rows could be read.
    broken_leaf: bool,
    /// How many rows came back from leaves that nothing refers to any more.
    pub(super) put_back: usize,
    /// How many rows on such leaves could be this table's and weren't put back.
    left_out: u64,
    /// Which of the rows that came back have values that no index holds.
    pub(super) unconfirmed: Unconfirmed,
    ranges: Vec<RowRange>,
    key_ranges: Vec<KeyRange>,
    /// What the tree itself doesn't have, before any index is asked.
    gaps: Vec<RowRange>,
    /// The same for a `WITHOUT ROWID` table, and as the report says it.
    key_gaps: Vec<KeyGap>,
    told_key_gaps: Vec<KeyRange>,
    /// An index names a row that is missing outside of these gaps.
    lacks_elsewhere: bool,
    /// Missing rows by their identity.
    known: BTreeMap<Vec<u8>, KnownRow>,
    /// Rows that are there and that a whole index or a newer page contradicts.
    disputed: BTreeMap<Vec<u8>, DisputedRow>,
    /// Rows that are there and were read from a damaged page.
    on_damaged_page: BTreeMap<Vec<u8>, DisputedRow>,
    /// What these three take in memory, about.
    collected: usize,
    /// What SQLite says about the table itself. A gap in the tree explains it.
    complaints: Vec<String>,
    /// Any other damage that can't be tied to rows.
    doubts: Vec<String>,
    /// Whole indexes over the whole table tell which rows there were, and nothing
    /// contradicts them.
    proven: bool,
    /// Such an index has the same rows as the table.
    agrees: bool,
    damaged_index: bool,
    /// SQLite's own check had something to say about the table or its indexes.
    complaint: bool,
    largest: Option<i64>,
}

impl Found {
    fn misses_rows(&self) -> bool {
        !(self.ranges.is_empty() && self.key_ranges.is_empty() && self.known.is_empty())
    }

    fn is_complete(&self) -> bool {
        !self.misses_rows()
            && self.disputed.is_empty()
            && self.on_damaged_page.is_empty()
            && self.unconfirmed.is_empty()
            && self.doubts.is_empty()
    }

    /// Whether the damage is such that no row can be wrong or missing: all that was
    /// lost led to leaves, these are back, and an index has the same rows with all
    /// their values.
    fn is_healed(&self) -> bool {
        self.put_back > 0 && !self.broken_leaf && self.agrees && self.unconfirmed.is_empty()
    }

    /// Whether a gap of the tree has room for the rows from `first` to `last`.
    pub(super) fn has_gap_for(&self, table: &Table, first: &LeafRow, last: &LeafRow) -> bool {
        match &table.shape {
            Shape::KeyedRows { key, .. } => {
                let (first, last): (Vec<_>, Vec<_>) =
                    (first.1.values().collect(), last.1.values().collect());
                let mut gaps = self.key_gaps.iter();
                gaps.any(|gap| gap.contains(key, &first) && gap.contains(key, &last))
            }
            _ => within(&self.gaps, first.0..last.0),
        }
    }

    /// The same for one row, by its number or its key.
    fn has_gap_at(&self, table: &Table, name: &[ValueRef<'_>]) -> bool {
        match (&table.shape, name.first()) {
            (Shape::KeyedRows { key, .. }, _) => {
                let mut gaps = self.key_gaps.iter();
                gaps.any(|gap| gap.contains(key, name))
            }
            (_, Some(ValueRef::Integer(number))) => within(&self.gaps, *number..*number),
            _ => false,
        }
    }

    pub(super) fn saw(&mut self, number: i64) {
        self.largest = Some(self.largest.map_or(number, |largest| largest.max(number)));
    }

    fn lacks_between(&mut self, before: Option<i64>, behind: Option<i64>) {
        let first = match before {
            Some(i64::MAX) => return,
            Some(before) => Some(before + 1),
            None => None,
        };
        let last = match behind {
            Some(i64::MIN) => return,
            Some(behind) => Some(behind - 1),
            None => None,
        };
        // Rows whose numbers follow each other have nothing between them.
        if matches!((first, last), (Some(first), Some(last)) if first > last) {
            return;
        }
        self.ranges.push(RowRange { first, last });
    }

    fn lacks_row(&mut self, identity: Vec<u8>, number: Option<i64>, columns: Columns) {
        if let Some(number) = number {
            self.saw(number);
        }
        self.collected += identity.len() + size_of_columns(&columns) + 64;
        let row = self.known.entry(identity).or_insert_with(|| KnownRow {
            row_number: number,
            columns: Vec::new(),
        });
        for (name, value) in columns {
            if row.column(&name).is_none() {
                row.columns.push((name, value));
            }
        }
    }

    /// An error when more has been collected than memory should hold.
    fn check_size(&self, table: &str) -> Result<(), RepairRefusal> {
        if self.collected > compare::MOST {
            return Err(RepairRefusal::new(
                refusal::TOO_MUCH_MISSING,
                Some(table),
                "too many rows are missing or in dispute to list them",
            ));
        }
        Ok(())
    }

    /// Weigh what the indexes said. `lacking` has the missing rows of each index,
    /// by identity, and whether the index is whole and over the whole table.
    ///
    /// A proof needs such an index and no contradiction: not with the table, not
    /// between two of these indexes, and no row that only another index knows.
    /// Otherwise one of them is wrong or out of date, and nothing says which.
    fn weigh(&mut self, lacking: &[(BTreeSet<Vec<u8>>, bool)]) {
        let mut proofs = lacking.iter().filter(|(_, proves)| *proves);
        let proof = proofs.next().map(|(rows, _)| rows);
        let Some(proof) = proof else {
            return;
        };
        self.proven = self.disputed.is_empty()
            && self.doubts.is_empty()
            && proofs.all(|(rows, _)| rows == proof)
            && lacking.iter().all(|(rows, _)| rows.is_subset(proof));
        self.agrees = self.proven && proof.is_empty();
    }

    /// Take back that an index proves which rows are missing: something shows that
    /// it is out of date.
    fn unprove(&mut self, table: &Table) {
        if std::mem::take(&mut self.proven) {
            self.agrees = false;
            self.ranges = self.gaps.clone();
            self.key_ranges = self.told_key_gaps.clone();
            self.sort_out(table);
        }
    }

    /// Bring the ranges in line with the rows that are known to be missing.
    fn sort_out(&mut self, table: &Table) {
        // A row whose key couldn't be kept isn't named by its other columns.
        let nameless = table.row_number.is_none()
            && self
                .known
                .values()
                .any(|row| table.key.iter().any(|key| row.column(key).is_none()));
        if nameless {
            self.proven = false;
        }
        if self.proven {
            self.ranges.clear();
            self.key_ranges.clear();
        } else if nameless || self.lacks_elsewhere {
            // The tree has no gap there, and an index knows of missing rows all the
            // same. There can be more of them, anywhere.
            if table.row_number.is_some() {
                self.ranges = vec![RowRange {
                    first: None,
                    last: None,
                }];
            } else {
                self.key_ranges = vec![KeyRange {
                    after: None,
                    before: None,
                }];
            }
        }
        for row in self.known.values() {
            let Some(number) = row.row_number else {
                continue;
            };
            if self.ranges.iter().any(|range| range.contains(number)) {
                continue;
            }
            match self.ranges.last_mut() {
                Some(range) if self.proven && range.last == number.checked_sub(1) => {
                    range.last = Some(number);
                }
                _ => self.ranges.push(RowRange {
                    first: Some(number),
                    last: Some(number),
                }),
            }
        }
    }

    fn doubtful_rows(&self) -> Vec<DisputedRow> {
        let mut rows = self.disputed.clone();
        for (identity, row) in &self.on_damaged_page {
            // One that was left out later is among the missing ones.
            if !self.known.contains_key(identity) {
                let row = rows.entry(identity.clone()).or_insert_with(|| row.clone());
                row.on_damaged_page = true;
            }
        }
        rows.into_values().collect()
    }

    fn report(&self, table: &str) -> Missing {
        Missing {
            table: table.to_owned(),
            ranges: self.ranges.clone(),
            key_ranges: self.key_ranges.clone(),
            rows: self.known.values().cloned().collect(),
            disputed: self.doubtful_rows(),
            left_out: self.left_out,
            unconfirmed: (!self.unconfirmed.is_empty()).then(|| self.unconfirmed.clone()),
            exact: self.proven && self.doubts.is_empty() && self.unconfirmed.is_empty(),
        }
    }
}

type Columns = Vec<(String, Value)>;

fn size_of_columns(columns: &Columns) -> usize {
    columns
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Value::Text(text) => text.len(),
                Value::Blob(blob) => blob.len(),
                _ => 0,
            };
            name.len() + value + 56
        })
        .sum()
}

/// What the new database is and lacks.
#[derive(Default)]
pub(super) struct Outcome {
    pub(super) missing: Vec<Missing>,
    pub(super) emptied: Vec<String>,
    pub(super) reindexed: Vec<String>,
    pub(super) renumbered: Vec<String>,
    pub(super) put_back: Vec<PutBack>,
    pub(super) settled: Option<Settled>,
    /// What tells the new database from every other, see [`write_mark`].
    pub(super) mark: String,
}

pub(super) struct Rebuild<'a> {
    pub(super) survey: &'a Survey,
    pub(super) schema: &'a Schema,
    pub(super) checker: &'a Checker,
    pub(super) rules: &'a dyn RepairRules,
    /// Pages that nothing refers to.
    pub(super) orphans: Vec<u32>,
    /// The damaged pages of each tree, by its root.
    pub(super) bad_pages: HashMap<u32, HashSet<u32>>,
    pub(super) path: PathBuf,
}

/// Write the identity of a row so that equal rows have equal bytes and row
/// numbers keep their order.
pub(super) fn identity_of(values: &[ValueRef<'_>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in values {
        match value {
            ValueRef::Null => bytes.push(0),
            ValueRef::Integer(number) => {
                bytes.push(1);
                bytes.extend_from_slice(&(*number as u64 ^ 1 << 63).to_be_bytes());
            }
            // A whole number names the same row either way.
            ValueRef::Real(number) if *number == (*number as i64) as f64 => {
                bytes.push(1);
                bytes.extend_from_slice(&(*number as i64 as u64 ^ 1 << 63).to_be_bytes());
            }
            ValueRef::Real(number) => {
                bytes.push(2);
                bytes.extend_from_slice(&number.to_bits().to_be_bytes());
            }
            ValueRef::Text(text) | ValueRef::Blob(text) => {
                bytes.push(if matches!(value, ValueRef::Text(_)) {
                    3
                } else {
                    4
                });
                bytes.extend_from_slice(&(text.len() as u64).to_be_bytes());
                bytes.extend_from_slice(text);
            }
        }
    }
    bytes
}

pub(super) fn bind(
    statement: &mut rusqlite::Statement<'_>,
    values: &[ValueRef<'_>],
) -> rusqlite::Result<()> {
    for (nth, value) in values.iter().enumerate() {
        statement.raw_bind_parameter(nth + 1, ToSqlOutput::Borrowed(*value))?;
    }
    Ok(())
}

/// The condition that finds a row by its row number or its key. A key can be
/// compared in another way than its column is, and then two rows of the table can
/// be equal by the column's.
fn condition(table: &Table) -> String {
    match &table.row_number {
        Some(row) => format!("{row} = ?1"),
        None => table
            .key
            .iter()
            .zip(&table.key_collations)
            .enumerate()
            .map(|(nth, (column, collation))| {
                format!(
                    "{} = ?{} COLLATE {}",
                    quoted(column),
                    nth + 1,
                    collation.name()
                )
            })
            .collect::<Vec<_>>()
            .join(" AND "),
    }
}

/// The statement that writes a row with this many stored values. Rows from before
/// a column was added have fewer. Leaving these columns out makes SQLite use their
/// default, as it does when it reads such a row.
///
/// `OR ABORT`, because a constraint of the table can say that SQLite drops one of
/// two rows without a word.
pub(super) fn insertion(table: &Table, values: usize, or: &str) -> String {
    let mut columns: Vec<String> = table.row_number.iter().cloned().collect();
    let written = table.written.iter().take(values).flatten();
    columns.extend(written.map(|column| quoted(column)));
    format!(
        "INSERT OR {or} INTO {} ({}) VALUES ({})",
        quoted(&table.name),
        columns.join(", "),
        vec!["?"; columns.len()].join(", ")
    )
}

/// The values for [`insertion`].
pub(super) fn inserted<'r>(table: &Table, number: i64, record: &'r Record) -> Vec<ValueRef<'r>> {
    let number = table.row_number.as_ref().map(|_| ValueRef::Integer(number));
    let written = record
        .values()
        .zip(&table.written)
        .filter(|(_, column)| column.is_some())
        .map(|(value, _)| value);
    number.into_iter().chain(written).collect()
}

/// The values that name a row of the table: its number or its key.
pub(super) fn name_of<'r>(table: &Table, number: i64, record: &'r Record) -> Vec<ValueRef<'r>> {
    match table.row_number {
        Some(_) => vec![ValueRef::Integer(number)],
        None => record.values().take(table.key.len()).collect(),
    }
}

/// The key of a row with the names of its columns. `None` when a part is too long to
/// keep: without it, the key would name another place.
pub(super) fn key_of(table: &Table, record: &Record) -> Option<Columns> {
    columns_of(&table.shape)
        .iter()
        .zip(record.values())
        .take(table.key.len())
        .map(|(column, value)| Some((column.name.clone(), read_back(value, Some(column))?)))
        .collect()
}

pub(super) fn columns_of(shape: &Shape) -> &[super::tree::Column] {
    match shape {
        Shape::Rows(columns) | Shape::KeyedRows { columns, .. } => columns,
        Shape::Index { .. } => &[],
    }
}

/// The values that find the row which an index entry is about.
pub(super) fn row_values<'r>(
    table: &Table,
    index: &Index,
    entry: &'r Record,
) -> Option<Vec<ValueRef<'r>>> {
    if table.row_number.is_some() {
        return Some(vec![ValueRef::Integer(row_of(entry)?)]);
    }
    let values: Vec<_> = entry.values().collect();
    table
        .key
        .iter()
        .map(|key| {
            let at = index.columns.iter().position(|column| {
                column
                    .as_ref()
                    .is_some_and(|column| column.eq_ignore_ascii_case(key))
            })?;
            values.get(at).copied()
        })
        .collect()
}

/// A value as a query gives it back.
fn read_back(value: ValueRef<'_>, column: Option<&super::tree::Column>) -> Option<Value> {
    match (value, column) {
        // SQLite stores 3.0 as 3 and gives it back as 3.0.
        (ValueRef::Integer(whole), Some(column)) if column.affinity == Affinity::Real => {
            Some(Value::Real(whole as f64))
        }
        (value, _) => record::owned(value),
    }
}

/// The named columns of an index entry.
fn known_columns(table: &Table, index: &Index, entry: &Record) -> Columns {
    index
        .columns
        .iter()
        .zip(entry.values())
        .filter_map(|(name, value)| {
            let name = name.as_ref()?;
            let mut columns = columns_of(&table.shape).iter();
            let column = columns.find(|column| column.name == *name);
            Some((name.clone(), read_back(value, column)?))
        })
        .collect()
}

/// The columns of a row as the table stores them.
fn stored_columns(table: &Table, number: i64, record: &Record) -> Columns {
    columns_of(&table.shape)
        .iter()
        .zip(record.values())
        .filter_map(|(column, value)| {
            let value = match column.row_number {
                true => Value::Integer(number),
                false => read_back(value, Some(column))?,
            };
            Some((column.name.clone(), value))
        })
        .collect()
}

pub(super) fn is_constraint(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)
}

/// Whether two rows have the same value where only one may. SQLite has a code of
/// its own for the key of a table.
fn is_unique_constraint(error: &rusqlite::Error) -> bool {
    matches!(error, rusqlite::Error::SqliteFailure(error, _)
    if matches!(
        error.extended_code,
        ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY
    ))
}

impl Rebuild<'_> {
    pub(super) fn run(mut self, progress: &mut Progress<'_>) -> Result<Outcome, Stop> {
        cortexkit_lease::create_private_file(&self.path)?;
        let mut conn = self.open_new()?;
        points::passed("build: the new file is there");

        let mut found = self.ask_sqlite(progress);
        self.copy_tables(&conn, &mut found, progress)?;
        conn.execute_batch("BEGIN")?;
        let placed = leaves::put_back(&self, &conn, &mut found)?;
        conn.execute_batch("COMMIT")?;
        self.orphans.retain(|page| !placed.contains(page));
        points::passed("build: the rows are copied");
        self.make_indexes(&conn, &mut found, progress)?;
        points::passed("build: the indexes are made");

        let mut outcome = Outcome::default();
        let ordinary = self
            .schema
            .tables
            .iter()
            .filter(|table| matches!(table.role, Role::Rule(_)));
        let promises = self
            .schema
            .tables
            .iter()
            .filter(|table| self.is_promise(table));
        // Each table judgment and virtual table, two scans of each promise,
        // preparing the schema, entering and leaving the decision, and closing.
        let work = ordinary.count() + self.schema.virtuals.len() + 2 * promises.count() + 4;
        progress.start(RepairPhase::Settling, work as u64);
        self.judge(&conn, &mut found, &mut outcome, progress)?;
        for view in self.schema.views.iter().filter(|view| !view.is_table()) {
            view.create(&conn)?;
        }
        for (nth, of) in self.schema.virtuals.iter().enumerate() {
            self.make_virtual(&conn, nth, of, &mut found, &mut outcome)?;
            progress.add(1);
        }
        for view in self.schema.views.iter().filter(|view| view.is_table()) {
            view.create(&conn)?;
        }
        for trigger in &self.schema.triggers {
            trigger.create(&conn)?;
        }
        self.set_counters(&conn, &found, &mut outcome)?;
        self.copy_statistics(&conn)?;
        let header = &self.survey.pages.header;
        conn.pragma_update(None, "user_version", header.user_version)?;
        conn.pragma_update(None, "application_id", header.application_id)?;
        points::passed("build: everything readable is in it");
        progress.add(1);

        self.settle(&mut conn, &found, &mut outcome, progress)?;
        outcome.mark = write_mark(&conn)?;
        points::passed("build: the program has decided");
        conn.close().map_err(|(_, error)| Stop::from(error))?;
        progress.finish();
        Ok(outcome)
    }

    fn open_new(&self) -> Result<Connection, Stop> {
        let conn = Connection::open(&self.path)?;
        let header = &self.survey.pages.header;
        conn.pragma_update(None, "page_size", header.page_size)?;
        if header.largest_root != 0 {
            let mode = if header.incremental_vacuum { 2 } else { 1 };
            conn.pragma_update(None, "auto_vacuum", mode)?;
        }
        if let Some(most) = points::most_pages() {
            conn.pragma_update(None, "max_page_count", most)?;
        }
        // Before format 4, SQLite ignored DESC in an index. The new file must have
        // the same order as the damaged one, or no index could be compared.
        if header.schema_format < 4 {
            conn.set_db_config(DbConfig::SQLITE_DBCONFIG_LEGACY_FILE_FORMAT, true)?;
        }
        // The file counts only once it is complete and synced as a whole.
        conn.pragma_update(None, "synchronous", "OFF")?;
        // Keep more dirty pages until commit so SQLite rewrites fewer of them
        // during the rebuild. The rollback journal still protects failed SQL
        // statements, such as a unique index creation that we retry as plain.
        conn.pragma_update(None, "cache_size", -131_072)?;
        conn.pragma_update(None, "foreign_keys", false)?;
        // Every row goes in as it was. The check at the end reports what breaks
        // a constraint.
        conn.pragma_update(None, "ignore_check_constraints", true)?;
        Ok(conn)
    }

    fn ask_sqlite(&self, progress: &mut Progress<'_>) -> Vec<Found> {
        let tables = &self.schema.tables;
        progress.start(RepairPhase::Checking, tables.len() as u64);
        tables
            .iter()
            .map(|table| {
                let index_pages = table
                    .indexes
                    .iter()
                    .filter_map(|index| self.bad_pages.get(&index.root))
                    .flatten()
                    .copied()
                    .collect();
                let complaints = self.checker.table(table, &index_pages);
                let mut found = Found {
                    complaint: complaints.any,
                    complaints: complaints.own,
                    ..Found::default()
                };
                if let Role::PartOf(_) = table.role {
                    self.find_gaps(table, &mut found);
                }
                progress.add(1);
                found
            })
            .collect()
    }

    /// Where the tree of a table has gaps, without copying its rows.
    fn find_gaps(&self, table: &Table, found: &mut Found) {
        let mut parts = Found::default();
        let (mut gap, mut before) = (false, None);
        for step in self.survey.read(table.root, &table.shape) {
            match step {
                Step::Gap { .. } => gap = true,
                Step::Row { number, .. } => {
                    if std::mem::take(&mut gap) {
                        found.touched = true;
                        parts.lacks_between(before, Some(number));
                    }
                    before = Some(number);
                }
            }
        }
        if gap {
            found.touched = true;
            parts.lacks_between(before, None);
        }
        found.gaps = parts.ranges;
    }

    fn copy_tables(
        &self,
        conn: &Connection,
        found: &mut [Found],
        progress: &mut Progress<'_>,
    ) -> Result<(), Stop> {
        progress.start(RepairPhase::Reading, self.survey.pages.bytes());
        conn.execute_batch("BEGIN")?;
        let ordinary = |table: &Table| matches!(table.role, Role::Rule(_));
        for table in self.schema.tables.iter().filter(|table| ordinary(table)) {
            table.create(conn)?;
        }
        // The crate's own tables first: they tell whether the database is one
        // that this version of the program can use at all.
        for turn in [true, false] {
            for (table, found) in self.schema.tables.iter().zip(found.iter_mut()) {
                if ordinary(table) && table.is_own() == turn {
                    self.copy_rows(conn, table, found, |bytes| progress.add(bytes))?;
                }
            }
            if turn {
                self.rules.accept(conn)?;
                steps::explain(&self.schema.absent, conn, self.rules.steps())?;
            }
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    }

    /// Read a table from its first to its last page and note every gap.
    fn copy_rows(
        &self,
        conn: &Connection,
        table: &Table,
        found: &mut Found,
        mut copied: impl FnMut(u64),
    ) -> Result<(), Stop> {
        let mut statements: HashMap<usize, String> = HashMap::new();
        let keyed = table.row_number.is_none();
        let key_of = |record: &Record| key_of(table, record);
        let mut gap = false;
        let mut before: Option<(i64, Rc<Record>)> = None;
        for step in self.survey.read(table.root, &table.shape) {
            let (number, record, on_damaged_page) = match step {
                Step::Row {
                    number,
                    record,
                    on_damaged_page,
                } => (number, record, on_damaged_page),
                Step::Gap { in_leaf } => {
                    gap = true;
                    found.broken_leaf |= in_leaf;
                    continue;
                }
            };
            if std::mem::take(&mut gap) {
                found.touched = true;
                if keyed {
                    let before = before.as_ref().map(|(_, record)| record);
                    found.key_ranges.push(KeyRange {
                        after: before.and_then(|record| key_of(record)),
                        before: key_of(&record),
                    });
                    found.key_gaps.push(KeyGap {
                        after: before.cloned(),
                        before: Some(Rc::clone(&record)),
                    });
                } else {
                    let before = before.as_ref().map(|(number, _)| *number);
                    found.lacks_between(before, Some(number));
                }
            }
            if !keyed {
                found.saw(number);
            }
            let statement = statements
                .entry(record.len())
                .or_insert_with(|| insertion(table, record.len(), "ABORT"));
            let mut statement = conn.prepare_cached(statement)?;
            bind(&mut statement, &inserted(table, number, &record))?;
            match statement.raw_execute() {
                Ok(1) if on_damaged_page => {
                    let row = DisputedRow {
                        row_number: table.row_number.as_ref().map(|_| number),
                        table: stored_columns(table, number, &record),
                        index: None,
                        unreferenced: None,
                        on_damaged_page: true,
                    };
                    found.collected += size_of_columns(&row.table) + 64;
                    let identity = identity_of(&name_of(table, number, &record));
                    found.on_damaged_page.insert(identity, row);
                    found.check_size(&table.name)?;
                }
                Ok(1) => {}
                Ok(_) => found.doubts.push("a row wasn't written".into()),
                Err(error) if is_constraint(&error) => {
                    self.clash(conn, table, number, &record, found, &error)?;
                    found.check_size(&table.name)?;
                }
                Err(error) => return Err(error.into()),
            }
            copied(record.size() as u64);
            before = Some((number, record));
        }
        if gap {
            found.touched = true;
            if keyed {
                let before = before.as_ref().map(|(_, record)| record);
                found.key_ranges.push(KeyRange {
                    after: before.and_then(|record| key_of(record)),
                    before: None,
                });
                found.key_gaps.push(KeyGap {
                    after: before.cloned(),
                    before: None,
                });
            } else {
                let before = before.map(|(number, _)| number);
                found.lacks_between(before, None);
            }
        }
        found.gaps = found.ranges.clone();
        found.told_key_gaps = found.key_ranges.clone();
        Ok(())
    }

    /// A row that the table can't have beside another one: one of the two is
    /// damaged, and nothing here says which. Both are left out and named.
    fn clash(
        &self,
        conn: &Connection,
        table: &Table,
        number: i64,
        record: &Record,
        found: &mut Found,
        error: &rusqlite::Error,
    ) -> Result<(), Stop> {
        let number_of = |number: i64| table.row_number.as_ref().map(|_| number);
        found.lacks_row(
            identity_of(&name_of(table, number, record)),
            number_of(number),
            stored_columns(table, number, record),
        );
        if !is_unique_constraint(error) {
            return Ok(());
        }
        let columns = columns_of(&table.shape);
        for index in table.indexes.iter().filter(|index| index.sql.is_none()) {
            let Shape::Index { key, .. } = &index.shape else {
                continue;
            };
            let names: Option<Vec<&String>> = index.columns[..index.key_columns]
                .iter()
                .map(Option::as_ref)
                .collect();
            let Some(names) = names else {
                continue;
            };
            let values: Option<Vec<_>> = names
                .iter()
                .map(|name| {
                    let at = columns.iter().position(|column| column.name == **name)?;
                    match columns[at].row_number {
                        true => Some(ValueRef::Integer(number)),
                        false => record.value(at),
                    }
                })
                .collect();
            let Some(values) = values else {
                continue;
            };
            let conditions: Vec<_> = names
                .iter()
                .zip(key)
                .enumerate()
                .map(|(nth, (name, part))| {
                    let collation = part.collation.name();
                    format!("{} = ?{} COLLATE {collation}", quoted(name), nth + 1)
                })
                .collect();
            for other in find(conn, table, &conditions.join(" AND "), &values)? {
                delete(conn, table, &other.name())?;
                found.lacks_row(identity_of(&other.name()), other.number, other.columns);
            }
        }
        Ok(())
    }

    /// Make the indexes and compare each with the damaged database's. A row that
    /// the table has stays, whatever an index says about it; only of two rows that
    /// a unique index can't both have, neither does.
    fn make_indexes(
        &self,
        conn: &Connection,
        found: &mut [Found],
        progress: &mut Progress<'_>,
    ) -> Result<(), Stop> {
        progress.start(RepairPhase::Indexing, self.survey.pages.bytes());
        conn.execute_batch("BEGIN")?;
        let mut not_unique = HashSet::new();
        for table in &self.schema.tables {
            for index in &table.indexes {
                let Some(sql) = &index.sql else {
                    continue;
                };
                match conn.execute(sql, []) {
                    Ok(_) => {}
                    Err(error) if is_unique_constraint(&error) => {
                        let plain = sql.replacen("CREATE UNIQUE INDEX", "CREATE INDEX", 1);
                        conn.execute(&plain, [])?;
                        not_unique.insert(index.name.clone());
                    }
                    Err(error) if is_constraint(&error) => return Err(error.into()),
                    Err(error) if error.sqlite_error_code() == Some(ErrorCode::Unknown) => {
                        return Err(RepairRefusal::new(
                            refusal::SCHEMA_UNUSABLE,
                            Some(&table.name),
                            format!("the index {:?} can't be made: {error}", index.name),
                        )
                        .into());
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        conn.execute_batch("COMMIT")?;

        let new = self.survey_new(conn)?;
        // The indexes aren't measured one by one; an even share is good enough
        // for a display.
        let count: usize = self
            .schema
            .tables
            .iter()
            .map(|table| table.indexes.len())
            .sum();
        let share = self.survey.pages.bytes() / count.max(1) as u64;
        conn.execute_batch("BEGIN")?;
        for (table, found) in self.schema.tables.iter().zip(found.iter_mut()) {
            if let Role::PartOf(_) = table.role {
                continue;
            }
            let mut lacking = Vec::new();
            let mut repeated = Vec::new();
            for index in &table.indexes {
                let root = new.roots.get(&index.name).copied().unwrap_or(0);
                let difference =
                    compare::compare(&table.name, index, self.survey, &new.survey, root)?;
                progress.add(share);
                if !difference.new_is_whole {
                    return Err(unreadable("an index has a gap".into()));
                }
                found.damaged_index |= !difference.sound;
                let mut rows = BTreeSet::new();
                for entry in &difference.old {
                    let Some(row) = row_values(table, index, entry) else {
                        found.doubts.push(format!(
                            "an entry of the index {:?} leads to no row",
                            index.name
                        ));
                        continue;
                    };
                    let identity = identity_of(&row);
                    let columns = known_columns(table, index, entry);
                    match find(conn, table, &condition(table), &row)?.pop() {
                        // The table has the row, but with other values.
                        Some(there) => dispute(found, identity, there, Some(columns)),
                        None => {
                            let number = table.row_number.as_ref().and_then(|_| row_of(entry));
                            found.lacks_elsewhere |= !found.has_gap_at(table, &row);
                            found.lacks_row(identity.clone(), number, columns);
                            rows.insert(identity);
                        }
                    }
                    found.check_size(&table.name)?;
                }
                // Rows that a whole index doesn't know, or not with these values.
                for entry in &difference.new {
                    let Some(row) = row_values(table, index, entry) else {
                        continue;
                    };
                    if let Some(there) = find(conn, table, &condition(table), &row)?.pop() {
                        dispute(found, identity_of(&row), there, None);
                        found.check_size(&table.name)?;
                    }
                }
                lacking.push((rows, difference.sound && !index.partial));
                if not_unique.contains(&index.name) {
                    for entry in compare::repeated(&table.name, index, &new.survey, root)? {
                        repeated.push((index, entry));
                    }
                }
            }
            for (index, entry) in repeated {
                let Some(row) = row_values(table, index, &entry) else {
                    continue;
                };
                if let Some(there) = find(conn, table, &condition(table), &row)?.pop() {
                    delete(conn, table, &row)?;
                    let identity = identity_of(&row);
                    found.disputed.remove(&identity);
                    found.lacks_row(identity, there.number, there.columns);
                    found.check_size(&table.name)?;
                }
            }
            for index in &table.indexes {
                if let (true, Some(sql)) = (not_unique.contains(&index.name), &index.sql) {
                    conn.execute(&format!("DROP INDEX {}", quoted(&index.name)), [])?;
                    conn.execute(sql, [])?;
                }
            }
            if !found.touched {
                let complaints = std::mem::take(&mut found.complaints);
                found.doubts.extend(complaints);
            }
            found.weigh(&lacking);
            found.sort_out(table);
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    }

    fn survey_new(&self, conn: &Connection) -> Result<NewIndexes, Stop> {
        let pages = Pages::open(
            Source::open(&self.path)?,
            &crate::damage::with_suffix(&self.path, "-wal"),
            Vec::new(),
        )?
        .map_err(unreadable)?;
        let roots: HashMap<String, u32> = conn
            .prepare("SELECT name, rootpage FROM sqlite_schema WHERE type = 'index'")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut survey = Survey::new(pages);
        for table in &self.schema.tables {
            for index in &table.indexes {
                if let Some(root) = roots.get(&index.name) {
                    survey.walk(*root, &index.shape);
                }
            }
        }
        Ok(NewIndexes { survey, roots })
    }

    /// Apply the rules: end at a promise that isn't whole, empty what can be
    /// made again.
    fn judge(
        &self,
        conn: &Connection,
        found: &mut [Found],
        outcome: &mut Outcome,
        progress: &mut Progress<'_>,
    ) -> Result<(), Stop> {
        let tables = &self.schema.tables;
        for (nth, table) in tables.iter().enumerate() {
            let Role::Rule(kind) = table.role else {
                continue;
            };
            // It gets a new row in any case.
            if table.name == MARK_TABLE {
                progress.add(1);
                continue;
            }
            match kind {
                TableKind::Promise => {
                    let one = &found[nth];
                    if one.misses_rows() {
                        return Err(RepairRefusal::new(
                            refusal::PROMISE_MISSING,
                            Some(&table.name),
                            format!(
                                "ranges {:?} {:?}, {} rows known from indexes",
                                one.ranges,
                                one.key_ranges,
                                one.known.len()
                            ),
                        )
                        .into());
                    }
                    if one.touched && !one.is_healed() {
                        let detail = match one.unconfirmed.is_empty() {
                            true => {
                                "a page of it is damaged, and nothing proves that its rows are \
                                     right"
                                    .to_owned()
                            }
                            false => format!(
                                "the page that led to its rows is lost, and no undamaged index \
                                 over the whole table holds the columns {:?}",
                                one.unconfirmed.columns
                            ),
                        };
                        return Err(RepairRefusal::new(
                            refusal::PROMISE_IN_DOUBT,
                            Some(&table.name),
                            detail,
                        )
                        .into());
                    }
                    let doubt = match (one.doubts.first(), one.disputed.values().next()) {
                        (Some(doubt), _) => Some(doubt.clone()),
                        (None, Some(row)) => Some(format!(
                            "{} rows are there and an index contradicts them, such as {row:?}",
                            one.disputed.len()
                        )),
                        (None, None) => self.lost_page(conn, nth, found)?,
                    };
                    if let Some(doubt) = doubt {
                        return Err(RepairRefusal::new(
                            refusal::PROMISE_IN_DOUBT,
                            Some(&table.name),
                            doubt,
                        )
                        .into());
                    }
                }
                TableKind::Judged => {
                    if let Some(doubt) = found[nth].doubts.first() {
                        return Err(RepairRefusal::new(
                            refusal::TABLE_IN_DOUBT,
                            Some(&table.name),
                            doubt.clone(),
                        )
                        .into());
                    }
                    self.ask_orphans(conn, nth, found)?;
                    if !found[nth].is_complete() {
                        outcome.missing.push(found[nth].report(&table.name));
                    }
                }
                TableKind::Rebuilt => {
                    self.ask_orphans(conn, nth, found)?;
                    if !found[nth].is_complete() {
                        outcome.missing.push(found[nth].report(&table.name));
                        outcome.emptied.push(table.name.clone());
                        // Without triggers and foreign keys, so that nothing of
                        // another table goes with it unseen.
                        conn.execute(&format!("DELETE FROM {}", quoted(&table.name)), [])?;
                    }
                }
            }
            let rows = found[nth].put_back as u64;
            if rows > 0 && !outcome.emptied.contains(&table.name) {
                outcome.put_back.push(PutBack {
                    table: table.name.clone(),
                    rows,
                });
            }
            progress.add(1);
        }
        Ok(())
    }

    /// What the pages that nothing refers to say about a table that isn't a promise.
    /// It can miss rows anywhere, or have an old version of some.
    fn ask_orphans(&self, conn: &Connection, nth: usize, found: &mut [Found]) -> Result<(), Stop> {
        let table = &self.schema.tables[nth];
        for page in &self.orphans {
            let orphan = self.survey.orphan(*page);
            if !orphan.is_like(&table.shape) {
                continue;
            }
            let rows = match &orphan {
                Orphan::Rows(rows) | Orphan::Keys(rows) => rows.as_slice(),
                Orphan::Inner { .. } | Orphan::Other => &[],
            };
            let is_own_gap = explains(table, &found[nth], &orphan);
            let is_others = found
                .iter()
                .zip(&self.schema.tables)
                .enumerate()
                .any(|(other, (found, table))| other != nth && explains(table, found, &orphan));
            if !is_own_gap && is_others {
                continue;
            }
            if is_own_gap {
                // The gap is told already. But an index that doesn't know all of
                // these rows can be older than they are, and then it can't prove
                // which ones are missing.
                let mut left_out = 0;
                for row in rows {
                    let known = match &row.record {
                        Some(record) => {
                            let name = name_of(table, row.number, record);
                            if !find(conn, table, &condition(table), &name)?.is_empty() {
                                continue;
                            }
                            found[nth].known.contains_key(&identity_of(&name))
                        }
                        None => false,
                    };
                    left_out += 1;
                    if !known {
                        found[nth].unprove(table);
                    }
                }
                found[nth].left_out += left_out;
                // Where the table has the rows all the same, this can be a newer
                // version of them.
                if let Some(differs) = differs(conn, table, rows)? {
                    dispute_with_page(table, &mut found[nth], differs.other)?;
                }
                continue;
            }
            let could_be_its = match &orphan {
                Orphan::Inner { .. } => self.is_lost_inner(conn, table, &orphan)?,
                _ => true,
            };
            let differs = match (rows, could_be_its) {
                (_, false) => continue,
                ([], true) => Differs::has_new(),
                (rows, true) => match differs(conn, table, rows)? {
                    Some(differs) => differs,
                    None => continue,
                },
            };
            let found = &mut found[nth];
            if differs.has_new {
                found.unprove(table);
                found.proven = false;
                if table.row_number.is_some() {
                    found.ranges.push(RowRange {
                        first: None,
                        last: None,
                    });
                } else {
                    found.key_ranges.push(KeyRange {
                        after: None,
                        before: None,
                    });
                }
            }
            dispute_with_page(table, found, differs.other)?;
        }
        Ok(())
    }

    /// Whether an inner page that nothing refers to could be a lost one of this
    /// table. It holds no rows. Those below it are on other pages, which are asked
    /// about themselves as long as they can be read.
    fn is_lost_inner(
        &self,
        conn: &Connection,
        table: &Table,
        orphan: &Orphan,
    ) -> rusqlite::Result<bool> {
        match orphan {
            Orphan::Inner {
                first,
                last,
                children_speak,
            } => Ok(!children_speak && !has_number_between(conn, table, *first, *last)?),
            _ => Ok(false),
        }
    }

    /// Why an unreferenced page could be a lost page of this promise table, or
    /// `None` when none can.
    ///
    /// A tree with an old version of one of its pages (a write that never reached
    /// the disk) can look whole. The page that it no longer leads to is the only
    /// trace. That goes for the root, too: before the table grew, it was a leaf. The
    /// table can have all the numbers of the page and older values.
    ///
    /// An index that agrees with the table isn't enough against such a page. One
    /// commit changes both, and one checkpoint writes both into the database, so
    /// when the disk loses these writes, both are old. It is enough
    /// when the page has another explanation: a gap in another table, just where
    /// its rows would be.
    fn lost_page(
        &self,
        conn: &Connection,
        nth: usize,
        found: &[Found],
    ) -> Result<Option<String>, Stop> {
        let (table, own) = (&self.schema.tables[nth], &found[nth]);
        let others = || {
            self.schema
                .tables
                .iter()
                .zip(found)
                .enumerate()
                .filter(|(other, _)| *other != nth)
                .map(|(_, other)| other)
        };
        let damage_elsewhere = others().any(|(_, found)| found.touched || found.damaged_index);
        for page in &self.orphans {
            let orphan = self.survey.orphan(*page);
            let is_like = orphan.is_like(&table.shape);
            let explained =
                own.agrees && others().any(|(other, found)| explains(other, found, &orphan));
            let could_be_its = !explained
                && match &orphan {
                    Orphan::Rows(rows) | Orphan::Keys(rows) => {
                        is_like
                            && differs(conn, table, rows)?
                                .is_some_and(|differs| differs.has_new || !differs.other.is_empty())
                    }
                    Orphan::Inner { .. } => is_like && self.is_lost_inner(conn, table, &orphan)?,
                    // A part of a long value names no table. It belongs to the
                    // damage that was found, unless there is none.
                    Orphan::Other => !damage_elsewhere || own.complaint || own.touched,
                };
            if could_be_its {
                return Ok(Some(format!(
                    "nothing refers to page {page}, which may be a newer one of this table's, and \
                     no undamaged index shows that the table is complete"
                )));
            }
        }
        Ok(None)
    }

    /// Make a virtual table with the tables that hold its content.
    fn make_virtual(
        &self,
        conn: &Connection,
        nth: usize,
        of: &Virtual,
        found: &mut [Found],
        outcome: &mut Outcome,
    ) -> Result<(), Stop> {
        let parts: Vec<usize> = (0..self.schema.tables.len())
            .filter(|part| self.schema.tables[*part].role == Role::PartOf(nth))
            .collect();
        let content_name = format!("{}_content", of.name);
        let content = parts.iter().copied().find(|part| {
            of.module == Module::SearchWithContent
                && self.schema.tables[*part]
                    .name
                    .eq_ignore_ascii_case(&content_name)
        });
        let damaged = |part: usize| {
            let part = &found[part];
            part.touched || !part.complaints.is_empty() || !part.doubts.is_empty()
        };
        let parts_damaged = parts.iter().any(|part| damaged(*part));
        let stale = match &of.module {
            // An index over another table must fit what that table still has.
            Module::SearchOf(source) => self
                .schema
                .tables
                .iter()
                .position(|table| table.name.eq_ignore_ascii_case(source))
                .map_or(!outcome.missing.is_empty(), |source| {
                    !found[source].is_complete()
                }),
            _ => false,
        };
        let complaint = self.checker.lines(&of.name).into_iter().next();
        if !parts_damaged && !stale && complaint.is_none() {
            return self.copy_virtual(conn, of, &parts, found);
        }

        let search = !matches!(of.module, Module::Other(_));
        let lost = |table: &str| Missing {
            table: table.to_owned(),
            ranges: vec![RowRange {
                first: None,
                last: None,
            }],
            key_ranges: Vec::new(),
            rows: Vec::new(),
            disputed: Vec::new(),
            left_out: 0,
            unconfirmed: None,
            exact: false,
        };
        let refuse = |detail: &str| {
            Stop::from(RepairRefusal::new(
                refusal::PROMISE_MISSING,
                Some(&of.name),
                detail,
            ))
        };
        conn.execute(&of.sql, [])
            .map_err(|error| unusable(&of.name, error))?;
        if of.module == Module::SearchOnly || !search {
            // Its tables hold everything there is, in a form that only the
            // module understands.
            if of.kind == TableKind::Promise {
                return Err(refuse("a part of it is damaged"));
            }
            outcome.missing.push(lost(&of.name));
            if of.kind == TableKind::Rebuilt {
                outcome.emptied.push(of.name.clone());
            }
            return Ok(());
        }

        conn.execute_batch("BEGIN")?;
        if let Some(part) = content {
            let table = &self.schema.tables[part];
            conn.execute(&format!("DELETE FROM {}", quoted(&table.name)), [])?;
            let before = std::mem::take(&mut found[part]);
            let mut now = Found {
                complaint: before.complaint,
                ..Found::default()
            };
            self.copy_rows(conn, table, &mut now, |_| {})?;
            if !now.touched {
                now.doubts.extend(before.complaints);
                now.doubts.extend(before.doubts);
                // The index and the content contradict each other although every
                // page of both is whole. Either can be the wrong one.
                if !parts_damaged {
                    now.doubts.extend(complaint);
                }
            }
            now.sort_out(table);
            if !now.is_complete() {
                match of.kind {
                    TableKind::Promise => {
                        return Err(refuse("rows of its content are missing"));
                    }
                    TableKind::Judged => match now.doubts.first() {
                        Some(doubt) => {
                            return Err(RepairRefusal::new(
                                refusal::TABLE_IN_DOUBT,
                                Some(&of.name),
                                doubt.clone(),
                            )
                            .into())
                        }
                        None => outcome.missing.push(now.report(&of.name)),
                    },
                    TableKind::Rebuilt => {
                        outcome.missing.push(now.report(&of.name));
                        outcome.emptied.push(of.name.clone());
                        conn.execute(&format!("DELETE FROM {}", quoted(&table.name)), [])?;
                    }
                }
            }
            found[part] = now;
        }
        if let Some(settings) = self.copy_settings(conn, of, &parts, found)? {
            if of.kind == TableKind::Promise {
                return Err(refuse("its settings are damaged"));
            }
            // Its rows have names and no numbers.
            outcome.missing.push(Missing {
                ranges: Vec::new(),
                key_ranges: vec![KeyRange {
                    after: None,
                    before: None,
                }],
                ..lost(settings)
            });
        }
        conn.execute_batch("COMMIT")?;
        let name = quoted(&of.name);
        conn.execute(
            &format!("INSERT INTO {name}({name}) VALUES ('rebuild')"),
            [],
        )
        .map_err(|error| unusable(&of.name, error))?;
        if !outcome.emptied.contains(&of.name) {
            outcome.reindexed.push(of.name.clone());
        }
        Ok(())
    }

    /// Copy an undamaged virtual table as it is, without its module: nothing of
    /// it has to be understood.
    fn copy_virtual(
        &self,
        conn: &Connection,
        of: &Virtual,
        parts: &[usize],
        found: &mut [Found],
    ) -> Result<(), Stop> {
        conn.pragma_update(None, "writable_schema", true)?;
        conn.execute(
            "INSERT INTO sqlite_schema (type, name, tbl_name, rootpage, sql) \
             VALUES ('table', ?1, ?1, 0, ?2)",
            [&of.name, &of.sql],
        )?;
        // Makes SQLite read the schema again, and ends the writing to it.
        conn.pragma_update(None, "writable_schema", "RESET")?;
        conn.execute_batch("BEGIN")?;
        for part in parts {
            let table = &self.schema.tables[*part];
            table.create(conn)?;
            self.copy_rows(conn, table, &mut found[*part], |_| {})?;
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    }

    /// Keep what a program has set for an FTS5 table, such as its ranking. Returns
    /// the name of the table that holds it when that is damaged: SQLite's own
    /// settings are in it then.
    fn copy_settings(
        &self,
        conn: &Connection,
        of: &Virtual,
        parts: &[usize],
        found: &[Found],
    ) -> Result<Option<&str>, Stop> {
        let name = format!("{}_config", of.name);
        let Some(part) = parts
            .iter()
            .find(|part| self.schema.tables[**part].name.eq_ignore_ascii_case(&name))
        else {
            return Ok(None);
        };
        let table = &self.schema.tables[*part];
        if found[*part].touched {
            return Ok(Some(&table.name));
        }
        for step in self.survey.read(table.root, &table.shape) {
            let Step::Row { record, .. } = step else {
                continue;
            };
            let values: Vec<_> = record.values().take(2).collect();
            // The version is that of the format in which the new index is made.
            if values.len() != 2 || values[0] == ValueRef::Text(b"version") {
                continue;
            }
            let mut statement = conn.prepare_cached(&format!(
                "INSERT OR REPLACE INTO {} VALUES (?1, ?2)",
                quoted(&name)
            ))?;
            bind(&mut statement, &values)?;
            statement.raw_execute()?;
        }
        Ok(None)
    }

    /// Keep the counters of the AUTOINCREMENT tables, so that no number comes back
    /// for another row. One that is lost can only be guessed.
    fn set_counters(
        &self,
        conn: &Connection,
        found: &[Found],
        outcome: &mut Outcome,
    ) -> Result<(), Stop> {
        let mut known: HashMap<Vec<u8>, i64> = HashMap::new();
        // SQLite makes the table of counters with the first table that needs it.
        let mut whole = self.schema.counters.is_some();
        if let Some(counters) = &self.schema.counters {
            for step in self.survey.read(counters.root, &counters.shape) {
                let Step::Row { record, .. } = step else {
                    whole = false;
                    continue;
                };
                match (record.value(0), record.value(1)) {
                    (Some(ValueRef::Text(name)), Some(ValueRef::Integer(count))) => {
                        let known = known.entry(name.to_vec()).or_insert(count);
                        *known = count.max(*known);
                    }
                    _ => whole = false,
                }
            }
        }
        for (table, found) in self.schema.tables.iter().zip(found) {
            if !table.counts_up {
                continue;
            }
            // A range that is missing can have ended with a larger number than
            // the last row that was read.
            let largest = found
                .ranges
                .iter()
                .filter_map(|range| range.last)
                .chain(found.largest)
                .max();
            let count = match known.get(table.name.as_bytes()) {
                // One that is behind the table's own rows is out of date.
                Some(count) if largest.is_none_or(|largest| largest <= *count) => *count,
                // The table never had a row. SQLite makes a counter with the
                // first one.
                None if whole && largest.is_none() && !found.touched => continue,
                _ => {
                    if table.role == Role::Rule(TableKind::Promise) {
                        return Err(RepairRefusal::new(
                            refusal::PROMISE_IN_DOUBT,
                            Some(&table.name),
                            "its AUTOINCREMENT counter is lost, so a number could be given again",
                        )
                        .into());
                    }
                    outcome.renumbered.push(table.name.clone());
                    largest.unwrap_or(0).max(0).saturating_add(COUNTER_GAP)
                }
            };
            conn.execute("DELETE FROM sqlite_sequence WHERE name = ?1", [&table.name])?;
            conn.execute(
                "INSERT INTO sqlite_sequence (name, seq) VALUES (?1, ?2)",
                rusqlite::params![table.name, count],
            )?;
        }
        Ok(())
    }

    /// What `ANALYZE` has gathered. It only helps SQLite choose an index, so a
    /// damaged table of it stays empty without a word.
    fn copy_statistics(&self, conn: &Connection) -> Result<(), Stop> {
        if self.schema.statistics.is_empty() {
            return Ok(());
        }
        // Makes the tables, which a program can't create itself.
        conn.execute_batch("ANALYZE sqlite_schema")?;
        for name in ["sqlite_stat1", "sqlite_stat4"] {
            let Some(table) = self
                .schema
                .statistics
                .iter()
                .find(|table| table.name == name)
            else {
                conn.execute_batch(&format!("DROP TABLE IF EXISTS {name}"))?;
                continue;
            };
            conn.execute(&format!("DELETE FROM {name}"), [])?;
            let mut rows = Found::default();
            self.copy_rows(conn, table, &mut rows, |_| {})?;
            if rows.touched {
                conn.execute(&format!("DELETE FROM {name}"), [])?;
            }
        }
        Ok(())
    }

    fn settle(
        &self,
        conn: &mut Connection,
        found: &[Found],
        outcome: &mut Outcome,
        progress: &mut Progress<'_>,
    ) -> Result<(), Stop> {
        let judged = |name: &str| {
            let table = self
                .schema
                .tables
                .iter()
                .zip(found)
                .find(|(table, _)| table.name == name)
                .map(|(table, _)| table.role == Role::Rule(TableKind::Judged));
            table.unwrap_or_else(|| {
                self.schema
                    .virtuals
                    .iter()
                    .any(|of| of.name == name && of.kind == TableKind::Judged)
            })
        };
        let missing: Vec<Missing> = outcome
            .missing
            .iter()
            .filter(|missing| judged(&missing.table))
            .cloned()
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let promises = self.promises(conn, progress)?;
        // As on every connection that the program uses itself.
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "ignore_check_constraints", false)?;
        let tx = conn.transaction()?;
        progress.advance(1);
        let settled = self.rules.settle(&tx, &missing);
        progress.advance(1);
        let settled = settled?;
        // A foreign key or a trigger can have taken a promise along, and nothing
        // else would say so.
        let now = self.promises(&tx, progress)?;
        if let Some((name, _)) = promises.iter().find(|promise| !now.contains(promise)) {
            return Err(RepairRefusal::new(
                refusal::PROMISE_CHANGED,
                Some(name),
                "settling the judged tables has changed it",
            )
            .into());
        }
        tx.commit()?;
        self.empty_again(conn, outcome)?;
        outcome.settled = Some(settled);
        Ok(())
    }

    fn is_promise(&self, table: &Table) -> bool {
        match table.role {
            Role::Rule(kind) => kind == TableKind::Promise,
            Role::PartOf(of) => self.schema.virtuals[of].kind == TableKind::Promise,
        }
    }

    /// What every promise table holds, as one digest for each.
    fn promises(
        &self,
        conn: &Connection,
        progress: &mut Progress<'_>,
    ) -> rusqlite::Result<Vec<(String, String)>> {
        let digest = |table: &Table| {
            let order = match &table.row_number {
                Some(row) => row.clone(),
                None => (1..=table.key.len())
                    .map(|nth| nth.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            let mut columns: Vec<String> = table.key.iter().map(|key| quoted(key)).collect();
            columns.extend(table.row_number.iter().cloned());
            let mut statement = conn.prepare(&format!(
                "SELECT {}, * FROM {} ORDER BY {order}",
                columns.join(", "),
                quoted(&table.name)
            ))?;
            let count = statement.column_count();
            let mut digest = Hasher::default();
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                for nth in 0..count {
                    digest.add(&identity_of(&[row.get_ref(nth)?]));
                }
            }
            progress.add(1);
            Ok((table.name.clone(), digest.finish().sha256))
        };
        let tables = self.schema.tables.iter();
        tables
            .filter(|table| self.is_promise(table))
            .map(digest)
            .collect()
    }

    /// Settling can have written to a table that was emptied, mostly through a
    /// trigger. A few rows in it would be taken for all of them.
    fn empty_again(&self, conn: &Connection, outcome: &Outcome) -> rusqlite::Result<()> {
        conn.pragma_update(None, "foreign_keys", false)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
        for table in &self.schema.tables {
            if outcome.emptied.contains(&table.name) {
                conn.execute(&format!("DELETE FROM {}", quoted(&table.name)), [])?;
            }
        }
        for of in &self.schema.virtuals {
            let name = quoted(&of.name);
            let is_emptied = |name: &String| outcome.emptied.contains(name);
            let statement = match &of.module {
                Module::SearchOnly if is_emptied(&of.name) => {
                    format!("INSERT INTO {name}({name}) VALUES ('delete-all')")
                }
                _ if is_emptied(&of.name) => format!("DELETE FROM {name}"),
                // The rows of its content went without a word to it.
                Module::SearchOf(source)
                    if outcome
                        .emptied
                        .iter()
                        .any(|emptied| emptied.eq_ignore_ascii_case(source)) =>
                {
                    format!("INSERT INTO {name}({name}) VALUES ('rebuild')")
                }
                _ => continue,
            };
            conn.execute(&statement, [])?;
        }
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, true)?;
        Ok(())
    }
}

/// Write a new random mark into the new database and return it. The note of the
/// exchange and the report have it, too. It is in a table of its own, because
/// every later version of the database keeps that, whatever is written to it, and
/// an older version of this crate doesn't look at it.
fn write_mark(conn: &Connection) -> rusqlite::Result<String> {
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {MARK_TABLE} (id INTEGER PRIMARY KEY CHECK (id = 1), \
                                                  mark TEXT NOT NULL); \
         DELETE FROM {MARK_TABLE}; \
         INSERT INTO {MARK_TABLE} VALUES (1, lower(hex(randomblob(16))));"
    ))?;
    let sql = format!("SELECT mark FROM {MARK_TABLE}");
    conn.query_row(&sql, [], |row| row.get(0))
}

/// The new database, which this repair has just written, can't be read.
fn unreadable(why: String) -> Stop {
    Stop::from(rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_CORRUPT),
        Some(format!("the new database can't be read: {why}")),
    ))
}

/// Note that a page that nothing refers to has other values for rows that the table
/// has.
fn dispute_with_page(
    table: &Table,
    found: &mut Found,
    other: Vec<(Vec<u8>, There, Columns)>,
) -> Result<(), RepairRefusal> {
    for (identity, there, other) in other {
        found.unprove(table);
        dispute(found, identity.clone(), there, None);
        if let Some(row) = found.disputed.get_mut(&identity) {
            row.unreferenced = Some(other);
        }
        found.check_size(&table.name)?;
    }
    Ok(())
}

/// Note that an index contradicts a row that the table has. `index` is what the
/// index says about the row, if it has it.
fn dispute(found: &mut Found, identity: Vec<u8>, there: There, index: Option<Columns>) {
    found.collected += identity.len()
        + size_of_columns(&there.columns)
        + index.as_ref().map_or(0, size_of_columns)
        + 64;
    let row = found
        .disputed
        .entry(identity)
        .or_insert_with(|| DisputedRow {
            row_number: there.number,
            table: there.columns,
            index: None,
            unreferenced: None,
            on_damaged_page: false,
        });
    if let Some(columns) = index {
        let known = row.index.get_or_insert_default();
        for (name, value) in columns {
            if !known.iter().any(|(known, _)| *known == name) {
                known.push((name, value));
            }
        }
    }
}

/// A row of the new database.
struct There {
    number: Option<i64>,
    key: Vec<Value>,
    columns: Columns,
}

impl There {
    fn name(&self) -> Vec<ValueRef<'_>> {
        match self.number {
            Some(number) => vec![ValueRef::Integer(number)],
            None => self.key.iter().map(ValueRef::from).collect(),
        }
    }
}

/// The rows of a table that a condition finds. A value that is too long to keep
/// is left out of the columns.
fn find(
    conn: &Connection,
    table: &Table,
    condition: &str,
    values: &[ValueRef<'_>],
) -> rusqlite::Result<Vec<There>> {
    let mut wanted: Vec<String> = table.key.iter().map(|key| quoted(key)).collect();
    wanted.extend(table.row_number.iter().cloned());
    let named = wanted.len();
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {}, * FROM {} WHERE {condition}",
        wanted.join(", "),
        quoted(&table.name)
    ))?;
    bind(&mut statement, values)?;
    let names: Vec<String> = statement
        .column_names()
        .skip(named)
        .map(str::to_owned)
        .collect();
    let mut found = Vec::new();
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next()? {
        let mut columns = Vec::new();
        for (nth, name) in names.iter().enumerate() {
            if let Some(value) = record::owned(row.get_ref(named + nth)?) {
                columns.push((name.clone(), value));
            }
        }
        let (mut number, mut key) = (None, Vec::new());
        if table.row_number.is_some() {
            number = Some(row.get(0)?);
        } else {
            for nth in 0..named {
                key.push(row.get(nth)?);
            }
        }
        found.push(There {
            number,
            key,
            columns,
        });
    }
    Ok(found)
}

fn has_number_between(
    conn: &Connection,
    table: &Table,
    first: i64,
    last: i64,
) -> rusqlite::Result<bool> {
    let Some(row_number) = &table.row_number else {
        return Ok(false);
    };
    conn.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE {row_number} BETWEEN ?1 AND ?2)",
            quoted(&table.name)
        ),
        [first, last],
        |row| row.get(0),
    )
}

/// How the rows of a page differ from those of a table.
struct Differs {
    /// The table doesn't have some of them.
    has_new: bool,
    /// The table has these with other values: the row's identity, the table's
    /// version and the page's.
    other: Vec<(Vec<u8>, There, Columns)>,
}

impl Differs {
    fn has_new() -> Self {
        Self {
            has_new: true,
            other: Vec::new(),
        }
    }
}

/// Compare the rows of a page with those of a table. `None` when the table can't
/// have such rows. A row that can't be read completely differs.
fn differs(conn: &Connection, table: &Table, rows: &[OrphanRow]) -> Result<Option<Differs>, Stop> {
    let mut found = Differs {
        has_new: false,
        other: Vec::new(),
    };
    let sql = format!(
        "SELECT * FROM {} WHERE {}",
        quoted(&table.name),
        condition(table)
    );
    let digest = |name: &[ValueRef<'_>]| -> rusqlite::Result<Option<Vec<u8>>> {
        let mut statement = conn.prepare_cached(&sql)?;
        let count = statement.column_count();
        bind(&mut statement, name)?;
        let mut rows = statement.raw_query();
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let values: Result<Vec<_>, _> = (0..count).map(|nth| row.get_ref(nth)).collect();
        Ok(Some(identity_of(&values?)))
    };
    let mut before = Vec::with_capacity(rows.len());
    for row in rows {
        before.push(match (&row.record, table.row_number.is_some()) {
            (Some(record), _) => digest(&name_of(table, row.number, record))?,
            (None, true) => digest(&[ValueRef::Integer(row.number)])?,
            (None, false) => None,
        });
    }
    // Written into the table and taken back, so that both versions are compared as
    // the table would have them, with the default of a column that was added later.
    let mut after = vec![None; rows.len()];
    let taken = tentatively(conn, || {
        for (row, after) in rows.iter().zip(&mut after) {
            let Some(record) = &row.record else {
                continue;
            };
            let sql = insertion(table, record.len(), "REPLACE");
            let mut statement = conn.prepare_cached(&sql)?;
            bind(&mut statement, &inserted(table, row.number, record))?;
            statement.raw_execute()?;
            *after = digest(&name_of(table, row.number, record))?;
        }
        Ok(())
    })?;
    if !taken {
        return Ok(None);
    }
    for ((row, before), after) in rows.iter().zip(before).zip(after) {
        if before.is_none() {
            found.has_new = true;
        } else if before != after {
            let number = [ValueRef::Integer(row.number)];
            let (name, other) = match &row.record {
                Some(record) => (
                    name_of(table, row.number, record),
                    stored_columns(table, row.number, record),
                ),
                None => (number.to_vec(), Columns::new()),
            };
            if let Some(there) = find(conn, table, &condition(table), &name)?.pop() {
                found.other.push((identity_of(&name), there, other));
            }
        }
    }
    Ok(Some(found))
}

/// Run something that writes, and take it back. `false` when a constraint didn't
/// allow it.
fn tentatively(
    conn: &Connection,
    write: impl FnOnce() -> rusqlite::Result<()>,
) -> Result<bool, Stop> {
    conn.pragma_update(None, "ignore_check_constraints", false)?;
    conn.execute_batch("SAVEPOINT rows")?;
    let written = write();
    conn.execute_batch("ROLLBACK TO rows; RELEASE rows")?;
    conn.pragma_update(None, "ignore_check_constraints", true)?;
    match written {
        Ok(()) => Ok(true),
        Err(error) if is_constraint(&error) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Whether a table could have had these rows: their number of columns, their types
/// and the table's own constraints allow it. A table that is made for one row, with
/// a CHECK of its key, can't have lost another table's page.
pub(super) fn takes(
    conn: &Connection,
    schema: &Schema,
    table: &Table,
    rows: &[LeafRow],
) -> Result<bool, Stop> {
    let is_keyed = matches!(table.shape, Shape::KeyedRows { .. });
    // The rows of a tree without row numbers all have the number 0.
    let has_numbers = rows.iter().any(|(number, _)| *number != 0);
    if is_keyed == has_numbers || !rows.iter().all(|(_, row)| table.shape.takes(&row.types)) {
        return Ok(false);
    }
    // The tables of a virtual one aren't made yet.
    if let Role::PartOf(of) = table.role {
        let of = &schema.virtuals[of];
        return Ok(rows.iter().all(|(_, row)| of.writes(&table.name, row)));
    }
    tentatively(conn, || {
        for (number, record) in rows {
            let sql = insertion(table, record.len(), "REPLACE");
            let mut statement = conn.prepare_cached(&sql)?;
            bind(&mut statement, &inserted(table, *number, record))?;
            statement.raw_execute()?;
        }
        Ok(())
    })
}

/// Whether the damage of a table explains why nothing refers to a page.
fn explains(table: &Table, found: &Found, orphan: &Orphan) -> bool {
    match orphan {
        Orphan::Rows(rows) => match (rows.first(), rows.last()) {
            (Some(first), Some(last)) => {
                orphan.is_like(&table.shape) && within(&found.gaps, first.number..last.number)
            }
            _ => false,
        },
        Orphan::Inner { first, last, .. } => {
            orphan.is_like(&table.shape) && within(&found.gaps, *first..*last)
        }
        Orphan::Keys(_) => {
            (found.touched && orphan.is_like(&table.shape))
                || (found.damaged_index
                    && table
                        .indexes
                        .iter()
                        .any(|index| orphan.is_like(&index.shape)))
        }
        // Only asked about when there is no damage elsewhere.
        Orphan::Other => false,
    }
}

/// SQLite can't make a virtual table again, for example because the program adds
/// its tokenizer to its own connections. A full disk stays what it is.
fn unusable(table: &str, error: rusqlite::Error) -> Stop {
    if error.sqlite_error_code() == Some(ErrorCode::Unknown) {
        return RepairRefusal::new(
            refusal::SCHEMA_UNUSABLE,
            Some(table),
            format!("it can't be made again: {error}"),
        )
        .into();
    }
    error.into()
}

struct NewIndexes {
    survey: Survey,
    roots: HashMap<String, u32>,
}

fn delete(conn: &Connection, table: &Table, row: &[ValueRef<'_>]) -> rusqlite::Result<()> {
    let mut statement = conn.prepare_cached(&format!(
        "DELETE FROM {} WHERE {}",
        quoted(&table.name),
        condition(table)
    ))?;
    bind(&mut statement, row)?;
    statement.raw_execute().map(drop)
}

/// The new database must be one that SQLite finds nothing wrong with. Asked
/// through a new connection once the file is synced: the one that has built it
/// would answer from its memory.
pub(super) fn verify(path: &Path) -> Result<(), Stop> {
    // Not as a file that can't be written, because SQLite then leaves CHECK
    // constraints out.
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.pragma_update(None, "query_only", true)?;
    conn.pragma_update(None, "mmap_size", 0)?;
    let broken: Option<(String, Option<i64>, String)> = conn
        .query_row("PRAGMA foreign_key_check", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()
        .map_err(|error| match error.sqlite_error_code() {
            // A foreign key to columns that aren't unique, for example.
            Some(ErrorCode::Unknown) => {
                RepairRefusal::new(refusal::FOREIGN_KEY_BROKEN, None, error.to_string()).into()
            }
            _ => Stop::from(error),
        })?;
    if let Some((table, row, parent)) = broken {
        return Err(RepairRefusal::new(
            refusal::FOREIGN_KEY_BROKEN,
            Some(&table),
            format!("row {row:?} refers to a row of {parent:?} that doesn't exist"),
        )
        .into());
    }
    let found: String = conn.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if found != "ok" {
        return Err(RepairRefusal::new(refusal::CHECK_FAILED, None, found).into());
    }
    Ok(())
}

/// Read every tree and tell whether anything of them is missing.
pub(super) fn reads_whole(survey: &Survey, schema: &Schema) -> bool {
    let whole = |root: u32, shape: &Shape| {
        survey
            .read(root, shape)
            .all(|step| matches!(step, Step::Row { .. }))
    };
    schema
        .tables
        .iter()
        .chain(&schema.counters)
        .chain(&schema.statistics)
        .all(|table| {
            whole(table.root, &table.shape)
                && table
                    .indexes
                    .iter()
                    .all(|index| whole(index.root, &index.shape))
        })
        && schema::is_whole(survey)
}
