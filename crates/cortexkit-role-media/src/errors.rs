use std::collections::BTreeMap;

use cortexkit_role_budget::{RefuseReason, Scope, SpendLimit};

use crate::encoded_len;
use crate::realtime::CallProtocol;

pub use cortexkit_role_budget::{SPENDING_UNSETTLED, SPEND_CHECK_UNAVAILABLE, SPEND_LIMIT_REACHED};

pub type CheckResult = Result<(), CheckError>;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckError {
    pub code: String,
    pub field: Option<String>,
}

impl CheckError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            field: None,
        }
    }

    pub fn with_field(mut self, field: impl Into<String>) -> Self {
        self.field = Some(field.into());
        self
    }
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(field) = &self.field {
            write!(f, ": {field}")?;
        }
        Ok(())
    }
}
impl std::error::Error for CheckError {}

open_enum!(RefusalClass { Transient => "transient", Permanent => "permanent" });

impl RefusalClass {
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Transient)
    }
}

wire_struct!(Failure { code: String, class: RefusalClass, message: String } optional {
    retry_after_ms: u64 => with_retry_after_ms,
    detail: BTreeMap<String, String> => with_detail,
});

/// Build the string-only detail for a terminal `spend_limit_reached` failure.
/// Submit and open refusals instead carry the nested `budget/v1` detail.
pub fn spend_limit_failure_detail(
    limit: &SpendLimit,
    card_id: Option<&str>,
) -> BTreeMap<String, String> {
    // Always there, so that an app never says "limit reached" when only the other
    // computers' spending couldn't be checked.
    let reason = limit.reason.as_ref().unwrap_or(&RefuseReason::LimitReached);
    let mut detail = BTreeMap::from([
        ("scope".into(), limit.scope.as_str().into()),
        ("period".into(), limit.period.as_str().into()),
        ("limit_nanos".into(), limit.limit_nanos.to_string()),
        ("spent_nanos".into(), limit.spent_nanos.to_string()),
        ("resets_at_ms".into(), limit.resets_at_ms.to_string()),
        ("reason".into(), reason.as_str().into()),
    ]);
    if limit.scope != Scope::Overall {
        if let Some(id) = &limit.id {
            detail.insert("id".into(), id.clone());
        }
    }
    if let Some(card_id) = card_id {
        detail.insert("card_id".into(), card_id.into());
    }
    detail
}

/// The ERROR-frame detail keeps classification separate from code-specific facts.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct RefusalDetail {
    pub class: RefusalClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    #[serde(flatten)]
    pub members: BTreeMap<String, serde_json::Value>,
}
impl RefusalDetail {
    pub fn new(class: RefusalClass) -> Self {
        Self {
            class,
            retry_after_ms: None,
            members: BTreeMap::new(),
        }
    }
    pub fn with_retry_after_ms(mut self, value: u64) -> Self {
        self.retry_after_ms = Some(value);
        self
    }
    pub fn with_members(mut self, value: BTreeMap<String, serde_json::Value>) -> Self {
        self.members = value;
        self
    }
}

wire_struct!(Refusal {
    code: String,
    message: String,
    detail: RefusalDetail
});

pub const PROTOCOL_UNSUPPORTED: &str = "protocol_unsupported";

pub fn protocol_unsupported(protocol: &CallProtocol, model: &str) -> Refusal {
    Refusal::new(
        PROTOCOL_UNSUPPORTED.into(),
        "The requested model's call protocol was not offered".into(),
        RefusalDetail::new(RefusalClass::Permanent).with_members(BTreeMap::from([
            ("protocol".into(), protocol.as_str().into()),
            ("model".into(), model.into()),
        ])),
    )
}

/// Refusal for a `realtime.token` request whose purpose the contract doesn't
/// define (`media.realtime.token`).
pub fn purpose_unsupported() -> Refusal {
    Refusal::new(
        "unsupported".into(),
        "The requested purpose is not supported".into(),
        RefusalDetail::new(RefusalClass::Permanent)
            .with_members(BTreeMap::from([("field".into(), "purpose".into())])),
    )
}

/// The person allows only local engines for this kind of media and the engine
/// that would run is remote (`media.privacy.enforced`).
pub const PRIVACY_LOCAL_ONLY: &str = "privacy_local_only";

/// The refusal a provider gives instead of sending media off the person's
/// devices. A queued job whose rule became stricter before its request went out
/// fails with the same code, class and message.
///
/// It is permanent, because only the person can change the rule, and it carries
/// no members. The message is written to be shown to that person, so it names
/// neither the engine nor the setting's wire value.
pub fn privacy_local_only() -> Refusal {
    Refusal::new(
        PRIVACY_LOCAL_ONLY.into(),
        "Your privacy settings keep this on your devices, so it was not sent to an online service"
            .into(),
        RefusalDetail::new(RefusalClass::Permanent),
    )
}

/// Refusal for a missing or malformed `offer_sdp` on an `openai_live` call
/// (`media.realtime.offer`). It never quotes the offer.
pub fn offer_sdp_invalid() -> Refusal {
    Refusal::new(
        "invalid_params".into(),
        "The WebRTC offer is missing or malformed".into(),
        RefusalDetail::new(RefusalClass::Permanent)
            .with_members(BTreeMap::from([("field".into(), "offer_sdp".into())])),
    )
}
pub fn check_failure(failure: &Failure) -> CheckResult {
    if failure.message.chars().count() > 1_024 {
        return Err(CheckError::new("invalid_failure").with_field("message"));
    }
    if let Some(detail) = &failure.detail {
        for (key, value) in detail {
            if matches!(key.as_str(), "class" | "retry_after_ms")
                || key.chars().count() > 256
                || value.chars().count() > 256
            {
                return Err(CheckError::new("invalid_failure").with_field(format!("detail.{key}")));
            }
        }
    }
    if failure.code == "routing_refused"
        && failure
            .detail
            .as_ref()
            .and_then(|d| d.get("routing_code"))
            .is_none()
    {
        return Err(CheckError::new("invalid_failure").with_field("detail.routing_code"));
    }
    // Serialization is also checked here so callers do not forward invalid JSON values.
    encoded_len(failure)?;
    Ok(())
}

pub fn truncate_failure_message(message: &str) -> String {
    message.chars().take(1_024).collect()
}

pub fn routing_refusal_class(code: &str) -> RefusalClass {
    if matches!(
        code,
        "account_hold"
            | "account_pool_exhausted"
            | "account_selection_unavailable"
            | "routing_not_ready"
            | "catalog_withdrawn"
    ) {
        RefusalClass::Transient
    } else {
        RefusalClass::Permanent
    }
}
