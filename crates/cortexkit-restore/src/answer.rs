//! Lines on standard output and first-start progress files (contract section 4).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::Instant;

use cortexkit_causes::{Cause, Causes};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::call::{Call, CallKind};
use crate::What;
use crate::{hex_lower, is_lower_hex_64};

/// Maximum size of one stdout line's JSON bytes, not counting its line feed.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// At most this many ids are listed in one row (`here_now` or `lost_here`).
pub const MAX_NAMED: usize = 200;
/// Minimum time between two progress lines that were both written.
pub const PROGRESS_INTERVAL_MS: u64 = 10_000;

/// Shared codes for a `refused` answer. Modules may also use their own codes
/// that follow the same spelling rule.
pub mod codes {
    pub const UPDATE_REQUIRED: &str = "update_required";
    pub const OTHER_MODULE: &str = "other_module";
    pub const FOLDER_UNREADABLE: &str = "folder_unreadable";
    pub const IN_USE: &str = "in_use";
    pub const NO_ROOM: &str = "no_room";
    pub const NO_DESTINATION: &str = "no_destination";
    pub const WOULD_DELETE: &str = "would_delete";
    pub const HERE_UNREADABLE: &str = "here_unreadable";
    pub const UNDELIVERED: &str = "undelivered";
    pub const PLAN_CHANGED: &str = "plan_changed";
    pub const RUN_UNKNOWN: &str = "run_unknown";

    pub const SHARED_REFUSAL_CODES: &[&str] = &[
        UPDATE_REQUIRED,
        OTHER_MODULE,
        FOLDER_UNREADABLE,
        IN_USE,
        NO_ROOM,
        NO_DESTINATION,
        WOULD_DELETE,
        HERE_UNREADABLE,
        UNDELIVERED,
        PLAN_CHANGED,
        RUN_UNKNOWN,
    ];
}

/// `code` is 1 to 64 characters of `a-z`, `0-9` and `_`, the first a letter.
pub fn valid_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerResult {
    WouldPlace,
    Placed,
    Undone,
    Nothing,
    Refused,
}

impl AnswerResult {
    fn has_todo(self) -> bool {
        matches!(self, Self::Placed | Self::Nothing)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::WouldPlace => "would_place",
            Self::Placed => "placed",
            Self::Undone => "undone",
            Self::Nothing => "nothing",
            Self::Refused => "refused",
        }
    }

    /// The process exit code section 3 pairs with this result: 0 for the four
    /// good results, 1 for `refused`.
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Refused => 1,
            Self::WouldPlace | Self::Placed | Self::Undone | Self::Nothing => 0,
        }
    }
}

impl fmt::Display for AnswerResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One `comes_back` row: `{ "what": ..., "count": ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CountRow {
    pub what: What,
    pub count: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl CountRow {
    pub fn new(what: impl Into<What>, count: u64) -> Self {
        Self {
            what: what.into(),
            count,
            extra: BTreeMap::new(),
        }
    }

    /// Say how many more of these stand in the backup but can't be read any more.
    /// `0` says nothing.
    pub fn with_not_readable(mut self, count: u64) -> Self {
        if count > 0 {
            self.extra.insert(NOT_READABLE.to_owned(), count.into());
        }
        self
    }

    /// How many of these the backup holds but can't give back; not in `count`.
    pub fn not_readable(&self) -> u64 {
        self.extra
            .get(NOT_READABLE)
            .and_then(Value::as_u64)
            .unwrap_or_default()
    }
}

const NOT_READABLE: &str = "not_readable";

/// One `here_now` row: `{ "what", "count"?, "ids"?, "names"?, "ids_sha256"? }`.
///
/// A row with `ids` always stands for all of them: up to 200 (`MAX_NAMED`) it
/// names each one and `count` is their number; with more than 200 it names the
/// first 200, `count` is the full number and `ids_sha256` is the SHA-256 of all
/// ids sorted by bytes, each followed by `\n`. Build such rows with
/// [`HereNow::from_all`] so count, cut and digest are computed together. The
/// special `{"what": "unreadable"}` store row has no count by design.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HereNow {
    pub what: What,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids_sha256: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl HereNow {
    pub fn counted(what: impl Into<What>, count: u64) -> Self {
        Self {
            what: what.into(),
            count: Some(count),
            ..Self::default()
        }
    }

    /// Builds a row from already-listed ids without cutting them. Returns an
    /// error rather than silently building an invalid row (for example more
    /// than 200 ids, or a `count` that doesn't fit `ids`). Use
    /// [`HereNow::from_all`] when `ids` is the full list and may exceed 200.
    pub fn named(
        what: impl Into<What>,
        count: Option<u64>,
        ids: Vec<String>,
        names: Option<Vec<String>>,
    ) -> Result<Self, AnswerError> {
        let row = Self {
            what: what.into(),
            count,
            ids: Some(ids),
            names,
            ids_sha256: None,
            extra: BTreeMap::new(),
        };
        row.validate()?;
        Ok(row)
    }

    /// Builds a valid row from the full id list (and optional full parallel
    /// names list): sets `count` to the full length, keeps all ids up to 200,
    /// and with more than 200 cuts to the first 200 (and first 200 names) and
    /// computes `ids_sha256` over all ids sorted by bytes, each plus `\n`.
    pub fn from_all(
        what: impl Into<What>,
        mut ids: Vec<String>,
        mut names: Option<Vec<String>>,
    ) -> Result<Self, AnswerError> {
        let what = what.into();
        validate_list(what.as_str(), Some(&ids), names.as_deref())?;
        let count = ids.len() as u64;
        let ids_sha256 = if ids.len() > MAX_NAMED {
            let digest = ids_sha256_hex(&ids);
            ids.truncate(MAX_NAMED);
            if let Some(names) = &mut names {
                names.truncate(MAX_NAMED);
            }
            Some(digest)
        } else {
            None
        };
        if what.as_str() == What::UNREADABLE {
            return Err(AnswerError::InvalidUnreadableRow);
        }
        Ok(Self {
            what,
            count: Some(count),
            ids: Some(ids),
            names,
            ids_sha256,
            extra: BTreeMap::new(),
        })
    }

    pub fn unreadable_store() -> Self {
        Self {
            what: What::UNREADABLE.into(),
            ..Self::default()
        }
    }

    /// The special `{"what": "unreadable"}` row that names a store here that
    /// can't be read and therefore carries no count.
    pub fn is_unreadable_store(&self) -> bool {
        self.what.as_str() == What::UNREADABLE && self.ids.is_none() && self.count.is_none()
    }

    pub(crate) fn validate(&self) -> Result<(), AnswerError> {
        validate_row_fields(
            self.what.as_str(),
            self.count,
            self.ids.as_deref(),
            self.names.as_deref(),
            self.ids_sha256.as_deref(),
            true,
        )
    }
}

/// SHA-256 (lowercase hex) of all ids sorted by bytes, each followed by `\n`.
fn ids_sha256_hex(all_ids: &[String]) -> String {
    let mut sorted: Vec<&str> = all_ids.iter().map(String::as_str).collect();
    sorted.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let mut hasher = Sha256::new();
    for id in sorted {
        hasher.update(id.as_bytes());
        hasher.update(b"\n");
    }
    hex_lower(&hasher.finalize())
}

fn validate_list(
    what: &str,
    ids: Option<&[String]>,
    names: Option<&[String]>,
) -> Result<(), AnswerError> {
    if what.is_empty() {
        return Err(AnswerError::EmptyWhat);
    }
    match (ids, names) {
        (None, Some(_)) => {
            return Err(AnswerError::NamesWithoutIds {
                what: what.to_owned(),
            })
        }
        (Some(ids), Some(names)) if ids.len() != names.len() => {
            return Err(AnswerError::NamesLengthMismatch {
                what: what.to_owned(),
                ids: ids.len(),
                names: names.len(),
            });
        }
        _ => {}
    }
    if let Some(ids) = ids {
        let mut seen = HashSet::with_capacity(ids.len());
        for id in ids {
            if id.is_empty() || id.len() > 200 || id.chars().any(char::is_control) {
                return Err(AnswerError::InvalidId { id: id.clone() });
            }
            if !seen.insert(id) {
                return Err(AnswerError::DuplicateId { id: id.clone() });
            }
        }
    }
    Ok(())
}

/// A plan's `lost_here` row confirms what may be deleted. It can omit its count
/// only when its list is complete; a module reporting current deletions must
/// always supply the count.
pub(crate) fn validate_row_fields(
    what: &str,
    count: Option<u64>,
    ids: Option<&[String]>,
    names: Option<&[String]>,
    ids_sha256: Option<&str>,
    require_count: bool,
) -> Result<(), AnswerError> {
    validate_list(what, ids, names)?;
    if what == What::UNREADABLE {
        return if ids.is_none() && count.is_none() && ids_sha256.is_none() {
            Ok(())
        } else {
            Err(AnswerError::InvalidUnreadableRow)
        };
    }
    let listed = ids.map_or(0, <[String]>::len);
    if listed > MAX_NAMED {
        return Err(AnswerError::TooManyIds {
            what: what.into(),
            count: listed,
        });
    }
    let Some(count) =
        count.or_else(|| (!require_count && ids_sha256.is_none()).then_some(listed as u64))
    else {
        return Err(AnswerError::RowWithoutCount { what: what.into() });
    };
    if let Some(hash) = ids_sha256 {
        if count <= MAX_NAMED as u64 || listed != MAX_NAMED || !is_lower_hex_64(hash) {
            return Err(AnswerError::InvalidIdsDigest { what: what.into() });
        }
    } else if ids.is_some() {
        if count > listed as u64 {
            return Err(AnswerError::CountExceedsIdsWithoutDigest { what: what.into() });
        }
        if count != listed as u64 {
            return Err(AnswerError::IdsCountMismatch {
                what: what.into(),
                count,
                listed,
            });
        }
    }
    Ok(())
}

/// The one final answer line on standard output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub result: AnswerResult,
    pub code: String,
    pub sentence: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comes_back: Vec<CountRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub here_now: Vec<HereNow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<PathBuf>,
    #[serde(
        default,
        deserialize_with = "deserialize_todo",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub todo: Vec<Cause>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for Answer {
    fn default() -> Self {
        Self {
            result: AnswerResult::Nothing,
            code: AnswerResult::Nothing.as_str().to_owned(),
            sentence: String::new(),
            comes_back: Vec::new(),
            here_now: Vec::new(),
            needs_bytes: None,
            undo: None,
            todo: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

/// Who must receive something from here before it may be deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitsFor {
    Module { id: String },
    Computer { id: String, name: Option<String> },
}

const PENDING_START: &str = "pending_start";

impl Answer {
    /// An answer for one of the four good results, whose code is the result's name.
    /// Use [`Answer::refused`] for `Refused`.
    pub fn new(result: AnswerResult, sentence: impl Into<String>) -> Self {
        Self {
            result,
            code: result.as_str().to_owned(),
            sentence: sentence.into(),
            ..Self::default()
        }
    }

    pub fn refused(code: impl Into<String>, sentence: impl Into<String>) -> Self {
        Self {
            result: AnswerResult::Refused,
            code: code.into(),
            sentence: sentence.into(),
            ..Self::default()
        }
    }

    /// Says that the module finishes this at its next start: an undo that a
    /// stopped program could only prepare.
    pub fn with_pending_start(mut self) -> Self {
        self.extra.insert(PENDING_START.into(), Value::Bool(true));
        self
    }

    /// Whether the module finishes this at its next start. Nothing about the
    /// order of a restore's steps depends on it.
    pub fn pending_start(&self) -> bool {
        self.extra.get(PENDING_START) == Some(&Value::Bool(true))
    }

    /// The refusal for too little space. Both sizes stand in `values`, so that an
    /// app can say them; leave out what the program couldn't measure.
    pub fn no_room(
        sentence: impl Into<String>,
        needs_bytes: Option<u64>,
        free_bytes: Option<u64>,
    ) -> Self {
        let mut answer = Self::refused(codes::NO_ROOM, sentence);
        let values: serde_json::Map<_, _> =
            [("needs_bytes", needs_bytes), ("free_bytes", free_bytes)]
                .into_iter()
                .filter_map(|(name, size)| Some((name.to_owned(), Value::from(size?))))
                .collect();
        if !values.is_empty() {
            answer.extra.insert("values".into(), Value::Object(values));
        }
        answer
    }

    /// Something here would be lost, because `waits_for` hasn't received it yet.
    pub fn undelivered(sentence: impl Into<String>, waits_for: Option<WaitsFor>) -> Self {
        let mut answer = Self::refused(codes::UNDELIVERED, sentence);
        if let Some(waits_for) = waits_for {
            let (name, thing) = match waits_for {
                WaitsFor::Module { id } => ("module", serde_json::json!({ "id": id })),
                WaitsFor::Computer { id, name: None } => {
                    ("to_computer", serde_json::json!({ "id": id }))
                }
                WaitsFor::Computer {
                    id,
                    name: Some(name),
                } => ("to_computer", serde_json::json!({"id": id, "name": name})),
            };
            answer
                .extra
                .insert("values".into(), serde_json::json!({ name: thing }));
        }
        answer
    }

    /// What went wrong, as facts. A refusal with a code of the module's own needs
    /// this, because only the module's list says what the code means.
    pub fn with_causes(mut self, causes: &Causes) -> Self {
        let rows = serde_json::to_value(causes).expect("causes are plain data");
        self.extra.insert("causes".into(), rows);
        self
    }

    /// Adds something to do after a successful placement or a no-op. The
    /// module owns the code; a restore task does not describe started work.
    pub fn with_todo(mut self, cause: Cause) -> Result<Self, AnswerError> {
        if !self.result.has_todo() {
            return Err(AnswerError::TodoForResult {
                result: self.result,
            });
        }
        check_todo(&cause)?;
        self.todo.push(cause);
        Ok(self)
    }

    pub fn exit_code(&self) -> i32 {
        self.result.exit_code()
    }

    pub fn validate(&self) -> Result<(), AnswerError> {
        if !valid_code(&self.code) {
            return Err(AnswerError::InvalidCode {
                code: self.code.clone(),
            });
        }
        if self.result != AnswerResult::Refused && self.code != self.result.as_str() {
            return Err(AnswerError::CodeMismatch {
                expected: self.result.as_str().to_owned(),
                found: self.code.clone(),
            });
        }
        if self.sentence.trim().is_empty() {
            return Err(AnswerError::EmptySentence);
        }
        for row in &self.comes_back {
            if row.what.as_str().is_empty() {
                return Err(AnswerError::EmptyWhat);
            }
        }
        for row in &self.here_now {
            row.validate()?;
        }
        if !self.todo.is_empty() && !self.result.has_todo() {
            return Err(AnswerError::TodoForResult {
                result: self.result,
            });
        }
        for item in &self.todo {
            check_todo(item)?;
        }
        Ok(())
    }

    /// Validates `self`, writes it as one compact JSON line (at most 64 KiB)
    /// followed by `\n`, flushes the writer, and returns the exit code that
    /// belongs with this answer (0 for good results, 1 for `refused`).
    pub fn write_to(&self, writer: &mut impl Write) -> Result<i32, AnswerError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|error| AnswerError::Encode {
            message: error.to_string(),
        })?;
        if bytes.len() > MAX_LINE_BYTES {
            return Err(AnswerError::LineTooLong { bytes: bytes.len() });
        }
        writer.write_all(&bytes)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        Ok(self.exit_code())
    }
}

fn check_todo(cause: &Cause) -> Result<(), AnswerError> {
    if cause.started.is_some() || cause.module.is_some() {
        return Err(AnswerError::InvalidTodo {
            message: "todo may not specify module or started".into(),
        });
    }
    cause.check().map_err(|error| AnswerError::InvalidTodo {
        message: error.to_string(),
    })
}

fn deserialize_todo<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Cause>, D::Error> {
    let rows = Vec::<Value>::deserialize(deserializer)?;
    rows.into_iter()
        .map(|row| {
            let fields = row
                .as_object()
                .ok_or_else(|| D::Error::custom("a todo must be an object"))?;
            // Check presence before Cause decoding, which treats null optional
            // members or wrong-typed values as if they were absent.
            if fields.contains_key("module") || fields.contains_key("started") {
                return Err(D::Error::custom("todo may not specify module or started"));
            }
            if fields
                .get("values")
                .is_some_and(|values| !values.is_object())
            {
                return Err(D::Error::custom("todo values must be an object"));
            }
            let cause = serde_json::from_value(row).map_err(D::Error::custom)?;
            check_todo(&cause).map_err(D::Error::custom)?;
            Ok(cause)
        })
        .collect()
}

/// The body inside `{"progress": { ... }}` on stdout and in `restored-progress.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ProgressStatus {
    pub done: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    pub what: What,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl ProgressStatus {
    pub fn new(done: u64, total: impl Into<Option<u64>>, what: impl Into<What>) -> Self {
        Self {
            done,
            total: total.into(),
            what: what.into(),
            extra: BTreeMap::new(),
        }
    }
}

/// A complete `{"progress": ...}` line's JSON value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressLine {
    pub progress: ProgressStatus,
}

/// Serializes `{"progress": ...}` without a trailing newline, refusing a line
/// over 64 KiB so no writer ever puts an oversized line on stdout.
pub fn progress_json_bytes(progress: &ProgressStatus) -> Result<Vec<u8>, AnswerError> {
    if progress.what.as_str().is_empty() {
        return Err(AnswerError::EmptyWhat);
    }
    let bytes = serde_json::to_vec(&ProgressLine {
        progress: progress.clone(),
    })
    .map_err(|error| AnswerError::Encode {
        message: error.to_string(),
    })?;
    if bytes.len() > MAX_LINE_BYTES {
        return Err(AnswerError::LineTooLong { bytes: bytes.len() });
    }
    Ok(bytes)
}

/// Source of milliseconds for [`Progress`]. Tests inject a counter they advance;
/// production uses [`MonotonicClock`], which cannot jump backwards.
pub trait Clock {
    fn now_ms(&self) -> u64;
}

impl<F: Fn() -> u64> Clock for F {
    fn now_ms(&self) -> u64 {
        self()
    }
}

#[derive(Debug)]
pub struct MonotonicClock {
    start: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

/// Writes `{"progress": ...}` lines to `writer` as the caller moves its counter
/// with [`Progress::worked`]. A line is written only when the counter differs
/// from the last written line, never by a timer, and at most once per ten
/// seconds (the first moved counter writes immediately). Time comes only from
/// the injected clock, so tests never sleep.
pub struct Progress<W: Write, C: Clock = MonotonicClock> {
    writer: W,
    clock: C,
    what: What,
    last_done: u64,
    last_write_ms: Option<u64>,
    answered: bool,
}

impl<W: Write> Progress<W, MonotonicClock> {
    pub fn new(writer: W, what: impl Into<What>) -> Self {
        Self::with_clock(writer, what, MonotonicClock::new())
    }
}

impl<W: Write, C: Clock> Progress<W, C> {
    pub fn with_clock(writer: W, what: impl Into<What>, clock: C) -> Self {
        Self {
            writer,
            clock,
            what: what.into(),
            last_done: 0,
            last_write_ms: None,
            answered: false,
        }
    }

    /// Reports that the counter reached `done` (`total` may be `None`).
    /// Returns `Ok(true)` when a line was written and `Ok(false)` when throttled
    /// or unchanged. Failed writes do not advance the throttle state.
    pub fn worked(
        &mut self,
        done: u64,
        total: impl Into<Option<u64>>,
    ) -> Result<bool, AnswerError> {
        if self.answered {
            return Err(AnswerError::AnswerAlreadyWritten);
        }
        let now = self.clock.now_ms();
        if done == self.last_done {
            return Ok(false);
        }
        if let Some(previous) = self.last_write_ms {
            if now.saturating_sub(previous) < PROGRESS_INTERVAL_MS {
                return Ok(false);
            }
        }
        let bytes = progress_json_bytes(&ProgressStatus::new(done, total, self.what.clone()))?;
        self.writer.write_all(&bytes)?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()?;
        self.last_done = done;
        self.last_write_ms = Some(now);
        Ok(true)
    }

    /// Writes the final answer line after the progress lines and returns its
    /// exit code. Does not close the underlying writer.
    pub fn write_answer(&mut self, answer: &Answer) -> Result<i32, AnswerError> {
        if self.answered {
            return Err(AnswerError::AnswerAlreadyWritten);
        }
        let code = answer.write_to(&mut self.writer)?;
        self.answered = true;
        Ok(code)
    }

    pub fn writer(&self) -> &W {
        &self.writer
    }

    pub fn into_writer(self) -> W {
        self.writer
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerError {
    AnswerAlreadyWritten,
    InvalidCode {
        code: String,
    },
    CodeMismatch {
        expected: String,
        found: String,
    },
    EmptySentence,
    EmptyWhat,
    InvalidUnreadableRow,
    MissingIds,
    InvalidId {
        id: String,
    },
    DuplicateId {
        id: String,
    },
    RowWithoutCount {
        what: String,
    },
    NamesWithoutIds {
        what: String,
    },
    NamesLengthMismatch {
        what: String,
        ids: usize,
        names: usize,
    },
    TooManyIds {
        what: String,
        count: usize,
    },
    InvalidIdsDigest {
        what: String,
    },
    CountExceedsIdsWithoutDigest {
        what: String,
    },
    IdsCountMismatch {
        what: String,
        count: u64,
        listed: usize,
    },
    TodoForResult {
        result: AnswerResult,
    },
    InvalidTodo {
        message: String,
    },
    LineTooLong {
        bytes: usize,
    },
    Encode {
        message: String,
    },
    Io {
        message: String,
    },
}

impl AnswerError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::AnswerAlreadyWritten => "answer_already_written",
            Self::InvalidCode { .. } => "invalid_code",
            Self::CodeMismatch { .. } => "code_mismatch",
            Self::EmptySentence => "empty_sentence",
            Self::EmptyWhat => "empty_what",
            Self::InvalidUnreadableRow => "invalid_unreadable_row",
            Self::MissingIds => "missing_ids",
            Self::InvalidId { .. } => "invalid_id",
            Self::DuplicateId { .. } => "duplicate_id",
            Self::RowWithoutCount { .. } => "row_without_count",
            Self::NamesWithoutIds { .. } => "names_without_ids",
            Self::NamesLengthMismatch { .. } => "names_length_mismatch",
            Self::TooManyIds { .. } => "too_many_ids",
            Self::InvalidIdsDigest { .. } => "invalid_ids_digest",
            Self::CountExceedsIdsWithoutDigest { .. } => "count_exceeds_ids_without_digest",
            Self::IdsCountMismatch { .. } => "ids_count_mismatch",
            Self::TodoForResult { .. } => "todo_for_result",
            Self::InvalidTodo { .. } => "invalid_todo",
            Self::LineTooLong { .. } => "line_too_long",
            Self::Encode { .. } => "encode",
            Self::Io { .. } => "io",
        }
    }
}

impl fmt::Display for AnswerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AnswerAlreadyWritten => f.write_str("the final answer has already been written"),
            Self::InvalidCode { code } => write!(f, "invalid code {code:?}"),
            Self::CodeMismatch { expected, found } => {
                write!(f, "code {found:?} does not match result {expected:?}")
            }
            Self::EmptySentence => f.write_str("sentence is empty"),
            Self::EmptyWhat => f.write_str("a row's what is empty"),
            Self::InvalidUnreadableRow => {
                f.write_str("an unreadable store has no count, ids or digest")
            }
            Self::MissingIds => f.write_str("a deletion row must list ids"),
            Self::InvalidId { id } => write!(
                f,
                "id {id:?} must be 1 to 200 UTF-8 bytes with no control characters"
            ),
            Self::DuplicateId { id } => write!(f, "id {id:?} stands twice in one row"),
            Self::RowWithoutCount { what } => {
                write!(f, "row {what:?} has no readable count")
            }
            Self::NamesWithoutIds { what } => {
                write!(f, "row {what:?} has names but no ids")
            }
            Self::NamesLengthMismatch { what, ids, names } => write!(
                f,
                "row {what:?} has {ids} ids and {names} names, which must match in length"
            ),
            Self::TooManyIds { what, count } => {
                write!(f, "row {what:?} names {count} items, at most {MAX_NAMED}")
            }
            Self::InvalidIdsDigest { what } => {
                write!(f, "row {what:?} must have 200 listed ids, a higher count and a digest of 64 lowercase hex characters")
            }
            Self::CountExceedsIdsWithoutDigest { what } => write!(
                f,
                "row {what:?} has a higher count than its ids but no ids_sha256"
            ),
            Self::IdsCountMismatch {
                what,
                count,
                listed,
            } => write!(
                f,
                "row {what:?} count {count} does not fit its {listed} listed ids"
            ),
            Self::TodoForResult { result } => {
                write!(f, "todo is not used with {}", result.as_str())
            }
            Self::InvalidTodo { message } => write!(f, "invalid todo: {message}"),
            Self::LineTooLong { bytes } => write!(
                f,
                "line is {bytes} bytes, at most {MAX_LINE_BYTES} bytes allowed"
            ),
            Self::Encode { message } => write!(f, "could not encode JSON: {message}"),
            Self::Io { message } => write!(f, "I/O error: {message}"),
        }
    }
}

impl std::error::Error for AnswerError {}

impl From<std::io::Error> for AnswerError {
    fn from(error: std::io::Error) -> Self {
        Self::Io {
            message: error.to_string(),
        }
    }
}

/// What [`read_lines`] got from a program's stdout: progress lines in order,
/// then the one final answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadOutput {
    pub progress: Vec<ProgressStatus>,
    pub answer: Answer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    Io {
        message: String,
    },
    LineTooLong {
        line: usize,
    },
    NotJson {
        line: usize,
    },
    LineShape {
        line: usize,
    },
    AnswerNotLast {
        line: usize,
    },
    InvalidProgress {
        line: usize,
        message: String,
    },
    InvalidAnswer {
        line: usize,
        message: String,
    },
    ResultNotForCall {
        result: AnswerResult,
    },
    ResultNotForExit {
        result: AnswerResult,
        exit_code: i32,
    },
    UnexpectedExitCode {
        exit_code: i32,
    },
    MissingAnswer,
}

impl ReadError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Io { .. } => "io",
            Self::LineTooLong { .. } => "line_too_long",
            Self::NotJson { .. } => "not_json",
            Self::LineShape { .. } => "line_shape",
            Self::AnswerNotLast { .. } => "answer_not_last",
            Self::InvalidProgress { .. } => "invalid_progress",
            Self::InvalidAnswer { .. } => "invalid_answer",
            Self::ResultNotForCall { .. } => "result_not_for_call",
            Self::ResultNotForExit { .. } => "result_not_for_exit",
            Self::UnexpectedExitCode { .. } => "unexpected_exit_code",
            Self::MissingAnswer => "missing_answer",
        }
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { message } => write!(f, "could not read output: {message}"),
            Self::LineTooLong { line } => {
                write!(f, "line {line} is longer than {MAX_LINE_BYTES} bytes")
            }
            Self::NotJson { line } => write!(f, "line {line} is not valid JSON"),
            Self::LineShape { line } => write!(
                f,
                "line {line} is not one progress object and is not an answer"
            ),
            Self::AnswerNotLast { line } => {
                write!(
                    f,
                    "standard output continues on line {line} after the answer"
                )
            }
            Self::InvalidProgress { line, message } => {
                write!(f, "line {line} has an invalid progress object: {message}")
            }
            Self::InvalidAnswer { line, message } => {
                write!(f, "line {line} has an invalid answer: {message}")
            }
            Self::ResultNotForCall { result } => {
                write!(f, "result {result} does not fit this call")
            }
            Self::ResultNotForExit { result, exit_code } => {
                write!(f, "result {result} does not fit exit code {exit_code}")
            }
            Self::UnexpectedExitCode { exit_code } => write!(
                f,
                "exit code {exit_code} is not a restore answer exit code (0 or 1)"
            ),
            Self::MissingAnswer => f.write_str("standard output ended without an answer line"),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<std::io::Error> for ReadError {
    fn from(error: std::io::Error) -> Self {
        Self::Io {
            message: error.to_string(),
        }
    }
}

/// The `ck`-side reader of a module program's standard output.
///
/// Refuses lines over 64 KiB, non-JSON lines, progress or any other output after
/// an answer, a second or missing answer, an invalid `code` or result/code pair,
/// rows naming more than 200 ids, a `result` that doesn't fit `call`, and any
/// `result` or output that doesn't fit `exit_code` (only 0 for the good results
/// and 1 for `refused` are accepted). A `comes_back` or `here_now` row whose
/// `count` is unreadable is left out if it is only a count. The
/// `{"what": "unreadable"}` store row intentionally has no count and is kept.
/// A deletion row with an invalid count is refused, never dropped.
pub fn read_lines<R: Read>(
    reader: R,
    call: &Call,
    exit_code: i32,
) -> Result<ReadOutput, ReadError> {
    if exit_code != 0 && exit_code != 1 {
        return Err(ReadError::UnexpectedExitCode { exit_code });
    }

    let mut reader = BufReader::new(reader);
    let mut line_number = 0usize;
    let mut progress = Vec::new();
    let mut answer: Option<Answer> = None;

    loop {
        let mut raw = Vec::new();
        // Cap how much one read_until call buffers so a gigabyte-long line fails
        // without first allocating a gigabyte.
        let read = (&mut reader)
            .take((MAX_LINE_BYTES + 2) as u64)
            .read_until(b'\n', &mut raw)?;
        if read == 0 {
            break;
        }
        line_number += 1;
        if raw.last() == Some(&b'\n') {
            raw.pop();
            if raw.last() == Some(&b'\r') {
                raw.pop();
            }
        }
        if raw.len() > MAX_LINE_BYTES {
            return Err(ReadError::LineTooLong { line: line_number });
        }
        if answer.is_some() {
            return Err(ReadError::AnswerNotLast { line: line_number });
        }

        let value: Value =
            serde_json::from_slice(&raw).map_err(|_| ReadError::NotJson { line: line_number })?;
        let mut object = value
            .as_object()
            .cloned()
            .ok_or(ReadError::LineShape { line: line_number })?;
        let has_progress = object.contains_key("progress");
        let has_result = object.contains_key("result");
        if has_progress == has_result {
            return Err(ReadError::LineShape { line: line_number });
        }

        if has_progress {
            let progress_value = object
                .remove("progress")
                .ok_or(ReadError::LineShape { line: line_number })?;
            let status: ProgressStatus =
                serde_json::from_value(progress_value).map_err(|error| {
                    ReadError::InvalidProgress {
                        line: line_number,
                        message: error.to_string(),
                    }
                })?;
            if status.what.as_str().is_empty() {
                return Err(ReadError::InvalidProgress {
                    line: line_number,
                    message: "what is empty".to_owned(),
                });
            }
            progress.push(status);
            continue;
        }

        clean_counted_rows(&mut object, "comes_back", line_number, false)?;
        clean_counted_rows(&mut object, "here_now", line_number, true)?;
        if !matches!(
            object.get("result").and_then(Value::as_str),
            Some("placed" | "nothing")
        ) {
            object.remove("todo");
        }

        let parsed: Answer = serde_json::from_value(Value::Object(object)).map_err(|error| {
            ReadError::InvalidAnswer {
                line: line_number,
                message: error.to_string(),
            }
        })?;
        parsed
            .validate()
            .map_err(|error| ReadError::InvalidAnswer {
                line: line_number,
                message: error.to_string(),
            })?;
        if !result_fits_call(&call.kind, parsed.result) {
            return Err(ReadError::ResultNotForCall {
                result: parsed.result,
            });
        }
        if parsed.result.exit_code() != exit_code {
            return Err(ReadError::ResultNotForExit {
                result: parsed.result,
                exit_code,
            });
        }
        answer = Some(parsed);
    }

    let answer = answer.ok_or(ReadError::MissingAnswer)?;
    Ok(ReadOutput { progress, answer })
}

fn clean_counted_rows(
    object: &mut Map<String, Value>,
    key: &str,
    line: usize,
    here_now: bool,
) -> Result<(), ReadError> {
    let Some(value) = object.get_mut(key) else {
        return Ok(());
    };
    let Value::Array(rows) = value else {
        return Err(ReadError::InvalidAnswer {
            line,
            message: format!("{key} is not an array"),
        });
    };
    retain_readable_rows(rows, here_now);
    Ok(())
}

pub(crate) fn retain_readable_rows(rows: &mut Vec<Value>, here_now: bool) {
    rows.retain(|row| {
        let Some(map) = row.as_object() else {
            return false;
        };
        if map.get("count").and_then(Value::as_u64).is_some() {
            return true;
        }
        // Keep deletion candidates so malformed rows fail validation instead
        // of silently concealing changes. The unreadable store has no count.
        here_now
            && (map.get("what").and_then(Value::as_str) == Some(What::UNREADABLE)
                || ["ids", "names", "ids_sha256"]
                    .iter()
                    .any(|key| map.get(*key).is_some_and(|v| !v.is_null())))
    });
}

fn result_fits_call(kind: &CallKind, result: AnswerResult) -> bool {
    match kind {
        CallKind::Here => matches!(result, AnswerResult::Nothing | AnswerResult::Refused),
        CallKind::Check { .. } => matches!(
            result,
            AnswerResult::WouldPlace | AnswerResult::Nothing | AnswerResult::Refused
        ),
        CallKind::TakeOver { .. } => matches!(
            result,
            AnswerResult::Placed | AnswerResult::Nothing | AnswerResult::Refused
        ),
        CallKind::Undo { .. } => matches!(
            result,
            AnswerResult::Undone | AnswerResult::Nothing | AnswerResult::Refused
        ),
    }
}
