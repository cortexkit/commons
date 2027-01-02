//! Whether a program's rules fit its database. For the program's tests.

use rusqlite::Connection;

use super::{schema, steps, RepairRules, TableKind};
use crate::{sqlite_backend::map_sqlite_error, StoreError};

/// Where rules and database don't fit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RuleGaps {
    /// Tables without a rule. Each of them would end a repair.
    pub tables_without_rule: Vec<String>,
    /// Rules without a table. For a promise, that would end a repair. Not for a
    /// table that a later one of the [`steps`](RepairRules::steps) has removed.
    pub rules_without_table: Vec<String>,
    /// The rules name no [`steps`](RepairRules::steps). A database that a later
    /// version of the program would still have to bring up to date may then not be
    /// repairable. Once a version is public, its database needs them.
    pub no_steps: bool,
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
        no_steps: rules.steps().is_empty(),
        promises_without_full_index: Vec::new(),
    };
    if !gaps.rules_without_table.is_empty() {
        let removed = steps::removed(rules.steps())?;
        gaps.rules_without_table
            .retain(|name| !removed.contains(&name.to_ascii_lowercase()));
    }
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

/// Do the same for the databases of older versions: one after each step of
/// `namespace` from `oldest` to the last, for example since the first public
/// version. The other namespaces are complete.
///
/// A promise that isn't there yet or no longer is no gap, because a repair
/// doesn't miss it either. All databases are made in memory from
/// [`steps`](RepairRules::steps), so they are empty.
pub fn check_rules_since(
    rules: &dyn RepairRules,
    namespace: &str,
    oldest: u32,
) -> Result<Vec<(u32, RuleGaps)>, StoreError> {
    let steps = rules.steps();
    let Some(chain) = steps.iter().position(|steps| steps.namespace == namespace) else {
        return Err(StoreError::Backend(format!(
            "the rules name no steps for {namespace:?}"
        )));
    };
    let mut versions: Vec<u32> = steps
        .iter()
        .map(|steps| steps.migrations.iter().map(|step| step.version).max())
        .map(Option::unwrap_or_default)
        .collect();
    let mut wanted: Vec<u32> = steps[chain]
        .migrations
        .iter()
        .map(|step| step.version)
        .filter(|version| *version >= oldest)
        .collect();
    wanted.sort_unstable();
    let mut all = Vec::new();
    for version in wanted {
        versions[chain] = version;
        let mut gaps = check_rules(&steps::made_at(steps, &versions)?, rules)?;
        // Made from the steps, so they explain every table that isn't there.
        gaps.rules_without_table.clear();
        all.push((version, gaps));
    }
    Ok(all)
}
