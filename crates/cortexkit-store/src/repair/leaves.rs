//! Puts leaves back whose parent is lost.
//!
//! A table's inner pages hold no rows, but they lead to all of them. When one is
//! damaged, often the only one, the whole leaves below it are still in the file,
//! and nothing refers to them. Such a leaf doesn't say whose it is. It can also be
//! an old version of one, or hold rows that were deleted.
//!
//! So it is put back only when everything speaks for it:
//!
//! 1. Exactly one table has a gap in which its rows lie and columns that can hold
//!    them, and no other leaf that nothing refers to has a row in the same range that
//!    the table could hold, not even one that can't be read completely. Two such
//!    leaves are two versions of one.
//! 2. Every whole index over the whole table names exactly these rows there, with
//!    the same values, and there is at least one.
//! 3. When the columns of another table could hold the rows as well, one of these
//!    indexes must be unique and hold enough text to tell the two tables apart.
//!
//! Most tables begin with a number and go on with a text, so the third case is the
//! usual one. The other table looks whole, but it can have lost the leaf without a
//! trace, or an old version of one of its pages lies around. An index that is only
//! unique doesn't tell it from the right one: two tables with a running number that
//! equals the row number agree in every entry. Nor does one short text, such as a
//! single row with the name "default", which many tables have. Then the columns
//! that the index doesn't hold would be another table's without a word. So the texts
//! of the index in this leaf must be there in every row, and the different ones must
//! have [`TELLING`] bytes together.
//!
//! 4. No other page that nothing refers to has a part of the same long value. When a
//!    row changes, or moves to another leaf, its long values mostly stay where they
//!    are, so the old and the new leaf both lead to them.
//!
//! An index confirms only what it holds. An old version of a leaf has the old values
//! in all the other columns, and nothing tells. So rows with such columns are put
//! back, but they are named as unconfirmed
//! ([`Missing::unconfirmed`](super::Missing::unconfirmed)). And when the list of free
//! pages is damaged, they aren't put back at all: then a page that the table gave up
//! long ago looks the same as one that it has lost, for example one of the table that
//! a migration has copied and dropped.
//!
//! What can't be confirmed so is left out, and the report counts it
//! ([`Missing::left_out`](super::Missing::left_out)). What was put back is in
//! [`Repaired::put_back`](super::Repaired::put_back).

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

use rusqlite::{types::ValueRef, Connection};

use super::{
    rebuild::{
        bind, columns_of, identity_of, inserted, insertion, is_constraint, key_of, name_of,
        row_values, takes, Found, Rebuild,
    },
    record::{compare_values, KeyPart, Record},
    run::Stop,
    schema::{Index, Role, Table},
    tree::{LeafRow, Orphan, Shape, Step},
    KeySpan, RowRange, Unconfirmed,
};
use crate::damage::exchange::MARK_TABLE;

/// How many rows are compared with an index at once. Each takes about 40 bytes.
const AT_ONCE: usize = 2_000_000;

/// How many bytes the different texts of a leaf must have together before they
/// tell one table from another.
const TELLING: usize = 32;

/// A leaf that could go back, by the first and the last of its rows.
struct Leaf {
    page: u32,
    first: LeafRow,
    last: LeafRow,
    rows: usize,
    /// Another table could hold these rows, too.
    is_ambiguous: bool,
    /// Without this, it only says which other leaves can't be put back.
    can_go_back: bool,
}

/// Put the leaves back that nothing refers to and that certainly belong to a gap
/// of a table. Returns their pages.
pub(super) fn put_back(
    rebuild: &Rebuild<'_>,
    conn: &Connection,
    found: &mut [Found],
) -> Result<HashSet<u32>, Stop> {
    let mut placed = HashSet::new();
    let tables = &rebuild.schema.tables;
    let has_gap = |nth: usize, found: &[Found]| {
        found[nth].touched
            && matches!(tables[nth].role, Role::Rule(_))
            && tables[nth].name != MARK_TABLE
    };
    if !(0..tables.len()).any(|nth| has_gap(nth, found)) {
        return Ok(placed);
    }
    // How many values lead to each page of long values. All are counted before any
    // leaf is put back: of two that share one, the first isn't the better one.
    let mut leading: HashMap<u32, u32> = HashMap::new();
    for page in &rebuild.orphans {
        for part in rebuild.survey.long_values(*page) {
            *leading.entry(part).or_default() += 1;
        }
    }
    let mut leaves: HashMap<usize, Vec<Leaf>> = HashMap::new();
    // Tables with a leaf that doesn't say where its rows begin and end.
    let mut unplaced = HashSet::new();
    for page in &rebuild.orphans {
        let Some((rows, others)) = rebuild.survey.leaf(*page) else {
            let Some(torn) = rebuild.survey.torn_leaf(*page) else {
                continue;
            };
            for (nth, table) in tables.iter().enumerate() {
                if !has_gap(nth, found) || !torn.is_like(&table.shape) {
                    continue;
                }
                match ends(&torn) {
                    Some((first, last)) => leaves.entry(nth).or_default().push(Leaf {
                        page: *page,
                        first,
                        last,
                        rows: 0,
                        is_ambiguous: true,
                        can_go_back: false,
                    }),
                    None => {
                        unplaced.insert(nth);
                    }
                }
            }
            continue;
        };
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            continue;
        };
        let mut like = Vec::new();
        for (nth, table) in tables.iter().enumerate() {
            if takes(conn, rebuild.schema, table, &rows)? {
                like.push(nth);
            }
        }
        let mut candidates = like.iter().copied().filter(|nth| {
            let found = &found[*nth];
            match (&tables[*nth].role, &tables[*nth].shape) {
                // Nothing tells where the gaps of such a table are.
                (Role::PartOf(_), Shape::KeyedRows { .. }) => found.touched,
                _ => found.touched && found.has_gap_for(&tables[*nth], first, last),
            }
        });
        let candidate = match (candidates.next(), candidates.next()) {
            (Some(nth), None) => Some(nth),
            _ => None,
        };
        let shares = others.iter().any(|part| leading.get(part) != Some(&1));
        for (nth, table) in tables.iter().enumerate() {
            let could_be = rows.iter().all(|(_, row)| table.shape.takes(&row.types));
            if has_gap(nth, found) && could_be {
                leaves.entry(nth).or_default().push(Leaf {
                    page: *page,
                    first: first.clone(),
                    last: last.clone(),
                    rows: rows.len(),
                    is_ambiguous: like.len() > 1,
                    can_go_back: candidate == Some(nth) && !shares,
                });
            }
        }
    }
    let mut leaves: Vec<_> = leaves.into_iter().collect();
    leaves.sort_by_key(|(nth, _)| *nth);
    for (nth, leaves) in leaves {
        if unplaced.contains(&nth) {
            continue;
        }
        let table = &tables[nth];
        let mut leaves = apart(table, leaves);
        leaves.retain(|leaf| leaf.can_go_back);
        let mut begin = 0;
        while begin < leaves.len() {
            let mut rows = 0;
            let mut end = begin;
            while end < leaves.len() && (end == begin || rows + leaves[end].rows <= AT_ONCE) {
                rows += leaves[end].rows;
                end += 1;
            }
            let (confirmed, columns) = confirmed(rebuild, table, &leaves[begin..end]);
            // A page that the table gave up long ago looks the same then.
            if !columns.is_empty() && rebuild.survey.free_list_damaged {
                break;
            }
            found[nth].unconfirmed.columns = columns;
            for leaf in confirmed {
                if write(rebuild, conn, table, leaf, &mut found[nth])? {
                    placed.insert(leaf.page);
                }
            }
            begin = end;
        }
    }
    Ok(placed)
}

/// The first and the last row of a leaf of which not everything can be read. `None`
/// when it can't be said which these are.
fn ends(leaf: &Orphan) -> Option<(LeafRow, LeafRow)> {
    match leaf {
        Orphan::Rows(rows) => Some((
            (rows.first()?.number, Record::default()),
            (rows.last()?.number, Record::default()),
        )),
        Orphan::Keys(rows) => Some((
            (0, rows.first()?.record.clone()?),
            (0, rows.last()?.record.clone()?),
        )),
        Orphan::Inner { .. } | Orphan::Other => None,
    }
}

/// How the names of two rows of a table are ordered.
fn order(table: &Table, a: &LeafRow, b: &LeafRow) -> Ordering {
    match &table.shape {
        Shape::KeyedRows { key, .. } => compare_parts(key, a.1.values(), b.1.values()),
        _ => a.0.cmp(&b.0),
    }
}

pub(super) fn compare_parts<'a, 'b>(
    key: &[KeyPart],
    a: impl Iterator<Item = ValueRef<'a>>,
    b: impl Iterator<Item = ValueRef<'b>>,
) -> Ordering {
    for (part, (a, b)) in key.iter().zip(a.zip(b)) {
        let order = compare_values(a, b, part.collation);
        if order.is_ne() {
            return if part.descending {
                order.reverse()
            } else {
                order
            };
        }
    }
    Ordering::Equal
}

/// The leaves in order, without those whose ranges overlap: of two versions of a
/// page, nothing says which is the newer one.
fn apart(table: &Table, mut leaves: Vec<Leaf>) -> Vec<Leaf> {
    leaves.sort_by(|a, b| order(table, &a.first, &b.first));
    let mut doubtful = vec![false; leaves.len()];
    // The one that reaches furthest so far.
    let mut furthest = 0;
    for nth in 1..leaves.len() {
        if order(table, &leaves[furthest].last, &leaves[nth].first).is_ge() {
            doubtful[furthest] = true;
            doubtful[nth] = true;
        }
        if order(table, &leaves[furthest].last, &leaves[nth].last).is_lt() {
            furthest = nth;
        }
    }
    let mut doubtful = doubtful.into_iter();
    leaves.retain(|_| !doubtful.next().unwrap_or(true));
    leaves
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Where each value of an index entry is in a row of its table; `None` for the row
/// number. No answer for an index with an expression, whose values can't be
/// compared here.
fn places(table: &Table, index: &Index) -> Option<Vec<Option<usize>>> {
    let Shape::Index { columns, .. } = &index.shape else {
        return None;
    };
    if columns.iter().any(Option::is_none) {
        return None;
    }
    let own = columns_of(&table.shape);
    index
        .columns
        .iter()
        .map(|name| {
            let Some(name) = name else {
                return Some(None);
            };
            let at = own.iter().position(|column| column.name == *name)?;
            Some((!own[at].row_number).then_some(at))
        })
        .collect()
}

/// The leaves that every whole index over the whole table confirms, if there is
/// one at all, and one that tells for those that could be another table's. And the
/// columns that none of these indexes holds.
fn confirmed<'l>(
    rebuild: &Rebuild<'_>,
    table: &Table,
    leaves: &'l [Leaf],
) -> (Vec<&'l Leaf>, Vec<String>) {
    let mut votes = 0;
    // The key of a `WITHOUT ROWID` table is in every index.
    let mut held: HashSet<usize> = (0..table.key.len()).collect();
    let mut good = vec![true; leaves.len()];
    let mut told: Vec<bool> = leaves.iter().map(|leaf| !leaf.is_ambiguous).collect();
    for index in table.indexes.iter().filter(|index| !index.partial) {
        let Some(places) = places(table, index) else {
            continue;
        };
        if let Some(answer) = ask(rebuild, table, index, &places, leaves) {
            votes += 1;
            held.extend(places.iter().flatten());
            for (nth, (agrees, tells)) in answer.into_iter().enumerate() {
                good[nth] &= agrees;
                told[nth] |= tells;
            }
        }
    }
    let good = good.iter().zip(told).map(|(good, told)| *good && told);
    let confirmed = leaves.iter().zip(good).filter(|(_, good)| *good);
    let confirmed = confirmed
        .map(|(leaf, _)| leaf)
        .take(if votes > 0 { usize::MAX } else { 0 })
        .collect();
    let columns = columns_of(&table.shape).iter().zip(&table.written);
    let unconfirmed = columns
        .enumerate()
        .filter(|(nth, (column, written))| {
            // SQLite computes a generated column again from the others.
            !column.row_number && written.is_some() && !held.contains(nth)
        })
        .map(|(_, (column, _))| column.name.clone())
        .collect();
    (confirmed, unconfirmed)
}

/// The texts that a unique index has of one leaf.
struct Texts {
    /// For each column of its key: the different ones, as long as every row has one
    /// that isn't empty.
    columns: Vec<Option<HashSet<Vec<u8>>>>,
}

impl Texts {
    fn new(index: &Index) -> Self {
        let columns = if index.is_unique() {
            index.key_columns
        } else {
            0
        };
        Self {
            columns: vec![Some(HashSet::new()); columns],
        }
    }

    fn add(&mut self, entry: &[ValueRef<'_>]) {
        for (texts, value) in self.columns.iter_mut().zip(entry) {
            match (texts.as_mut(), value) {
                (Some(texts), ValueRef::Text(text) | ValueRef::Blob(text)) if !text.is_empty() => {
                    // A few of them are enough.
                    if texts.iter().map(Vec::len).sum::<usize>() < TELLING {
                        texts.insert(text[..text.len().min(TELLING)].to_vec());
                    }
                }
                _ => *texts = None,
            }
        }
    }

    /// Whether these texts tell this table's rows from those of another one with the
    /// same columns. That an index is unique isn't enough, and neither is one short
    /// text: see the beginning of this file.
    fn tell(self) -> bool {
        let different: HashSet<Vec<u8>> = self.columns.into_iter().flatten().flatten().collect();
        different.iter().map(Vec::len).sum::<usize>() >= TELLING
    }
}

/// For each leaf, whether an index names it row by row: no row less, no row more in
/// the leaf's range, and the same values. And whether the index has enough text of
/// it to tell its table from another. `None` when the index isn't whole.
fn ask(
    rebuild: &Rebuild<'_>,
    table: &Table,
    index: &Index,
    places: &[Option<usize>],
    leaves: &[Leaf],
) -> Option<Vec<(bool, bool)>> {
    // For each row, by its name: its leaf and what the index should say.
    let mut wanted: HashMap<u64, (usize, u64)> = HashMap::new();
    let mut good = vec![true; leaves.len()];
    let mut tells = Vec::with_capacity(leaves.len());
    for (nth, leaf) in leaves.iter().enumerate() {
        let mut texts = Texts::new(index);
        let rows = rebuild.survey.leaf(leaf.page).map(|(rows, _)| rows);
        for (number, record) in rows.unwrap_or_default() {
            let entry: Vec<ValueRef<'_>> = places
                .iter()
                .map(|place| match place {
                    Some(at) => record.value(*at).unwrap_or(ValueRef::Null),
                    None => ValueRef::Integer(number),
                })
                .collect();
            texts.add(&entry);
            let name = hash(&identity_of(&name_of(table, number, &record)));
            // Values that a row from before a column was added doesn't have aren't
            // NULL but the column's default, so such a row isn't confirmed.
            let is_short = places.iter().flatten().any(|at| *at >= record.len());
            if is_short
                || wanted
                    .insert(name, (nth, hash(&identity_of(&entry))))
                    .is_some()
            {
                good[nth] = false;
            }
        }
        tells.push(texts.tell());
    }
    let mut named = vec![0usize; leaves.len()];
    for step in rebuild.survey.read(index.root, &index.shape) {
        let Step::Row { record, .. } = step else {
            return None;
        };
        let row = row_values(table, index, &record)?;
        let values: Vec<ValueRef<'_>> = record.values().collect();
        match wanted.get(&hash(&identity_of(&row))) {
            Some((nth, entry)) if *entry == hash(&identity_of(&values)) => named[*nth] += 1,
            Some((nth, _)) => good[*nth] = false,
            None => {
                if let Some(nth) = leaf_around(table, leaves, &row) {
                    good[nth] = false;
                }
            }
        }
    }
    for (nth, leaf) in leaves.iter().enumerate() {
        good[nth] &= named[nth] == leaf.rows;
    }
    Some(good.into_iter().zip(tells).collect())
}

/// The leaf in whose range a row would have to be. The leaves are in order.
fn leaf_around(table: &Table, leaves: &[Leaf], row: &[ValueRef<'_>]) -> Option<usize> {
    let against = |bound: &LeafRow| match (&table.shape, row.first()) {
        (Shape::KeyedRows { key, .. }, _) => {
            compare_parts(key, bound.1.values(), row.iter().copied())
        }
        (_, Some(ValueRef::Integer(number))) => bound.0.cmp(number),
        _ => Ordering::Less,
    };
    let behind = leaves.partition_point(|leaf| against(&leaf.first).is_le());
    let nth = behind.checked_sub(1)?;
    against(&leaves[nth].last).is_ge().then_some(nth)
}

/// Write the rows of a leaf into the new database, all of them or none.
fn write(
    rebuild: &Rebuild<'_>,
    conn: &Connection,
    table: &Table,
    leaf: &Leaf,
    found: &mut Found,
) -> Result<bool, Stop> {
    let Some((rows, _)) = rebuild.survey.leaf(leaf.page) else {
        return Ok(false);
    };
    let is_unconfirmed = !found.unconfirmed.columns.is_empty();
    let keys = match table.row_number {
        Some(_) => None,
        None => match (key_of(table, &leaf.first.1), key_of(table, &leaf.last.1)) {
            (Some(first), Some(last)) => Some(KeySpan { first, last }),
            // Rows that can't be named can't be put back with a doubt.
            _ if is_unconfirmed => return Ok(false),
            _ => None,
        },
    };
    conn.execute_batch("SAVEPOINT leaf")?;
    let mut written = Ok(true);
    for (number, record) in &rows {
        let result = conn
            .prepare_cached(&insertion(table, record.len(), "ABORT"))
            .and_then(|mut statement| {
                bind(&mut statement, &inserted(table, *number, record))?;
                statement.raw_execute()
            });
        written = match result {
            Ok(1) => continue,
            Ok(_) => Ok(false),
            Err(error) if is_constraint(&error) => Ok(false),
            Err(error) => Err(error.into()),
        };
        break;
    }
    if !matches!(written, Ok(true)) {
        conn.execute_batch("ROLLBACK TO leaf")?;
    }
    conn.execute_batch("RELEASE leaf")?;
    if matches!(written, Ok(true)) {
        found.put_back += rows.len();
        if table.row_number.is_some() {
            found.saw(leaf.last.0);
        }
        if is_unconfirmed {
            found.unconfirmed.add(leaf.first.0..leaf.last.0, keys);
        }
    }
    written
}

/// A gap between two rows of a `WITHOUT ROWID` table.
#[derive(Default)]
pub(super) struct KeyGap {
    pub(super) after: Option<std::rc::Rc<Record>>,
    pub(super) before: Option<std::rc::Rc<Record>>,
}

impl KeyGap {
    /// Whether a row with this key lies in the gap.
    pub(super) fn contains(&self, key: &[KeyPart], row: &[ValueRef<'_>]) -> bool {
        let against = |bound: &Record| compare_parts(key, bound.values(), row.iter().copied());
        self.after
            .as_ref()
            .is_none_or(|after| against(after).is_lt())
            && self
                .before
                .as_ref()
                .is_none_or(|before| against(before).is_gt())
    }
}

/// Whether both numbers lie in one of the gaps.
pub(super) fn within(gaps: &[RowRange], rows: Range<i64>) -> bool {
    gaps.iter()
        .any(|gap| gap.contains(rows.start) && gap.contains(rows.end))
}

impl Unconfirmed {
    /// Add the rows of a leaf. The leaves come in order.
    fn add(&mut self, rows: Range<i64>, keys: Option<KeySpan>) {
        if let Some(keys) = keys {
            self.key_spans.push(keys);
            return;
        }
        match self.ranges.last_mut() {
            Some(last) if last.last.and_then(|last| last.checked_add(1)) == Some(rows.start) => {
                last.last = Some(rows.end);
            }
            _ => self.ranges.push(RowRange {
                first: Some(rows.start),
                last: Some(rows.end),
            }),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.ranges.is_empty() && self.key_spans.is_empty()
    }
}
