//! `agent_data.busy {refs}`: whether each ref's data can be cut now.
//!
//! "Busy" covers anything that would change the data during a move: a turn
//! or run in flight, a queued send, an open approval card, a background
//! job. A read: it changes nothing and needs no `cutId`.

use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::refs::Refs;

/// Example `reason_code` values from the contract. The set is open: a
/// participant may answer with another short code, and a reader that does
/// not know one still shows `reason`.
pub mod reason_codes {
    pub const TURN_IN_FLIGHT: &str = "turn_in_flight";
    pub const RUN_ACTIVE: &str = "run_active";
    pub const SEND_QUEUED: &str = "send_queued";
    pub const APPROVAL_OPEN: &str = "approval_open";
    pub const HISTORIAN_RUNNING: &str = "historian_running";
    pub const DREAMER_RUNNING: &str = "dreamer_running";
}

/// The `busy` request: `{refs}`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct BusyRequest {
    pub refs: Refs,
}

impl BusyRequest {
    pub fn new(refs: Refs) -> Self {
        Self { refs }
    }
}

/// The `busy` reply: `{refs: [{state, reason_code?, reason?, detail?}]}`, one entry
/// per request ref, in request order.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct BusyReply {
    pub refs: Vec<BusyEntry>,
}

impl BusyReply {
    pub fn new(refs: Vec<BusyEntry>) -> Self {
        Self { refs }
    }

    /// Whether this reply has one entry per ref of `request`. Entries carry
    /// no ref of their own, so a reply of any other length cannot be read.
    pub fn answers(&self, request: &BusyRequest) -> bool {
        self.refs.len() == request.refs.len()
    }

    /// Whether any ref blocks a move: `busy` or `unknown`.
    pub fn any_busy(&self) -> bool {
        self.refs.iter().any(|entry| entry.state.counts_as_busy())
    }
}

/// The `busy` answer for one request ref: its state and optional
/// explanations (CONTRACT.md §7.2).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct BusyEntry {
    pub state: BusyState,
    /// A short code the phone can show without parsing text
    /// ([`reason_codes`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    /// Short text the participant writes for the operator to read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A participant-defined JSON object passed through unchanged to the apps.
    #[serde(
        default,
        deserialize_with = "deserialize_detail",
        skip_serializing_if = "Option::is_none"
    )]
    pub detail: Option<Value>,
}

impl BusyEntry {
    pub fn new(state: BusyState) -> Self {
        Self {
            state,
            reason_code: None,
            reason: None,
            detail: None,
        }
    }

    pub fn with_reason_code(mut self, reason_code: impl Into<String>) -> Self {
        self.reason_code = Some(reason_code.into());
        self
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// Explain why the ref is busy. Returns an error if `detail` isn't a JSON object.
    pub fn with_detail(mut self, detail: Value) -> Result<Self, &'static str> {
        self.detail = Some(check_detail(detail)?);
        Ok(self)
    }
}

fn check_detail(detail: Value) -> Result<Value, &'static str> {
    if detail.is_object() {
        Ok(detail)
    } else {
        Err("detail must be a JSON object")
    }
}

fn deserialize_detail<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Value>, D::Error> {
    // Only omission means no detail. A present null is not an object.
    check_detail(Value::deserialize(de)?)
        .map(Some)
        .map_err(D::Error::custom)
}

/// `idle`, `busy` or `unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BusyState {
    Idle,
    Busy,
    /// The participant could not tell whether the data is idle. Counts as
    /// busy: a move that cuts data still being written would lose those
    /// writes or fork the agent, so only a confirmed `idle` lets it go on.
    Unknown,
}

impl BusyState {
    /// Whether this state blocks moving the agent. `unknown` counts as
    /// busy, because a move cut while data may still be changing would lose
    /// or fork the changes.
    pub fn counts_as_busy(self) -> bool {
        self != Self::Idle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn busy_entry_without_detail_keeps_original_bytes() {
        let wire =
            r#"{"state":"busy","reason_code":"turn_in_flight","reason":"a turn is in flight"}"#;
        let built = BusyEntry::new(BusyState::Busy)
            .with_reason_code(reason_codes::TURN_IN_FLIGHT)
            .with_reason("a turn is in flight");
        let decoded: BusyEntry = serde_json::from_str(wire).unwrap();
        assert_eq!(decoded, built);
        assert_eq!(decoded.detail, None);
        assert_eq!(serde_json::to_string(&decoded).unwrap(), wire);
    }

    #[test]
    fn busy_detail_round_trips_as_an_opaque_object() {
        for detail in [
            json!({}),
            json!({"participant_defined": [42, null, {"extra": true}]}),
        ] {
            let wire = json!({"state": "busy", "detail": detail});
            let built = BusyEntry::new(BusyState::Busy).with_detail(detail).unwrap();
            let decoded: BusyEntry = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(decoded, built);
            assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
        }
    }

    #[test]
    fn busy_non_object_detail_is_rejected_and_named() {
        for detail in [
            json!("explanation"),
            json!([]),
            json!(null),
            json!(1),
            json!(true),
        ] {
            let wire = json!({"refs": [{"state": "busy", "detail": detail}]});
            let error = serde_json::from_value::<BusyReply>(wire).unwrap_err();
            assert!(error.to_string().contains("detail"), "{detail}: {error}");
            assert!(BusyEntry::new(BusyState::Busy)
                .with_detail(detail)
                .unwrap_err()
                .contains("detail"));
        }
    }
}
