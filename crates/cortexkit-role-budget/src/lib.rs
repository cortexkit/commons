//! Wire types, request validation, and owner reply decoding for `budget/v1`.
//! See CONTRACT.md for the budget owner's and spenders' duties.

#![forbid(unsafe_code)]

mod reply;
mod request;

pub use reply::{decode_release_reply, decode_verdict_reply, ReplyDecodeError};
pub use request::{validate_verdict_request, Kind, ValidationError, VerdictRequest};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const CONTRACT: &str = "budget/v1";
pub const VERDICT: &str = "budget.verdict";
pub const RELEASE: &str = "budget.release";
pub const SPEND_LIMIT_REACHED: &str = "spend_limit_reached";
pub const MALFORMED: &str = "malformed";
pub const NOT_PERMITTED: &str = "not_permitted";

/// Maximum wire amount in US nanodollars, exactly representable in JSON peers.
pub const MAX_NANOS: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum Scope {
    Alfonso,
    Project,
    Overall,
    SignIn,
    Other(String),
}

impl Scope {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Alfonso => "alfonso",
            Self::Project => "project",
            Self::Overall => "overall",
            Self::SignIn => "sign_in",
            Self::Other(value) => value.as_str(),
        }
    }
}

impl From<String> for Scope {
    fn from(value: String) -> Self {
        match value.as_str() {
            "alfonso" => Self::Alfonso,
            "project" => Self::Project,
            "overall" => Self::Overall,
            "sign_in" => Self::SignIn,
            _ => Self::Other(value),
        }
    }
}

impl From<Scope> for String {
    fn from(value: Scope) -> Self {
        match value {
            Scope::Alfonso => "alfonso".into(),
            Scope::Project => "project".into(),
            Scope::Overall => "overall".into(),
            Scope::SignIn => "sign_in".into(),
            Scope::Other(value) => value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum Period {
    Day,
    Month,
    Other(String),
}

impl Period {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Day => "day",
            Self::Month => "month",
            Self::Other(value) => value.as_str(),
        }
    }
}

impl From<String> for Period {
    fn from(value: String) -> Self {
        match value.as_str() {
            "day" => Self::Day,
            "month" => Self::Month,
            _ => Self::Other(value),
        }
    }
}

impl From<Period> for String {
    fn from(value: Period) -> Self {
        match value {
            Period::Day => "day".into(),
            Period::Month => "month".into(),
            Period::Other(value) => value,
        }
    }
}

/// Why the budget owner refused a request with this limit.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum RefuseReason {
    LimitReached,
    TotalsUnsynced,
    Other(String),
}

impl RefuseReason {
    pub fn as_str(&self) -> &str {
        match self {
            Self::LimitReached => "limit_reached",
            Self::TotalsUnsynced => "totals_unsynced",
            Self::Other(value) => value.as_str(),
        }
    }
}

impl From<String> for RefuseReason {
    fn from(value: String) -> Self {
        match value.as_str() {
            "limit_reached" => Self::LimitReached,
            "totals_unsynced" => Self::TotalsUnsynced,
            _ => Self::Other(value),
        }
    }
}

impl From<RefuseReason> for String {
    fn from(value: RefuseReason) -> Self {
        match value {
            RefuseReason::LimitReached => "limit_reached".into(),
            RefuseReason::TotalsUnsynced => "totals_unsynced".into(),
            RefuseReason::Other(value) => value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SpendLimit {
    pub scope: Scope,
    /// The agent, project or credential id. Absent for an overall limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub period: Period,
    #[serde(with = "nanos")]
    pub limit_nanos: u64,
    /// Counted spend plus open reservations this period, before this request.
    #[serde(with = "nanos")]
    pub spent_nanos: u64,
    pub resets_at_ms: u64,
    /// Only set on a refusal and its relayed detail, never on a pending verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RefuseReason>,
}

impl SpendLimit {
    pub fn new(
        scope: Scope,
        period: Period,
        limit_nanos: u64,
        spent_nanos: u64,
        resets_at_ms: u64,
    ) -> Self {
        Self {
            scope,
            id: None,
            period,
            limit_nanos,
            spent_nanos,
            resets_at_ms,
            reason: None,
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with_reason(mut self, reason: RefuseReason) -> Self {
        self.reason = Some(reason);
        self
    }

    /// On a refusal, an omitted reason means the limit was reached.
    pub fn effective_reason(&self) -> &RefuseReason {
        static DEFAULT_REASON: RefuseReason = RefuseReason::LimitReached;
        self.reason.as_ref().unwrap_or(&DEFAULT_REASON)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Verdict {
    Allow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold_expires_at_ms: Option<u64>,
    },
    Refuse {
        limit: SpendLimit,
    },
    Pending {
        limit: SpendLimit,
        card_id: String,
    },
}

impl Verdict {
    /// Permission without a recorded hold does not prove there is no limit.
    pub fn allow() -> Self {
        Self::Allow {
            hold_id: None,
            hold_expires_at_ms: None,
        }
    }

    pub fn allow_with_hold(hold_id: impl Into<String>, hold_expires_at_ms: u64) -> Self {
        Self::Allow {
            hold_id: Some(hold_id.into()),
            hold_expires_at_ms: Some(hold_expires_at_ms),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SpendLimitReached {
    pub limit: SpendLimit,
    /// Present while the person's card is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
}

impl SpendLimitReached {
    pub fn new(limit: SpendLimit) -> Self {
        Self {
            limit,
            card_id: None,
        }
    }

    pub fn with_card_id(mut self, card_id: impl Into<String>) -> Self {
        self.card_id = Some(card_id.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReleaseRequest {
    pub hold_id: String,
}

impl ReleaseRequest {
    pub fn new(hold_id: impl Into<String>) -> Self {
        Self {
            hold_id: hold_id.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReleaseReply {
    pub released: bool,
}

impl ReleaseReply {
    pub fn new(released: bool) -> Self {
        Self { released }
    }
}

mod nanos {
    use super::*;

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        if *value > MAX_NANOS {
            return Err(serde::ser::Error::custom(
                "amount exceeds 2^53 - 1 nanodollars",
            ));
        }
        serializer.serialize_u64(*value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let value = u64::deserialize(deserializer)?;
        if value > MAX_NANOS {
            return Err(serde::de::Error::custom(
                "amount exceeds 2^53 - 1 nanodollars",
            ));
        }
        Ok(value)
    }
}
