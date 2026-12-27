//! Other texts a program can send beside their full English wording.

use crate::grammar::{
    is_valid_code, is_valid_group, is_valid_module, is_valid_value_name, is_valid_value_text,
};
use crate::{Join, Value, MAX_VALUES};
use serde::de::Error as _;
use serde::ser::SerializeStruct as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value as JsonValue};
use std::collections::BTreeMap;
use std::fmt;

const MAX_JOIN_PARTS: usize = 32;
const MAX_JOIN_DEPTH: usize = 2;

/// A phrase code and the facts that its words express.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[non_exhaustive]
pub struct Phrase {
    pub code: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, Value>,
    /// Whose code this is. Absent means the program that answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
}

impl Phrase {
    /// Builds a phrase without optional members. Use [`Text::check`] to check
    /// the producer rules after setting the values and module.
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            values: BTreeMap::new(),
            module: None,
        }
    }

    /// Adds or replaces a value by name.
    pub fn with_value(mut self, name: impl Into<String>, value: Value) -> Self {
        self.values.insert(name.into(), value);
        self
    }

    /// Sets the module that owns this code.
    pub fn with_module(mut self, module: impl Into<String>) -> Self {
        self.module = Some(module.into());
        self
    }

    fn check(&self) -> Result<(), TextError> {
        if !is_valid_code(&self.code) {
            return Err(TextError::InvalidCode {
                code: self.code.clone(),
            });
        }
        if let Some(module) = &self.module {
            if !is_valid_module(module) {
                return Err(TextError::InvalidModule {
                    module: module.clone(),
                });
            }
        }
        check_value_count(self.values.len())?;
        for (name, value) in &self.values {
            if !is_valid_value_name(name) {
                return Err(TextError::InvalidValueName { name: name.clone() });
            }
            check_phrase_value(value).map_err(|reason| TextError::InvalidValue {
                name: name.clone(),
                reason,
            })?;
        }
        Ok(())
    }

    fn read(map: &Map<String, JsonValue>) -> Result<Self, TextError> {
        let code = string_member(map, "code")?;
        let mut phrase = Self::new(code);
        if map.contains_key("module") {
            phrase = phrase.with_module(string_member(map, "module")?);
        }
        if let Some(values) = map.get("values") {
            let values = values
                .as_object()
                .ok_or(TextError::InvalidShape("values must be an object"))?;
            check_value_count(values.len())?;
            for (name, value) in values {
                let value =
                    Value::from_known_json(value).ok_or_else(|| TextError::InvalidValue {
                        name: name.clone(),
                        reason: "value does not have one of the contract's wire forms",
                    })?;
                phrase.values.insert(name.clone(), value);
            }
        }
        phrase.check()?;
        Ok(phrase)
    }
}

pub(crate) fn check_phrase_value(value: &Value) -> Result<(), &'static str> {
    if matches!(value, Value::Thing { name: None, .. }) {
        return Err("a thing in a phrase needs its name");
    }
    value.content_error()
}

fn check_value_count(count: usize) -> Result<(), TextError> {
    if count > MAX_VALUES {
        return Err(TextError::TooManyValues { count });
    }
    Ok(())
}

/// A text that stands beside the complete English wording.
///
/// Reading is all or nothing: if one part is malformed, the whole text fails
/// to deserialize and the caller can keep the English wording.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Text {
    Phrase(Phrase),
    /// The English member holds the text to show as it stands.
    AsWritten,
    Joined {
        join: Join,
        of: Vec<Text>,
    },
    /// A piece of outside text, only inside a join.
    Written(String),
}

impl Text {
    /// Builds a joined text. Use [`Text::check`] to validate its parts.
    pub fn joined(join: impl Into<Join>, of: Vec<Self>) -> Self {
        Self::Joined {
            join: join.into(),
            of,
        }
    }

    /// Builds a piece of outside text to put inside a join.
    pub fn written(text: impl Into<String>) -> Self {
        Self::Written(text.into())
    }

    /// Checks grammar, nesting, lengths and value forms before sending a text.
    pub fn check(&self) -> Result<(), TextError> {
        self.check_at(0)
    }

    fn check_at(&self, depth: usize) -> Result<(), TextError> {
        match self {
            Self::Phrase(phrase) => phrase.check(),
            Self::AsWritten => check_as_written(depth),
            Self::Joined { join, of } => {
                check_join(join.as_str(), of.len(), depth)?;
                for part in of {
                    part.check_at(depth + 1)?;
                }
                Ok(())
            }
            Self::Written(text) => check_written(text, depth),
        }
    }

    /// Reads the entire text, ignoring unknown members on text objects.
    /// Malformed known members or any invalid child fail the whole read.
    pub fn from_json(json: &JsonValue) -> Result<Self, TextError> {
        Self::read_at(json, 0)
    }

    fn read_at(json: &JsonValue, depth: usize) -> Result<Self, TextError> {
        if json.as_str() == Some("as_written") {
            check_as_written(depth)?;
            return Ok(Self::AsWritten);
        }
        let map = json.as_object().ok_or(TextError::InvalidShape(
            "expected a text object or the string \"as_written\"",
        ))?;
        match (
            map.contains_key("code"),
            map.contains_key("join"),
            map.contains_key("written"),
        ) {
            (true, false, false) => Phrase::read(map).map(Self::Phrase),
            (false, true, false) => {
                let join = string_member(map, "join")?;
                let of = map
                    .get("of")
                    .and_then(JsonValue::as_array)
                    .ok_or(TextError::InvalidShape("a join needs an array of parts"))?;
                // Check the limits before descending to keep the read bounded.
                check_join(join, of.len(), depth)?;
                let of = of
                    .iter()
                    .map(|part| Self::read_at(part, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Self::joined(join, of))
            }
            (false, false, true) => {
                let text = string_member(map, "written")?;
                check_written(text, depth)?;
                Ok(Self::written(text))
            }
            _ => Err(TextError::InvalidShape(
                "a text object needs exactly one of code, join or written",
            )),
        }
    }

    /// Borrows every phrase in the order it appears, including inside joins.
    pub fn phrases(&self) -> impl Iterator<Item = &Phrase> {
        let mut pending = vec![std::slice::from_ref(self).iter()];
        std::iter::from_fn(move || {
            while let Some(parts) = pending.last_mut() {
                match parts.next() {
                    Some(Self::Phrase(phrase)) => return Some(phrase),
                    Some(Self::Joined { of, .. }) => pending.push(of.iter()),
                    Some(Self::AsWritten | Self::Written(_)) => {}
                    None => {
                        pending.pop();
                    }
                }
            }
            None
        })
    }
}

fn string_member<'a>(
    map: &'a Map<String, JsonValue>,
    member: &'static str,
) -> Result<&'a str, TextError> {
    map.get(member)
        .and_then(JsonValue::as_str)
        .ok_or(TextError::InvalidStringMember { member })
}

fn check_as_written(depth: usize) -> Result<(), TextError> {
    if depth != 0 {
        return Err(TextError::AsWrittenInJoin);
    }
    Ok(())
}

fn check_join(join: &str, count: usize, depth: usize) -> Result<(), TextError> {
    if !is_valid_group(join) {
        return Err(TextError::InvalidJoin {
            join: join.to_owned(),
        });
    }
    if depth >= MAX_JOIN_DEPTH {
        return Err(TextError::JoinTooDeep);
    }
    if !(1..=MAX_JOIN_PARTS).contains(&count) {
        return Err(TextError::InvalidJoinLength { count });
    }
    Ok(())
}

fn check_written(text: &str, depth: usize) -> Result<(), TextError> {
    if depth == 0 {
        return Err(TextError::WrittenOutsideJoin);
    }
    if !is_valid_value_text(text) {
        return Err(TextError::InvalidWritten);
    }
    Ok(())
}

impl Serialize for Text {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Phrase(phrase) => phrase.serialize(serializer),
            Self::AsWritten => serializer.serialize_str("as_written"),
            Self::Joined { join, of } => {
                let mut text = serializer.serialize_struct("Text", 2)?;
                text.serialize_field("join", join)?;
                text.serialize_field("of", of)?;
                text.end()
            }
            Self::Written(written) => {
                let mut text = serializer.serialize_struct("Text", 1)?;
                text.serialize_field("written", written)?;
                text.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json(&JsonValue::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

/// Why a text could not be read or sent.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextError {
    InvalidShape(&'static str),
    InvalidStringMember { member: &'static str },
    InvalidCode { code: String },
    InvalidModule { module: String },
    TooManyValues { count: usize },
    InvalidValueName { name: String },
    InvalidValue { name: String, reason: &'static str },
    InvalidJoin { join: String },
    InvalidJoinLength { count: usize },
    JoinTooDeep,
    AsWrittenInJoin,
    WrittenOutsideJoin,
    InvalidWritten,
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidShape(reason) => write!(f, "invalid text: {reason}"),
            Self::InvalidStringMember { member } => {
                write!(f, "invalid text: {member} must be a string")
            }
            Self::InvalidCode { code } => write!(f, "invalid phrase code {code:?}"),
            Self::InvalidModule { module } => write!(f, "invalid phrase module {module:?}"),
            Self::TooManyValues { count } => {
                write!(
                    f,
                    "a phrase carries at most {MAX_VALUES} values, found {count}"
                )
            }
            Self::InvalidValueName { name } => write!(f, "invalid phrase value name {name:?}"),
            Self::InvalidValue { name, reason } => write!(f, "invalid value {name:?}: {reason}"),
            Self::InvalidJoin { join } => write!(f, "invalid join {join:?}"),
            Self::InvalidJoinLength { count } => {
                write!(f, "a join holds 1 to {MAX_JOIN_PARTS} texts, found {count}")
            }
            Self::JoinTooDeep => {
                write!(f, "a text can have at most {MAX_JOIN_DEPTH} levels of join")
            }
            Self::AsWrittenInJoin => write!(f, "as_written cannot stand inside a join"),
            Self::WrittenOutsideJoin => write!(f, "written can only stand inside a join"),
            Self::InvalidWritten => write!(
                f,
                "written must be 1 to 400 characters without control characters"
            ),
        }
    }
}

impl std::error::Error for TextError {}
