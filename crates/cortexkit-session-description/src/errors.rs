//! Refusals of `session.describe`. Codes are open strings: a reader keeps a
//! code it doesn't know and treats it as terminal.

use serde::{Deserialize, Serialize};

/// The request is malformed. Terminal.
pub const INVALID_PARAMS: &str = "invalid_params";
/// The scope isn't the owner's or has ended, or this caller may not ask.
/// Terminal.
pub const SCOPE_UNKNOWN: &str = "scope_unknown";
/// The scope lives, but not under the epoch asked for. Terminal.
pub const SCOPE_EPOCH_STALE: &str = "scope_epoch_stale";
/// The plan isn't one of this session, or is no longer kept. Terminal.
pub const PLAN_UNKNOWN: &str = "plan_unknown";
/// The owner is still starting. The only retryable code.
pub const NOT_READY: &str = "not_ready";

/// Every code this version defines.
pub const CODES: &[&str] = &[
    INVALID_PARAMS,
    SCOPE_UNKNOWN,
    SCOPE_EPOCH_STALE,
    PLAN_UNKNOWN,
    NOT_READY,
];

/// Whether the same request may succeed later. Unknown codes are terminal.
pub fn is_retryable(code: &str) -> bool {
    code == NOT_READY
}

pub fn is_terminal(code: &str) -> bool {
    !is_retryable(code)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Refusal {
    pub code: String,
    /// For people. Never tell two refusals apart by it.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Detail>,
}

/// Structured facts of a refusal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Detail {
    /// On `not_ready`: how long to wait before asking again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    /// On `invalid_params`: the member that is wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

impl Refusal {
    fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.to_owned(),
            message: message.to_owned(),
            detail: None,
        }
    }

    pub fn invalid_params(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: INVALID_PARAMS.to_owned(),
            message: message.into(),
            detail: Some(Detail {
                field: Some(field.into()),
                ..Detail::default()
            }),
        }
    }

    /// The one answer for a ref the owner doesn't know, a scope that has
    /// ended and a caller who may not ask. It takes no argument, so these
    /// three can't be told apart.
    pub fn scope_unknown() -> Self {
        Self::new(SCOPE_UNKNOWN, "No live scope with this ref")
    }

    pub fn scope_epoch_stale() -> Self {
        Self::new(SCOPE_EPOCH_STALE, "The scope has another epoch")
    }

    pub fn plan_unknown() -> Self {
        Self::new(PLAN_UNKNOWN, "No such plan is kept for this session")
    }

    pub fn not_ready(retry_after_ms: u64) -> Self {
        Self {
            detail: Some(Detail {
                retry_after_ms: Some(retry_after_ms),
                ..Detail::default()
            }),
            ..Self::new(NOT_READY, "Still starting")
        }
    }

    pub fn is_retryable(&self) -> bool {
        is_retryable(&self.code)
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        self.detail.as_ref()?.retry_after_ms
    }
}
