//! SQLite's record format: a header with one type number per value, then the
//! values. Read strictly, because that is how damage shows: SQLite writes a
//! header and values that fill the record exactly.

use std::cmp::Ordering;

use rusqlite::types::{Value, ValueRef};

/// Read a variable-length integer. Returns it with its length in bytes.
pub(super) fn varint(bytes: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (nth, byte) in bytes.iter().take(9).enumerate() {
        if nth == 8 {
            return Some((value << 8 | u64::from(*byte), 9));
        }
        value = value << 7 | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some((value, nth + 1));
        }
    }
    None
}

/// The type numbers of a record and where its values begin.
#[derive(Debug, Clone, Default)]
pub(super) struct Types {
    pub(super) types: Vec<u64>,
    header: usize,
}

/// The size of a value with this type number.
fn size_of(kind: u64) -> Option<u64> {
    match kind {
        0 | 8 | 9 => Some(0),
        1..=4 => Some(kind),
        5 => Some(6),
        6 | 7 => Some(8),
        10 | 11 => None,
        kind => Some((kind - 12) / 2),
    }
}

impl Types {
    /// Read a record's header. `bytes` may be only the beginning of the record,
    /// whose whole length is `length`. `None` when it isn't one that SQLite
    /// would write, or when the header isn't within `bytes`.
    pub(super) fn read(bytes: &[u8], length: u64) -> Option<Self> {
        let (header, mut at) = varint(bytes)?;
        let header = usize::try_from(header).ok()?;
        if header < at || header > bytes.len() {
            return None;
        }
        let mut types = Vec::new();
        let mut total = header as u64;
        while at < header {
            let (kind, size) = varint(&bytes[at..header])?;
            at += size;
            total = total.checked_add(size_of(kind)?)?;
            types.push(kind);
        }
        (at == header && total == length).then_some(Self { types, header })
    }

    /// Whether the header of a record of this length may be longer than what is
    /// at hand, so that nothing can be said about it yet.
    pub(super) fn needs_more(bytes: &[u8]) -> bool {
        varint(bytes).is_some_and(|(header, _)| header > bytes.len() as u64)
    }
}

/// A whole record: its bytes and where each value is.
#[derive(Debug, Clone, Default)]
pub(super) struct Record {
    bytes: Vec<u8>,
    pub(super) types: Types,
}

impl Record {
    pub(super) fn read(bytes: Vec<u8>) -> Option<Self> {
        let types = Types::read(&bytes, bytes.len() as u64)?;
        Some(Self { bytes, types })
    }

    /// How many bytes it takes in memory.
    pub(super) fn size(&self) -> usize {
        self.bytes.len() + self.types.types.len() * 8
    }

    /// The number of its values.
    pub(super) fn len(&self) -> usize {
        self.types.types.len()
    }

    /// The values, in order. Text is passed on as the bytes it is: SQLite lets a
    /// program store text that isn't valid UTF-8.
    pub(super) fn values(&self) -> impl Iterator<Item = ValueRef<'_>> {
        let mut at = self.types.header;
        self.types.types.iter().map(move |kind| {
            // `Types::read` has checked that the sizes add up to the record.
            let size = size_of(*kind).map_or(0, |size| size as usize);
            let bytes = self.bytes.get(at..at + size).unwrap_or_default();
            at += size;
            match kind {
                0 => ValueRef::Null,
                1..=6 => {
                    let negative = bytes.first().is_some_and(|first| first & 0x80 != 0);
                    let mut value = if negative { -1i64 } else { 0 };
                    for byte in bytes {
                        value = value << 8 | i64::from(*byte);
                    }
                    ValueRef::Integer(value)
                }
                7 => {
                    let mut eight = [0; 8];
                    eight.copy_from_slice(bytes);
                    ValueRef::Real(f64::from_be_bytes(eight))
                }
                8 => ValueRef::Integer(0),
                9 => ValueRef::Integer(1),
                kind if kind % 2 == 0 => ValueRef::Blob(bytes),
                _ => ValueRef::Text(bytes),
            }
        })
    }

    pub(super) fn value(&self, nth: usize) -> Option<ValueRef<'_>> {
        self.values().nth(nth)
    }
}

/// The longest value that [`owned`] keeps.
const LONGEST: usize = 64 * 1024;

/// A value to keep, or `None` for one that is too large to collect or a text that
/// isn't valid UTF-8.
pub(super) fn owned(value: ValueRef<'_>) -> Option<Value> {
    Some(match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(value) => Value::Integer(value),
        ValueRef::Real(value) => Value::Real(value),
        ValueRef::Text(text) if text.len() <= LONGEST => {
            Value::Text(std::str::from_utf8(text).ok()?.to_owned())
        }
        ValueRef::Blob(blob) if blob.len() <= LONGEST => Value::Blob(blob.to_vec()),
        ValueRef::Text(_) | ValueRef::Blob(_) => return None,
    })
}

/// How SQLite compares two texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Collation {
    Binary,
    NoCase,
    RTrim,
}

impl Collation {
    /// `None` for a collation that a program adds to its own connections.
    pub(super) fn named(name: &str) -> Option<Self> {
        [
            ("BINARY", Self::Binary),
            ("NOCASE", Self::NoCase),
            ("RTRIM", Self::RTrim),
        ]
        .into_iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|(_, collation)| collation)
    }

    /// Its name in a statement.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Binary => "BINARY",
            Self::NoCase => "NOCASE",
            Self::RTrim => "RTRIM",
        }
    }

    fn compare(self, a: &[u8], b: &[u8]) -> Ordering {
        fn trimmed(text: &[u8]) -> &[u8] {
            let end = text.iter().rposition(|byte| *byte != b' ');
            &text[..end.map_or(0, |last| last + 1)]
        }
        match self {
            Self::Binary => a.cmp(b),
            // SQLite compares these like C strings: behind a zero byte in both,
            // only the lengths count.
            Self::NoCase => {
                for (a, b) in a.iter().zip(b) {
                    let order = a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase());
                    if order != Ordering::Equal {
                        return order;
                    }
                    if *a == 0 {
                        break;
                    }
                }
                a.len().cmp(&b.len())
            }
            Self::RTrim => trimmed(a).cmp(trimmed(b)),
        }
    }
}

/// One column of an index's order.
#[derive(Debug, Clone, Copy)]
pub(super) struct KeyPart {
    pub(super) collation: Collation,
    pub(super) descending: bool,
}

/// SQLite's order of two values: NULL, numbers, text, blobs.
pub(super) fn compare_values(a: ValueRef<'_>, b: ValueRef<'_>, collation: Collation) -> Ordering {
    fn class(value: &ValueRef<'_>) -> u8 {
        match value {
            ValueRef::Null => 0,
            ValueRef::Integer(_) | ValueRef::Real(_) => 1,
            ValueRef::Text(_) => 2,
            ValueRef::Blob(_) => 3,
        }
    }
    match (a, b) {
        (ValueRef::Integer(a), ValueRef::Integer(b)) => a.cmp(&b),
        (ValueRef::Real(a), ValueRef::Real(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
        (ValueRef::Integer(a), ValueRef::Real(b)) => compare_mixed(a, b),
        (ValueRef::Real(a), ValueRef::Integer(b)) => compare_mixed(b, a).reverse(),
        (ValueRef::Text(a), ValueRef::Text(b)) => collation.compare(a, b),
        (ValueRef::Blob(a), ValueRef::Blob(b)) => a.cmp(b),
        (a, b) => class(&a).cmp(&class(&b)),
    }
}

/// Compare without the loss that a conversion of a large integer would bring.
fn compare_mixed(a: i64, b: f64) -> Ordering {
    if b.is_nan() {
        return Ordering::Greater;
    }
    if b < -9_223_372_036_854_775_808.0 {
        return Ordering::Greater;
    }
    if b >= 9_223_372_036_854_775_808.0 {
        return Ordering::Less;
    }
    a.cmp(&(b as i64))
        .then_with(|| (a as f64).partial_cmp(&b).unwrap_or(Ordering::Equal))
}

/// The order of two entries of an index, by the first `key.len()` values.
pub(super) fn compare_keys(a: &Record, b: &Record, key: &[KeyPart]) -> Ordering {
    let mut pairs = a.values().zip(b.values());
    for part in key {
        let Some((a, b)) = pairs.next() else {
            break;
        };
        let order = compare_values(a, b, part.collation);
        let order = if part.descending {
            order.reverse()
        } else {
            order
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}

/// Whether two values are the same, not only equal in an index's order: `a` and
/// `A` are equal without regard to case, but not the same. So are 3 and 3.0,
/// except in a column of real numbers (`real`), where SQLite stores 3.0 as 3.
pub(super) fn same(a: ValueRef<'_>, b: ValueRef<'_>, real: bool) -> bool {
    match (a, b) {
        (ValueRef::Integer(_), ValueRef::Real(_)) | (ValueRef::Real(_), ValueRef::Integer(_)) => {
            real && compare_values(a, b, Collation::Binary) == Ordering::Equal
        }
        (ValueRef::Real(a), ValueRef::Real(b)) => a.to_bits() == b.to_bits() || a == b,
        _ => compare_values(a, b, Collation::Binary) == Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_compare_without_loss() {
        let large = 9_007_199_254_740_993i64;
        assert_eq!(
            compare_mixed(large, 9_007_199_254_740_992.0),
            Ordering::Greater
        );
        assert_eq!(compare_mixed(3, 3.5), Ordering::Less);
        assert_eq!(compare_mixed(-3, -3.5), Ordering::Greater);
        assert_eq!(compare_mixed(3, 3.0), Ordering::Equal);
        assert_eq!(compare_mixed(i64::MAX, 1e300), Ordering::Less);
    }

    /// SQLite's own answer to each comparison.
    #[test]
    fn texts_compare_as_sqlite_compares_them() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let texts = [
            "", "a", "A", "b", "a ", "a  b", "a\0z", "A\0a", "a\0", "a\0aa", "ä", "Ä", "[", "_",
            " ",
        ];
        for (name, collation) in [
            ("BINARY", Collation::Binary),
            ("NOCASE", Collation::NoCase),
            ("RTRIM", Collation::RTrim),
        ] {
            for a in texts {
                for b in texts {
                    let sql = format!("SELECT (?1 > ?2 COLLATE {name}) - (?1 < ?2 COLLATE {name})");
                    let expected: i8 = conn.query_row(&sql, [a, b], |row| row.get(0)).unwrap();
                    let found = collation.compare(a.as_bytes(), b.as_bytes()) as i8;
                    assert_eq!(found, expected, "{a:?} {b:?} {name}");
                }
            }
        }
    }

    #[test]
    fn a_record_must_fill_its_length() {
        // One text of three bytes.
        let record = [2u8, 19, b'a', b'b', b'c'];
        assert!(Record::read(record.to_vec()).is_some());
        assert!(Record::read(record[..4].to_vec()).is_none());
        assert!(Record::read([&record[..], &[0]].concat()).is_none());
        // The reserved type numbers.
        assert!(Record::read(vec![2, 10]).is_none());
    }
}
