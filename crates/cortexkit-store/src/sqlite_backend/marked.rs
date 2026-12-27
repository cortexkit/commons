//! Which older programs can go on with a database that a newer one migrated.
//!
//! Without this, a program can only refuse every store that is ahead of it, or
//! serve every one. The newest program knows better: most steps only add a table
//! or a column. It writes the last step that a program has to know into the
//! database, and the older program reads it there.

use rusqlite::{Connection, OptionalExtension};

use super::map_migration_error;
use crate::{causes, Migration, MigrationOutcome, StoreError};
use cortexkit_causes::Cause;

/// A step after which programs that don't know it can go on.
#[derive(Debug, Clone, Copy)]
pub struct HarmlessStep {
    pub version: u32,
    /// Why, for the next engineer: what the older program does with the change,
    /// and what the newer one does with rows that the older one wrote after it.
    pub because: &'static str,
}

/// A migration chain that names its harmless steps. Every other step counts as
/// one that a program has to know, so forgetting to name one is safe.
#[derive(Debug, Clone, Copy)]
pub struct MarkedChain<'a> {
    migrations: &'a [Migration],
    harmless: &'a [HarmlessStep],
}

/// What a program found in a database whose chain is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct MarkedOutcome {
    pub migrated: MigrationOutcome,
    /// The step that a program has to know, as the database says. `None` when it
    /// doesn't say, because no program with a marked chain has migrated it yet.
    pub needed: Option<u32>,
}

impl MarkedOutcome {
    /// Whether this program can use the database.
    pub fn can_serve(&self) -> bool {
        !self.migrated.store_ahead()
            || self
                .needed
                .is_some_and(|needed| needed <= self.migrated.chain_max)
    }

    /// The structured cause when this program can't use the database.
    pub fn cause(&self, module_id: &str) -> Option<Cause> {
        (!self.can_serve()).then(|| causes::database_newer(module_id))
    }
}

impl<'a> MarkedChain<'a> {
    pub const fn new(migrations: &'a [Migration], harmless: &'a [HarmlessStep]) -> Self {
        Self {
            migrations,
            harmless,
        }
    }

    /// The step that a program has to know after the whole chain: its last one
    /// that isn't harmless. Steps before the chain's first count as needed.
    ///
    /// This is the number for `stores` in `release-manifest.json`. For several
    /// chains in one database, take the sum.
    pub fn needed(&self) -> u32 {
        self.needed_up_to(u32::MAX)
    }

    /// Compare the database with this chain and change nothing. A read-only
    /// connection is enough, so a self-check can ask the same question.
    pub fn check(&self, conn: &Connection, namespace: &str) -> Result<MarkedOutcome, StoreError> {
        let read = || -> rusqlite::Result<MarkedOutcome> {
            let recorded = if has_table(conn, "cortexkit_schema_version")? {
                conn.query_row(
                    "SELECT COALESCE(MAX(version), 0) FROM cortexkit_schema_version \
                     WHERE namespace = ?1",
                    [namespace],
                    |row| row.get(0),
                )?
            } else {
                0
            };
            let chain_max = self.migrations.iter().map(|m| m.version).max().unwrap_or(0);
            Ok(MarkedOutcome {
                migrated: MigrationOutcome {
                    applied: 0,
                    recorded,
                    chain_max,
                },
                needed: stored(conn, namespace)?,
            })
        };
        read().map_err(|error| map_migration_error(error, None))
    }

    pub(super) fn migrations(&self) -> &'a [Migration] {
        self.migrations
    }

    /// The step that a program has to know when the chain has run up to `step`.
    pub(super) fn needed_up_to(&self, step: u32) -> u32 {
        self.migrations
            .iter()
            .map(|m| m.version)
            .filter(|version| *version <= step && !self.is_harmless(*version))
            .max()
            // A chain can begin later than at step 1. Nobody said that what came
            // before it is harmless.
            .unwrap_or_else(|| {
                let first = self.migrations.iter().map(|m| m.version).min();
                first.map_or(0, |first| first.saturating_sub(1)).min(step)
            })
    }

    pub(super) fn validate(&self) -> Result<(), StoreError> {
        let wrong = self.harmless.iter().find(|step| {
            step.because.trim().is_empty()
                || !self.migrations.iter().any(|m| m.version == step.version)
        });
        match wrong {
            None => Ok(()),
            Some(step) => Err(StoreError::Migration(format!(
                "harmless step {} isn't in the chain or gives no reason",
                step.version
            ))),
        }
    }

    fn is_harmless(&self, version: u32) -> bool {
        self.harmless.iter().any(|step| step.version == version)
    }
}

/// Called in the transaction of the step, so the two can't come apart.
pub(super) fn step_applied(
    conn: &Connection,
    namespace: &str,
    version: u32,
    marks: Option<MarkedChain<'_>>,
) -> rusqlite::Result<()> {
    let needed = match marks {
        Some(chain) => !chain.is_harmless(version),
        // Nobody marked this chain. A program that did, earlier or later, left a
        // number behind that would now be too low.
        None => stored(conn, namespace)?.is_some(),
    };
    if needed {
        write(conn, namespace, version)?;
    }
    Ok(())
}

pub(super) fn write(conn: &Connection, namespace: &str, needed: u32) -> rusqlite::Result<()> {
    // Most starts change nothing, and then nothing is written.
    if stored(conn, namespace)? == Some(needed) {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS cortexkit_schema_needed (\
             namespace TEXT PRIMARY KEY, \
             version INTEGER NOT NULL\
         )",
    )?;
    conn.execute(
        "INSERT INTO cortexkit_schema_needed (namespace, version) VALUES (?1, ?2) \
         ON CONFLICT (namespace) DO UPDATE SET version = excluded.version",
        rusqlite::params![namespace, needed],
    )?;
    Ok(())
}

fn stored(conn: &Connection, namespace: &str) -> rusqlite::Result<Option<u32>> {
    if !has_table(conn, "cortexkit_schema_needed")? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT version FROM cortexkit_schema_needed WHERE namespace = ?1",
        [namespace],
        |row| row.get(0),
    )
    .optional()
}

fn has_table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
}
