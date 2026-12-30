use std::collections::BTreeSet;
use std::fmt;

use serde::{de, ser::SerializeMap, Deserialize, Deserializer, Serialize, Serializer};

use crate::wire::Object;
use crate::{Address, AddressError, SubjectError, SubjectFilter};

const MAX_SENDERS: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    from: Option<Vec<Address>>,
    subject_contains: Option<SubjectFilter>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RuleError {
    InvalidJson,
    InvalidShape,
    MissingCondition,
    InvalidAllNew,
    EmptyFrom,
    TooManyFrom,
    DuplicateFrom,
    InvalidFrom(AddressError),
    InvalidSubject(SubjectError),
}

impl RuleError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidJson => "invalid_json",
            Self::InvalidShape => "invalid_rule_shape",
            Self::MissingCondition => "missing_condition",
            Self::InvalidAllNew => "invalid_all_new",
            Self::EmptyFrom => "empty_from",
            Self::TooManyFrom => "too_many_from",
            Self::DuplicateFrom => "duplicate_from",
            Self::InvalidFrom(error) => error.code(),
            Self::InvalidSubject(error) => error.code(),
        }
    }
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for RuleError {}

impl Rule {
    /// Require only a matching recipient, with no sender or subject filter.
    pub const fn all_new() -> Self {
        Self {
            from: None,
            subject_contains: None,
        }
    }

    /// Require at least one filter. An explicitly empty sender list is invalid.
    pub fn filtered(
        from: Option<Vec<Address>>,
        subject_contains: Option<SubjectFilter>,
    ) -> Result<Self, RuleError> {
        if from.is_none() && subject_contains.is_none() {
            return Err(RuleError::MissingCondition);
        }
        if let Some(from) = &from {
            check_sender_count(from.len())?;
            let mut keys = BTreeSet::new();
            if from.iter().any(|address| !keys.insert(address.key())) {
                return Err(RuleError::DuplicateFrom);
            }
        }
        Ok(Self {
            from,
            subject_contains,
        })
    }

    pub fn from(&self) -> Option<&[Address]> {
        self.from.as_deref()
    }

    pub fn subject_contains(&self) -> Option<&SubjectFilter> {
        self.subject_contains.as_ref()
    }

    pub fn is_all_new(&self) -> bool {
        self.from.is_none() && self.subject_contains.is_none()
    }

    /// Parse directly from JSON text so duplicate member names cannot be lost.
    pub fn from_json(json: &str) -> Result<Self, RuleError> {
        let Object(wire) = serde_json::from_str::<Object<RuleWire>>(json).map_err(|error| {
            if error.is_data() {
                RuleError::InvalidShape
            } else {
                RuleError::InvalidJson
            }
        })?;
        wire.try_into()
    }
}

fn check_sender_count(count: usize) -> Result<(), RuleError> {
    match count {
        0 => Err(RuleError::EmptyFrom),
        1..=MAX_SENDERS => Ok(()),
        _ => Err(RuleError::TooManyFrom),
    }
}

// Only absence defaults to None. A present member must deserialize as its
// actual type, so null cannot erase a condition.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleWire {
    #[serde(default, deserialize_with = "present")]
    all_new: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    from: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    subject_contains: Option<String>,
}

impl TryFrom<RuleWire> for Rule {
    type Error = RuleError;

    fn try_from(wire: RuleWire) -> Result<Self, Self::Error> {
        if let Some(all_new) = wire.all_new {
            return if all_new && wire.from.is_none() && wire.subject_contains.is_none() {
                Ok(Self::all_new())
            } else {
                Err(RuleError::InvalidAllNew)
            };
        }
        let from = if let Some(from) = wire.from {
            check_sender_count(from.len())?;
            Some(
                from.iter()
                    .map(|address| Address::parse(address).map_err(RuleError::InvalidFrom))
                    .collect::<Result<Vec<_>, _>>()?,
            )
        } else {
            None
        };
        let subject_contains = wire
            .subject_contains
            .as_deref()
            .map(SubjectFilter::parse)
            .transpose()
            .map_err(RuleError::InvalidSubject)?;
        Self::filtered(from, subject_contains)
    }
}

impl<'de> Deserialize<'de> for Rule {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Serde's original error can contain untrusted field names or values.
        Object::<RuleWire>::deserialize(deserializer)
            .map_err(|_| de::Error::custom(RuleError::InvalidShape))?
            .0
            .try_into()
            .map_err(de::Error::custom)
    }
}

impl Serialize for Rule {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(if self.is_all_new() {
            1
        } else {
            usize::from(self.from.is_some()) + usize::from(self.subject_contains.is_some())
        }))?;
        if self.is_all_new() {
            map.serialize_entry("all_new", &true)?;
        }
        if let Some(from) = &self.from {
            let spellings = from.iter().map(Address::as_str).collect::<Vec<_>>();
            map.serialize_entry("from", &spellings)?;
        }
        if let Some(filter) = &self.subject_contains {
            map.serialize_entry("subject_contains", filter.as_str())?;
        }
        map.end()
    }
}
