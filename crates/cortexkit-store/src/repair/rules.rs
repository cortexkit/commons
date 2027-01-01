//! Whether a program's rules fit its database. For the program's tests.

use rusqlite::Connection;

use super::{schema, RepairRules, TableKind};
use crate::{sqlite_backend::map_sqlite_error, StoreError};

/// Where rules and database don't fit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RuleGaps {
    /// Tables without a rule. Each of them would end a repair.
    pub tables_without_rule: Vec<String>,
    /// Rules without a table. For a promise, that would end a repair.
    pub rules_without_table: Vec<String>,
    /// A hint, not a mistake: promise tables without an index over all their
    /// rows. When another table loses a page that leads to others, these can put
    /// such a table in doubt, which ends the repair. An index that isn't partial
    /// (a UNIQUE constraint makes one, too) settles it. A table that a CHECK keeps
    /// to one row needs none. Other tables from which people delete should have such
    /// an index as well: without it, an old page brings deleted rows back unseen.
    pub promises_without_full_index: Vec<String>,
}

impl RuleGaps {
    /// Every table has a rule, and every rule a table.
    pub fn is_empty(&self) -> bool {
        self.tables_without_rule.is_empty() && self.rules_without_table.is_empty()
    }
}

/// Compare a program's rules with a healthy database of that program, for
/// example one that its test has just made with all its migrations.
///
/// Fails when the database has something in it that a repair can't handle, such
/// as a virtual table of a module that this crate doesn't know. Such a database
/// could never be repaired, so a program's test should hear of it.
pub fn check_rules(conn: &Connection, rules: &dyn RepairRules) -> Result<RuleGaps, StoreError> {
    let refused = |refusal: super::RepairRefusal| StoreError::Backend(refusal.to_string());
    let entries = schema::entries_of(conn).map_err(map_sqlite_error)?;
    let sorted = schema::sort(&entries, rules).map_err(refused)?;
    let mut gaps = RuleGaps {
        tables_without_rule: sorted.unknown.clone(),
        rules_without_table: schema::without_table(&entries, rules)
            .map(|rule| rule.name.to_owned())
            .collect(),
        promises_without_full_index: Vec::new(),
    };
    if gaps.tables_without_rule.is_empty() {
        let schema = schema::describe(&entries, sorted, 4).map_err(refused)?;
        gaps.promises_without_full_index = schema
            .tables
            .iter()
            .filter(|table| {
                table.role == schema::Role::Rule(TableKind::Promise)
                    && !table.is_own()
                    && !table.has_full_index()
            })
            .map(|table| table.name.clone())
            .collect();
    }
    Ok(gaps)
}
