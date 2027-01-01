//! Damages databases on purpose, for tests: this crate's own and those of the
//! programs that use [`repair`](super). Behind the feature `test-support`.
//!
//! A program's test makes a database with its own migrations and data, reads its
//! [`Contents`], damages it with a [`Damager`], repairs it and asks
//! [`Contents::differences`] whether every row is either as it was or named in
//! the report.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
};

use rusqlite::{
    config::DbConfig,
    types::{Value, ValueRef},
    Connection, OpenFlags,
};

use super::{
    record::{compare_values, Collation},
    KeyRange, KnownRow, Missing, Repaired,
};
use crate::damage::{points::armed, with_suffix};

/// Name one of [`STOPS`] in this environment variable, and the process ends
/// there without running destructors, as if it had been killed.
pub const STOP_AT: &str = armed::STOP_AT;
/// The exit code of a process that ended at such a point.
pub const STOPPED: i32 = armed::STOPPED;

/// Every point at which a repair can be cut, in order. From
/// [`FIRST_IN_EXCHANGE`] on, the next open finishes the repair, if nobody has
/// written to the damaged database since; before, it removes what is left of it.
pub const STOPS: &[&str] = &[
    "begin: the folder is there",
    "begin: the folder is marked",
    "copy: the database is copied",
    "copy: everything is copied",
    "build: the new file is there",
    "build: the rows are copied",
    "build: the indexes are made",
    "build: everything readable is in it",
    "build: the program has decided",
    "build: the new file is synced",
    "build: the new database is checked",
    FIRST_IN_EXCHANGE,
    "exchange: the copy is kept",
    "exchange: the -wal is in the database",
    "exchange: the -shm is gone",
    "exchange: the -wal is gone",
    IN_PLACE,
    "exchange: the new database is in place",
    "exchange: the note is finished",
];
/// The first of [`STOPS`] after which a repair is finished instead of dropped.
pub const FIRST_IN_EXCHANGE: &str = "exchange: the note is written";
/// The first of [`STOPS`] at which the new database has the damaged one's name.
pub const IN_PLACE: &str = "exchange: the new database has the name";

/// Every point at which [`StoreLease::restore_database`](crate::StoreLease::restore_database)
/// can be cut, in order.
pub const RESTORE_STOPS: &[&str] = &[
    "restore: the backup is copied",
    "restore: the old database has a second name",
    "restore: the placeholder has the name",
    "restore: a file beside it is moved",
    RESTORED,
];
/// The first of [`RESTORE_STOPS`] at which the backup has the database's name.
pub const RESTORED: &str = "restore: the backup has the name";
/// Where a restore can fail before that, for [`with_full_disk_at`].
pub const RESTORE_FAILS: &[&str] = &[
    "restore: the backup is copied",
    "restore: the placeholder takes the name",
    "restore: the backup takes the name",
];
/// Where it can fail after that.
pub const RESTORE_UNCONFIRMED: &str = "restore: the new name is synced";

/// From now on, this crate can't read any of these bytes of the file at `path`,
/// as if the disk had a bad sector there. For the whole process; other files and
/// SQLite itself aren't affected.
pub fn make_unreadable(path: &Path, bytes: Range<u64>) {
    armed::make_unreadable(path, bytes);
}

/// How much this crate has read on this thread without SQLite.
pub fn bytes_read() -> u64 {
    armed::bytes_read()
}

/// From now on, a repair finds this much free space in the store's directory.
pub fn limit_free_space(directory: &Path, bytes: u64) {
    armed::limit_free_space(directory, bytes);
}

/// Where the disk can be full, for [`with_full_disk_at`].
pub const FULL: &[&str] = &[
    "copy: a file",
    "exchange: the copy gets its place",
    "exchange: the -wal goes into the database",
    "exchange: the new database takes its place",
];

/// Where a step can fail after the new database has taken its place, for
/// [`with_full_disk_at`]. The repair isn't finished then, and the next open goes
/// on.
pub const FAILS_IN_PLACE: &[&str] = &[
    "exchange: the new name is synced",
    "exchange: the note gets its last name",
];

/// Run something while the disk is full at one of [`FULL`], [`FAILS_IN_PLACE`] or
/// [`RESTORE_FAILS`].
pub fn with_full_disk_at<T>(point: &'static str, during: impl FnOnce() -> T) -> T {
    armed::fill_disk_at(Some(point));
    let result = during();
    armed::fill_disk_at(None);
    result
}

/// Run something while the file system doesn't answer whether `path` exists or
/// what it is. Only this crate's questions fail. SQLite asks the file system on its
/// own and still gets an answer.
pub fn with_no_answer_about<T>(path: &Path, during: impl FnOnce() -> T) -> T {
    armed::make_unknown(Some(path.to_path_buf()));
    let result = during();
    armed::make_unknown(None);
    result
}

/// The moment before an exchange, or the end of one that was cut, takes SQLite's
/// lock on the database. For [`with_somebody_at`].
pub const BEFORE_LOCK: &str = "exchange: before the lock";

/// On Windows, the moment after somebody has kept the new database from taking its
/// place, before the repair tries again. For [`with_somebody_at`].
pub const RENAME_REFUSED: &str = "exchange: the rename was refused";

/// Run something, and let somebody else act once when it comes to
/// [`BEFORE_LOCK`], [`RENAME_REFUSED`] or one of [`STOPS`].
pub fn with_somebody_at<T>(
    point: &'static str,
    acts: impl FnOnce() + 'static,
    during: impl FnOnce() -> T,
) -> T {
    armed::meanwhile_at(Some((point, Box::new(acts))));
    let result = during();
    armed::meanwhile_at(None);
    result
}

/// Run something while SQLite finds the disk full as soon as a new database has
/// more than this many pages.
pub fn with_room_for<T>(pages: u32, during: impl FnOnce() -> T) -> T {
    armed::limit_pages(Some(pages));
    let result = during();
    armed::limit_pages(None);
    result
}

/// What this crate does to files on this thread while `during` runs, as far as
/// its order matters after a power cut: each sync, rename and removal with the
/// path. What SQLite does isn't among it.
pub fn file_steps<T>(during: impl FnOnce() -> T) -> (T, Vec<(&'static str, PathBuf)>) {
    armed::record(during)
}

/// Pseudo-random numbers that are the same for the same seed.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    /// Begin a series.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number, any of 64 bits.
    pub fn number(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `end`, or 0 when `end` is 0.
    pub fn below(&mut self, end: usize) -> usize {
        match end {
            0 => 0,
            end => (self.number() % end as u64) as usize,
        }
    }

    /// One of the items.
    pub fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        items.get(self.below(items.len())).copied()
    }

    /// Bytes that mean nothing.
    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(len + 8);
        while bytes.len() < len {
            bytes.extend_from_slice(&self.number().to_le_bytes());
        }
        bytes.truncate(len);
        bytes
    }
}

/// What a page of a database is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageUse {
    /// Holds rows of a table or entries of an index.
    Leaf,
    /// Leads to other pages of a table or an index.
    Inner,
    /// Holds a part of a long value.
    Overflow,
    /// Isn't used: it is in the list of free pages.
    Free,
    /// SQLite uses it for itself, as a map of the other pages.
    Internal,
}

/// A page of a healthy database.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageFacts {
    /// Its number; the first page of the file is 1.
    pub page: u32,
    /// The table or index it belongs to; `sqlite_schema` for the table of
    /// tables, and empty for a page that belongs to none.
    pub owner: String,
    /// What it is for.
    pub usage: PageUse,
}

/// Damages a closed database file. What it does depends on nothing but the file
/// and the seed.
#[derive(Debug)]
pub struct Damager {
    path: PathBuf,
    page_size: usize,
    /// Every page, as SQLite described the database before any damage.
    pub pages: Vec<PageFacts>,
    /// Chooses pages and makes noise.
    pub random: Random,
}

fn sql(error: rusqlite::Error) -> io::Error {
    io::Error::other(error)
}

/// The list of free pages of a healthy database file.
fn free_pages(file: &[u8], page_size: usize) -> io::Result<BTreeSet<u32>> {
    let number = |at: usize| -> io::Result<u32> {
        let bytes = file.get(at..at + 4).ok_or(io::ErrorKind::UnexpectedEof)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let mut free = BTreeSet::new();
    let mut trunk = number(32)?;
    while trunk != 0 && free.insert(trunk) {
        let at = (trunk as usize - 1) * page_size;
        for nth in 0..number(at + 4)? as usize {
            free.insert(number(at + 8 + 4 * nth)?);
        }
        trunk = number(at)?;
    }
    Ok(free)
}

impl Damager {
    /// Look at a healthy, closed database.
    pub fn new(path: &Path, seed: u64) -> io::Result<Self> {
        let conn =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(sql)?;
        let page_size: u32 = conn
            .query_row("PRAGMA page_size", [], |row| row.get(0))
            .map_err(sql)?;
        let count: u32 = conn
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .map_err(sql)?;
        let mut pages: Vec<PageFacts> = conn
            .prepare("SELECT pageno, name, pagetype FROM dbstat ORDER BY pageno")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| {
                        Ok(PageFacts {
                            page: row.get(0)?,
                            owner: row.get(1)?,
                            usage: match row.get::<_, String>(2)?.as_str() {
                                "internal" => PageUse::Inner,
                                "leaf" => PageUse::Leaf,
                                _ => PageUse::Overflow,
                            },
                        })
                    })?
                    .collect()
            })
            .map_err(sql)?;
        let used: BTreeSet<u32> = pages.iter().map(|page| page.page).collect();
        let free = free_pages(&std::fs::read(path)?, page_size as usize)?;
        pages.extend(
            (1..=count)
                .filter(|page| !used.contains(page))
                .map(|page| PageFacts {
                    page,
                    owner: String::new(),
                    usage: match free.contains(&page) {
                        true => PageUse::Free,
                        false => PageUse::Internal,
                    },
                }),
        );
        pages.sort_by_key(|page| page.page);
        Ok(Self {
            path: path.to_path_buf(),
            page_size: page_size as usize,
            pages,
            random: Random::new(seed),
        })
    }

    /// The pages of a table or an index with this use.
    pub fn pages_of(&self, owner: &str, usage: PageUse) -> Vec<u32> {
        self.pages
            .iter()
            .filter(|page| page.owner == owner && page.usage == usage)
            .map(|page| page.page)
            .collect()
    }

    /// One of the pages of a table or an index with this use.
    pub fn any_page_of(&mut self, owner: &str, usage: PageUse) -> Option<u32> {
        let pages = self.pages_of(owner, usage);
        self.random.pick(&pages)
    }

    /// Whether a part of a long value is its last one. Zeros in it can't be told
    /// from a value that ends in zeros.
    pub fn is_last_part(&self, page: u32) -> io::Result<bool> {
        Ok(self.read(page)?[..4] == [0; 4])
    }

    fn file(&self) -> io::Result<File> {
        OpenOptions::new().read(true).write(true).open(&self.path)
    }

    /// Where a page's bytes are in the file.
    pub fn bytes_of(&self, page: u32) -> Range<u64> {
        let start = u64::from(page - 1) * self.page_size as u64;
        start..start + self.page_size as u64
    }

    /// A page's content.
    pub fn read(&self, page: u32) -> io::Result<Vec<u8>> {
        let mut file = self.file()?;
        file.seek(SeekFrom::Start(self.bytes_of(page).start))?;
        let mut content = vec![0; self.page_size];
        file.read_exact(&mut content)?;
        Ok(content)
    }

    /// Replace a page's content.
    pub fn write(&self, page: u32, content: &[u8]) -> io::Result<()> {
        let mut file = self.file()?;
        file.seek(SeekFrom::Start(self.bytes_of(page).start))?;
        file.write_all(content)
    }

    /// Fill a page with zeros.
    pub fn zeros(&self, page: u32) -> io::Result<()> {
        self.write(page, &vec![0; self.page_size])
    }

    /// Fill a page with noise.
    pub fn noise(&mut self, page: u32) -> io::Result<()> {
        let noise = self.random.bytes(self.page_size);
        self.write(page, &noise)
    }

    /// Exchange the content of two pages.
    pub fn swap(&self, a: u32, b: u32) -> io::Result<()> {
        let (first, second) = (self.read(a)?, self.read(b)?);
        self.write(a, &second)?;
        self.write(b, &first)
    }

    /// Cut the file behind this many pages.
    pub fn cut(&self, pages: u32) -> io::Result<()> {
        self.file()?
            .set_len(u64::from(pages) * self.page_size as u64)
    }

    /// Make one entry of a page of a table or an index lead elsewhere in the
    /// page.
    pub fn wrong_cell_pointer(&mut self, page: u32) -> io::Result<()> {
        let mut content = self.read(page)?;
        let start = if page == 1 { 100 } else { 0 };
        let inner = matches!(content[start], 2 | 5);
        let pointers = start + if inner { 12 } else { 8 };
        let count = usize::from(u16::from_be_bytes([content[start + 3], content[start + 4]]));
        let at = pointers + 2 * self.random.below(count);
        let old = [content[at], content[at + 1]];
        while content[at..at + 2] == old {
            let place = self.random.below(self.page_size) as u16;
            content[at..at + 2].copy_from_slice(&place.to_be_bytes());
        }
        self.write(page, &content)
    }

    /// Make an inner page lead to another page than its child.
    pub fn wrong_child(&mut self, page: u32, instead: u32) -> io::Result<()> {
        let mut content = self.read(page)?;
        let start = if page == 1 { 100 } else { 0 };
        let count = usize::from(u16::from_be_bytes([content[start + 3], content[start + 4]]));
        let nth = self.random.below(count + 1);
        let at = if nth == count {
            start + 8
        } else {
            let pointer = start + 12 + 2 * nth;
            usize::from(u16::from_be_bytes([content[pointer], content[pointer + 1]]))
        };
        content[at..at + 4].copy_from_slice(&instead.to_be_bytes());
        self.write(page, &content)
    }
}

/// Write to a database and leave its `-wal` behind, as a killed program does.
pub fn leave_wal(
    path: &Path,
    write: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> io::Result<()> {
    let run = || -> rusqlite::Result<()> {
        let conn = Connection::open(path)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        conn.pragma_update(None, "wal_autocheckpoint", 0)?;
        write(&conn)
    };
    run().map_err(sql)
}

/// One entry of a `-wal`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WalEntry {
    /// The page that it holds.
    pub page: u32,
    /// It ends a transaction.
    pub commits: bool,
    /// Where its 24-byte header is in the file.
    pub header: Range<u64>,
    /// Where its page is in the file.
    pub content: Range<u64>,
}

/// The entries of the `-wal` beside a database, damaged ones included.
pub fn wal_entries(database: &Path) -> io::Result<Vec<WalEntry>> {
    let bytes = std::fs::read(with_suffix(database, "-wal"))?;
    let number =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if bytes.len() < 32 {
        return Ok(Vec::new());
    }
    let size = 24 + number(8) as usize;
    Ok((0..(bytes.len() - 32) / size)
        .map(|nth| {
            let at = 32 + nth * size;
            WalEntry {
                page: number(at),
                commits: number(at + 4) != 0,
                header: at as u64..at as u64 + 24,
                content: at as u64 + 24..(at + size) as u64,
            }
        })
        .collect())
}

/// Fill a part of the `-wal` beside a database with noise.
pub fn damage_wal(database: &Path, bytes: Range<u64>, random: &mut Random) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .open(with_suffix(database, "-wal"))?;
    file.seek(SeekFrom::Start(bytes.start))?;
    file.write_all(&random.bytes((bytes.end - bytes.start) as usize))
}

/// A value without any loss: text that isn't valid UTF-8 becomes a blob.
fn exactly(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Text(text) => match std::str::from_utf8(text) {
            Ok(text) => Value::Text(text.to_owned()),
            Err(_) => Value::Blob(text.to_vec()),
        },
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => Value::Integer(number),
        ValueRef::Real(number) => Value::Real(number),
        ValueRef::Blob(blob) => Value::Blob(blob.to_vec()),
    }
}

/// One row: its row number, if its table has them, and its values.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Row {
    /// `None` in a `WITHOUT ROWID` table.
    pub number: Option<i64>,
    /// Every column with its name.
    pub values: Vec<(String, Value)>,
}

impl Row {
    /// The value of a column.
    pub fn column(&self, name: &str) -> Option<&Value> {
        self.values
            .iter()
            .find(|(column, _)| column == name)
            .map(|(_, value)| value)
    }
}

/// The rows of one table, by a text that names the row.
type Rows = BTreeMap<String, Row>;

/// A column of the key of a `WITHOUT ROWID` table and how it is ordered.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    column: String,
    collation: Collation,
    descending: bool,
}

/// Every row of every table of a database, and the counters of its AUTOINCREMENT
/// tables.
#[derive(Debug, Clone, PartialEq)]
pub struct Contents {
    tables: BTreeMap<String, Rows>,
    keys: BTreeMap<String, Vec<Key>>,
}

const COUNTERS: &str = "sqlite_sequence";

impl Contents {
    /// Read a healthy database. Of the tables of a virtual table, only the
    /// content and the settings of an FTS5 table are read: the rest is made from
    /// the content, and a repair can make it in another way. The table with the
    /// mark of a repair, which every repair writes anew, is left out. Statistics of
    /// `ANALYZE` are left out, too.
    pub fn read(path: &Path) -> io::Result<Self> {
        let conn = Connection::open(path).map_err(sql)?;
        Self::read_from(&conn).map_err(sql)
    }

    /// The same for an open connection.
    pub fn read_from(conn: &Connection) -> rusqlite::Result<Self> {
        let mut contents = Self {
            tables: BTreeMap::new(),
            keys: BTreeMap::new(),
        };
        let tables: Vec<(String, bool)> = conn
            .prepare(
                "SELECT name, wr FROM pragma_table_list WHERE schema = 'main' \
                 AND name <> 'cortexkit_repair' \
                 AND (name = 'sqlite_sequence' OR name NOT LIKE 'sqlite\\_%' ESCAPE '\\') \
                 AND (type = 'table' OR (type = 'shadow' AND (name LIKE '%\\_content' ESCAPE '\\' \
                                                              OR name LIKE '%\\_config' ESCAPE '\\')))",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (table, keyed) in tables {
            let key = if table == COUNTERS {
                vec![Key {
                    column: "name".into(),
                    collation: Collation::Binary,
                    descending: false,
                }]
            } else if keyed {
                key_of(conn, &table)?
            } else {
                Vec::new()
            };
            let has_numbers = key.is_empty();
            let columns: Vec<String> = conn
                .prepare("SELECT name FROM pragma_table_info(?1)")?
                .query_map([&table], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            // A column can have the name under which SQLite gives the row number.
            let number = ["rowid", "_rowid_", "oid"]
                .into_iter()
                .find(|alias| !columns.iter().any(|name| name.eq_ignore_ascii_case(alias)));
            let selected = match number {
                Some(number) if has_numbers => format!("{number}, *"),
                None if has_numbers => {
                    return Err(rusqlite::Error::InvalidColumnName(format!(
                        "{table} hides its row number"
                    )))
                }
                _ => "*".to_owned(),
            };
            let mut statement = conn.prepare(&format!("SELECT {selected} FROM \"{table}\""))?;
            let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
            let mut rows = Rows::new();
            let mut found = statement.query([])?;
            while let Some(row) = found.next()? {
                let mut values = Vec::with_capacity(names.len());
                for (nth, name) in names.iter().enumerate() {
                    values.push((name.clone(), exactly(row.get_ref(nth)?)));
                }
                let number = if has_numbers {
                    values.remove(0);
                    Some(row.get(0)?)
                } else {
                    None
                };
                let row = Row { number, values };
                if let Some(other) = rows.insert(row.name(&key), row) {
                    return Err(rusqlite::Error::InvalidColumnName(format!(
                        "two rows of {table} have the name of {other:?}"
                    )));
                }
            }
            contents.keys.insert(table.clone(), key);
            contents.tables.insert(table, rows);
        }
        Ok(contents)
    }

    /// The rows of a table.
    pub fn rows(&self, table: &str) -> impl Iterator<Item = &Row> {
        self.tables.get(table).into_iter().flat_map(Rows::values)
    }

    /// Compare a repaired database with this healthy original. Every row must be
    /// exactly as it was, or be named as missing or in dispute, or belong to an
    /// emptied table, or be one that the program removed or changed when it
    /// settled: `settled` says so for a table's row. A row that the original
    /// doesn't have must be explained by `settled` or be in dispute, too. A
    /// counter must be as it was, or larger and named. Returns what isn't
    /// explained.
    pub fn differences(
        &self,
        repaired: &Contents,
        report: &Repaired,
        settled: &dyn Fn(&str, &Row) -> bool,
    ) -> Vec<String> {
        let mut found = Vec::new();
        let none = Rows::new();
        let named =
            |table: &str, name: &str| table == name || table.strip_suffix("_content") == Some(name);
        for (table, rows) in &self.tables {
            let new = repaired.tables.get(table).unwrap_or(&none);
            if table == COUNTERS {
                found.extend(counters_differ(rows, new, report));
                continue;
            }
            if report.emptied.iter().any(|name| named(table, name)) {
                if !new.is_empty() {
                    found.push(format!("{table} was emptied and has {} rows", new.len()));
                }
                continue;
            }
            let missing = report.missing.iter().find(|one| named(table, &one.table));
            let key = self.keys.get(table).map(Vec::as_slice).unwrap_or_default();
            let disputed = |row: &Row| missing.is_some_and(|one| disputes(one, row, key));
            for (name, row) in rows {
                let explained = match new.get(name) {
                    Some(now) if now == row => continue,
                    Some(now) => settled(table, row) || disputed(now),
                    None => settled(table, row) || missing.is_some_and(|one| names(one, row, key)),
                };
                if !explained {
                    found.push(format!("{table}: the row {name} is gone or different"));
                }
            }
            for (name, row) in new {
                if !rows.contains_key(name) && !settled(table, row) && !disputed(row) {
                    found.push(format!("{table}: the row {name} is new"));
                }
            }
            // What a proof says must be true.
            for one in missing.iter().filter(|one| one.exact) {
                for known in &one.rows {
                    let was = rows.values().any(|row| is_row(known, row, key));
                    if !was {
                        found.push(format!("{table}: {known:?} is missing and never was there"));
                    }
                }
            }
        }
        for table in repaired.tables.keys() {
            if !self.tables.contains_key(table) {
                found.push(format!("the table {table} is new"));
            }
        }
        found
    }
}

/// The key of a `WITHOUT ROWID` table, as its own index has it.
fn key_of(conn: &Connection, table: &str) -> rusqlite::Result<Vec<Key>> {
    conn.prepare(
        "SELECT x.name, x.coll, x.\"desc\" FROM pragma_index_list(?1) AS l, \
         pragma_index_xinfo(l.name) AS x WHERE l.origin = 'pk' AND x.\"key\" ORDER BY x.seqno",
    )?
    .query_map([table], |row| {
        let collation: String = row.get(1)?;
        Ok(Key {
            column: row.get(0)?,
            collation: Collation::named(&collation).unwrap_or(Collation::Binary),
            descending: row.get(2)?,
        })
    })?
    .collect()
}

fn counters_differ(old: &Rows, new: &Rows, report: &Repaired) -> Vec<String> {
    let count = |row: Option<&Row>| match row.and_then(|row| row.column("seq")) {
        Some(Value::Integer(count)) => Some(*count),
        _ => None,
    };
    let named = |row: &Row| match row.column("name") {
        Some(Value::Text(name)) => report.renumbered.contains(name),
        _ => false,
    };
    old.iter()
        .chain(new.iter().filter(|(name, _)| !old.contains_key(*name)))
        .filter(|(name, row)| {
            let (before, now) = (count(old.get(*name)), count(new.get(*name)));
            !(before == now || (now > before && named(row)))
        })
        .map(|(name, _)| format!("the counter of {name} has changed"))
        .collect()
}

impl Row {
    fn name(&self, key: &[Key]) -> String {
        match self.number {
            Some(number) => number.to_string(),
            None => format!(
                "{:?}",
                key.iter()
                    .filter_map(|key| self.column(&key.column))
                    .collect::<Vec<_>>()
            ),
        }
    }
}

/// Whether the report means this row.
fn is_row(known: &KnownRow, row: &Row, key: &[Key]) -> bool {
    match (row.number, known.row_number) {
        (Some(number), Some(known)) => number == known,
        (None, None) => key.iter().all(|key| {
            known.column(&key.column).is_some()
                && known.column(&key.column) == row.column(&key.column)
        }),
        _ => false,
    }
}

fn disputes(missing: &Missing, row: &Row, key: &[Key]) -> bool {
    missing.disputed.iter().any(|disputed| {
        let there = KnownRow {
            row_number: disputed.row_number,
            columns: disputed.table.clone(),
        };
        is_row(&there, row, key)
    })
}

fn names(missing: &Missing, row: &Row, key: &[Key]) -> bool {
    if let Some(number) = row.number {
        return missing.ranges.iter().any(|range| range.contains(number));
    }
    // In the order of the key, how the bound compares with this row.
    let order = |bound: &Vec<(String, Value)>| {
        for (part, (_, bound)) in key.iter().zip(bound) {
            let Some(own) = row.column(&part.column) else {
                continue;
            };
            let order = compare_values(bound.into(), own.into(), part.collation);
            if order.is_ne() {
                return if part.descending {
                    order.reverse()
                } else {
                    order
                };
            }
        }
        std::cmp::Ordering::Equal
    };
    let within = |range: &KeyRange| {
        range
            .after
            .as_ref()
            .is_none_or(|after| order(after).is_lt())
            && range
                .before
                .as_ref()
                .is_none_or(|before| order(before).is_gt())
    };
    missing.rows.iter().any(|known| is_row(known, row, key))
        || missing.key_ranges.iter().any(within)
}

/// What an open that looks for lost commits finds in the `-wal` beside a database: why commits
/// in it are lost, if they are. For measuring what that look costs.
pub fn look_at_wal(database: &Path) -> io::Result<Option<String>> {
    Ok(
        crate::damage::wal::read(&with_suffix(database, "-wal"), false)?
            .and_then(|wal| wal.lost)
            .map(|lost| lost.detail),
    )
}
