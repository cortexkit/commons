//! One cause (`Cause`) and the list a program sends (`Causes`, 1 to 8 entries).

use crate::grammar::{is_valid_code, is_valid_group, is_valid_module, is_valid_value_name};
use crate::{Group, Started, Value, MAX_CAUSES, MAX_VALUES};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value as JsonValue};
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Deref;

/// One cause: the facts an app needs to say what went wrong in the person's
/// language. Build with [`Cause::new`] and the `with_*` builders; call
/// [`Cause::check`] to check producer rules.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Cause {
    /// The exact cause, 1 to 64 characters of `a-z`, `0-9` and `_`, the first a letter.
    pub code: String,
    /// What kind of trouble. Kept as sent; a reader treats an unknown group as `other`.
    pub group: Group,
    /// Whose code this is. Absent means the program that answers.
    pub module: Option<String>,
    /// Named facts for the words. On the wire `values?: {name: value}`.
    pub values: BTreeMap<String, Value>,
    /// Whether work that costs money or changes something began.
    pub started: Option<Started>,
}

impl Cause {
    /// A cause with `code` and `group`, and nothing optional set yet.
    ///
    /// The builders do not check grammar or lengths; call [`Cause::check`].
    pub fn new(code: impl Into<String>, group: impl Into<Group>) -> Self {
        Self {
            code: code.into(),
            group: group.into(),
            module: None,
            values: BTreeMap::new(),
            started: None,
        }
    }

    /// Sets `module` (1 to 64 characters of `a-z`, `0-9` and `-`).
    pub fn with_module(mut self, module: impl Into<String>) -> Self {
        self.module = Some(module.into());
        self
    }

    /// Adds or replaces a value by name.
    pub fn with_value(mut self, name: impl Into<String>, value: Value) -> Self {
        self.values.insert(name.into(), value);
        self
    }

    /// Sets `started` (`"no"`, `"unknown"` or `"yes"` for producers).
    pub fn with_started(mut self, started: impl Into<Started>) -> Self {
        self.started = Some(started.into());
        self
    }

    /// The group a reader reports: the group itself when this crate knows it,
    /// else `"other"`. `group` itself always keeps what was sent.
    pub fn group_for_reader(&self) -> &str {
        self.group.for_reader()
    }

    /// Strict producer checks: code and value-name grammar, module grammar,
    /// group and started values, lengths, number of values, string and
    /// integer value limits, control characters and value wire forms.
    pub fn check(&self) -> Result<(), CauseError> {
        if !is_valid_code(&self.code) {
            return Err(CauseError::InvalidCode {
                code: self.code.clone(),
            });
        }
        if !is_valid_group(self.group.as_str()) {
            return Err(CauseError::InvalidGroup {
                group: self.group.as_str().to_owned(),
            });
        }
        if let Some(module) = &self.module {
            if !is_valid_module(module) {
                return Err(CauseError::InvalidModule {
                    module: module.clone(),
                });
            }
        }
        if let Some(started) = &self.started {
            if !started.known() {
                return Err(CauseError::InvalidStarted {
                    started: started.as_str().to_owned(),
                });
            }
        }
        if self.values.len() > MAX_VALUES {
            return Err(CauseError::TooManyValues {
                count: self.values.len(),
            });
        }
        for (name, value) in &self.values {
            if !is_valid_value_name(name) {
                return Err(CauseError::InvalidValueName { name: name.clone() });
            }
            if let Err(reason) = value.content_error() {
                return Err(CauseError::InvalidValue {
                    value: Some(name.clone()),
                    reason,
                });
            }
        }
        Ok(())
    }

    /// The entry as a JSON object: `code`, `group`, and only the optional
    /// members that are set (and non-empty `values`). Never panics.
    pub fn to_json_value(&self) -> JsonValue {
        let mut map = Map::new();
        map.insert("code".to_owned(), JsonValue::String(self.code.clone()));
        map.insert(
            "group".to_owned(),
            JsonValue::String(self.group.as_str().to_owned()),
        );
        if let Some(module) = &self.module {
            map.insert("module".to_owned(), JsonValue::String(module.clone()));
        }
        if !self.values.is_empty() {
            let mut values = Map::new();
            for (name, value) in &self.values {
                values.insert(name.clone(), value.to_json());
            }
            map.insert("values".to_owned(), JsonValue::Object(values));
        }
        if let Some(started) = &self.started {
            map.insert(
                "started".to_owned(),
                JsonValue::String(started.as_str().to_owned()),
            );
        }
        JsonValue::Object(map)
    }

    fn from_json_object(map: &Map<String, JsonValue>) -> Self {
        let code = map
            .get("code")
            .and_then(JsonValue::as_str)
            .unwrap_or("")
            .to_owned();
        let group = map.get("group").and_then(JsonValue::as_str).unwrap_or("");
        let module = map
            .get("module")
            .and_then(JsonValue::as_str)
            .map(str::to_owned);
        let values = match map.get("values").and_then(JsonValue::as_object) {
            Some(values) => values
                .iter()
                .map(|(name, value)| (name.clone(), Value::from_json(value)))
                .collect(),
            None => BTreeMap::new(),
        };
        let started = map
            .get("started")
            .and_then(JsonValue::as_str)
            .map(Started::from);
        Self {
            code,
            group: Group::from(group),
            module,
            values,
            started,
        }
    }
}

impl Serialize for Cause {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Cause {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Deserializes the JSON object shape leniently on members that the
        // entry's own grammar leaves open; strict checks live in `check()`.
        let json = JsonValue::deserialize(deserializer)?;
        let Some(map) = json.as_object() else {
            return Err(D::Error::custom("a cause must be a JSON object"));
        };
        if !map.get("code").is_some_and(JsonValue::is_string) {
            return Err(D::Error::custom("a cause needs a string code"));
        }
        if !map.get("group").is_some_and(JsonValue::is_string) {
            return Err(D::Error::custom("a cause needs a string group"));
        }
        Ok(Self::from_json_object(map))
    }
}

/// Why a [`Cause`] or [`Causes`] fails strict checks.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CauseError {
    InvalidCode {
        code: String,
    },
    InvalidGroup {
        group: String,
    },
    InvalidModule {
        module: String,
    },
    InvalidStarted {
        started: String,
    },
    TooManyValues {
        count: usize,
    },
    InvalidValueName {
        name: String,
    },
    InvalidValue {
        value: Option<String>,
        reason: &'static str,
    },
    EmptyCauses,
    TooManyCauses {
        count: usize,
    },
}

impl fmt::Display for CauseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCode { code } => write!(
                f,
                "invalid cause code {code:?}: expected 1 to 64 characters of a-z, 0-9 and _, starting with a letter"
            ),
            Self::InvalidGroup { group } => write!(
                f,
                "invalid cause group {group:?}: expected a non-blank string of at most 64 characters without control characters"
            ),
            Self::InvalidModule { module } => write!(
                f,
                "invalid module {module:?}: expected 1 to 64 characters of a-z, 0-9 and -"
            ),
            Self::InvalidStarted { started } => write!(
                f,
                "invalid started value {started:?}: producers send \"no\", \"unknown\" or \"yes\""
            ),
            Self::TooManyValues { count } => {
                write!(f, "a cause carries at most {MAX_VALUES} values, found {count}")
            }
            Self::InvalidValueName { name } => write!(
                f,
                "invalid value name {name:?}: expected 1 to 32 characters of a-z, 0-9 and _, starting with a letter"
            ),
            Self::InvalidValue { value, reason } => match value {
                Some(name) => write!(f, "invalid value {name:?}: {reason}"),
                None => write!(f, "invalid value: {reason}"),
            },
            Self::EmptyCauses => write!(f, "a causes list is never empty (1 to {MAX_CAUSES} entries)"),
            Self::TooManyCauses { count } => write!(
                f,
                "a causes list holds at most {MAX_CAUSES} entries, found {count}"
            ),
        }
    }
}

impl std::error::Error for CauseError {}

/// The 1 to 8 causes sent in one place, most important first.
///
/// Every value of this type holds 1 to 8 entries: the constructors and the
/// lenient readers return no list (or `None`) rather than build an empty or
/// over-long one.
#[derive(Clone, Debug, PartialEq)]
pub struct Causes {
    causes: Vec<Cause>,
}

impl Causes {
    /// Checks the 1 to 8 length rule and builds the list.
    pub fn new(causes: Vec<Cause>) -> Result<Self, CauseError> {
        if causes.is_empty() {
            return Err(CauseError::EmptyCauses);
        }
        if causes.len() > MAX_CAUSES {
            return Err(CauseError::TooManyCauses {
                count: causes.len(),
            });
        }
        Ok(Self { causes })
    }

    /// Checks the 1 to 8 length rule and runs [`Cause::check`] on every entry.
    pub fn check(&self) -> Result<(), CauseError> {
        if self.causes.is_empty() {
            return Err(CauseError::EmptyCauses);
        }
        if self.causes.len() > MAX_CAUSES {
            return Err(CauseError::TooManyCauses {
                count: self.causes.len(),
            });
        }
        for cause in &self.causes {
            cause.check()?;
        }
        Ok(())
    }

    /// Borrows the entries in their order, most important first.
    pub fn as_slice(&self) -> &[Cause] {
        &self.causes
    }

    /// Number of entries (always between 1 and 8).
    pub fn len(&self) -> usize {
        self.causes.len()
    }

    /// Always `false`, because a `Causes` never holds an empty list.
    pub fn is_empty(&self) -> bool {
        self.causes.is_empty()
    }

    /// The most important entry (always present by construction).
    pub fn first(&self) -> &Cause {
        &self.causes[0]
    }

    /// Consumes the list into its entries.
    pub fn into_vec(self) -> Vec<Cause> {
        self.causes
    }

    /// Reads `detail.causes` leniently, as `CONTRACT.md` says for readers:
    ///
    /// - Unknown members of an entry and of `detail` are ignored.
    /// - An entry is skipped only when it is not an object or lacks a valid
    ///   `code` or `group`; the rest of the list still counts.
    /// - Values and optional members are kept as they came (unknown values
    ///   keep their JSON form in [`Value::Other`], so checking them against
    ///   the reader's list can still treat the entry as an unknown code).
    ///
    /// Returns `None` when `detail` is not an object, `causes` is missing or
    /// not an array, or no valid entry remains. If more than 8 entries are
    /// valid, keeps the first 8 (most important first).
    pub fn from_detail(detail: &JsonValue) -> Option<Self> {
        Self::from_object(detail)
    }

    /// Reads `"causes"` directly beside state, `summary` or text (a failed
    /// row, a health report, a stored notice). Same lenient rules as
    /// [`Causes::from_detail`].
    pub fn from_object(object: &JsonValue) -> Option<Self> {
        let array = object.get("causes")?.as_array()?;
        Self::from_array_lenient(array)
    }

    fn from_array_lenient(array: &[JsonValue]) -> Option<Self> {
        let mut kept = Vec::new();
        for item in array {
            if let Some(cause) = Self::lenient_entry(item) {
                kept.push(cause);
                if kept.len() == MAX_CAUSES {
                    break;
                }
            }
        }
        Causes::new(kept).ok()
    }

    fn lenient_entry(item: &JsonValue) -> Option<Cause> {
        let map = item.as_object()?;
        let code = map.get("code").and_then(JsonValue::as_str)?;
        let group = map.get("group").and_then(JsonValue::as_str)?;
        if !is_valid_code(code) || !is_valid_group(group) {
            return None;
        }
        Some(Cause::from_json_object(map))
    }

    /// Writes this list under `detail.causes` and returns the new `detail`,
    /// keeping every other member that an object `detail` already had
    /// (including a plain-word `cause` member, which is left untouched).
    ///
    /// When `detail` is `None` or not a JSON object (for example `null` or a
    /// string), there is no `detail.causes` slot to write into; the result is
    /// a fresh object `{"causes": [...]}`.
    pub fn add_to_detail(&self, detail: Option<JsonValue>) -> JsonValue {
        self.add_to_object(detail)
    }

    /// Writes `"causes"` directly on an object beside its other members
    /// (row state, `summary` or text). Same rules as [`Causes::add_to_detail`].
    pub fn add_to_object(&self, object: Option<JsonValue>) -> JsonValue {
        let mut map = match object {
            Some(JsonValue::Object(map)) => map,
            _ => Map::new(),
        };
        let array = self.causes.iter().map(Cause::to_json_value).collect();
        map.insert("causes".to_owned(), JsonValue::Array(array));
        JsonValue::Object(map)
    }

    /// Builds a passed-on list: `own` (the entry of whoever answers, first)
    /// followed by `origin`'s entries. Each origin entry keeps what it came
    /// with, except that an absent `module` is filled with `origin_module`.
    ///
    /// Stops after 8 entries so the most important first entries fit the
    /// 1 to 8 rule. `origin` is `None` when nothing came back from the origin
    /// (then the result is just `own`).
    pub fn pass_on(own: Cause, origin: Option<&Causes>, origin_module: impl Into<String>) -> Self {
        let origin_module = origin_module.into();
        let mut causes = Vec::with_capacity(MAX_CAUSES);
        causes.push(own);
        if let Some(origin) = origin {
            for entry in &origin.causes {
                if causes.len() == MAX_CAUSES {
                    break;
                }
                let mut entry = entry.clone();
                if entry.module.is_none() {
                    entry.module = Some(origin_module.clone());
                }
                causes.push(entry);
            }
        }
        Self { causes }
    }

    /// Shorthand for `Causes::pass_on(own, Some(self), origin_module)`:
    /// passes on this origin list behind `own`.
    pub fn passed_on(&self, own: Cause, origin_module: impl Into<String>) -> Self {
        Self::pass_on(own, Some(self), origin_module)
    }
}

impl From<Cause> for Causes {
    fn from(cause: Cause) -> Self {
        Self {
            causes: vec![cause],
        }
    }
}

impl TryFrom<Vec<Cause>> for Causes {
    type Error = CauseError;

    fn try_from(causes: Vec<Cause>) -> Result<Self, Self::Error> {
        Self::new(causes)
    }
}

impl Deref for Causes {
    type Target = [Cause];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl IntoIterator for Causes {
    type Item = Cause;
    type IntoIter = std::vec::IntoIter<Cause>;

    fn into_iter(self) -> Self::IntoIter {
        self.causes.into_iter()
    }
}

impl<'a> IntoIterator for &'a Causes {
    type Item = &'a Cause;
    type IntoIter = std::slice::Iter<'a, Cause>;

    fn into_iter(self) -> Self::IntoIter {
        self.causes.iter()
    }
}

impl Serialize for Causes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let array: Vec<JsonValue> = self.causes.iter().map(Cause::to_json_value).collect();
        JsonValue::Array(array).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Causes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let causes = Vec::<Cause>::deserialize(deserializer)?;
        Causes::new(causes).map_err(D::Error::custom)
    }
}
