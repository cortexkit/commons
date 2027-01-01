//! A program with tables of every kind, and its rules.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU32, Ordering},
        OnceLock,
    },
};

use cortexkit_store::{
    open_sqlite,
    repair::{
        acknowledge_repair,
        kit::{Contents, Random, Row},
        repair_sqlite, Missing, RepairEnd, RepairRefusal, RepairRules, Repaired, Settled,
        TableKind, TableRule,
    },
    Isolation, Migration, StorageBackend, StorageDescriptor,
};
use rusqlite::{params, types::Value, Connection, Transaction};

const SCHEMA: &[Migration] = &[
    Migration {
        version: 1,
        statements: "
CREATE TABLE chats (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    made REAL NOT NULL
);
CREATE TABLE messages (
    id INTEGER PRIMARY KEY,
    chat INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('user', 'agent')),
    body TEXT COLLATE NOCASE,
    extra BLOB
);
CREATE INDEX messages_by_chat ON messages (chat, id DESC);
CREATE TABLE tasks (
    id INTEGER PRIMARY KEY,
    chat INTEGER REFERENCES chats(id) ON DELETE CASCADE,
    state TEXT NOT NULL,
    due INTEGER
);
CREATE INDEX tasks_by_chat ON tasks (chat);
CREATE INDEX open_tasks ON tasks (due) WHERE state = 'open';
CREATE INDEX tasks_by_state ON tasks (lower(state), due);
CREATE TABLE labels (
    chat INTEGER NOT NULL,
    name TEXT NOT NULL,
    weight REAL,
    PRIMARY KEY (chat, name)
) WITHOUT ROWID;
CREATE INDEX labels_by_name ON labels (name COLLATE NOCASE);
CREATE TABLE jobs (key TEXT PRIMARY KEY, done INTEGER NOT NULL, result TEXT);
CREATE TABLE sent (id INTEGER PRIMARY KEY, target TEXT NOT NULL, at INTEGER NOT NULL);
CREATE TABLE identity (id INTEGER PRIMARY KEY CHECK (id = 1), value BLOB NOT NULL);
CREATE TABLE pages (id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, body BLOB);
CREATE TABLE days (
    day TEXT NOT NULL,
    n INTEGER NOT NULL,
    double_n INTEGER GENERATED ALWAYS AS (n * 2) VIRTUAL,
    label TEXT GENERATED ALWAYS AS (day || ':' || n) STORED
) STRICT;
CREATE UNIQUE INDEX days_by_day ON days (day);
CREATE TABLE sizes (chat INTEGER PRIMARY KEY, n INTEGER NOT NULL);
CREATE VIRTUAL TABLE found USING fts5(body, content='messages', content_rowid='id');
CREATE VIRTUAL TABLE notes USING fts5(title, body);
CREATE TRIGGER message_added AFTER INSERT ON messages BEGIN
    INSERT INTO found (rowid, body) VALUES (new.id, new.body);
    INSERT INTO sizes (chat, n) VALUES (new.chat, 1) ON CONFLICT (chat) DO UPDATE SET n = n + 1;
END;
CREATE TRIGGER message_removed AFTER DELETE ON messages BEGIN
    INSERT INTO found (found, rowid, body) VALUES ('delete', old.id, old.body);
    UPDATE sizes SET n = n - 1 WHERE chat = old.chat;
END;
CREATE VIEW open_chats AS SELECT DISTINCT chat FROM tasks WHERE state = 'open';
",
    },
    Migration {
        version: 2,
        statements: "ALTER TABLE tasks ADD COLUMN priority INTEGER NOT NULL DEFAULT 5;",
    },
];

use TableKind::{Judged, Promise, Rebuilt};

pub const RULES: &[TableRule] = &[
    TableRule {
        name: "chats",
        kind: Judged,
    },
    TableRule {
        name: "messages",
        kind: Judged,
    },
    TableRule {
        name: "tasks",
        kind: Judged,
    },
    TableRule {
        name: "labels",
        kind: Judged,
    },
    TableRule {
        name: "jobs",
        kind: Promise,
    },
    TableRule {
        name: "sent",
        kind: Promise,
    },
    TableRule {
        name: "identity",
        kind: Promise,
    },
    TableRule {
        name: "pages",
        kind: Rebuilt,
    },
    TableRule {
        name: "days",
        kind: Rebuilt,
    },
    TableRule {
        name: "sizes",
        kind: Rebuilt,
    },
    TableRule {
        name: "found",
        kind: Rebuilt,
    },
    TableRule {
        name: "notes",
        kind: Judged,
    },
];

/// Removes every chat that misses something.
pub struct Rules;

impl RepairRules for Rules {
    fn tables(&self) -> &[TableRule] {
        RULES
    }

    fn settle(&self, tx: &Transaction<'_>, missing: &[Missing]) -> Result<Settled, RepairRefusal> {
        let sql = |error: rusqlite::Error| RepairRefusal::new("sql", None, error.to_string());
        let mut chats = BTreeSet::new();
        for one in missing {
            // Notes stand for themselves, and what points to a missing chat is
            // found below.
            if matches!(one.table.as_str(), "notes" | "chats") {
                continue;
            }
            if !one.exact && !names_every_row(one) && one.disputed.is_empty() {
                return Err(RepairRefusal::new(
                    "unknown_chats",
                    Some(&one.table),
                    "no index tells which chats miss something",
                ));
            }
            let rows = one.rows.iter().map(|row| &row.columns);
            let disputed = one
                .disputed
                .iter()
                .flat_map(|row| std::iter::once(&row.table).chain(&row.index));
            for row in rows.chain(disputed) {
                let chat = row.iter().find(|(name, _)| name == "chat");
                match chat.map(|(_, chat)| chat) {
                    Some(Value::Integer(chat)) => {
                        chats.insert(*chat);
                    }
                    _ => {
                        return Err(RepairRefusal::new(
                            "unknown_chats",
                            Some(&one.table),
                            format!("{row:?}"),
                        ))
                    }
                }
            }
        }
        let homeless: Vec<i64> = tx
            .prepare(
                "SELECT chat FROM messages UNION SELECT chat FROM tasks UNION SELECT chat FROM labels \
                 EXCEPT SELECT id FROM chats",
            )
            .and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect())
            .map_err(sql)?;
        chats.extend(homeless);
        for chat in &chats {
            for statement in [
                "DELETE FROM messages WHERE chat = ?1",
                "DELETE FROM tasks WHERE chat = ?1",
                "DELETE FROM labels WHERE chat = ?1",
                "DELETE FROM sizes WHERE chat = ?1",
                "DELETE FROM chats WHERE id = ?1",
            ] {
                tx.execute(statement, [chat]).map_err(sql)?;
            }
        }
        Ok(Settled::new(
            chats.iter().map(i64::to_string).collect(),
            Vec::new(),
        ))
    }
}

/// Whether the missing rows are known, and the list isn't exact only because rows
/// came back whose values nothing confirms. These chats stay.
fn names_every_row(missing: &Missing) -> bool {
    let named: BTreeSet<_> = missing.rows.iter().map(|row| row.row_number).collect();
    missing.unconfirmed.is_some()
        && missing.key_ranges.is_empty()
        && missing
            .ranges
            .iter()
            .all(|range| match (range.first, range.last) {
                (Some(first), Some(last)) => (first..=last).all(|row| named.contains(&Some(row))),
                _ => false,
            })
}

/// Whether a row went with a chat that [`Rules`] removed.
pub fn went_with_chat(report: &Repaired) -> impl Fn(&str, &Row) -> bool {
    let removed: BTreeSet<i64> = report
        .settled
        .iter()
        .flat_map(|settled| &settled.removed)
        .map(|chat| chat.parse().unwrap())
        .collect();
    move |table, row| {
        let chat = match table {
            "chats" => row.number,
            "messages" | "tasks" | "labels" | "sizes" => match row.column("chat") {
                Some(Value::Integer(chat)) => Some(*chat),
                _ => None,
            },
            _ => None,
        };
        chat.is_some_and(|chat| removed.contains(&chat))
    }
}

/// A folder that is removed at the end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        Self::below(&std::env::temp_dir())
    }

    pub fn below(parent: &Path) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = parent.join(format!(
            "cortexkit-store-repair-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn store(&self) -> PathBuf {
        self.0.join("store").join("store.db")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn descriptor(path: &Path) -> StorageDescriptor {
    StorageDescriptor {
        module_id: "sample".into(),
        storage_namespace: "default".into(),
        backend: StorageBackend::Sqlite {
            path: path.to_string_lossy().into_owned(),
        },
        isolation: Isolation::Module,
    }
}

fn words(random: &mut Random, count: usize) -> String {
    const WORDS: &[&str] = &[
        "river", "stone", "Garden", "letter", "window", "morning", "paper", "silver", "Übung",
        "coffee", "music", "north", "planet", "日本", "quiet", "bridge",
    ];
    let mut text = String::new();
    for _ in 0..count {
        text.push_str(random.pick(WORDS).unwrap());
        text.push(' ');
    }
    text
}

fn fill(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let random = &mut Random::new(7);
    tx.execute("INSERT INTO identity VALUES (1, ?1)", [random.bytes(32)])?;
    let mut message = 0i64;
    for chat in 1..=160i64 {
        tx.execute(
            "INSERT INTO chats (title, made) VALUES (?1, ?2)",
            params![words(random, 40), chat as f64 * 1.5],
        )?;
        for nth in 0..12 {
            // Numbers with holes, as in a table that is in use.
            message += 1 + random.below(3) as i64;
            let long = random.below(25) == 0;
            let body = words(random, if long { 1500 } else { 8 + nth });
            let extra = (random.below(40) == 0).then(|| random.bytes(9000));
            tx.execute(
                "INSERT INTO messages VALUES (?1, ?2, ?3, ?4, ?5)",
                params![message, chat, ["user", "agent"][nth % 2], body, extra],
            )?;
        }
        for name in ["alpha", "Beta", "gamma", "delta"] {
            tx.execute(
                "INSERT INTO labels VALUES (?1, ?2, ?3)",
                params![
                    chat,
                    format!("{name}-{}", random.below(9000)),
                    chat as f64 / 4.0
                ],
            )?;
        }
    }
    for nth in 0..1500i64 {
        tx.execute(
            "INSERT INTO jobs VALUES (?1, ?2, ?3)",
            params![
                format!("job-{:016x}", random.number()),
                nth % 2,
                words(random, 4)
            ],
        )?;
        tx.execute(
            "INSERT INTO sent VALUES (?1, ?2, ?3)",
            params![nth * 2 + 1, words(random, 3), nth * 1000],
        )?;
    }
    for nth in 0..300i64 {
        let size = 500 + random.below(4000);
        tx.execute(
            "INSERT INTO pages VALUES (?1, ?2, ?3)",
            params![
                nth,
                format!("https://example.com/{:x}", random.number()),
                random.bytes(size)
            ],
        )?;
        tx.execute(
            "INSERT INTO days (day, n) VALUES (?1, ?2)",
            params![format!("day {nth:05} {}", words(random, 5)), nth],
        )?;
        tx.execute(
            "INSERT INTO notes (title, body) VALUES (?1, ?2)",
            params![words(random, 3), words(random, 60)],
        )?;
    }
    Ok(())
}

/// The same database with small pages and with `auto_vacuum`. SQLite then keeps
/// pointer map pages, which say for every page where it belongs.
pub fn other_format() -> &'static (Folder, Contents) {
    static OTHER: OnceLock<(Folder, Contents)> = OnceLock::new();
    OTHER.get_or_init(|| {
        let folder = fresh();
        let conn = Connection::open(folder.store()).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = DELETE; PRAGMA page_size = 1024; PRAGMA auto_vacuum = FULL; VACUUM;
             PRAGMA auto_vacuum = INCREMENTAL; DELETE FROM pages WHERE id % 7 = 4;
             PRAGMA journal_mode = WAL;",
        )
        .unwrap();
        drop(conn);
        let contents = Contents::read(&folder.store()).unwrap();
        (folder, contents)
    })
}

/// A copy of [`other_format`].
pub fn fresh_other() -> Folder {
    let folder = Folder::new();
    std::fs::create_dir_all(folder.0.join("store")).unwrap();
    std::fs::copy(other_format().0.store(), folder.store()).unwrap();
    folder
}

/// The folder with the healthy database, made once for all tests.
fn original() -> &'static (Folder, Contents) {
    static ORIGINAL: OnceLock<(Folder, Contents)> = OnceLock::new();
    ORIGINAL.get_or_init(|| {
        let folder = Folder::new();
        let store = open_sqlite(&descriptor(&folder.store())).unwrap();
        store.migrate("sample", &SCHEMA[..1]).unwrap();
        let tasks = |from: i64, to: i64| {
            store
                .with_conn_fenced(|tx| {
                    for nth in from..to {
                        tx.execute(
                            "INSERT INTO tasks (id, chat, state, due) VALUES (?1, ?2, ?3, ?4)",
                            params![
                                nth,
                                nth % 160 + 1,
                                ["Open", "open", "done"][nth as usize % 3],
                                nth * 7 % 1000
                            ],
                        )?;
                    }
                    Ok(())
                })
                .unwrap();
        };
        store.with_conn_fenced(fill).unwrap();
        tasks(1, 1200);
        store.migrate("sample", SCHEMA).unwrap();
        tasks(1200, 2400);
        store
            .with_conn(|conn| {
                // Free pages, an unusual setting, and an index's statistics.
                conn.execute_batch(
                    "DELETE FROM pages WHERE id % 7 = 3;
                     INSERT INTO notes (notes, rank) VALUES ('rank', 'bm25(5.0, 1.0)');
                     PRAGMA user_version = 41;
                     PRAGMA application_id = 77;
                     ANALYZE;",
                )
            })
            .unwrap();
        drop(store);
        let contents = Contents::read(&folder.store()).unwrap();
        // Nothing may keep the file open or beside it.
        assert!(!folder.0.join("store/store.db-wal").exists());
        (folder, contents)
    })
}

pub fn healthy() -> &'static Contents {
    &original().1
}

/// A copy of the healthy database in a folder of its own.
pub fn fresh() -> Folder {
    fresh_in(Folder::new())
}

pub fn fresh_in(folder: Folder) -> Folder {
    std::fs::create_dir_all(folder.0.join("store")).unwrap();
    std::fs::copy(original().0.store(), folder.store()).unwrap();
    folder
}

/// Repair a database and acknowledge the report.
pub fn repair(path: &Path) -> RepairEnd {
    let descriptor = descriptor(path);
    let end = repair_sqlite(&descriptor, &Rules, &mut |_| {}).unwrap();
    if let RepairEnd::Repaired(report) = &end {
        assert!(acknowledge_repair(&descriptor, &report.kept.name).unwrap());
    }
    end
}

/// Repair a database and compare it with the healthy one. Whatever the end is,
/// nothing may be different without being named.
pub fn repair_and_compare(path: &Path, healthy: &Contents) -> (RepairEnd, Vec<String>) {
    let files = |path: &Path| {
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        (std::fs::read(path).unwrap(), std::fs::read(wal).ok())
    };
    let before = files(path);
    let end = repair(path);
    let mut wrong = Vec::new();
    match &end {
        RepairEnd::Repaired(report) => {
            let kept = path
                .parent()
                .unwrap()
                .join("damaged-store")
                .join(&report.kept.name)
                .join("store.db");
            if files(&kept) != before {
                wrong.push("the kept copy isn't the damaged original".into());
            }
            let repaired = Contents::read(path).unwrap();
            wrong.extend(healthy.differences(&repaired, report, &went_with_chat(report)));
            wrong.extend(unusable(path));
        }
        other => {
            if *other == RepairEnd::NotDamaged && Contents::read(path).unwrap() != *healthy {
                wrong.push("a damaged database is called healthy".into());
            }
            if files(path) != before {
                wrong.push(format!("{end:?} has changed the damaged files"));
            }
            let mut names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| !name.ends_with(".lease"))
                .collect();
            names.retain(|name| {
                !matches!(name.as_str(), "store.db" | "store.db-wal" | "store.db-shm")
            });
            // A log that lost commits is kept, so that they can be acknowledged.
            if let RepairEnd::NotRepairable(refused) = other {
                let is_kept = refused.lost_commits.as_ref().is_some_and(|lost| lost.kept);
                names.retain(|name| !is_kept || name != "damaged-store");
            }
            if !names.is_empty() {
                wrong.push(format!("{end:?} has left {names:?}"));
            }
        }
    }
    (end, wrong)
}

/// What an ordinary program would stumble over in a repaired database.
fn unusable(path: &Path) -> Vec<String> {
    let mut wrong = Vec::new();
    let store = open_sqlite(&descriptor(path)).unwrap();
    if store.migrate("sample", SCHEMA).unwrap().applied != 0 {
        wrong.push("a migration ran again".into());
    }
    store
        .with_conn(|conn| {
            let schema = |conn: &Connection| -> rusqlite::Result<Vec<String>> {
                conn.prepare(
                    "SELECT type || name || tbl_name || coalesce(sql, '') FROM sqlite_schema \
                     WHERE name NOT LIKE 'sqlite_stat%' AND name <> 'cortexkit_repair' ORDER BY 1",
                )?
                .query_map([], |row| row.get(0))?
                .collect()
            };
            let original = Connection::open(original().0.store())?;
            if schema(conn)? != schema(&original)? {
                wrong.push("the schema is another one".into());
            }
            for pragma in ["user_version", "application_id"] {
                let read = |conn: &Connection| {
                    conn.query_row(&format!("PRAGMA {pragma}"), [], |row| row.get::<_, i64>(0))
                };
                if read(conn)? != read(&original)? {
                    wrong.push(format!("{pragma} is another one"));
                }
            }
            // The triggers, the search index and the counter work.
            conn.execute("INSERT INTO chats (title, made) VALUES ('new', 1)", [])?;
            let chat = conn.last_insert_rowid();
            if chat <= 160 {
                wrong.push(format!("the counter of chats went back to {chat}"));
            }
            conn.execute(
                "INSERT INTO messages (chat, role, body) VALUES (?1, 'user', 'unheardof')",
                [chat],
            )?;
            let hits: i64 = conn.query_row(
                "SELECT count(*) FROM found WHERE found MATCH 'unheardof'",
                [],
                |row| row.get(0),
            )?;
            if hits != 1 {
                wrong.push(format!("the search finds {hits} messages"));
            }
            conn.execute("DELETE FROM chats WHERE id = ?1", [chat])?;
            conn.execute_batch(
                "INSERT INTO found (found, rank) VALUES ('integrity-check', 1);
                 INSERT INTO notes (notes, rank) VALUES ('integrity-check', 1);",
            )?;
            Ok(())
        })
        .unwrap();
    wrong
}
