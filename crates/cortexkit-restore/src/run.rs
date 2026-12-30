//! `restore.run`, `restore.active` and `restore.here` (contract section 5).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use serde::{de::Error as _, ser::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::answer::{codes, retain_readable_rows, valid_code, HereNow};
use crate::plan::Plan;
use crate::{is_lower_hex_64, sha256_hex};

pub const OP_RESTORE_RUN: &str = "restore.run";
pub const OP_RESTORE_ACTIVE: &str = "restore.active";
pub const METHOD_RESTORE_HERE: &str = "restore.here";
pub const METHOD_RESTORE_HERE_SINCE: &str = "restore.here_since";

/// Step `module` values for steps that belong to no data of a module.
pub const STEP_REMOVE_LOST: &str = "remove_lost";
pub const STEP_SETTINGS: &str = "settings";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    Running,
    Finished,
    Stopped,
    Expired,
}

impl RunState {
    pub fn allows_action(self) -> bool {
        matches!(self, Self::Running)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Stopped => "stopped",
            Self::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Here,
    Prepare,
    Check,
    Place,
    Start,
    Undo,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Here => "here",
            Self::Prepare => "prepare",
            Self::Check => "check",
            Self::Place => "place",
            Self::Start => "start",
            Self::Undo => "undo",
        }
    }
}

/// The step the service is currently working on, or absent between two steps.
/// `storage` stays an opaque JSON value because it is the module's own stored
/// registration value given back by the service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Step {
    pub module: String,
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Step {
    pub fn validate(&self) -> Result<(), RunError> {
        if matches!(self.module.as_str(), STEP_REMOVE_LOST | STEP_SETTINGS)
            && (self.phase != Phase::Place || self.has_folders())
        {
            return Err(RunError::InvalidNonDataStep);
        }
        if let Some(hash) = &self.document_sha256 {
            if !is_lower_hex_64(hash) {
                return Err(RunError::InvalidDocumentDigest);
            }
        }
        Ok(())
    }

    /// True for steps that act on a module's own data (have folders), false for
    /// `remove_lost` and `settings` steps which carry `phase: "place"` and no folders.
    pub fn has_folders(&self) -> bool {
        self.folder.is_some() || self.undo.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreRunRequest {
    pub op: String,
    pub run: String,
}

impl RestoreRunRequest {
    pub const OP: &'static str = OP_RESTORE_RUN;

    pub fn new(run: impl Into<String>) -> Self {
        Self {
            op: OP_RESTORE_RUN.to_owned(),
            run: run.into(),
        }
    }
}

#[derive(Deserialize)]
struct RunReplyWire {
    op: String,
    run: String,
    state: RunState,
    #[serde(default)]
    confirmed_at_ms: Option<u64>,
    #[serde(default)]
    plan_sha256: Option<String>,
    #[serde(default)]
    plan: Option<Plan>,
    #[serde(default)]
    step: Option<Step>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// The service's reply to `restore.run`.
///
/// Only `state == running` (with a matching `run`, a `plan` whose RFC 8785
/// canonical digest equals `plan_sha256`, and a valid `step` when one is named)
/// allows anything. [`RestoreRunReply::verify_running`] checks all of that;
/// every error it returns carries code `run_unknown` via [`RunError::code`], so
/// a module maps any `Err` to `Answer::refused(error.code(), sentence)` with no
/// way around a no.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RestoreRunReply {
    pub op: String,
    pub run: String,
    pub state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for RestoreRunReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(value).map_err(D::Error::custom)
    }
}

impl RestoreRunReply {
    pub const OP: &'static str = OP_RESTORE_RUN;

    /// Decodes a JSON reply from the service (including a non-standard error
    /// body from a service that doesn't know `restore.run`: that fails decoding
    /// and the caller refuses with `run_unknown`, never proceeding by hand).
    pub fn decode(bytes: &[u8]) -> Result<Self, RunError> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| RunError::Undecodable)?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Self, RunError> {
        let wire: RunReplyWire =
            serde_json::from_value(value).map_err(|_| RunError::Undecodable)?;
        let reply = Self {
            op: wire.op,
            run: wire.run,
            state: wire.state,
            confirmed_at_ms: wire.confirmed_at_ms,
            plan_sha256: wire.plan_sha256,
            plan: wire.plan,
            step: wire.step,
            extra: wire.extra,
        };
        reply.validate_fields()?;
        Ok(reply)
    }

    fn validate_fields(&self) -> Result<(), RunError> {
        if self.op != OP_RESTORE_RUN {
            return Err(RunError::WrongOp);
        }
        if let Some(hash) = &self.plan_sha256 {
            if !is_lower_hex_64(hash) {
                return Err(RunError::InvalidPlanDigest);
            }
        }
        if let Some(step) = &self.step {
            step.validate()?;
        }
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.state == RunState::Running
    }

    /// Verifies a running reply for `expected_run` and its plan digest. A run
    /// can be between steps; modules must also check their step before acting.
    pub fn verify_running(&self, expected_run: &str) -> Result<(&Plan, Option<&Step>), RunError> {
        self.validate_fields()?;
        if self.state != RunState::Running {
            return Err(RunError::NotRunning { state: self.state });
        }
        if self.run != expected_run {
            return Err(RunError::RunMismatch);
        }
        let plan = self.plan.as_ref().ok_or(RunError::MissingPlan)?;
        let stated = self
            .plan_sha256
            .as_deref()
            .ok_or(RunError::MissingPlanDigest)?;
        let canonical = plan
            .canonical_bytes()
            .map_err(|error| RunError::PlanInvalid {
                message: error.to_string(),
            })?;
        let actual = sha256_hex(&canonical);
        if actual != stated {
            return Err(RunError::PlanDigestMismatch {
                expected: stated.to_owned(),
                actual,
            });
        }
        Ok((plan, self.step.as_ref()))
    }

    /// Like [`Self::verify_running`], also requiring a `step` naming
    /// `module_id` as the module being worked on right now. The module still
    /// compares the requested action and folders to the verified step.
    pub fn verify_step_for(
        &self,
        expected_run: &str,
        module_id: &str,
    ) -> Result<(&Plan, &Step), RunError> {
        let (plan, step) = self.verify_running(expected_run)?;
        let step = step.ok_or(RunError::NoStep)?;
        if step.module != module_id {
            return Err(RunError::OtherModulesStep);
        }
        Ok((plan, step))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    Undecodable,
    WrongOp,
    NotRunning { state: RunState },
    RunMismatch,
    MissingPlan,
    MissingPlanDigest,
    InvalidPlanDigest,
    InvalidDocumentDigest,
    InvalidNonDataStep,
    PlanDigestMismatch { expected: String, actual: String },
    PlanInvalid { message: String },
    NoStep,
    OtherModulesStep,
}

impl RunError {
    /// The shared refusal code a module answers with when a run question fails:
    /// `run_unknown` ("there is no way around a no", section 5).
    pub fn code(&self) -> &'static str {
        codes::RUN_UNKNOWN
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Undecodable => "undecodable",
            Self::WrongOp => "wrong_op",
            Self::NotRunning { .. } => "not_running",
            Self::RunMismatch => "run_mismatch",
            Self::MissingPlan => "missing_plan",
            Self::MissingPlanDigest => "missing_plan_digest",
            Self::InvalidPlanDigest => "invalid_plan_digest",
            Self::InvalidDocumentDigest => "invalid_document_digest",
            Self::InvalidNonDataStep => "invalid_non_data_step",
            Self::PlanDigestMismatch { .. } => "plan_digest_mismatch",
            Self::PlanInvalid { .. } => "plan_invalid",
            Self::NoStep => "no_step",
            Self::OtherModulesStep => "other_modules_step",
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undecodable => f.write_str("service reply is not a restore.run answer"),
            Self::WrongOp => f.write_str("reply op is not restore.run"),
            Self::NotRunning { state } => write!(f, "restore run state is {}", state.as_str()),
            Self::RunMismatch => f.write_str("reply names a different run id"),
            Self::MissingPlan => f.write_str("running reply has no plan"),
            Self::MissingPlanDigest => f.write_str("running reply has no plan_sha256"),
            Self::InvalidPlanDigest => f.write_str("plan_sha256 is not 64 lowercase hex"),
            Self::InvalidDocumentDigest => {
                f.write_str("step document_sha256 is not 64 lowercase hex")
            }
            Self::InvalidNonDataStep => {
                f.write_str("a non-data step must have phase place and no folders")
            }
            Self::PlanDigestMismatch { .. } => {
                f.write_str("plan canonical digest differs from plan_sha256")
            }
            Self::PlanInvalid { message } => write!(f, "plan invalid: {message}"),
            Self::NoStep => f.write_str("no step is being worked on right now"),
            Self::OtherModulesStep => f.write_str("the current step belongs to another module"),
        }
    }
}

impl std::error::Error for RunError {}

/// `{"op": "restore.active"}`: asks which run is under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreActiveRequest {
    pub op: String,
}

impl RestoreActiveRequest {
    pub const OP: &'static str = OP_RESTORE_ACTIVE;

    pub fn new() -> Self {
        Self {
            op: OP_RESTORE_ACTIVE.to_owned(),
        }
    }
}

impl Default for RestoreActiveRequest {
    fn default() -> Self {
        Self::new()
    }
}

/// `{"op": "restore.active", "run": ...}`: names the run under way, or has no
/// `run` member when no restore run is active. Backup and Restore asks this at
/// its start and makes no backup meanwhile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RestoreActiveReply {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl RestoreActiveReply {
    pub const OP: &'static str = OP_RESTORE_ACTIVE;

    pub fn new(run: Option<String>) -> Self {
        Self {
            op: OP_RESTORE_ACTIVE.to_owned(),
            run,
            extra: BTreeMap::new(),
        }
    }

    pub fn active_run(&self) -> Option<&str> {
        self.run.as_deref()
    }

    /// Adds `half_placed`, see [`RestoreActiveReply::half_placed`].
    #[must_use]
    pub fn with_half_placed(mut self, modules: BTreeSet<String>) -> Self {
        self.extra
            .insert("half_placed".to_owned(), modules.into_iter().collect());
        self
    }

    /// The modules whose data a restore or its undo has begun to replace and not
    /// finished, whether or not a run is under way. A backup of such a folder could
    /// take the place of a good one, so Backup and Restore leaves it unread.
    ///
    /// `Ok(None)`: the service is too old to say it. An error: the service names
    /// modules in a form that can't be read, so none of them counts as whole.
    pub fn half_placed(&self) -> Result<Option<BTreeSet<String>>, serde_json::Error> {
        self.extra
            .get("half_placed")
            .map(BTreeSet::deserialize)
            .transpose()
    }
}

/// Parameters of the `restore.here` query: `{}`. Sent as an ordinary local
/// program call with principal `direct` and no scope; the reply is the object
/// itself or `{"result": <object>}` (read by [`HereReply::read`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HereRequest {}

impl HereRequest {
    pub const METHOD: &'static str = METHOD_RESTORE_HERE;
}

/// Parameters of the `restore.here_since` query, which `ck` asks in place of
/// `restore.here` when the backup is this computer's own older state and the
/// module lists it. The reply is a [`HereReply`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct HereSinceRequest {
    /// Milliseconds since 1970: the start of the backup, minus one hour.
    pub since_ms: u64,
}

impl HereSinceRequest {
    pub const METHOD: &'static str = METHOD_RESTORE_HERE_SINCE;

    pub fn new(since_ms: u64) -> Self {
        Self { since_ms }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HereRefusal {
    pub code: String,
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
}

/// Rows reply is `{"here_now": [ ... ]}` and refusal reply is
/// `{"here_now": [], "refused": {"code": ..., "values": ...}}` with a shared or
/// module code, in which case there is no plan at all.
///
/// [`HereReply::read`] reads both wire forms a
/// module may use for its local queries: the plain object or `{"result": ...}`
/// (ignoring members beside `result`). Serialization always writes the plain
/// object form.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HereReply {
    pub here_now: Vec<HereNow>,
    pub refused: Option<HereRefusal>,
    pub extra: BTreeMap<String, Value>,
}

impl HereReply {
    pub const METHOD: &'static str = METHOD_RESTORE_HERE;

    pub fn rows(here_now: Vec<HereNow>) -> Self {
        Self {
            here_now,
            refused: None,
            extra: BTreeMap::new(),
        }
    }

    pub fn refused(code: impl Into<String>, values: BTreeMap<String, Value>) -> Self {
        Self {
            here_now: Vec::new(),
            refused: Some(HereRefusal {
                code: code.into(),
                values,
            }),
            extra: BTreeMap::new(),
        }
    }

    pub fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    /// The one reader for a `restore.here` reply from local bytes: accepts
    /// both the plain object and `{"result": <object>}` (even with other
    /// members beside `result`).
    pub fn read(bytes: &[u8]) -> Result<Self, HereError> {
        let value: Value = serde_json::from_slice(bytes).map_err(|_| HereError::InvalidJson)?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Self, HereError> {
        let mut inner = match value {
            Value::Object(mut map) => map.remove("result").unwrap_or(Value::Object(map)),
            _ => return Err(HereError::InvalidJson),
        };
        // A refusal must actually carry an empty list; do not make a mixed
        // reply look like a refusal by removing unreadable counts.
        if inner.get("refused").is_none_or(Value::is_null) {
            if let Some(Value::Array(rows)) = inner.get_mut("here_now") {
                retain_readable_rows(rows, true);
            }
        }
        let wire: HereReplyWire =
            serde_json::from_value(inner).map_err(|error| HereError::Invalid {
                message: error.to_string(),
            })?;
        let reply = Self {
            here_now: wire.here_now,
            refused: wire.refused,
            extra: wire.extra,
        };
        reply.validate()?;
        Ok(reply)
    }

    fn validate(&self) -> Result<(), HereError> {
        if let Some(refusal) = &self.refused {
            if !valid_code(&refusal.code) {
                return Err(HereError::InvalidCode {
                    code: refusal.code.clone(),
                });
            }
            if !self.here_now.is_empty() {
                return Err(HereError::RowsWithRefusal);
            }
        }
        for row in &self.here_now {
            row.validate().map_err(|error| HereError::Invalid {
                message: error.to_string(),
            })?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct HereReplyWire {
    here_now: Vec<HereNow>,
    #[serde(default)]
    refused: Option<HereRefusal>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl<'de> Deserialize<'de> for HereReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(value).map_err(D::Error::custom)
    }
}

impl Serialize for HereReply {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            here_now: &'a [HereNow],
            #[serde(skip_serializing_if = "Option::is_none")]
            refused: Option<&'a HereRefusal>,
            #[serde(flatten)]
            extra: &'a BTreeMap<String, Value>,
        }
        self.validate().map_err(S::Error::custom)?;
        Wire {
            here_now: &self.here_now,
            refused: self.refused.as_ref(),
            extra: &self.extra,
        }
        .serialize(serializer)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HereError {
    InvalidJson,
    Invalid { message: String },
    InvalidCode { code: String },
    RowsWithRefusal,
}

impl fmt::Display for HereError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson => f.write_str("restore.here reply is not JSON"),
            Self::Invalid { message } => write!(f, "restore.here reply invalid: {message}"),
            Self::InvalidCode { code } => {
                write!(f, "restore.here refusal code {code:?} is invalid")
            }
            Self::RowsWithRefusal => {
                f.write_str("restore.here refusal must carry an empty here_now")
            }
        }
    }
}

impl std::error::Error for HereError {}

/// Free helper to compute the digest `ck` puts in `step.document_sha256`:
/// SHA-256 of the exact `restore.json` bytes Backup and Restore wrote.
pub fn restore_document_sha256(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}
