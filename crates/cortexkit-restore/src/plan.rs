//! The restore plan and its canonical RFC 8785 bytes and digest (section 6).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use serde::{de::Error as _, ser::Error as _, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::answer::{codes, validate_row_fields, Answer, AnswerError, CountRow, HereNow};
use crate::manifest::{How, Replaces};
use crate::{hex_lower, is_lower_hex_64, What};

pub const SCHEMA: &str = "cortexkit.restore-plan/v1";
/// A plan's canonical JSON is at most 256 KiB.
pub const MAX_PLAN_BYTES: usize = 256 * 1024;

/// Known codes for `left_out[].code`. Unknown strings are kept as they are
/// because section 6 says unknown ones are shown as they are.
pub mod left_out_code {
    pub const NOT_INSTALLED: &str = "not_installed";
    pub const NOTHING_IN_BACKUP: &str = "nothing_in_backup";
    pub const UPDATE_REQUIRED: &str = "update_required";
    pub const OTHER_MAKER: &str = "other_maker";
    pub const KEY_NEEDED: &str = "key_needed";
    pub const THIS_COMPUTER_ONLY: &str = "this_computer_only";

    pub const KNOWN: &[&str] = &[
        NOT_INSTALLED,
        NOTHING_IN_BACKUP,
        UPDATE_REQUIRED,
        OTHER_MAKER,
        KEY_NEEDED,
        THIS_COMPUTER_ONLY,
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LostComputer {
    /// The name the account has for this entry now, not the one in the backup.
    #[serde(default)]
    pub name: String,
    pub machine_id: String,
    /// That entry's public key: 64 lowercase hexadecimal characters. Absent
    /// when nobody knows it, and then nothing is removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_device: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HereComputer {
    pub machine_id: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Names exactly one signed backup of one computer of the account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PlanBackup {
    pub account_id: String,
    pub device: String,
    pub manifest_id: String,
    /// Digest in the backup's signed header (BLAKE3 with a domain): 64
    /// lowercase hexadecimal characters.
    pub commit_hash: String,
    pub made_at_ms: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LostHere {
    pub what: What,
    /// Empty only for a store that can't be read ([`LostHere::unreadable_store`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids_sha256: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl LostHere {
    /// Builds a `lost_here` row from the full id list (and optional full names
    /// list): `count`, first 200 cut and `ids_sha256` are computed together so
    /// a caller never cuts by hand.
    pub fn from_all(
        what: impl Into<What>,
        ids: Vec<String>,
        names: Option<Vec<String>>,
    ) -> Result<Self, AnswerError> {
        Self::try_from(HereNow::from_all(what, ids, names)?)
    }

    /// The row for a store of this module that nobody can read. The person's yes
    /// to it counts for this module only.
    pub fn unreadable_store() -> Self {
        Self {
            what: What::from(What::UNREADABLE),
            ..Self::default()
        }
    }

    fn is_unreadable_store(&self) -> bool {
        self.what.as_str() == What::UNREADABLE
    }

    fn validate(&self) -> Result<(), AnswerError> {
        if self.ids.is_empty() && !self.is_unreadable_store() {
            return Err(AnswerError::MissingIds);
        }
        validate_row_fields(
            self.what.as_str(),
            self.count,
            (!self.ids.is_empty()).then_some(self.ids.as_slice()),
            self.names.as_deref(),
            self.ids_sha256.as_deref(),
            false,
        )
    }
}

impl TryFrom<HereNow> for LostHere {
    type Error = AnswerError;

    /// Carries a deletion row, or that of an unreadable store, into the plan without
    /// recomputing a digest from the IDs shown. Count-only rows are not deletion rows.
    fn try_from(row: HereNow) -> Result<Self, Self::Error> {
        row.validate()?;
        let ids = match row.ids {
            None if row.what.as_str() == What::UNREADABLE => Vec::new(),
            ids => ids
                .filter(|ids| !ids.is_empty())
                .ok_or(AnswerError::MissingIds)?,
        };
        Ok(Self {
            what: row.what,
            ids,
            names: row.names,
            count: row.count,
            ids_sha256: row.ids_sha256,
            extra: row.extra,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PlanModule {
    pub module: String,
    pub version: String,
    pub how: How,
    #[serde(default)]
    pub after: Vec<String>,
    #[serde(default)]
    pub replaces: Replaces,
    /// Absent when the size is unknown; zero is a known size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub entries: Vec<String>,
    #[serde(default)]
    pub comes_back: Vec<CountRow>,
    #[serde(default)]
    pub lost_here: Vec<LostHere>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsLeftOutWhy {
    Path,
    Program,
    ThisComputer,
    OtherSystem,
    Service,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SettingsLeftOut {
    pub module: String,
    pub key: String,
    pub why: SettingsLeftOutWhy,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PlanSettings {
    pub plan_sha256: String,
    pub changes: u64,
    #[serde(default)]
    pub left_out: Vec<SettingsLeftOut>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `left_out` row. `code` is a plain `String` so unknown codes stay readable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LeftOut {
    pub module: String,
    pub code: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl LeftOut {
    pub fn known_code(&self) -> Option<&'static str> {
        left_out_code::KNOWN
            .iter()
            .copied()
            .find(|known| *known == self.code)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SpaceRow {
    pub disk: String,
    pub needed_bytes: u64,
    pub free_bytes: u64,
    /// True when `needed_bytes` omits an unknown part of the total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_least: Option<bool>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct PlanWire {
    schema: String,
    #[serde(default)]
    this_computer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lost: Option<LostComputer>,
    #[serde(default)]
    here: HereComputer,
    #[serde(default)]
    joined: bool,
    #[serde(default)]
    backup: PlanBackup,
    #[serde(default)]
    modules: Vec<PlanModule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secrets: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<PlanSettings>,
    #[serde(default)]
    left_out: Vec<LeftOut>,
    #[serde(default)]
    space: Vec<SpaceRow>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// The confirmed plan (`cortexkit.restore-plan/v1`).
///
/// `modules` stand in the order in which they are brought back. Unknown members
/// at every level are preserved in `extra` so canonical bytes and the digest
/// cover exactly what was sent, not a reduced subset of members.
#[derive(Debug, Clone)]
pub struct Plan {
    pub schema: String,
    pub this_computer: bool,
    pub lost: Option<LostComputer>,
    pub here: HereComputer,
    pub joined: bool,
    pub backup: PlanBackup,
    pub modules: Vec<PlanModule>,
    pub secrets: BTreeMap<String, Vec<String>>,
    pub settings: Option<PlanSettings>,
    pub left_out: Vec<LeftOut>,
    pub space: Vec<SpaceRow>,
    pub extra: BTreeMap<String, Value>,
    /// Exact RFC 8785 canonical bytes of the JSON this plan was decoded from.
    /// Returned while typed fields are unmodified so an explicit empty map
    /// (`"secrets": {}`) or `null` in the received plan never changes its digest
    /// compared with `serde_jcs` over the received JSON. A fresh serialization
    /// compared against `reencoded_at_parse` detects any later field edit.
    source_canonical: Option<Vec<u8>>,
    reencoded_at_parse: Option<Vec<u8>>,
}

impl PartialEq for Plan {
    fn eq(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.this_computer == other.this_computer
            && self.lost == other.lost
            && self.here == other.here
            && self.joined == other.joined
            && self.backup == other.backup
            && self.modules == other.modules
            && self.secrets == other.secrets
            && self.settings == other.settings
            && self.left_out == other.left_out
            && self.space == other.space
            && self.extra == other.extra
    }
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            schema: SCHEMA.to_owned(),
            this_computer: false,
            lost: None,
            here: HereComputer::default(),
            joined: false,
            backup: PlanBackup::default(),
            modules: Vec::new(),
            secrets: BTreeMap::new(),
            settings: None,
            left_out: Vec::new(),
            space: Vec::new(),
            extra: BTreeMap::new(),
            source_canonical: None,
            reencoded_at_parse: None,
        }
    }
}

impl<'de> Deserialize<'de> for Plan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(value).map_err(D::Error::custom)
    }
}

impl Serialize for Plan {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // A plan carried in a service reply must serialize to the same JSON
        // value that its companion digest covers, including explicit defaults.
        let bytes = self.canonical_bytes().map_err(S::Error::custom)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(S::Error::custom)?;
        value.serialize(serializer)
    }
}

impl Plan {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, PlanError> {
        let value: Value = serde_json::from_slice(bytes).map_err(|error| PlanError::Invalid {
            message: format!("plan is not valid JSON: {error}"),
        })?;
        Self::from_value(value)
    }

    pub fn from_value(value: Value) -> Result<Self, PlanError> {
        let object = value.as_object().ok_or(PlanError::NotAnObject)?;
        let schema = object.get("schema").and_then(Value::as_str);
        if schema != Some(SCHEMA) {
            return Err(PlanError::WrongSchema {
                found: schema.map(str::to_owned),
            });
        }
        // The size limit covers the complete canonical document, not only
        // the fields this reader knows.
        let canonical = serde_jcs::to_vec(&value).map_err(|error| PlanError::Canonical {
            message: error.to_string(),
        })?;
        if canonical.len() > MAX_PLAN_BYTES {
            return Err(PlanError::TooLarge {
                bytes: canonical.len(),
            });
        }

        let wire: PlanWire = serde_json::from_value(value).map_err(|error| PlanError::Invalid {
            message: error.to_string(),
        })?;
        let plan = Self::from_wire(wire);
        plan.validate_fields()?;
        let reencoded = plan.encode_fields()?;
        Ok(Self {
            source_canonical: Some(canonical),
            reencoded_at_parse: Some(reencoded),
            ..plan
        })
    }

    fn from_wire(wire: PlanWire) -> Self {
        Self {
            schema: wire.schema,
            this_computer: wire.this_computer,
            lost: wire.lost,
            here: wire.here,
            joined: wire.joined,
            backup: wire.backup,
            modules: wire.modules,
            secrets: wire.secrets,
            settings: wire.settings,
            left_out: wire.left_out,
            space: wire.space,
            extra: wire.extra,
            source_canonical: None,
            reencoded_at_parse: None,
        }
    }

    fn encode_fields(&self) -> Result<Vec<u8>, PlanError> {
        serde_jcs::to_vec(&PlanWire {
            schema: self.schema.clone(),
            this_computer: self.this_computer,
            lost: self.lost.clone(),
            here: self.here.clone(),
            joined: self.joined,
            backup: self.backup.clone(),
            modules: self.modules.clone(),
            secrets: self.secrets.clone(),
            settings: self.settings.clone(),
            left_out: self.left_out.clone(),
            space: self.space.clone(),
            extra: self.extra.clone(),
        })
        .map_err(|error| PlanError::Canonical {
            message: error.to_string(),
        })
    }

    fn validate_fields(&self) -> Result<(), PlanError> {
        if self.schema != SCHEMA {
            return Err(PlanError::WrongSchema {
                found: Some(self.schema.clone()),
            });
        }
        if !is_lower_hex_64(&self.backup.commit_hash) {
            return Err(PlanError::InvalidCommitHash);
        }
        if let Some(lost) = &self.lost {
            if let Some(device) = &lost.account_device {
                if !is_lower_hex_64(device) {
                    return Err(PlanError::InvalidAccountDevice);
                }
            }
        }
        for module in &self.modules {
            for row in &module.lost_here {
                row.validate().map_err(|error| PlanError::InvalidLostHere {
                    message: format!("module {}: {error}", module.module),
                })?;
            }
        }
        Ok(())
    }

    /// RFC 8785 canonical JSON bytes of this plan (via `serde_jcs`, the same
    /// canonicalizer `cortexkit-fleet-records` uses). Refuses if larger than 256 KiB.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PlanError> {
        self.validate_fields()?;
        let current = self.encode_fields()?;
        if let (Some(original), Some(at_parse)) = (&self.source_canonical, &self.reencoded_at_parse)
        {
            if current == *at_parse {
                return Ok(original.clone());
            }
        }
        let bytes = current;
        if bytes.len() > MAX_PLAN_BYTES {
            return Err(PlanError::TooLarge { bytes: bytes.len() });
        }
        Ok(bytes)
    }

    /// Lowercase hex SHA-256 of [`Plan::canonical_bytes`] (`plan_sha256`).
    pub fn canonical_digest(&self) -> Result<String, PlanError> {
        Ok(hex_lower(&Sha256::digest(&self.canonical_bytes()?)))
    }

    /// Finds the module's plan entry by module id, or `None` if the plan does
    /// not name this module.
    pub fn module(&self, id: &str) -> Option<&PlanModule> {
        self.modules.iter().find(|m| m.module == id)
    }

    /// True when the plan names a lost entry whose `account_device` is known,
    /// which section 6 says is when something is removed from the account.
    pub fn removes_lost_computer(&self) -> bool {
        self.lost
            .as_ref()
            .and_then(|lost| lost.account_device.as_ref())
            .is_some()
    }

    /// Checks what the module would delete for good against `lost_here` across
    /// **all** modules of the plan.
    ///
    /// A large row must match a plan row's kind, count and digest. For small
    /// rows each ID must be confirmed by a complete list of the same kind;
    /// large rows do not authorize a smaller deletion. Names must agree where
    /// both sides show a name for the same ID. Valid count-only rows are ignored.
    ///
    /// A store that can't be read has no IDs, so it must stand under `module` itself:
    /// a yes for one module's store says nothing about another's.
    pub fn may_delete(&self, module: &str, here_now: &[HereNow]) -> Result<(), NotInPlan> {
        let mut complete: HashMap<_, Vec<_>> = HashMap::new();
        let mut large: HashMap<_, Vec<_>> = HashMap::new();
        let mut listed = HashSet::new();
        let mut result = NotInPlan::default();
        for row in self.modules.iter().flat_map(|m| &m.lost_here) {
            if row.validate().is_err() {
                return Err(result);
            }
            let what = row.what.as_str();
            listed.extend(row.ids.iter().map(|id| (what, id.as_str())));
            if let (Some(count), Some(digest)) = (row.count, row.ids_sha256.as_deref()) {
                large.entry((what, count, digest)).or_default().push(row);
            } else {
                for (id, name) in id_names(&row.ids, row.names.as_deref()) {
                    complete.entry((what, id)).or_default().push(name);
                }
            }
        }

        let mut invalid = false;
        let mut seen_new = HashSet::new();
        let mut seen_renamed = HashSet::new();
        for row in here_now {
            if row.validate().is_err() {
                // Do not turn a malformed request into a seemingly complete list.
                invalid = true;
                continue;
            }
            let what = row.what.as_str();
            let Some(ids) = &row.ids else {
                let confirmed = || {
                    self.module(module)
                        .is_some_and(|m| m.lost_here.iter().any(LostHere::is_unreadable_store))
                };
                if what == What::UNREADABLE && !confirmed() {
                    result.rows.push(row.clone());
                }
                continue;
            };
            if let (Some(count), Some(digest)) = (row.count, row.ids_sha256.as_deref()) {
                if let Some(candidates) = large.get(&(what, count, digest)) {
                    let mut renamed = None;
                    if candidates.iter().any(|candidate| {
                        let differences = renamed_in_large_row(row, ids, candidate);
                        if differences.is_empty() {
                            true
                        } else {
                            renamed.get_or_insert(differences);
                            false
                        }
                    }) {
                        continue;
                    }
                    for difference in renamed.into_iter().flatten() {
                        if seen_renamed.insert((what, difference.0)) {
                            result.other_names.push(other_name(what, difference));
                        }
                    }
                } else {
                    for id in ids.iter().map(String::as_str) {
                        if !listed.contains(&(what, id)) && seen_new.insert((what, id)) {
                            result.new_ids.push(id.to_owned());
                        }
                    }
                }
                // Keep the full count and digest even when all visible IDs match.
                result.rows.push(row.clone());
                continue;
            }

            let mut denied_ids = Vec::new();
            let mut denied_names = row.names.as_ref().map(|_| Vec::new());
            for (id, name) in id_names(ids, row.names.as_deref()) {
                let key = (what, id);
                match complete.get(&key) {
                    Some(names) if names.iter().any(|planned| names_agree(*planned, name)) => {
                        continue
                    }
                    Some(names) => {
                        if seen_renamed.insert(key) {
                            result
                                .other_names
                                .push(other_name(what, (id, names[0], name)));
                        }
                    }
                    None => {
                        if !listed.contains(&key) && seen_new.insert(key) {
                            result.new_ids.push(id.to_owned());
                        }
                    }
                }
                denied_ids.push(id.to_owned());
                if let (Some(names), Some(name)) = (&mut denied_names, name) {
                    names.push(name.to_owned());
                }
            }
            if !denied_ids.is_empty() {
                result.rows.push(HereNow {
                    what: row.what.clone(),
                    count: Some(denied_ids.len() as u64),
                    ids: Some(denied_ids),
                    names: denied_names,
                    ..HereNow::default()
                });
            }
        }
        if invalid || !result.rows.is_empty() {
            Err(result)
        } else {
            Ok(())
        }
    }
}

fn id_names<'a>(
    ids: &'a [String],
    names: Option<&'a [String]>,
) -> impl Iterator<Item = (&'a str, Option<&'a str>)> {
    ids.iter().enumerate().map(move |(i, id)| {
        (
            id.as_str(),
            names.and_then(|n| n.get(i)).map(String::as_str),
        )
    })
}

fn names_agree(planned: Option<&str>, current: Option<&str>) -> bool {
    planned.is_none() || current.is_none() || planned == current
}

type NameDifference<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

fn renamed_in_large_row<'a>(
    current: &'a HereNow,
    ids: &'a [String],
    planned: &'a LostHere,
) -> Vec<NameDifference<'a>> {
    let (Some(current_names), Some(planned_names)) = (&current.names, &planned.names) else {
        return Vec::new();
    };
    let planned: HashMap<_, _> = planned.ids.iter().zip(planned_names).collect();
    ids.iter()
        .zip(current_names)
        .filter_map(|(id, name)| {
            let previous = *planned.get(id)?;
            (previous != name).then_some((
                id.as_str(),
                Some(previous.as_str()),
                Some(name.as_str()),
            ))
        })
        .collect()
}

fn other_name(what: &str, (id, planned, given): NameDifference<'_>) -> OtherName {
    OtherName {
        what: what.into(),
        id: id.to_owned(),
        planned_name: planned.map(str::to_owned),
        given_name: given.map(str::to_owned),
    }
}

/// One id that stands in `here_now` with a name different from the plan's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherName {
    pub what: What,
    pub id: String,
    pub planned_name: Option<String>,
    pub given_name: Option<String>,
}

/// Why a module refuses with `plan_changed` before touching anything: the
/// `here_now` ids that are new to the plan and those with another name.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NotInPlan {
    new_ids: Vec<String>,
    other_names: Vec<OtherName>,
    rows: Vec<HereNow>,
}

impl NotInPlan {
    pub fn new_ids(&self) -> &[String] {
        &self.new_ids
    }

    pub fn other_names(&self) -> &[OtherName] {
        &self.other_names
    }

    /// Valid refusal rows. A truncated row keeps its original count and digest.
    pub fn here_now(&self) -> &[HereNow] {
        &self.rows
    }

    pub fn code(&self) -> &'static str {
        codes::PLAN_CHANGED
    }

    /// Builds the `refused` answer with code `plan_changed` and the offending
    /// `here_now` rows. `sentence` must be English and name no module.
    pub fn answer(&self, sentence: impl Into<String>) -> Answer {
        let mut answer = Answer::refused(self.code(), sentence);
        answer.here_now = self.rows.clone();
        answer
    }

    /// A `plan_changed` answer with a generic sentence naming no module.
    pub fn refusal(&self) -> Answer {
        self.answer("What would be deleted on this computer changed since the plan was confirmed.")
    }
}

impl fmt::Display for NotInPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "deletion does not match the confirmed plan ({} new listed ids, {} renamed listed ids)",
            self.new_ids.len(),
            self.other_names.len()
        )
    }
}

impl std::error::Error for NotInPlan {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    NotAnObject,
    WrongSchema { found: Option<String> },
    TooLarge { bytes: usize },
    InvalidCommitHash,
    InvalidAccountDevice,
    InvalidLostHere { message: String },
    Invalid { message: String },
    Canonical { message: String },
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnObject => f.write_str("plan is not a JSON object"),
            Self::WrongSchema { found } => write!(f, "plan schema {found:?} is not {SCHEMA:?}"),
            Self::TooLarge { bytes } => write!(
                f,
                "plan canonical JSON is {bytes} bytes, over {MAX_PLAN_BYTES} bytes"
            ),
            Self::InvalidCommitHash => {
                f.write_str("backup.commit_hash is not 64 lowercase hexadecimal characters")
            }
            Self::InvalidAccountDevice => {
                f.write_str("lost.account_device is not 64 lowercase hexadecimal characters")
            }
            Self::InvalidLostHere { message } => {
                write!(f, "plan has an invalid lost_here row: {message}")
            }
            Self::Invalid { message } => write!(f, "plan is invalid: {message}"),
            Self::Canonical { message } => {
                write!(f, "could not canonicalize plan: {message}")
            }
        }
    }
}

impl std::error::Error for PlanError {}
