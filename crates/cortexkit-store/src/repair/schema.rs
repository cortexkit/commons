//! The damaged database's schema: read from its own first tree, built again in
//! an empty database in memory, and described there by SQLite itself. That way
//! nothing here has to understand `CREATE TABLE`.

use rusqlite::{types::Type, Connection, ErrorCode, OptionalExtension};

use super::{
    record::{Collation, KeyPart, Record},
    refusal,
    tree::{Affinity, Column, Shape, Step, Survey},
    RepairRefusal, RepairRules, TableKind,
};
use crate::damage::exchange::MARK_TABLE;

/// The tables that this crate keeps in every store. Each of them is a promise:
/// whose database it is, which writer may write, which removals it has applied
/// and how old its schema is.
const OWN_TABLES: &[&str] = &[
    "cortexkit_owner",
    "cortexkit_fence",
    "cortexkit_removals",
    "cortexkit_schema_version",
    "cortexkit_schema_needed",
];

/// One row of `sqlite_schema`.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    kind: String,
    pub(super) name: String,
    table: String,
    pub(super) root: u32,
    sql: Option<String>,
}

/// What a missing row of a table means, with the tables of a virtual table
/// counted to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Rule(TableKind),
    /// Holds the content of the virtual table with this number.
    PartOf(usize),
}

pub(super) struct Index {
    pub(super) name: String,
    pub(super) root: u32,
    /// `None` for an index that a UNIQUE or PRIMARY KEY constraint made.
    pub(super) sql: Option<String>,
    pub(super) shape: Shape,
    /// How many of its columns make an entry unique.
    pub(super) key_columns: usize,
    pub(super) partial: bool,
    /// The table's column behind each of its columns; `None` for an expression
    /// and for the row number.
    pub(super) columns: Vec<Option<String>>,
}

impl Index {
    pub(super) fn is_unique(&self) -> bool {
        let sql = self.sql.as_ref();
        sql.is_none_or(|sql| sql.starts_with("CREATE UNIQUE INDEX"))
    }
}

pub(super) struct Table {
    pub(super) name: String,
    pub(super) root: u32,
    sql: String,
    pub(super) shape: Shape,
    pub(super) role: Role,
    /// The columns to write for each value of a row; `None` for a value that
    /// SQLite makes again.
    pub(super) written: Vec<Option<String>>,
    /// The name under which this table's row number can be written. `None` in a
    /// `WITHOUT ROWID` table.
    pub(super) row_number: Option<String>,
    /// The key columns of a `WITHOUT ROWID` table.
    pub(super) key: Vec<String>,
    /// How each of them is compared, which can differ from how the column is.
    pub(super) key_collations: Vec<Collation>,
    pub(super) indexes: Vec<Index>,
    pub(super) counts_up: bool,
}

/// A virtual table whose content is in ordinary tables.
pub(super) struct Virtual {
    pub(super) name: String,
    pub(super) sql: String,
    pub(super) kind: TableKind,
    pub(super) module: Module,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Module {
    /// FTS5 with its own copy of the content.
    SearchWithContent,
    /// FTS5 over the content of a table or view.
    SearchOf(String),
    /// FTS5 without content: what is lost of it can't be made again.
    SearchOnly,
    /// Another module of SQLite, by its name.
    Other(String),
}

impl Virtual {
    /// Whether the module could have written this row into one of its tables. Most
    /// of their columns have no type in the schema, so they would take every row,
    /// but each module writes always the same.
    pub(super) fn writes(&self, table: &str, row: &Record) -> bool {
        let part = table.get(self.name.len() + 1..).unwrap_or_default();
        let is = |nth: usize, kind: Type| {
            row.value(nth)
                .is_some_and(|value| value.data_type() == kind)
        };
        match (&self.module, part) {
            // The content is the program's.
            (_, "content") => true,
            (Module::Other(name), "docsize" | "stat" | "segments" | "segdir")
                if name.starts_with("fts") =>
            {
                row.len()
                    .checked_sub(1)
                    .is_some_and(|last| is(last, Type::Blob) || is(last, Type::Null))
            }
            (Module::Other(_), "node") => is(1, Type::Blob),
            (Module::Other(_), _) => is(1, Type::Integer),
            (_, "data" | "docsize") => is(1, Type::Blob),
            (_, "idx") => is(0, Type::Integer) && is(1, Type::Blob) && is(2, Type::Integer),
            (_, "config") => is(0, Type::Text),
            _ => true,
        }
    }
}

pub(super) struct Schema {
    pub(super) tables: Vec<Table>,
    pub(super) virtuals: Vec<Virtual>,
    /// Statements for views and for virtual tables without content of their own.
    pub(super) views: Vec<Entry>,
    pub(super) triggers: Vec<Entry>,
    /// The counters for AUTOINCREMENT.
    pub(super) counters: Option<Table>,
    pub(super) statistics: Vec<Table>,
    /// Promise tables that have a rule but aren't there. The steps have to
    /// explain them.
    pub(super) absent: Vec<&'static str>,
}

pub(super) fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn unusable(table: Option<&str>, detail: impl std::fmt::Display) -> RepairRefusal {
    RepairRefusal::new(refusal::SCHEMA_UNUSABLE, table, detail.to_string())
}

fn text(name: &str) -> Column {
    Column {
        name: name.into(),
        affinity: Affinity::Text,
        not_null: false,
        row_number: false,
        strict: None,
    }
}

fn schema_shape() -> Shape {
    let mut root = text("rootpage");
    root.affinity = Affinity::Integer;
    Shape::Rows(vec![
        text("type"),
        text("name"),
        text("tbl_name"),
        root,
        text("sql"),
    ])
}

/// Read `sqlite_schema`. All of it must be readable: a table that isn't known
/// can't be reported as missing.
pub(super) fn read_entries(survey: &mut Survey) -> Result<Vec<Entry>, RepairRefusal> {
    let unreadable =
        |detail: &str| RepairRefusal::new(refusal::SCHEMA_UNREADABLE, None, detail.to_owned());
    let shape = schema_shape();
    survey.walk(1, &shape);
    let mut entries = Vec::new();
    for step in survey.read(1, &shape) {
        let Step::Row { record, .. } = step else {
            return Err(unreadable("a page of the table of tables is damaged"));
        };
        let values: Vec<_> = record.values().collect();
        let text =
            |nth: usize| -> Option<String> { Some(values.get(nth)?.as_str().ok()?.to_owned()) };
        let entry = (|| {
            Some(Entry {
                kind: text(0)?,
                name: text(1)?,
                table: text(2)?,
                root: match values.get(3)?.as_i64_or_null().ok()? {
                    Some(root) => u32::try_from(root).ok()?,
                    None => 0,
                },
                sql: values.get(4)?.as_str_or_null().ok()?.map(str::to_owned),
            })
        })();
        entries.push(entry.ok_or_else(|| unreadable("an entry of the table of tables"))?);
    }
    if entries.is_empty() {
        return Err(unreadable("the database has no tables"));
    }
    Ok(entries)
}

/// The owner that the database names, `(module_id, storage_namespace)`, when it
/// can be read. Damage elsewhere in the table of tables doesn't matter.
pub(super) fn owner(survey: &mut Survey) -> Option<(String, String)> {
    let row = first_row(
        survey,
        "cortexkit_owner",
        &["module_id", "storage_namespace"],
    )
    .ok()??;
    let [module_id, namespace] = row.try_into().ok()?;
    Some((module_id, namespace))
}

/// The mark of the repair that has made the database, if one has. `Err` when that
/// can't be read.
pub(super) fn mark(survey: &mut Survey) -> Result<Option<String>, Unreadable> {
    Ok(first_row(survey, MARK_TABLE, &["mark"])?.and_then(|mut row| row.pop()))
}

/// A value of a small table can't be read, because that table or its entry in the
/// table of tables is damaged.
pub(super) struct Unreadable;

/// The texts in the first row of a small table of this crate, without its `id`.
/// `None` when there is no such table or no row in it.
fn first_row(
    survey: &mut Survey,
    table: &str,
    columns: &[&str],
) -> Result<Option<Vec<String>>, Unreadable> {
    let shape = schema_shape();
    survey.walk(1, &shape);
    let mut gap = false;
    let root = survey.read(1, &shape).find_map(|step| {
        let Step::Row { record, .. } = step else {
            gap = true;
            return None;
        };
        let is_table =
            record.value(0)?.as_str().ok()? == "table" && record.value(1)?.as_str().ok()? == table;
        let root = record.value(3)?.as_i64_or_null().ok()??;
        is_table.then(|| u32::try_from(root).ok())?
    });
    let Some(root) = root else {
        return match gap {
            true => Err(Unreadable),
            false => Ok(None),
        };
    };
    let mut id = text("id");
    id.affinity = Affinity::Integer;
    id.row_number = true;
    let columns: Vec<Column> = [id]
        .into_iter()
        .chain(columns.iter().map(|name| text(name)))
        .collect();
    let count = columns.len();
    let shape = Shape::Rows(columns);
    survey.walk(root, &shape);
    let row = match survey.read(root, &shape).next() {
        None => return Ok(None),
        Some(Step::Gap { .. }) => return Err(Unreadable),
        Some(Step::Row { record, .. }) => record,
    };
    let texts = (1..count).map(|nth| Some(row.value(nth)?.as_str().ok()?.to_owned()));
    texts
        .collect::<Option<Vec<_>>>()
        .map(Some)
        .ok_or(Unreadable)
}

/// Whether the table of tables is still whole now that every tree has claimed
/// its pages.
pub(super) fn is_whole(survey: &Survey) -> bool {
    let shape = schema_shape();
    let whole = survey
        .read(1, &shape)
        .all(|step| matches!(step, Step::Row { .. }));
    whole
}

impl Entry {
    pub(super) fn is_table(&self) -> bool {
        self.kind == "table"
    }

    fn is_virtual(&self) -> bool {
        self.is_table() && self.root == 0
    }

    /// Run its statement and check that it made exactly this entry. A damaged
    /// statement can still be a valid one.
    pub(super) fn create(&self, conn: &Connection) -> Result<(), NotMade> {
        create(conn, &self.kind, &self.name, self.sql.as_deref())
    }
}

/// Why something of the schema wasn't made again.
pub(super) enum NotMade {
    /// The statement is no good.
    Refused(RepairRefusal),
    /// The statement could be good, but the disk was full, for example.
    Failed(rusqlite::Error),
}

impl From<NotMade> for RepairRefusal {
    fn from(error: NotMade) -> Self {
        match error {
            NotMade::Refused(refusal) => refusal,
            NotMade::Failed(error) => unusable(None, error),
        }
    }
}

fn create(conn: &Connection, kind: &str, name: &str, sql: Option<&str>) -> Result<(), NotMade> {
    let refused = |detail: String| NotMade::Refused(unusable(Some(name), detail));
    let sql = sql
        .filter(|sql| sql.starts_with("CREATE "))
        .ok_or_else(|| refused("it has no CREATE statement".into()))?;
    conn.execute(sql, []).map_err(|error| {
        if error
            .sqlite_error_code()
            .is_some_and(|code| code != ErrorCode::Unknown)
        {
            return NotMade::Failed(error);
        }
        let detail = format!("its statement fails: {error}");
        // SQLite has no code of its own for this.
        if detail.contains("no such collation sequence") {
            let code = refusal::UNKNOWN_COLLATION;
            return NotMade::Refused(RepairRefusal::new(code, Some(name), detail));
        }
        refused(detail)
    })?;
    let made: Option<Option<String>> = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = ?1 AND name = ?2",
            [kind, name],
            |row| row.get(0),
        )
        .optional()
        .map_err(NotMade::Failed)?;
    if made.flatten().as_deref() != Some(sql) {
        return Err(refused("its statement makes something else".into()));
    }
    Ok(())
}

impl Table {
    pub(super) fn create(&self, conn: &Connection) -> Result<(), NotMade> {
        create(conn, "table", &self.name, Some(&self.sql))
    }

    /// Whether this crate keeps the table for itself.
    pub(super) fn is_own(&self) -> bool {
        OWN_TABLES.iter().any(|own| same_name(own, &self.name)) || self.name == MARK_TABLE
    }

    /// Whether an index holds every row of this table.
    pub(super) fn has_full_index(&self) -> bool {
        self.indexes.iter().any(|index| !index.partial)
    }
}

/// The rule for each table and the tables that nobody has a rule for.
pub(super) struct Sorted {
    virtuals: Vec<Virtual>,
    views: Vec<Entry>,
    roles: Vec<(Entry, Role)>,
    pub(super) unknown: Vec<String>,
    internal: Vec<Entry>,
}

fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The ordinary tables in which SQLite's own modules keep their content.
fn parts_of(module: &Module) -> Option<&'static [&'static str]> {
    Some(match module {
        Module::SearchWithContent | Module::SearchOf(_) | Module::SearchOnly => {
            &["data", "idx", "content", "docsize", "config"]
        }
        Module::Other(name) => match name.as_str() {
            "fts3" | "fts4" => &["content", "segments", "segdir", "docsize", "stat"],
            "rtree" | "rtree_i32" => &["node", "rowid", "parent"],
            _ => return None,
        },
    })
}

/// The ordinary tables of one virtual table. Some options leave one out. The
/// program can then have a table of its own with that name, which must not be
/// taken for a part, so SQLite is asked. It can't
/// answer when the program adds something to the module, such as a tokenizer.
fn parts_made(of: &Virtual) -> Vec<String> {
    let made = || -> rusqlite::Result<Vec<String>> {
        let alone = Connection::open_in_memory()?;
        alone.execute(&of.sql, [])?;
        let mut names = alone
            .prepare("SELECT name FROM sqlite_schema WHERE rootpage > 0 AND type = 'table'")?;
        let names = names.query_map([], |row| row.get(0))?.collect();
        names
    };
    made().unwrap_or_else(|_| {
        let known = parts_of(&of.module).unwrap_or_default().iter();
        known.map(|part| format!("{}_{part}", of.name)).collect()
    })
}

/// Sort the tables by what the rules say about them.
pub(super) fn sort(entries: &[Entry], rules: &dyn RepairRules) -> Result<Sorted, RepairRefusal> {
    let rule = |name: &str| {
        rules
            .tables()
            .iter()
            .find(|rule| same_name(rule.name, name))
            .map(|rule| rule.kind)
    };
    let mut sorted = Sorted {
        virtuals: Vec::new(),
        views: Vec::new(),
        roles: Vec::new(),
        unknown: Vec::new(),
        internal: Vec::new(),
    };
    for entry in entries.iter().filter(|entry| entry.is_virtual()) {
        let sql = entry.sql.clone().unwrap_or_default();
        let (module, arguments) = module_of(&sql)
            .ok_or_else(|| unusable(Some(&entry.name), "its module can't be read"))?;
        // These show the content of another virtual table and hold nothing.
        if matches!(module.as_str(), "fts5vocab" | "fts4aux" | "fts3tokenize") {
            sorted.views.push(entry.clone());
            continue;
        }
        let module = match module.as_str() {
            "fts5" => search(&entry.name, entries, &arguments),
            _ => Module::Other(module),
        };
        if parts_of(&module).is_none() {
            return Err(RepairRefusal::new(
                refusal::UNKNOWN_MODULE,
                Some(&entry.name),
                format!("{module:?} isn't a module whose tables are known"),
            ));
        }
        match rule(&entry.name) {
            Some(kind) => sorted.virtuals.push(Virtual {
                name: entry.name.clone(),
                sql,
                kind,
                module,
            }),
            None => sorted.unknown.push(entry.name.clone()),
        }
    }
    let parts: Vec<Vec<String>> = sorted.virtuals.iter().map(parts_made).collect();
    for entry in entries.iter() {
        if entry.kind == "view" {
            sorted.views.push(entry.clone());
            continue;
        }
        if !entry.is_table() || entry.is_virtual() {
            continue;
        }
        if entry.name.to_ascii_lowercase().starts_with("sqlite_") {
            sorted.internal.push(entry.clone());
            continue;
        }
        if same_name(MARK_TABLE, &entry.name) {
            sorted
                .roles
                .push((entry.clone(), Role::Rule(TableKind::Rebuilt)));
            continue;
        }
        if OWN_TABLES.iter().any(|own| same_name(own, &entry.name)) {
            sorted
                .roles
                .push((entry.clone(), Role::Rule(TableKind::Promise)));
            continue;
        }
        let part = parts
            .iter()
            .position(|parts| parts.iter().any(|part| same_name(part, &entry.name)));
        match (part, rule(&entry.name)) {
            (Some(part), _) => sorted.roles.push((entry.clone(), Role::PartOf(part))),
            (None, Some(kind)) => sorted.roles.push((entry.clone(), Role::Rule(kind))),
            (None, None) => {
                // A part of a virtual table that itself has no rule is named
                // with it, not on its own.
                let named = sorted.unknown.iter().any(|name| {
                    entry
                        .name
                        .to_ascii_lowercase()
                        .starts_with(&format!("{}_", name.to_ascii_lowercase()))
                        && entries
                            .iter()
                            .any(|other| other.is_virtual() && same_name(&other.name, name))
                });
                if !named {
                    sorted.unknown.push(entry.name.clone());
                }
            }
        }
    }
    Ok(sorted)
}

/// The rules without a table.
pub(super) fn without_table<'a>(
    entries: &'a [Entry],
    rules: &'a dyn RepairRules,
) -> impl Iterator<Item = &'a super::TableRule> {
    rules.tables().iter().filter(|rule| {
        !entries
            .iter()
            .any(|entry| entry.is_table() && same_name(&entry.name, rule.name))
    })
}

fn search(name: &str, entries: &[Entry], arguments: &[String]) -> Module {
    if entries
        .iter()
        .any(|entry| same_name(&entry.name, &format!("{name}_content")))
    {
        return Module::SearchWithContent;
    }
    let content = arguments.iter().find_map(|argument| {
        let (option, value) = argument.split_once('=')?;
        same_name(option.trim(), "content").then(|| unquote(value.trim()))
    });
    match content {
        Some(of) if !of.is_empty() => Module::SearchOf(of),
        _ => Module::SearchOnly,
    }
}

fn unquote(text: &str) -> String {
    let Some(first) = text.chars().next() else {
        return String::new();
    };
    let last = match first {
        '\'' | '"' | '`' => first,
        '[' => ']',
        _ => return text.to_owned(),
    };
    let inner = text[1..].strip_suffix(last).unwrap_or(&text[1..]);
    inner.replace(&format!("{last}{last}"), &last.to_string())
}

/// The module of a `CREATE VIRTUAL TABLE name USING module(...)`, in lower case,
/// and its arguments.
fn module_of(sql: &str) -> Option<(String, Vec<String>)> {
    let mut words = Words(sql);
    for expected in ["CREATE", "VIRTUAL", "TABLE"] {
        if !same_name(words.next()?, expected) {
            return None;
        }
    }
    words.next()?;
    if !same_name(words.next()?, "USING") {
        return None;
    }
    let module = unquote(words.next()?).to_ascii_lowercase();
    let mut arguments = Vec::new();
    if words.next() == Some("(") {
        let start = words.0;
        let (mut depth, mut from) = (1, 0);
        while depth > 0 {
            let word = words.next()?;
            let at = start.len() - words.0.len();
            match word {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            if depth == 0 || (depth == 1 && word == ",") {
                arguments.push(start[from..at - 1].trim().to_owned());
                from = at;
            }
        }
    }
    Some((module, arguments))
}

/// The words of an SQL statement: names, quoted texts and single signs.
struct Words<'a>(&'a str);

impl<'a> Iterator for Words<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        loop {
            self.0 = self.0.trim_start();
            if self.0.starts_with("--") {
                self.0 = self.0.split_once('\n').map_or("", |(_, rest)| rest);
            } else if self.0.starts_with("/*") {
                self.0 = self.0.split_once("*/").map_or("", |(_, rest)| rest);
            } else {
                break;
            }
        }
        let first = self.0.chars().next()?;
        let close = match first {
            '\'' | '"' | '`' => Some(first),
            '[' => Some(']'),
            _ => None,
        };
        let end = match close {
            Some(close) => {
                let mut signs = self.0.char_indices().skip(1).peekable();
                let mut end = self.0.len();
                while let Some((at, sign)) = signs.next() {
                    if sign == close {
                        // A doubled quotation mark is one inside the text.
                        if close != ']' && signs.peek().is_some_and(|(_, next)| *next == close) {
                            signs.next();
                            continue;
                        }
                        end = at + close.len_utf8();
                        break;
                    }
                }
                end
            }
            None if first.is_alphanumeric() || first == '_' => self
                .0
                .find(|sign: char| !(sign.is_alphanumeric() || matches!(sign, '_' | '$')))
                .unwrap_or(self.0.len()),
            None => first.len_utf8(),
        };
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(word)
    }
}

/// Build the schema again in memory and describe every table and index.
pub(super) fn describe(
    entries: &[Entry],
    sorted: Sorted,
    schema_format: u32,
) -> Result<Schema, RepairRefusal> {
    let sql = |error: rusqlite::Error| unusable(None, error);
    let model = Connection::open_in_memory().map_err(sql)?;
    let mut schema = Schema {
        tables: Vec::new(),
        virtuals: sorted.virtuals,
        views: sorted.views,
        triggers: Vec::new(),
        counters: None,
        statistics: Vec::new(),
        absent: Vec::new(),
    };
    for (entry, _) in &sorted.roles {
        entry.create(&model)?;
    }
    for entry in entries
        .iter()
        .filter(|entry| entry.kind == "index" && entry.sql.is_some())
    {
        entry.create(&model)?;
    }
    for entry in schema.views.iter().filter(|entry| entry.kind == "view") {
        entry.create(&model)?;
    }
    for entry in entries {
        match entry.kind.as_str() {
            "trigger" => {
                // A trigger on a virtual table isn't possible, so its table is
                // in the model.
                entry.create(&model)?;
                schema.triggers.push(entry.clone());
            }
            "table" | "index" | "view" => {}
            other => {
                return Err(unusable(
                    Some(&entry.name),
                    format!("{other:?} is no kind of entry"),
                ))
            }
        }
    }
    for (entry, role) in &sorted.roles {
        schema
            .tables
            .push(table(&model, entry, *role, entries, schema_format)?);
    }
    for entry in &sorted.internal {
        let columns: &[&str] = match entry.name.as_str() {
            "sqlite_sequence" => &["name", "seq"],
            "sqlite_stat1" => &["tbl", "idx", "stat"],
            "sqlite_stat4" => &["tbl", "idx", "neq", "nlt", "ndlt", "sample"],
            _ => {
                return Err(RepairRefusal::new(
                    refusal::UNKNOWN_TABLE,
                    Some(&entry.name),
                    "SQLite's own table isn't one that this version knows",
                ))
            }
        };
        let table = internal(entry, columns);
        if entry.name == "sqlite_sequence" {
            schema.counters = Some(table);
        } else {
            schema.statistics.push(table);
        }
    }
    Ok(schema)
}

/// How a row number stands in an index: always as an integer.
fn row_number_column() -> Column {
    Column {
        name: String::new(),
        affinity: Affinity::Integer,
        not_null: true,
        row_number: false,
        strict: Some("INTEGER".into()),
    }
}

/// A table that SQLite makes itself.
fn internal(entry: &Entry, columns: &[&str]) -> Table {
    Table {
        name: entry.name.clone(),
        root: entry.root,
        sql: String::new(),
        shape: Shape::Rows(
            columns
                .iter()
                .map(|name| Column {
                    name: (*name).to_owned(),
                    affinity: Affinity::Blob,
                    not_null: false,
                    row_number: false,
                    strict: None,
                })
                .collect(),
        ),
        role: Role::Rule(TableKind::Rebuilt),
        written: columns
            .iter()
            .map(|name| Some((*name).to_owned()))
            .collect(),
        row_number: Some("rowid".into()),
        key: Vec::new(),
        key_collations: Vec::new(),
        indexes: Vec::new(),
        counts_up: false,
    }
}

/// SQLite's rule for a declared type.
fn affinity(declared: &str) -> Affinity {
    let declared = declared.to_ascii_uppercase();
    let has = |part: &str| declared.contains(part);
    if has("INT") {
        Affinity::Integer
    } else if has("CHAR") || has("CLOB") || has("TEXT") {
        Affinity::Text
    } else if has("BLOB") || declared.is_empty() {
        Affinity::Blob
    } else if has("REAL") || has("FLOA") || has("DOUB") {
        Affinity::Real
    } else {
        Affinity::Numeric
    }
}

/// A row of `PRAGMA index_xinfo`.
struct IndexColumn {
    column: i64,
    name: Option<String>,
    descending: bool,
    collation: String,
    key: bool,
}

fn index_columns(model: &Connection, index: &str) -> rusqlite::Result<Vec<IndexColumn>> {
    model
        .prepare(
            "SELECT cid, name, \"desc\", coll, \"key\" FROM pragma_index_xinfo(?1) ORDER BY seqno",
        )?
        .query_map([index], |row| {
            Ok(IndexColumn {
                column: row.get(0)?,
                name: row.get(1)?,
                descending: row.get(2)?,
                collation: row.get(3)?,
                key: row.get(4)?,
            })
        })?
        .collect()
}

fn key_parts<'a>(
    table: &str,
    columns: impl Iterator<Item = &'a IndexColumn>,
    schema_format: u32,
) -> Result<Vec<KeyPart>, RepairRefusal> {
    columns
        .map(|column| {
            let collation = Collation::named(&column.collation).ok_or_else(|| {
                RepairRefusal::new(
                    refusal::UNKNOWN_COLLATION,
                    Some(table),
                    format!("the collation {:?} isn't SQLite's own", column.collation),
                )
            })?;
            Ok(KeyPart {
                collation,
                // Before schema format 4, SQLite ignored DESC in an index.
                descending: column.descending && schema_format >= 4,
            })
        })
        .collect()
}

fn table(
    model: &Connection,
    entry: &Entry,
    role: Role,
    entries: &[Entry],
    schema_format: u32,
) -> Result<Table, RepairRefusal> {
    let name = &entry.name;
    let sql = |error: rusqlite::Error| unusable(Some(name), error);
    let (keyed, strict): (bool, bool) = model
        .query_row(
            "SELECT wr, strict FROM pragma_table_list WHERE schema = 'main' AND name = ?1",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql)?;

    struct Info {
        column: Column,
        key: i64,
        hidden: i64,
        declared: String,
    }
    let mut infos: Vec<Info> = model
        .prepare(
            "SELECT name, type, \"notnull\", pk, hidden FROM pragma_table_xinfo(?1) ORDER BY cid",
        )
        .and_then(|mut statement| {
            statement
                .query_map([name], |row| {
                    let declared: String = row.get(1)?;
                    Ok(Info {
                        column: Column {
                            name: row.get(0)?,
                            affinity: affinity(&declared),
                            not_null: row.get(2)?,
                            row_number: false,
                            strict: strict.then(|| declared.to_ascii_uppercase()),
                        },
                        key: row.get(3)?,
                        hidden: row.get(4)?,
                        declared,
                    })
                })?
                .collect()
        })
        .map_err(sql)?;

    let found: Vec<(String, String, bool)> = model
        .prepare("SELECT name, origin, partial FROM pragma_index_list(?1) ORDER BY seq")
        .and_then(|mut statement| {
            statement
                .query_map([name], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect()
        })
        .map_err(sql)?;
    let key_index = found
        .iter()
        .find(|(_, origin, _)| origin == "pk")
        .map(|(index, ..)| index.clone());

    // SQLite uses the row number itself for a single INTEGER key, and then makes
    // no index for it.
    if !keyed && key_index.is_none() && infos.iter().filter(|info| info.key > 0).count() == 1 {
        for info in &mut infos {
            info.column.row_number = info.key > 0 && info.declared.eq_ignore_ascii_case("INTEGER");
        }
    }
    const VIRTUAL: i64 = 2;
    const STORED: i64 = 3;
    let write = |info: &Info| {
        (info.hidden != STORED && !info.column.row_number).then(|| info.column.name.clone())
    };

    let mut key = Vec::new();
    let mut key_collations = Vec::new();
    let (shape, written) = if keyed {
        let index = key_index
            .as_deref()
            .ok_or_else(|| unusable(Some(name), "a table without row numbers has no key"))?;
        let order = index_columns(model, index).map_err(sql)?;
        let mut columns = Vec::new();
        let mut written = Vec::new();
        for part in &order {
            let info = usize::try_from(part.column)
                .ok()
                .and_then(|nth| infos.get(nth))
                .ok_or_else(|| unusable(Some(name), "its key can't be read"))?;
            columns.push(info.column.clone());
            written.push(write(info));
            if part.key {
                key.push(info.column.name.clone());
            }
        }
        let parts = key_parts(name, order.iter().filter(|part| part.key), schema_format)?;
        key_collations.extend(parts.iter().map(|part| part.collation));
        (
            Shape::KeyedRows {
                columns,
                key: parts,
            },
            written,
        )
    } else {
        let stored: Vec<_> = infos.iter().filter(|info| info.hidden != VIRTUAL).collect();
        (
            Shape::Rows(stored.iter().map(|info| info.column.clone()).collect()),
            stored.into_iter().map(write).collect(),
        )
    };

    let row_number = if keyed {
        None
    } else {
        let taken = |alias: &str| infos.iter().any(|info| same_name(&info.column.name, alias));
        let alias = ["rowid", "_rowid_", "oid"]
            .into_iter()
            .find(|alias| !taken(alias))
            .map(str::to_owned)
            .or_else(|| {
                infos
                    .iter()
                    .find(|info| info.column.row_number)
                    .map(|info| quoted(&info.column.name))
            });
        Some(alias.ok_or_else(|| {
            unusable(
                Some(name),
                "its columns hide the row number under each of its names",
            )
        })?)
    };

    let mut indexes = Vec::new();
    for (index, _, partial) in found
        .iter()
        .filter(|(index, ..)| !(keyed && Some(index) == key_index.as_ref()))
    {
        let entry = entries
            .iter()
            .find(|entry| entry.kind == "index" && entry.name == *index)
            .filter(|entry| same_name(&entry.table, name))
            .ok_or_else(|| unusable(Some(name), format!("the index {index:?} isn't listed")))?;
        let columns = index_columns(model, index).map_err(sql)?;
        let held = columns
            .iter()
            .map(|column| match usize::try_from(column.column) {
                Ok(nth) => infos.get(nth).map(|info| {
                    let mut held = info.column.clone();
                    if std::mem::take(&mut held.row_number) {
                        held = row_number_column();
                    }
                    held
                }),
                // The row number; -2 is an expression.
                Err(_) => (column.column == -1).then(row_number_column),
            })
            .collect();
        indexes.push(Index {
            name: index.clone(),
            root: entry.root,
            sql: entry.sql.clone(),
            shape: Shape::Index {
                key: key_parts(name, columns.iter(), schema_format)?,
                columns: held,
            },
            key_columns: columns.iter().filter(|column| column.key).count(),
            partial: *partial,
            columns: columns.into_iter().map(|column| column.name).collect(),
        });
    }
    let listed = entries
        .iter()
        .filter(|entry| entry.kind == "index" && same_name(&entry.table, name))
        .count();
    if listed != indexes.len() {
        return Err(unusable(
            Some(name),
            "the list of its indexes doesn't fit its statement",
        ));
    }

    let statement = entry.sql.clone().unwrap_or_default();
    let counts_up = counts_up(&statement).map_err(sql)?;
    Ok(Table {
        name: name.clone(),
        root: entry.root,
        sql: statement,
        shape,
        role,
        written,
        row_number,
        key,
        key_collations,
        indexes,
        counts_up,
    })
}

/// Whether a table is AUTOINCREMENT. SQLite makes its table of counters with
/// the first such table, which tells it without reading the statement.
fn counts_up(statement: &str) -> rusqlite::Result<bool> {
    if !statement.to_ascii_uppercase().contains("AUTOINCREMENT") {
        return Ok(false);
    }
    let alone = Connection::open_in_memory()?;
    alone.execute(statement, [])?;
    alone.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'sqlite_sequence')",
        [],
        |row| row.get(0),
    )
}

/// The entries of a database that SQLite can read.
pub(super) fn entries_of(conn: &Connection) -> rusqlite::Result<Vec<Entry>> {
    conn.prepare("SELECT type, name, tbl_name, rootpage, sql FROM sqlite_schema ORDER BY rowid")?
        .query_map([], |row| {
            Ok(Entry {
                kind: row.get(0)?,
                name: row.get(1)?,
                table: row.get(2)?,
                root: row.get::<_, Option<u32>>(3)?.unwrap_or(0),
                sql: row.get(4)?,
            })
        })?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_of_a_virtual_table_is_read_past_quotes_and_comments() {
        let (module, arguments) = module_of(
            "CREATE VIRTUAL TABLE \"a USING b\" /* USING c */ USING FTS5(\n body, \
             content='it''s, one', tokenize = \"porter unicode61 tokenchars '()'\")",
        )
        .unwrap();
        assert_eq!(module, "fts5");
        assert_eq!(
            arguments,
            [
                "body",
                "content='it''s, one'",
                "tokenize = \"porter unicode61 tokenchars '()'\""
            ]
        );
        assert_eq!(
            search("s", &[], &arguments),
            Module::SearchOf("it's, one".into())
        );
        assert_eq!(
            search("s", &[], &["body".into(), "content=''".into()]),
            Module::SearchOnly
        );
        assert_eq!(module_of("CREATE VIRTUAL TABLE x"), None);
        assert_eq!(module_of("CREATE VIRTUAL TABLE x USING y(a, 'b"), None);
    }

    #[test]
    fn a_declared_type_has_sqlites_affinity() {
        for (declared, expected) in [
            ("INTEGER", Affinity::Integer),
            ("CHARINT", Affinity::Integer),
            ("varchar(20)", Affinity::Text),
            ("", Affinity::Blob),
            ("DOUBLE PRECISION", Affinity::Real),
            ("DECIMAL(3)", Affinity::Numeric),
        ] {
            assert_eq!(affinity(declared), expected, "{declared}");
        }
    }
}
