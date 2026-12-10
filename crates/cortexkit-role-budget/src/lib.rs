//! Wire types and pure request validation for spend limits (`budget/v1`).
//! See CONTRACT.md for the budget owner's and spenders' duties.

#![forbid(unsafe_code)]

mod request;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Scope {
    Alfonso,
    Project,
    Overall,
    SignIn,
}

impl Scope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alfonso => "alfonso",
            Self::Project => "project",
            Self::Overall => "overall",
            Self::SignIn => "sign_in",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Period {
    Day,
    Month,
}

impl Period {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Month => "month",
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
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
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
