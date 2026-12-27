//! The owner's session-wide gate on starting or resuming a turn.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// A session is addressed by its route, never by a request member.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SessionHoldRequest {
    pub on: bool,
    pub rev: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_reason"
    )]
    pub reason: Option<String>,
}

impl SessionHoldRequest {
    pub fn new(on: bool, rev: u64) -> Self {
        Self {
            on,
            rev,
            reason: None,
        }
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
}

/// The highest `rev`, 2^53 - 1. Only `on: false` may use it.
pub const MAX_REV: u64 = 9_007_199_254_740_991;

fn is_reason(reason: &str) -> bool {
    (1..=64).contains(&reason.len())
        && reason
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn decode_reason<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let reason = String::deserialize(deserializer)?;
    if !is_reason(&reason) {
        return Err(serde::de::Error::custom(
            "reason must be 1–64 lowercase ASCII letters, digits or underscores",
        ));
    }
    Ok(Some(reason))
}

/// Decode request parameters before writing. An error is the exact field to
/// name in an `invalid_params` refusal.
pub fn check_request(params: &Map<String, Value>) -> Result<SessionHoldRequest, String> {
    for key in params.keys() {
        if !matches!(key.as_str(), "on" | "rev" | "reason") {
            return Err(key.clone());
        }
    }
    let on = params.get("on").and_then(Value::as_bool).ok_or("on")?;
    let rev = params.get("rev").and_then(Value::as_u64).ok_or("rev")?;
    // A session held at the highest number could never be released again.
    if rev > MAX_REV || (on && rev == MAX_REV) {
        return Err("rev".into());
    }
    let mut request = SessionHoldRequest::new(on, rev);
    if let Some(reason) = params.get("reason") {
        request = request.with_reason(
            reason
                .as_str()
                .filter(|reason| is_reason(reason))
                .ok_or("reason")?,
        );
    }
    Ok(request)
}

/// The durable hold state; the number of waiting sends is a separate observation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SessionHoldState {
    pub on: bool,
    pub rev: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl SessionHoldState {
    pub fn new(on: bool, rev: u64) -> Self {
        Self {
            on,
            rev,
            reason: None,
        }
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
}

/// Apply a request to the current durable revision. A stale request can't
/// change the gate or replace the reason the owner last set.
pub fn apply(current: &SessionHoldState, request: &SessionHoldRequest) -> (SessionHoldState, bool) {
    if request.rev <= current.rev {
        return (current.clone(), false);
    }
    (
        SessionHoldState {
            on: request.on,
            rev: request.rev,
            reason: request.reason.clone(),
        },
        true,
    )
}

/// Always reports the current state, even after an equal or older revision.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SessionHoldReply {
    #[serde(flatten)]
    pub state: SessionHoldState,
    /// Sends that would start or continue a turn.
    pub waiting: u64,
}

impl SessionHoldReply {
    pub fn new(state: SessionHoldState, waiting: u64) -> Self {
        Self { state, waiting }
    }
}
