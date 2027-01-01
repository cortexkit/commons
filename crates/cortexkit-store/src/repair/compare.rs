//! Compares a damaged database's index with the same index of the new database.
//!
//! A scan of a table that ends without an error doesn't prove that the table is
//! whole. Its indexes hold every row number a second time, on other pages.

use std::{cmp::Ordering, rc::Rc};

use super::{
    record::{compare_keys, same, Record},
    refusal,
    schema::Index,
    tree::{Affinity, Shape, Step, Survey},
    RepairRefusal,
};

/// How many bytes of index entries are collected for one table at most.
pub(super) const MOST: usize = 256 << 20;

/// Where the two indexes differ.
#[derive(Default)]
pub(super) struct Difference {
    /// Entries of the damaged database that the new one doesn't have.
    pub(super) old: Vec<Rc<Record>>,
    /// The other way round. Only filled when `sound`.
    pub(super) new: Vec<Rc<Record>>,
    /// Every page of the damaged database's index could be read.
    pub(super) sound: bool,
    /// Every page of the new one's. Without that, nothing can be said.
    pub(super) new_is_whole: bool,
}

struct Entries<'a> {
    steps: super::tree::Cursor<'a>,
    whole: bool,
}

impl Iterator for Entries<'_> {
    type Item = Rc<Record>;

    fn next(&mut self) -> Option<Rc<Record>> {
        loop {
            match self.steps.next()? {
                Step::Row { record, .. } => return Some(record),
                Step::Gap { .. } => self.whole = false,
            }
        }
    }
}

fn key(shape: &Shape) -> &[super::record::KeyPart] {
    match shape {
        Shape::Index { key, .. } | Shape::KeyedRows { key, .. } => key,
        Shape::Rows(_) => &[],
    }
}

/// Both indexes are in the same order, so one pass over each is enough.
pub(super) fn compare(
    table: &str,
    index: &Index,
    old: &Survey,
    new: &Survey,
    new_root: u32,
) -> Result<Difference, RepairRefusal> {
    let mut old = Entries {
        steps: old.read(index.root, &index.shape),
        whole: true,
    };
    let mut new = Entries {
        steps: new.read(new_root, &index.shape),
        whole: true,
    };
    let key = key(&index.shape);
    let real: Vec<bool> = match &index.shape {
        Shape::Index { columns, .. } => columns
            .iter()
            .map(|column| {
                column
                    .as_ref()
                    .is_some_and(|column| column.affinity == Affinity::Real)
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut found = Difference::default();
    let mut bytes = 0;
    let mut keep = |list: &mut Vec<Rc<Record>>, record: Rc<Record>| {
        bytes += record.size() + 64;
        list.push(record);
        if bytes > MOST {
            return Err(too_much(table, index));
        }
        Ok(())
    };
    let (mut a, mut b) = (old.next(), new.next());
    loop {
        let order = match (&a, &b) {
            (None, None) => break,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => compare_keys(a, b, key),
        };
        match order {
            Ordering::Less => {
                if let Some(record) = std::mem::replace(&mut a, old.next()) {
                    keep(&mut found.old, record)?;
                }
            }
            Ordering::Greater => {
                // Without a whole index, an entry can be missing there because
                // of the damage.
                if let Some(record) = std::mem::replace(&mut b, new.next()) {
                    if old.whole {
                        keep(&mut found.new, record)?;
                    }
                }
            }
            Ordering::Equal => {
                let (Some(one), Some(other)) = (
                    std::mem::replace(&mut a, old.next()),
                    std::mem::replace(&mut b, new.next()),
                ) else {
                    break;
                };
                // Equal in the index's order isn't the same: "a" and "A" are
                // equal without regard to case.
                let is_same = one
                    .values()
                    .zip(other.values())
                    .zip(&real)
                    .all(|((a, b), real)| same(a, b, *real));
                if !is_same {
                    keep(&mut found.old, one)?;
                    keep(&mut found.new, other)?;
                }
            }
        }
    }
    found.sound = old.whole;
    found.new_is_whole = new.whole;
    if !found.sound {
        found.new.clear();
    }
    Ok(found)
}

/// The entries of a new index that isn't unique although it should be. Each of
/// them shares its key with a neighbour.
pub(super) fn repeated(
    table: &str,
    index: &Index,
    new: &Survey,
    new_root: u32,
) -> Result<Vec<Rc<Record>>, RepairRefusal> {
    let key = &key(&index.shape)[..index.key_columns.min(key(&index.shape).len())];
    let mut found: Vec<Rc<Record>> = Vec::new();
    let mut bytes = 0;
    let mut before: Option<(Rc<Record>, bool)> = None;
    let entries = Entries {
        steps: new.read(new_root, &index.shape),
        whole: true,
    };
    for record in entries {
        // NULL is never equal to another NULL in a unique index.
        let has_null = record
            .values()
            .take(key.len())
            .any(|value| value == rusqlite::types::ValueRef::Null);
        let repeats = !has_null
            && before
                .as_ref()
                .is_some_and(|(before, _)| compare_keys(before, &record, key) == Ordering::Equal);
        if repeats {
            if let Some((before, false)) = &before {
                found.push(Rc::clone(before));
            }
            bytes += 2 * (record.size() + 64);
            found.push(Rc::clone(&record));
        }
        if bytes > MOST {
            return Err(too_much(table, index));
        }
        before = Some((record, repeats));
    }
    Ok(found)
}

fn too_much(table: &str, index: &Index) -> RepairRefusal {
    RepairRefusal::new(
        refusal::TOO_MUCH_MISSING,
        Some(table),
        format!("the index {:?} differs in too many entries", index.name),
    )
}
