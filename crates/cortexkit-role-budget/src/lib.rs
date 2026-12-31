//! Wire types, request validation, and owner reply decoding for `budget/v1`.
//! See CONTRACT.md for the budget owner's and spenders' duties.

#![forbid(unsafe_code)]

mod media;
mod outage;
mod reply;
mod request;

pub use media::{
    Covers, EstCovers, MediaKind, MediaPeriod, MediaRule, MediaScope, MediaSpend, MediaUse, Mode,
    OutputFacts,
};
pub use outage::{
    spend_check_action, spending_unsettled_action, spending_unsettled_deadline_ms,
    spending_unsettled_retry_pause, verdict_retry_pause, CatalogAnswer, LastLimits, Limits,
    OwnerCatalog, SpendCheck, SpendCheckAction, FIRST_VERDICT_RETRY_PAUSE, LIVE_SPEND_CHECK_GRACE,
    MAX_VERDICT_RETRY_PAUSE, NEW_SPEND_CHECK_WAIT, SPENDING_UNSETTLED_DEFAULT_RETRY_MS,
    SPENDING_UNSETTLED_WAIT,
};
pub use reply::{
    decode_release_reply, decode_verdict_reply, decode_verdict_reply_with_approval,
    decode_verdict_reply_with_limits, decode_withdraw_reply, encode_verdict_reply_with_limits,
    ReplyDecodeError,
};
pub use request::{
    decode_verdict_ask, validate_verdict_request, CardPolicy, Kind, PlacementRun,
    UnpricedVerdictRequest, ValidationError, VerdictAsk, VerdictRequest,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const CONTRACT: &str = "budget/v1";
/// Listed by owners that evaluate the media facts and rules in `budget/v1`.
pub const BUDGET_MEDIA_CAPABILITY: &str = "budget-media/v1";
/// Listed by owners that read [`MediaSpend::output_facts`].
pub const MEDIA_OUTPUT_FACTS_CAPABILITY: &str = "media-output-facts/v1";
/// Listed by owners that serve `budget.withdraw`; a spender holds single
/// requests on a card only while the owner lists it.
pub const BUDGET_CARD_WAIT_CAPABILITY: &str = "budget-card-wait/v1";
/// Listed by owners that accept a `budget.verdict` without an estimate.
pub const BUDGET_UNPRICED_CAPABILITY: &str = "budget-unpriced/v1";
/// Listed by owners that also accept a `hold_id` without an estimate.
pub const BUDGET_UNPRICED_EXTEND_CAPABILITY: &str = "budget-unpriced-extend/v1";
/// Listed by owners that accept an estimate for a whole run ([`EstCovers::Run`]).
pub const BUDGET_RUN_ESTIMATE_CAPABILITY: &str = "budget-run-estimate/v1";
/// Listed by owners that compare an earlier request with a strict repeat.
pub const BUDGET_STRICT_PLACEMENT_CAPABILITY: &str = "budget-strict-placement/v1";
/// Listed by owners whose approvals can cover later steps of a run.
pub const BUDGET_RUN_APPROVAL_CAPABILITY: &str = "budget-run-approval/v1";
/// Listed together with `budget-run-approval/v1` by owners whose placement approvals can cover a run.
pub const BUDGET_RUN_APPROVAL_PLACEMENT_CAPABILITY: &str = "budget-run-approval-placement/v1";
/// Listed by owners that know [`ReleaseRequest::nothing_sent`].
pub const BUDGET_RELEASE_UNUSED_CAPABILITY: &str = "budget-release-unused/v1";
/// Listed by owners that say whether a limit exists for the kind being checked.
pub const LIMITS_KNOWN_CAPABILITY: &str = "budget-limits-known/v1";
/// Named in `consumer_capabilities` by spenders that read the `limits` word.
pub const LIMITS_KNOWN_CONSUMER: &str = "limits-known/v1";
/// Named in `consumer_capabilities` by spenders that read the `wait` verdict.
pub const SPENDING_UNSETTLED_CONSUMER: &str = "spending-unsettled/v1";
/// Named by a spender in the `consumer_capabilities` of its route when none of its
/// readers drops a [`SpendLimit`] because of a member that it doesn't know. The owner
/// sends `held_nanos` and later optional members only to such a spender.
pub const OPEN_SPEND_LIMIT_CONSUMER: &str = "open-spend-limit/v1";
/// Named in `consumer_capabilities` by readers of [`SpendLimitReached::keys_exhausted`].
pub const SPEND_KEYS_EXHAUSTED_CONSUMER: &str = "spend-keys-exhausted/v1";
pub const VERDICT: &str = "budget.verdict";
pub const RELEASE: &str = "budget.release";
pub const WITHDRAW: &str = "budget.withdraw";
pub const SPEND_LIMIT_REACHED: &str = "spend_limit_reached";
/// Retryable spender refusal for a request that waited on a still-open card;
/// its detail is [`SpendApprovalPending`].
pub const SPEND_APPROVAL_PENDING: &str = "spend_approval_pending";
/// Retryable spender refusal when a required spending check cannot be answered.
pub const SPEND_CHECK_UNAVAILABLE: &str = "spend_check_unavailable";
/// Retryable spender refusal when earlier spending could not be checked in time.
pub const SPENDING_UNSETTLED: &str = "spending_unsettled";
/// Final owner refusal of every bind and call while its database is damaged. A
/// spender treats it as an absent owner; the contract says what differs.
pub const STORE_DAMAGED: &str = "store_damaged";
pub const MALFORMED: &str = "malformed";
pub const NOT_PERMITTED: &str = "not_permitted";
/// Retryable owner refusal when a required approval card cannot be filed.
pub const UNAVAILABLE: &str = "unavailable";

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
    /// A person answered no to the card of this request. The work ends; nobody looks for another key.
    Declined,
    Other(String),
}

impl RefuseReason {
    pub fn as_str(&self) -> &str {
        match self {
            Self::LimitReached => "limit_reached",
            Self::TotalsUnsynced => "totals_unsynced",
            Self::Declined => "declined",
            Self::Other(value) => value.as_str(),
        }
    }
}

impl From<String> for RefuseReason {
    fn from(value: String) -> Self {
        match value.as_str() {
            "limit_reached" => Self::LimitReached,
            "totals_unsynced" => Self::TotalsUnsynced,
            "declined" => Self::Declined,
            _ => Self::Other(value),
        }
    }
}

impl From<RefuseReason> for String {
    fn from(value: RefuseReason) -> Self {
        match value {
            RefuseReason::LimitReached => "limit_reached".into(),
            RefuseReason::TotalsUnsynced => "totals_unsynced".into(),
            RefuseReason::Declined => "declined".into(),
            RefuseReason::Other(value) => value,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SpendLimit {
    pub scope: Scope,
    /// The agent, project or credential id. Absent for an overall limit.
    pub id: Option<String>,
    pub period: Period,
    pub limit_nanos: u64,
    /// Counted spend plus open reservations this period, before this request.
    pub spent_nanos: u64,
    /// The part of `spent_nanos` held by open reservations. A larger value
    /// contradicts the total and makes the limit unreadable.
    pub held_nanos: Option<u64>,
    pub resets_at_ms: u64,
    /// Only set on a refusal and its relayed detail, never on a pending verdict.
    pub reason: Option<RefuseReason>,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "SpendLimit")]
struct SpendLimitWire {
    scope: Scope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    period: Period,
    #[serde(with = "nanos")]
    limit_nanos: u64,
    #[serde(with = "nanos")]
    spent_nanos: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_nanos"
    )]
    held_nanos: Option<u64>,
    resets_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<RefuseReason>,
}

impl<'de> Deserialize<'de> for SpendLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let limit = SpendLimitWire::deserialize(deserializer)?;
        if limit
            .held_nanos
            .is_some_and(|held| held > limit.spent_nanos)
        {
            return Err(serde::de::Error::custom("held_nanos exceeds spent_nanos"));
        }
        Ok(limit)
    }
}

impl Serialize for SpendLimit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.held_nanos.is_some_and(|held| held > self.spent_nanos) {
            return Err(serde::ser::Error::custom("held_nanos exceeds spent_nanos"));
        }
        SpendLimitWire::serialize(self, serializer)
    }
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
            held_nanos: None,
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

    pub fn with_held_nanos(mut self, held_nanos: u64) -> Self {
        self.held_nanos = Some(held_nanos);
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
    Ask {
        rule: MediaRule,
        card_id: String,
    },
    Declined {
        rule: MediaRule,
        card_id: String,
    },
    /// The earlier request did not cover this strict repeat. Do not spend or release.
    PlacementMismatch,
    /// The owner cannot decide yet. Ask again with the same id and terms.
    #[non_exhaustive]
    Wait {
        #[serde(
            default,
            deserialize_with = "reply::read_retry_after_ms",
            skip_serializing_if = "Option::is_none"
        )]
        retry_after_ms: Option<i64>,
    },
}

impl Verdict {
    /// Whether this refusal is the limit of the credential in the question.
    /// A hold can still count toward another credential that it named earlier.
    pub fn is_own_key_limit(&self, credential_id: &str) -> bool {
        matches!(self, Self::Refuse { limit }
            if limit.scope == Scope::SignIn
                && limit.id.as_deref() == Some(credential_id)
                && *limit.effective_reason() == RefuseReason::LimitReached)
    }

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

    /// Defer a spending decision until earlier spending is available.
    pub fn wait(retry_after_ms: i64) -> Self {
        Self::Wait {
            retry_after_ms: Some(retry_after_ms),
        }
    }
}

/// A card filed with Approvals, distinct from the budget owner's `card_id`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ApprovalCard {
    /// The id a spender uses to link to the person's card.
    pub elicitation_id: String,
}

impl ApprovalCard {
    pub fn new(elicitation_id: impl Into<String>) -> Self {
        Self {
            elicitation_id: elicitation_id.into(),
        }
    }
}

/// A verdict with the optional Approvals card in the same wire object.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct VerdictReply {
    #[serde(flatten)]
    pub verdict: Verdict,
    /// Present only on `pending`, `ask` or `declined` after the card is filed.
    #[serde(
        default,
        deserialize_with = "reply::approval_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub approval: Option<ApprovalCard>,
    /// Until when the card can still be answered, in Unix milliseconds. Present only on
    /// `pending` or `ask`, once the card is filed and if the owner states it. It isn't an
    /// answer: only the next reply says what became of the card.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub card_expires_at_ms: Option<u64>,
    /// On a refusal of a question with `card: "never"`: without `card`, the owner would
    /// file a card now. `false` means unknown.
    #[serde(
        default,
        deserialize_with = "read_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub would_ask: bool,
}

impl VerdictReply {
    pub fn new(verdict: Verdict) -> Self {
        Self {
            verdict,
            approval: None,
            card_expires_at_ms: None,
            would_ask: false,
        }
    }

    /// Mark a refusal of a question with `card: "never"` that would be `pending` without it.
    pub fn with_would_ask(mut self) -> Self {
        self.would_ask = true;
        self
    }

    pub fn with_approval(mut self, approval: ApprovalCard) -> Self {
        self.approval = Some(approval);
        self
    }

    pub fn with_card_expires_at_ms(mut self, card_expires_at_ms: u64) -> Self {
        self.card_expires_at_ms = Some(card_expires_at_ms);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SpendLimitReached {
    pub limit: SpendLimit,
    /// Present while the person's card is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    /// Every eligible key was refused by its own limit. `false` means unknown.
    #[serde(
        default,
        deserialize_with = "read_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub keys_exhausted: bool,
    /// Why, in the shared form of `cortexkit-causes`. Kept as sent, so that a
    /// program that stores this detail gives back what it got, and a list that
    /// nobody can read never costs the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<serde_json::Value>,
}

impl SpendLimitReached {
    pub fn new(limit: SpendLimit) -> Self {
        Self {
            limit,
            card_id: None,
            keys_exhausted: false,
            causes: None,
        }
    }

    pub fn with_causes(mut self, causes: serde_json::Value) -> Self {
        self.causes = Some(causes);
        self
    }

    pub fn with_card_id(mut self, card_id: impl Into<String>) -> Self {
        self.card_id = Some(card_id.into());
        self
    }

    /// Mark known exhaustion. Send it only to readers that named
    /// [`SPEND_KEYS_EXHAUSTED_CONSUMER`].
    pub fn with_keys_exhausted(mut self) -> Self {
        self.keys_exhausted = true;
        self
    }
}

fn read_true<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)? == serde_json::Value::Bool(true))
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReleaseRequest {
    pub hold_id: String,
    /// The run ended for good. Send only while the owner lists `budget-run-approval/v1`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub ended_run_id: Option<String>,
    /// No request under this hold has gone to a provider, so its reservation ends at once.
    /// Send only while the owner lists `budget-release-unused/v1`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nothing_sent: bool,
}

impl ReleaseRequest {
    pub fn new(hold_id: impl Into<String>) -> Self {
        Self {
            hold_id: hold_id.into(),
            ended_run_id: None,
            nothing_sent: false,
        }
    }

    pub fn with_ended_run_id(mut self, id: impl Into<String>) -> Self {
        self.ended_run_id = Some(id.into());
        self
    }

    pub fn with_nothing_sent(mut self) -> Self {
        self.nothing_sent = true;
        self
    }

    /// Check the optional run id. Hold ids are opaque to the spender.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self
            .ended_run_id
            .as_deref()
            .is_some_and(|id| !is_run_id(id))
        {
            return Err(ValidationError::field("ended_run_id"));
        }
        Ok(())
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

/// Params of `budget.withdraw`: the request whose open card to withdraw.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct WithdrawRequest {
    pub request_id: String,
}

impl WithdrawRequest {
    pub fn new(request_id: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
        }
    }

    /// Check the `request_id` grammar; a failure names the member.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if is_wire_id(&self.request_id) {
            Ok(())
        } else {
            Err(ValidationError::field("request_id"))
        }
    }
}

/// `withdrawn: false` means no open card existed for that id from this spender.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct WithdrawReply {
    pub withdrawn: bool,
}

impl WithdrawReply {
    pub fn new(withdrawn: bool) -> Self {
        Self { withdrawn }
    }
}

/// Detail of a [`SPEND_APPROVAL_PENDING`] refusal: the call waited on a card
/// that is still open. Calling the same tool with only `resume_id` runs the
/// reviewed request once the person allows it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SpendApprovalPending {
    pub limit: SpendLimit,
    pub card_id: String,
    /// The spender's own id for the stored request, never its `request_id`.
    pub resume_id: String,
}

impl SpendApprovalPending {
    pub fn new(
        limit: SpendLimit,
        card_id: impl Into<String>,
        resume_id: impl Into<String>,
    ) -> Self {
        Self {
            limit,
            card_id: card_id.into(),
            resume_id: resume_id.into(),
        }
    }
}

/// Whether `id` fits the wire grammar for a `request_id`, `resume_id` or `elicitation_id`:
/// 1-128 printable ASCII characters (0x21-0x7E).
pub fn is_wire_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

fn is_run_id(id: &str) -> bool {
    !id.is_empty() && id.chars().take(513).count() <= 512 && !id.chars().any(char::is_control)
}

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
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

mod optional_nanos {
    use super::*;

    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => nanos::serialize(value, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        nanos::deserialize(deserializer).map(Some)
    }
}
