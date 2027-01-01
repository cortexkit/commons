//! The report of a repair as a file. It is written before the new database takes
//! its place, so that whoever finishes the repair after a crash can still tell
//! the program what is missing and what it has to make again.

use std::{
    io::{self, BufReader, Write},
    path::Path,
    time::UNIX_EPOCH,
};

use rusqlite::types::Value as Sql;
use serde_json::{json, Value};

use super::{
    DisputedRow, KeptCopy, KeyRange, KeySpan, KnownRow, Missing, PutBack, Repaired, RowRange,
    Settled, Unconfirmed,
};
use crate::damage::{
    files::{self, from_hex, hex, Plain},
    folder,
    kept::{self, KeptKind},
};

const FORMAT: u64 = 1;

type Columns = Vec<(String, Sql)>;

/// Integers can have more digits than a reader of JSON keeps, but `serde_json`
/// keeps them all. A real number is written as its bits, which are exact and
/// can also be no number at all.
fn value_to(value: &Sql) -> Value {
    match value {
        Sql::Null => Value::Null,
        Sql::Integer(number) => json!({ "integer": number }),
        Sql::Real(number) => json!({ "real": hex(&number.to_bits().to_be_bytes()) }),
        Sql::Text(text) => json!({ "text": text }),
        Sql::Blob(bytes) => json!({ "blob": hex(bytes) }),
    }
}

fn value_from(value: &Value) -> Option<Sql> {
    if value.is_null() {
        return Some(Sql::Null);
    }
    let (kind, value) = value.as_object()?.iter().next()?;
    Some(match kind.as_str() {
        "integer" => Sql::Integer(value.as_i64()?),
        "real" => {
            let bits = from_hex(value.as_str()?)?.try_into().ok()?;
            Sql::Real(f64::from_bits(u64::from_be_bytes(bits)))
        }
        "text" => Sql::Text(value.as_str()?.to_owned()),
        "blob" => Sql::Blob(from_hex(value.as_str()?)?),
        _ => return None,
    })
}

fn columns_to(columns: &Columns) -> Value {
    columns
        .iter()
        .map(|(name, value)| json!([name, value_to(value)]))
        .collect()
}

fn columns_from(value: &Value) -> Option<Columns> {
    let columns = value.as_array()?.iter();
    columns
        .map(|column| {
            let name = column.get(0)?.as_str()?.to_owned();
            Some((name, value_from(column.get(1)?)?))
        })
        .collect()
}

fn number_from(value: &Value) -> Option<Option<i64>> {
    if value.is_null() {
        return Some(None);
    }
    value.as_i64().map(Some)
}

fn range_from(range: &Value) -> Option<RowRange> {
    Some(RowRange {
        first: number_from(range.get(0)?)?,
        last: number_from(range.get(1)?)?,
    })
}

fn key_from(value: &Value) -> Option<Option<Columns>> {
    if value.is_null() {
        return Some(None);
    }
    columns_from(value).map(Some)
}

fn names_from(value: &Value) -> Option<Vec<String>> {
    let names = value.as_array()?.iter();
    names.map(|name| Some(name.as_str()?.to_owned())).collect()
}

fn list_from<T>(value: &Value, one: impl Fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    value.as_array()?.iter().map(one).collect()
}

fn write_list<T>(
    file: &mut impl Write,
    items: &[T],
    mut one: impl FnMut(&mut dyn Write, &T) -> io::Result<()>,
) -> io::Result<()> {
    file.write_all(b"[")?;
    for (nth, item) in items.iter().enumerate() {
        file.write_all(if nth == 0 { b"\n" } else { b",\n" })?;
        one(file, item)?;
    }
    file.write_all(b"]")
}

fn write_missing(file: &mut dyn Write, missing: &Missing) -> io::Result<()> {
    let ranges: Vec<_> = missing
        .ranges
        .iter()
        .map(|range| json!([range.first, range.last]))
        .collect();
    let key_ranges: Vec<_> = missing
        .key_ranges
        .iter()
        .map(|range| {
            json!([
                range.after.as_ref().map(columns_to),
                range.before.as_ref().map(columns_to)
            ])
        })
        .collect();
    write!(
        file,
        "{{\"table\": {}, \"exact\": {}, \"ranges\": {}, \"key_ranges\": {}, \"rows\": ",
        json!(missing.table),
        missing.exact,
        json!(ranges),
        json!(key_ranges)
    )?;
    // There can be very many, so they aren't collected a second time.
    write_list(&mut &mut *file, &missing.rows, |file, row| {
        let row = json!([row.row_number, columns_to(&row.columns)]);
        write!(file, "{row}")
    })?;
    file.write_all(b", \"disputed\": ")?;
    write_list(&mut &mut *file, &missing.disputed, |file, row| {
        let index = row.index.as_ref().map(columns_to);
        let page = row.unreferenced.as_ref().map(columns_to);
        let row = json!([
            row.row_number,
            columns_to(&row.table),
            index,
            page,
            row.on_damaged_page
        ]);
        write!(file, "{row}")
    })?;
    let unconfirmed = missing.unconfirmed.as_ref().map(|one| {
        let ranges = one
            .ranges
            .iter()
            .map(|range| json!([range.first, range.last]));
        let spans = one.key_spans.iter();
        let spans = spans.map(|span| json!([columns_to(&span.first), columns_to(&span.last)]));
        json!({
            "columns": one.columns,
            "ranges": ranges.collect::<Vec<_>>(),
            "key_spans": spans.collect::<Vec<_>>(),
        })
    });
    write!(
        file,
        ", \"left_out\": {}, \"unconfirmed\": {}",
        missing.left_out,
        json!(unconfirmed)
    )?;
    file.write_all(b"}")
}

pub(super) fn write(path: &Path, report: &Repaired) -> io::Result<()> {
    folder::write(path, |file| {
        let settled = report
            .settled
            .as_ref()
            .map(|settled| json!({ "removed": settled.removed, "kept": settled.kept }));
        let put_back: Vec<_> = report
            .put_back
            .iter()
            .map(|one| json!([one.table, one.rows]))
            .collect();
        write!(
            file,
            "{{\"format\": {FORMAT},\n\"kept_copy\": {},\n\"kept_bytes\": {},\n\"emptied\": {},\n\
             \"reindexed\": {},\n\"renumbered\": {},\n\"put_back\": {},\n\"settled\": {},\n\
             \"missing\": ",
            json!(report.kept.name),
            report.kept.bytes,
            json!(report.emptied),
            json!(report.reindexed),
            json!(report.renumbered),
            json!(put_back),
            json!(settled)
        )?;
        write_list(file, &report.missing, write_missing)?;
        file.write_all(b"}")
    })
}

pub(super) fn read(path: &Path) -> io::Result<Repaired> {
    let file = match files::open_plain(path)? {
        Plain::File(file) => BufReader::new(file),
        Plain::Missing => return Err(io::ErrorKind::NotFound.into()),
        Plain::Odd => return Err(io::Error::other("the report of the repair isn't a file")),
    };
    let value: Value = serde_json::from_reader(file)?;
    from_value(&value).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} doesn't hold a report that this version can read",
                path.display()
            ),
        )
    })
}

fn from_value(value: &Value) -> Option<Repaired> {
    if value.get("format")?.as_u64()? != FORMAT {
        return None;
    }
    let name = value.get("kept_copy")?.as_str()?.to_owned();
    let settled = value.get("settled")?;
    Some(Repaired {
        kept: KeptCopy {
            made_at: kept::made_at(&name).unwrap_or(UNIX_EPOCH),
            name,
            bytes: value.get("kept_bytes")?.as_u64()?,
            kind: KeptKind::Database,
        },
        emptied: names_from(value.get("emptied")?)?,
        reindexed: names_from(value.get("reindexed")?)?,
        renumbered: names_from(value.get("renumbered")?)?,
        put_back: list_from(value.get("put_back")?, |one| {
            Some(PutBack {
                table: one.get(0)?.as_str()?.to_owned(),
                rows: one.get(1)?.as_u64()?,
            })
        })?,
        settled: if settled.is_null() {
            None
        } else {
            Some(Settled {
                removed: names_from(settled.get("removed")?)?,
                kept: names_from(settled.get("kept")?)?,
            })
        },
        missing: list_from(value.get("missing")?, |missing| {
            Some(Missing {
                table: missing.get("table")?.as_str()?.to_owned(),
                left_out: missing.get("left_out")?.as_u64()?,
                exact: missing.get("exact")?.as_bool()?,
                unconfirmed: match missing.get("unconfirmed")? {
                    Value::Null => None,
                    one => Some(Unconfirmed {
                        columns: names_from(one.get("columns")?)?,
                        ranges: list_from(one.get("ranges")?, range_from)?,
                        key_spans: list_from(one.get("key_spans")?, |span| {
                            Some(KeySpan {
                                first: columns_from(span.get(0)?)?,
                                last: columns_from(span.get(1)?)?,
                            })
                        })?,
                    }),
                },
                ranges: list_from(missing.get("ranges")?, range_from)?,
                key_ranges: list_from(missing.get("key_ranges")?, |range| {
                    Some(KeyRange {
                        after: key_from(range.get(0)?)?,
                        before: key_from(range.get(1)?)?,
                    })
                })?,
                rows: list_from(missing.get("rows")?, |row| {
                    Some(KnownRow {
                        row_number: number_from(row.get(0)?)?,
                        columns: columns_from(row.get(1)?)?,
                    })
                })?,
                disputed: list_from(missing.get("disputed")?, |row| {
                    Some(DisputedRow {
                        row_number: number_from(row.get(0)?)?,
                        table: columns_from(row.get(1)?)?,
                        index: key_from(row.get(2)?)?,
                        unreferenced: key_from(row.get(3)?)?,
                        on_damaged_page: row.get(4)?.as_bool()?,
                    })
                })?,
            })
        })?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_comes_back_as_it_was() {
        let columns = vec![
            ("a".to_owned(), Sql::Null),
            ("b\"".to_owned(), Sql::Integer(i64::MIN)),
            ("c".to_owned(), Sql::Real(-0.1)),
            ("d".to_owned(), Sql::Text("ä\n\u{0}".into())),
            ("e".to_owned(), Sql::Blob(vec![0, 255])),
        ];
        let report = Repaired {
            kept: KeptCopy {
                name: "20260714T101112Z-2".into(),
                made_at: kept::made_at("20260714T101112Z-2").unwrap(),
                bytes: 5,
                kind: KeptKind::Database,
            },
            missing: vec![
                Missing {
                    table: "one \"table\"".into(),
                    ranges: vec![RowRange {
                        first: Some(i64::MAX),
                        last: None,
                    }],
                    key_ranges: vec![KeyRange {
                        after: None,
                        before: Some(columns.clone()),
                    }],
                    disputed: vec![
                        DisputedRow {
                            row_number: Some(3),
                            table: columns.clone(),
                            index: None,
                            unreferenced: Some(columns.clone()),
                            on_damaged_page: false,
                        },
                        DisputedRow {
                            row_number: None,
                            table: Vec::new(),
                            index: Some(columns.clone()),
                            unreferenced: None,
                            on_damaged_page: true,
                        },
                    ],
                    rows: vec![
                        KnownRow {
                            row_number: None,
                            columns,
                        },
                        KnownRow {
                            row_number: Some(-1),
                            columns: Vec::new(),
                        },
                    ],
                    left_out: 0,
                    unconfirmed: Some(Unconfirmed {
                        columns: vec!["note".into()],
                        ranges: vec![RowRange {
                            first: Some(5),
                            last: Some(9),
                        }],
                        key_spans: vec![KeySpan {
                            first: vec![("k".into(), rusqlite::types::Value::Integer(1))],
                            last: Vec::new(),
                        }],
                    }),
                    exact: true,
                },
                Missing {
                    table: "other".into(),
                    ranges: Vec::new(),
                    key_ranges: Vec::new(),
                    rows: Vec::new(),
                    disputed: Vec::new(),
                    left_out: 400,
                    unconfirmed: None,
                    exact: false,
                },
            ],
            emptied: vec!["x".into()],
            reindexed: Vec::new(),
            renumbered: vec!["y".into(), "z".into()],
            put_back: vec![PutBack {
                table: "chats".into(),
                rows: 7,
            }],
            settled: Some(Settled::new(vec!["7".into()], Vec::new())),
        };
        let path = std::env::temp_dir().join(format!("cortexkit-report-{}", std::process::id()));
        write(&path, &report).unwrap();
        let read = read(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read.unwrap(), report);
    }
}
