//! The steps of a repair from the lease to the exchange.

use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    time::{Duration, Instant},
};

use super::{
    check::Checker,
    copy::{self, Copies},
    pages::Pages,
    rebuild::{self, Outcome, Rebuild},
    refusal, report, schema, steps,
    tree::Survey,
    KeptCopy, RepairEnd, RepairPhase, RepairRefusal, RepairRules, RepairStep, Repaired, TableKind,
};
use crate::{
    damage::{
        exchange::{self, Fault, Finished, Held, Note, Unsettled},
        files::{self, Source},
        folder::{self, Blocked, Lock, Owner},
        is_log_without_database,
        kept::{self, LostCommits},
        log_without_database, points, wal, Places,
    },
    sqlite_backend::{initialize_sqlite, map_sqlite_error, store_file, take_store_lease},
    LeaseError, StorageDescriptor, StoreError,
};

/// Why a repair stops before its end.
#[derive(Debug)]
pub(super) enum Stop {
    Refused(RepairRefusal),
    NoSpace,
    Failed(StoreError),
}

impl From<RepairRefusal> for Stop {
    fn from(refusal: RepairRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::NoSpace,
            _ => Self::Failed(StoreError::Io(error)),
        }
    }
}

impl From<rusqlite::Error> for Stop {
    fn from(error: rusqlite::Error) -> Self {
        match map_sqlite_error(error) {
            StoreError::StorageFull(_) => Self::NoSpace,
            error => Self::Failed(error),
        }
    }
}

impl From<schema::NotMade> for Stop {
    fn from(error: schema::NotMade) -> Self {
        match error {
            schema::NotMade::Refused(refusal) => refusal.into(),
            schema::NotMade::Failed(error) => error.into(),
        }
    }
}

impl From<Unsettled> for Stop {
    fn from(error: Unsettled) -> Self {
        match error {
            Unsettled::InUse => refused(
                refusal::FILES_IN_USE,
                "another repair or connection works on this file",
            ),
            Unsettled::Damaged(detail) => refused(refusal::DATABASE_MISSING, detail),
            Unsettled::Failed(error) => error.into(),
        }
    }
}

impl Fault {
    fn with(self, places: &Places) -> Stop {
        match self {
            Fault::NoDatabase => refused(refusal::DATABASE_MISSING, log_without_database(places)),
            Fault::InUse => refused(
                refusal::FILES_IN_USE,
                "another connection has the database open",
            ),
            Fault::Changed(how) => refused(refusal::FILES_CHANGED, how),
            Fault::Failed(error) => error.into(),
            // Not `NoSpace`, whatever the error was: that says that nothing has
            // changed.
            Fault::Unfinished(error) => Stop::Failed(StoreError::Io(io::Error::other(format!(
                "the repaired database is in its place, but the disk didn't confirm it ({error}); \
                 the next open of the store goes on there"
            )))),
        }
    }
}

/// How long a repair waits for a connection that is just being closed.
const WAIT: Duration = Duration::from_secs(2);

/// Tells the caller where the repair is, a few times a second.
pub(super) struct Progress<'a> {
    tell: &'a mut dyn FnMut(RepairStep),
    step: RepairStep,
    told: Instant,
}

impl<'a> Progress<'a> {
    const OFTEN: Duration = Duration::from_millis(200);

    pub(super) fn new(tell: &'a mut dyn FnMut(RepairStep)) -> Self {
        Self {
            tell,
            step: RepairStep {
                phase: RepairPhase::Copying,
                done_bytes: 0,
                total_bytes: 0,
            },
            told: Instant::now(),
        }
    }

    pub(super) fn start(&mut self, phase: RepairPhase, total_bytes: u64) {
        self.step = RepairStep {
            phase,
            done_bytes: 0,
            total_bytes,
        };
        self.tell();
    }

    pub(super) fn add(&mut self, bytes: u64) {
        self.add_count(bytes);
        if self.told.elapsed() >= Self::OFTEN {
            self.tell();
        }
    }

    pub(super) fn advance(&mut self, amount: u64) {
        self.add_count(amount);
        self.tell();
    }

    pub(super) fn finish(&mut self) {
        self.step.done_bytes = self.step.total_bytes;
        self.tell();
    }

    fn add_count(&mut self, amount: u64) {
        let step = &mut self.step;
        step.done_bytes = step.done_bytes.saturating_add(amount);
        if step.total_bytes > 0 {
            step.done_bytes = step.done_bytes.min(step.total_bytes);
        }
    }

    fn tell(&mut self) {
        (self.tell)(self.step);
        self.told = Instant::now();
    }
}

/// Clears the repair's folder at its end, whatever that is, also when the
/// program's code panics.
struct Folder<'a> {
    places: &'a Places,
    /// Only empty while it is dropped.
    lock: Option<Lock>,
}

impl Drop for Folder<'_> {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            folder::clear(self.places, lock);
        }
    }
}

fn commits_lost(lost: LostCommits) -> Stop {
    let mut refusal = RepairRefusal::new(refusal::COMMITS_LOST, None, lost.detail.clone());
    refusal.lost_commits = Some(Box::new(lost));
    refusal.into()
}

fn refused(code: &'static str, detail: impl Into<String>) -> Stop {
    RepairRefusal::new(code, None, detail).into()
}

pub(super) fn repair(
    descriptor: &StorageDescriptor,
    rules: &dyn RepairRules,
    progress: &mut dyn FnMut(RepairStep),
) -> Result<RepairEnd, StoreError> {
    let Some(file) = store_file(descriptor)? else {
        return Err(StoreError::Backend(
            "a database in memory can't be repaired".into(),
        ));
    };
    initialize_sqlite()?;
    // Before the lease, which would make the directory of a store that doesn't
    // exist.
    let places = Places::of(&file).map_err(StoreError::Io)?;
    let missing = files::metadata(&places.database)
        .map_err(StoreError::Io)?
        .is_none();
    if missing && !is_log_without_database(&places).map_err(StoreError::Io)? {
        return Err(StoreError::Io(io::ErrorKind::NotFound.into()));
    }
    let (_, _lease) = match take_store_lease(descriptor) {
        Ok(taken) => taken,
        Err(error @ StoreError::Lease(LeaseError::Held { .. })) => {
            return Ok(RepairEnd::NotRepairable(RepairRefusal::new(
                refusal::FILES_IN_USE,
                None,
                error.to_string(),
            )));
        }
        Err(error) => return Err(error),
    };
    let mut needed_bytes = 0;
    let end = run(
        &places,
        descriptor,
        rules,
        &mut Progress::new(progress),
        &mut needed_bytes,
    );
    match end {
        Ok(end) => Ok(end),
        Err(Stop::Refused(refusal)) => Ok(RepairEnd::NotRepairable(refusal)),
        Err(Stop::NoSpace) => Ok(RepairEnd::NoSpace {
            needed_bytes,
            free_bytes: free(&places.directory).map_err(StoreError::Io)?,
        }),
        Err(Stop::Failed(error)) => Err(error),
    }
}

fn free(directory: &Path) -> io::Result<u64> {
    match points::free_space(directory) {
        Some(bytes) => Ok(bytes),
        None => fs2::available_space(directory),
    }
}

fn run(
    places: &Places,
    descriptor: &StorageDescriptor,
    rules: &dyn RepairRules,
    progress: &mut Progress<'_>,
    needed: &mut u64,
) -> Result<RepairEnd, Stop> {
    let kept_copies = kept::Copies::of(places);
    let owner = Owner::of(descriptor);
    if let Some(finished) = exchange::settle(places, &owner, WAIT)? {
        if is_about(places, &finished)? {
            return Ok(RepairEnd::Repaired(report::read(&places.report())?));
        }
        exchange::retire(places);
    }
    // SQLite would delete the log, which can be all that is left. It has to be
    // kept, but nothing can be repaired from it alone.
    if is_log_without_database(places)? {
        return Err(Fault::NoDatabase.with(places));
    }
    if cfg!(windows) && exchange::is_link(&places.database)? {
        return Err(refused(
            refusal::REACHED_BY_LINK,
            format!("{} is a link", places.database.display()),
        ));
    }
    // Before anything is written: nobody may repair somebody else's database.
    if let Some(recorded) = recorded_owner(places)? {
        if recorded != owner {
            return Err(refused(
                refusal::FOREIGN_DATABASE,
                format!(
                    "it belongs to ({:?}, {:?})",
                    recorded.module_id, recorded.storage_namespace
                ),
            ));
        }
    }
    if let Some(lost) = kept_copies.unacknowledged()?.into_iter().next() {
        return Err(commits_lost(lost));
    }
    // The exchange at the end needs the database for itself. Trying that now, too,
    // spares the person the wait for a repair that can't end well.
    // What else goes wrong here can be the damage itself.
    match Held::take(places, WAIT) {
        Err(fault @ (Fault::InUse | Fault::Changed(_))) if has_journal(places) => {
            drop(fault);
            return Err(refused(
                refusal::UNFINISHED_TRANSACTION,
                "a rollback journal lies beside the database",
            ));
        }
        Err(fault @ (Fault::InUse | Fault::NoDatabase)) => return Err(fault.with(places)),
        _ => {}
    }

    let size = |path: &Path| std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    let (database, log) = (size(&places.database), size(&places.wal()));
    *needed = 2 * (database + log);
    let lock = folder::begin(places, &owner)?.map_err(|blocked| match blocked {
        Blocked::InUse => Unsettled::InUse.into(),
        Blocked::InTheWay(what) => refused(refusal::FOLDER_IN_THE_WAY, what),
    })?;
    let mut folder = Folder {
        places,
        lock: Some(lock),
    };
    let can_clone = copy::can_clone(places);
    // A new database is rarely larger than the old one: its pages are filled
    // better. The rest is for its journal and for what rounding takes.
    let new = database + log;
    let copied = if can_clone { 0 } else { database + log };
    *needed = copied + new + new / 8 + (1 << 20);
    if free(&places.directory)? < *needed {
        return Err(Stop::NoSpace);
    }

    // The damaged files are read twice: once to copy them and once to compare.
    progress.start(RepairPhase::Copying, database + log);
    let copies = copy::copy(places, can_clone, &mut |bytes| progress.add(bytes))?;
    let Some(copies) = copies else {
        return Err(refused(
            refusal::FILES_CHANGED,
            "the damaged files changed while they were copied",
        ));
    };
    let Some(built) = build(places, &copies, rules, progress)? else {
        return Ok(RepairEnd::NotDamaged);
    };

    progress.start(RepairPhase::Verifying, 0);
    let new = exchange::complete(&places.new_database())?;
    points::passed("build: the new file is synced");
    rebuild::verify(&places.new_database())?;
    points::passed("build: the new database is checked");

    progress.start(RepairPhase::Exchanging, 0);
    let wal = wal::read(&copies.wal_path(), true)?.unwrap_or_default();
    let database = Source::open(&copies.database.path)?;
    let merged = match Source::open_if_present(&copies.wal_path())? {
        Some(log) => exchange::merged_facts(&database, &log, &wal)?,
        None => copies.database.facts.clone(),
    };
    let held = Held::take(places, WAIT).map_err(|fault| fault.with(places))?;
    let wal = copies.wal.as_ref().map(|wal| &wal.facts);
    if !held.are(&copies.database.facts, wal)? {
        return Err(refused(
            refusal::FILES_CHANGED,
            "the damaged files changed during the repair",
        ));
    }
    let bytes = copies.bytes();
    drop(database);
    let name = kept_copies.new_name()?;
    let kept = KeptCopy {
        made_at: kept::made_at(&name).unwrap_or(std::time::UNIX_EPOCH),
        name,
        bytes,
        kind: kept::KeptKind::Database,
    };
    let Outcome {
        missing,
        emptied,
        reindexed,
        renumbered,
        put_back,
        settled,
        mark,
    } = built;
    let note = Note {
        new,
        damaged: copies.database.facts,
        wal: copies.wal.map(|wal| wal.facts),
        merged,
        kept: kept.name.clone(),
        mark,
    };
    let repaired = Repaired {
        kept,
        missing,
        emptied,
        reindexed,
        renumbered,
        put_back,
        settled,
    };
    report::write(&places.report(), &repaired)?;
    let ended = exchange::exchange(places, held, &note);
    if matches!(ended, Ok(()) | Err(Fault::Unfinished(_))) {
        // The folder stays with the report until the program has acknowledged it,
        // or with the note until the next open has finished the exchange.
        folder.lock = None;
    }
    ended.map_err(|fault| fault.with(places))?;
    Ok(RepairEnd::Repaired(repaired))
}

fn has_journal(places: &Places) -> bool {
    std::fs::metadata(places.rollback_journal()).is_ok_and(|journal| journal.len() > 0)
}

/// The owner that the live files name, or `None` when it can't be read. The file
/// is read without SQLite, which would write beside it.
fn recorded_owner(places: &Places) -> Result<Option<Owner>, Stop> {
    let pages = Pages::open(Source::live(&places.database)?, &places.wal(), Vec::new())?;
    Ok(pages.ok().and_then(|pages| {
        let (module_id, storage_namespace) = schema::owner(&mut Survey::new(pages))?;
        Some(Owner {
            module_id,
            storage_namespace,
        })
    }))
}

/// Whether the report of a finished repair is about the database that is in its
/// place now. When the database's mark can't be read, the answer is yes: a report
/// that is told once too often does less harm than one that is never told.
fn is_about(places: &Places, finished: &Finished) -> Result<bool, Stop> {
    let Some(mark) = &finished.mark else {
        return Ok(true);
    };
    if files::metadata(&places.database)?.is_none_or(|file| file.len() == 0) {
        return Ok(false);
    }
    let pages = Pages::open(Source::live(&places.database)?, &places.wal(), Vec::new())?;
    Ok(
        match pages.map(|pages| schema::mark(&mut Survey::new(pages))) {
            Ok(Ok(found)) => found.as_ref() == Some(mark),
            Ok(Err(schema::Unreadable)) | Err(_) => true,
        },
    )
}

/// Look at the copy and build the new database. `None` when nothing is damaged.
fn build(
    places: &Places,
    copies: &Copies,
    rules: &dyn RepairRules,
    progress: &mut Progress<'_>,
) -> Result<Option<Outcome>, Stop> {
    progress.start(RepairPhase::Checking, 0);
    // Zeros in place of an entry look like the end of the log, and nothing would
    // say how much of it is behind them.
    if copies.wal.as_ref().is_some_and(|wal| !wal.lost.is_empty()) {
        return Err(refused(
            refusal::COMMITS_LOST,
            "the disk can't read all of the -wal",
        ));
    }
    let pages = Pages::open(
        Source::open(&copies.database.path)?,
        &copies.wal_path(),
        copies.database.lost.clone(),
    )?
    .map_err(|why| refused(refusal::SCHEMA_UNREADABLE, why))?;
    // An open lets a doubt pass, because a power cut leaves it, too. Here, somebody
    // relies on it that no promise is missing.
    let kept_copies = kept::Copies::of(places);
    for (found, certain) in [(&pages.wal.lost, true), (&pages.wal.doubt, false)] {
        if let Some(found) = found {
            if let Some(lost) = kept_copies.told(places, found, certain)? {
                return Err(commits_lost(lost));
            }
        }
    }
    // 0 is a database that never had a table, which can't be damaged.
    if pages.header.encoding > 1 {
        return Err(refused(
            refusal::UNKNOWN_ENCODING,
            "its text isn't stored as UTF-8",
        ));
    }
    let checker = Checker::open(copies)?;
    let sound = checker.finds_nothing();

    let page_size = u64::from(pages.header.page_size);
    progress.start(RepairPhase::Checking, pages.bytes());
    let mut survey = Survey::new(pages);
    let schema_format = survey.pages.header.schema_format;
    let described = schema::read_entries(&mut survey).and_then(|entries| {
        let sorted = schema::sort(&entries, rules)?;
        if let Some(name) = sorted.unknown.first() {
            return Err(RepairRefusal::new(
                refusal::UNKNOWN_TABLE,
                Some(name),
                format!("no rule for {:?}", sorted.unknown),
            ));
        }
        let absent: Vec<_> = schema::without_table(&entries, rules)
            .filter(|rule| rule.kind == TableKind::Promise)
            .map(|rule| rule.name)
            .collect();
        // The steps can only be asked later, when the recorded version has been read.
        if let Some(name) = absent.first().filter(|_| rules.steps().is_empty()) {
            return Err(steps::missing(name, "it doesn't exist"));
        }
        let mut schema = schema::describe(&entries, sorted, schema_format)?;
        schema.absent = absent;
        Ok(schema)
    });
    let schema = match described {
        Ok(schema) => schema,
        // What a repair can't handle doesn't matter when there is no damage.
        Err(_) if sound => return Ok(None),
        Err(refusal) => return Err(refusal.into()),
    };

    let mut trees = Vec::new();
    let tables = schema.tables.iter();
    let mut counted = || progress.add(page_size);
    for table in tables.chain(&schema.counters).chain(&schema.statistics) {
        for index in &table.indexes {
            trees.push((
                index.root,
                &index.shape,
                survey.walk_with(index.root, &index.shape, &mut counted),
            ));
        }
        trees.push((
            table.root,
            &table.shape,
            survey.walk_with(table.root, &table.shape, &mut counted),
        ));
    }
    progress.tell();
    survey.condemn_swapped(&trees);
    let mut bad_pages: HashMap<u32, HashSet<u32>> = HashMap::new();
    for (root, _, facts) in trees {
        bad_pages.insert(root, facts.bad_pages);
    }
    let orphans = survey.orphans();
    if sound
        && orphans.is_empty()
        && !survey.free_list_damaged
        && rebuild::reads_whole(&survey, &schema)
    {
        return Ok(None);
    }
    if !schema::is_whole(&survey) {
        return Err(refused(
            refusal::SCHEMA_UNREADABLE,
            "another tree claims a page of the table of tables",
        ));
    }
    let path = places.new_database();
    let outcome = Rebuild {
        survey: &survey,
        schema: &schema,
        checker: &checker,
        rules,
        orphans,
        bad_pages,
        path,
    }
    .run(progress)?;
    Ok(Some(outcome))
}
