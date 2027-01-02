//! Which tables a database of an older version of the program has.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension};

use super::{refusal, schema, RepairRefusal};
use crate::{
    sqlite_backend::{map_sqlite_error, run_migrations},
    Migration, StoreError,
};

/// The migrations of one namespace, as the program gives them to
/// [`SqliteStore::migrate`](crate::SqliteStore::migrate).
#[derive(Debug, Clone, Copy)]
pub struct Steps<'a> {
    pub namespace: &'a str,
    pub migrations: &'a [Migration],
}

pub(super) fn missing(table: &str, detail: impl std::fmt::Display) -> RepairRefusal {
    RepairRefusal::new(refusal::MISSING_TABLE, Some(table), detail.to_string())
}

/// Refuse unless the steps up to the recorded version leave a database without
/// these tables, too.
///
/// `new` has the rows of this crate's own tables. They are promises: if the
/// recorded version is missing or in doubt, the repair ends for that reason,
/// whatever it has excused here.
pub(super) fn explain(
    absent: &[&'static str],
    new: &Connection,
    steps: &[Steps<'_>],
) -> Result<(), RepairRefusal> {
    let Some(first) = absent.first() else {
        return Ok(());
    };
    let recorded = recorded(new, steps).map_err(|error| missing(first, error))?;
    // A database always has a version as soon as the program has made a table.
    if recorded.iter().all(|version| *version == 0) {
        return Err(missing(first, "no version is recorded"));
    }
    let tables = tables_at(steps, &recorded).map_err(|error| missing(first, error))?;
    match absent
        .iter()
        .find(|name| tables.contains(&name.to_ascii_lowercase()))
    {
        Some(name) => Err(missing(
            name,
            format_args!("it doesn't exist, and a database of version {recorded:?} has it"),
        )),
        None => Ok(()),
    }
}

/// The version that the database names for each namespace, 0 for none.
fn recorded(conn: &Connection, steps: &[Steps<'_>]) -> rusqlite::Result<Vec<u32>> {
    let is_there: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'cortexkit_schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if is_there.is_none() {
        return Ok(vec![0; steps.len()]);
    }
    let mut version = conn.prepare(
        "SELECT COALESCE(MAX(version), 0) FROM cortexkit_schema_version WHERE namespace = ?1",
    )?;
    steps
        .iter()
        .map(|steps| version.query_row([steps.namespace], |row| row.get(0)))
        .collect()
}

/// A new database in memory, made with the steps up to the given version of each
/// namespace.
pub(super) fn made_at(steps: &[Steps<'_>], versions: &[u32]) -> Result<Connection, StoreError> {
    let mut conn = Connection::open_in_memory().map_err(map_sqlite_error)?;
    for (steps, version) in steps.iter().zip(versions) {
        let mut until: Vec<Migration> = steps.migrations.to_vec();
        until.retain(|step| step.version <= *version);
        run_migrations(&mut conn, steps.namespace, &until, None)?;
    }
    Ok(conn)
}

/// The names of the tables of such a database, in lower case.
fn tables_at(steps: &[Steps<'_>], versions: &[u32]) -> Result<BTreeSet<String>, StoreError> {
    let conn = made_at(steps, versions)?;
    let entries = schema::entries_of(&conn).map_err(map_sqlite_error)?;
    let tables = entries.iter().filter(|entry| entry.is_table());
    Ok(tables
        .map(|entry| entry.name.to_ascii_lowercase())
        .collect())
}

/// The tables that some step has made and a later one has removed for good.
pub(super) fn removed(steps: &[Steps<'_>]) -> Result<BTreeSet<String>, StoreError> {
    let mut made = BTreeSet::new();
    let mut left = BTreeSet::new();
    for steps in steps.chunks(1) {
        for step in steps[0].migrations {
            made.append(&mut tables_at(steps, &[step.version])?);
        }
        left.append(&mut tables_at(steps, &[u32::MAX])?);
    }
    Ok(&made - &left)
}
