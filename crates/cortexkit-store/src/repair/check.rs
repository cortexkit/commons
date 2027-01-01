//! What SQLite itself says about the damaged database. It sees less than
//! [`tree`](super::tree) does, but it is a second opinion that shares none of
//! its mistakes: what SQLite reports and the trees don't explain is doubt.

use std::{collections::HashSet, path::PathBuf};

use rusqlite::{config::DbConfig, Connection, OpenFlags};

use super::{copy::Copies, schema::Table};

pub(super) struct Checker {
    /// Only empty while it is dropped.
    conn: Option<Connection>,
    /// The `-wal` that SQLite makes when the copy has none.
    made: Option<PathBuf>,
}

impl Drop for Checker {
    fn drop(&mut self) {
        drop(self.conn.take());
        if let Some(made) = &self.made {
            let _ = std::fs::remove_file(made);
        }
    }
}

/// What one check of a table found.
#[derive(Debug, Default)]
pub(super) struct Complaints {
    /// About the table itself, not about its indexes.
    pub(super) own: Vec<String>,
    /// About anything at all.
    pub(super) any: bool,
}

impl Checker {
    /// Open the copy. Nothing is written to it: the connection takes queries
    /// only, SQLite keeps the index of the `-wal` in memory, and it may not copy
    /// the `-wal` into the database at the end. It isn't opened as a file that
    /// can't be written, because SQLite then ignores CHECK constraints.
    pub(super) fn open(copies: &Copies) -> rusqlite::Result<Self> {
        let conn =
            Connection::open_with_flags(&copies.database.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        conn.pragma_update(None, "query_only", true)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        // With this, SQLite reads a file that is shorter than its header says.
        // Nothing can write to the schema: the connection is for queries only.
        conn.pragma_update(None, "writable_schema", true)?;
        Ok(Self {
            conn: Some(conn),
            made: copies.wal.is_none().then(|| copies.wal_path()),
        })
    }

    /// SQLite's lines, and the error that ended the check early. It stops where a
    /// page of an index leads nowhere, after it has looked at every tree.
    fn check(&self, table: Option<&str>) -> (Vec<String>, Option<String>) {
        let mut lines = Vec::new();
        let add = |row: &rusqlite::Row<'_>| {
            let text: String = row.get(0)?;
            lines.extend(
                text.lines()
                    .filter(|line| !line.starts_with("*** in database") && *line != "ok")
                    .map(str::to_owned),
            );
            Ok(())
        };
        let ended = match (&self.conn, table) {
            (Some(conn), Some(table)) => conn.pragma(None, "integrity_check", table, add),
            (Some(conn), None) => conn.pragma_query(None, "integrity_check", add),
            (None, _) => Ok(()),
        };
        let failed = ended
            .err()
            .map(|error| format!("SQLite can't check it: {error}"));
        (lines, failed)
    }

    /// Whether SQLite finds nothing wrong with the whole database.
    pub(super) fn finds_nothing(&self) -> bool {
        self.check(None) == (Vec::new(), None)
    }

    /// What SQLite says about a table or a virtual table.
    pub(super) fn lines(&self, table: &str) -> Vec<String> {
        let (mut lines, failed) = self.check(Some(table));
        lines.extend(failed);
        lines
    }

    /// What SQLite says about an ordinary table. `index_pages` are the damaged
    /// pages of its indexes: some of SQLite's lines name only a page.
    pub(super) fn table(&self, table: &Table, index_pages: &HashSet<u32>) -> Complaints {
        let (mut lines, failed) = self.check(Some(&table.name));
        let about_index = |line: &String| {
            let tree = line
                .strip_prefix("Tree ")
                .and_then(|rest| rest.split(' ').next())
                .and_then(|root| root.parse::<u32>().ok());
            if let Some(tree) = tree {
                return tree != table.root;
            }
            let page = line
                .rsplit_once(" page ")
                .and_then(|(_, page)| page.trim().parse::<u32>().ok());
            if let Some(page) = page {
                return index_pages.contains(&page);
            }
            // These compare the table with an index. `compare` does the same,
            // row by row, and leaves out what isn't readable.
            [
                " missing from index ",
                "wrong # of entries in index ",
                "non-unique entry in index ",
                " values differ from index ",
                "rowid not at end-of-record for row ",
            ]
            .iter()
            .any(|part| line.contains(part))
        };
        let any = !lines.is_empty() || failed.is_some();
        // The trees are checked first, so an error behind that is about the
        // damaged index. Without one, it can only be about the table.
        if index_pages.is_empty() {
            lines.extend(failed);
        }
        Complaints {
            any,
            own: lines
                .into_iter()
                .filter(|line| !about_index(line))
                .collect(),
        }
    }
}
