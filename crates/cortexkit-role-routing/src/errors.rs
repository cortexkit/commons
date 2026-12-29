//! Refusal codes, the refusal body, and each code's detail.
//!
//! A refusal is an `ERROR` frame whose body is `{code, message, detail}`
//! ([`Refusal`]). `detail`, when present, is an object; every refusal field other
//! than `code` and `message` lives inside it. Codes are an open set
//! ([`RefusalCode`]): a code this crate does not name decodes as
//! [`RefusalCode::Other`], and a reader treats it as a refusal that is not
//! timed, whatever its detail carries ([`Refusal::wait_until_ms`]).
//!
//! A timed refusal names when its cause ends: `reset_at_ms` on
//! `pin_unavailable`, `no_route` and `account_pool_exhausted`, and
//! `until_ms` on `account_hold`. A consumer waits until then and asks again
//! rather than failing its work. A refusal without that time is not timed.

use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

pub use cortexkit_role_budget::{SpendLimitReached, SPEND_CHECK_UNAVAILABLE, SPEND_LIMIT_REACHED};

pub const SPENDING_UNSETTLED: &str = "spending_unsettled";
const SPENDING_UNSETTLED_DEFAULT_RETRY_MS: i64 = 1_000;

open_set! {
    /// A refusal code. The contract's refusal table lists which op answers
    /// each one.
    pub enum RefusalCode {
        /// A request member is missing, of the wrong type, or out of its
        /// bounds; `detail.field` names it. Any op.
        InvalidRequest => "invalid_request",
        /// `route.select`: a requirement is unknown or invalid;
        /// `detail.field` names it. Never ignored.
        InvalidRequirements => "invalid_requirements",
        /// `route.select`: the consumer id is unknown in configuration and
        /// accepted declarations; `detail.consumer` names it.
        UnknownConsumer => "unknown_consumer",
        /// `route.select`: neither the attested caller nor its stamped scope
        /// owns the declared consumer, or ownership conflicts. Terminal;
        /// `detail.consumer` names it.
        ConsumerNotOwned => "consumer_not_owned",
        /// `route.select`: the pin cannot be served now;
        /// `detail {pin, reason, reset_at_ms?}`.
        PinUnavailable => "pin_unavailable",
        /// `route.select`, or capacity on `route.account_for`: nothing meets the request;
        /// `detail {reason, reset_at_ms?}`.
        NoRoute => "no_route",
        /// `route.select_engine`: no engine remains after `detail.filter`.
        /// Never timed.
        NoEngine => "no_engine",
        /// Engine measurements: the attested caller did not declare the engine.
        EngineNotDeclaredByCaller => "engine_not_declared_by_caller",
        /// `route.report` or `route.account_for`: no decision with that id is
        /// visible to this caller. Answered the same way whether or not the
        /// decision exists.
        UnknownDecision => "unknown_decision",
        /// `route.report`: a report with a different body was already
        /// recorded for the decision.
        ReportConflict => "report_conflict",
        /// The account ops: the caller is not an attested runner or media
        /// provider, or may not use the account or engine pair it named.
        AccountNotAuthorized => "account_not_authorized",
        /// `route.account_for`: the provider needs a login or credential the
        /// runner does not have.
        AuthRequired => "auth_required",
        /// `route.account_for`: the account is held for longer than the
        /// runner waits; timed by `detail.until_ms`.
        AccountHold => "account_hold",
        /// `route.account_for`: the provider cannot tell the account's quota.
        AccountQuotaUnknown => "account_quota_unknown",
        /// `route.account_for`: no account has headroom;
        /// `detail.reset_at_ms` when one is known.
        AccountPoolExhausted => "account_pool_exhausted",
        /// A limit the person set, not account quota; detail is [`SpendLimitReached`].
        SpendLimitReached => "spend_limit_reached",
        /// No other key to offer for the step. Transient and untimed.
        NoOtherKey => "no_other_key",
        /// A spending check did not answer. Transient, untimed, and without detail.
        SpendCheckUnavailable => "spend_check_unavailable",
        /// Earlier spending isn't added up yet. Transient and untimed;
        /// `detail.retry_after_ms` is the pause before asking again.
        SpendingUnsettled => "spending_unsettled",
        /// `route.account_for`: the accounts left are held in reserve.
        AccountPoolReserveLimited => "account_pool_reserve_limited",
        /// `route.account_for`: account selection is off on this router for
        /// every provider and pool. Use your own credential; never timed,
        /// not exhaustion or a hold, and not a reason to try another provider.
        AccountSelectionDisabled => "account_selection_disabled",
        /// `route.account_for`: a temporary allocator condition that a later
        /// retry can fix; transient, but not timed.
        AccountSelectionUnavailable => "account_selection_unavailable",
        /// `route.account_for`: the request cannot be served by retrying.
        /// Permanent, untimed, and never a reason to pause for sign-in.
        AccountUnservable => "account_unservable",
        /// `route.account_for`: the admission id was already used with a
        /// different body.
        AdmissionConflict => "admission_conflict",
        /// `route.account_for`: `expected_pin.generation` is not the pin's
        /// current generation.
        PinGenerationConflict => "pin_generation_conflict",
        /// The model list is no longer trusted, so routing chooses nothing;
        /// `detail.state` is `withdrawn`. Transient, never timed.
        CatalogWithdrawn => "catalog_withdrawn",
        /// Routing can't answer yet, for example while it starts or reads a
        /// new model list. Transient, never timed; `detail.retry_after_ms` may
        /// hint when to ask again, and `detail.reason` says what it waits for
        /// ([`ROUTING_NOT_READY_PROJECT_SETTINGS`]).
        RoutingNotReady => "routing_not_ready",
        /// A consumer's own refusal of its work when the catalog lists no
        /// routing provider. Never answered by a provider.
        RoutingUnavailable => "routing_unavailable",
        /// A consumer's own refusal of its work when the catalog lists more
        /// than one routing provider; `detail.modules` names them. Never
        /// answered by a provider.
        RoutingAmbiguous => "routing_ambiguous",
    }
}

/// The optional member that says why a caller waits, on a `no_route`
/// `concurrency_full` refusal ([`Refusal::waiting_for`]) and on a continuation
/// hold ([`crate::account_continue::ContinueHold::waiting_for`]).
///
/// It never changes what the caller does: wait until the given time and ask
/// again. A caller that ignores it, or doesn't know its value, behaves the same.
pub const WAITING_FOR: &str = "waiting_for";

/// The [`WAITING_FOR`] value for a saved reset of a usage limit that is being
/// used right now. No place is missing: every account that could serve is at a
/// limit its provider confirmed. This is a wait of a few seconds, not a used-up
/// account and not a failure.
pub const WAITING_FOR_SAVED_RESET: &str = "saved_reset";

/// Codes a consumer answers for its own work, never a provider.
pub const CONSUMER_CODES: &[&str] = &["routing_unavailable", "routing_ambiguous"];

open_set! {
    /// Why a `pin` or `pin_slot` cannot be served (`pin_unavailable`'s `detail.reason`).
    pub enum PinUnavailableReason {
        /// The pin is not `provider/model[:variant]`.
        Invalid => "invalid",
        /// The operator policy has no slot with the requested `pin_slot` token.
        UnknownSlot => "unknown_slot",
        UnknownProvider => "unknown_provider",
        UnknownModel => "unknown_model",
        InvalidVariant => "invalid_variant",
        /// The pin's route key is in the request's `exclude`.
        Excluded => "excluded",
        NotAvailable => "not_available",
        CredentialUnentitled => "credential_unentitled",
        CredentialBillingExhausted => "credential_billing_exhausted",
        /// Timed: carries `reset_at_ms`.
        Cooldown => "cooldown",
        /// Timed when the reset is known.
        QuotaExhausted => "quota_exhausted",
        /// Timed: carries `reset_at_ms`.
        Backoff => "backoff",
        /// The provider explicitly retired the route's model.
        DeprecatedUpstream => "deprecated_upstream",
        CostsExtra => "costs_extra",
    }
}

open_set! {
    /// Why nothing meets a `route.select`, or capacity on `route.account_for`
    /// (`no_route`'s `detail.reason`).
    pub enum NoRouteReason {
        NoAvailableModel => "no_available_model",
        /// No session-starting runner and harness pair meets the requested
        /// harness or per-harness capabilities.
        HarnessUnavailable => "harness_unavailable",
        /// A requirement such as `tools`, `tool_capabilities`, `modalities`
        /// or `structured_output` is met by no route.
        MissingCapability => "missing_capability",
        ContextTooSmall => "context_too_small",
        /// Every route that would serve is cooling down or out of quota;
        /// carries `reset_at_ms` when the earliest end is known.
        QuotaOrCooldown => "quota_or_cooldown",
        /// Every eligible account for every adequate route is at its in-flight
        /// cap. Always carries `reset_at_ms`; wait, never fail the work.
        /// With [`WAITING_FOR`] = [`WAITING_FOR_SAVED_RESET`] the accounts are
        /// at a confirmed usage limit instead, and the wait is the same.
        ConcurrencyFull => "concurrency_full",
        /// Every candidate falls short of the requirements.
        AllInadequate => "all_inadequate",
        /// Every entry that would serve has all its eligible accounts
        /// blocked, and none can be held under the provider's hold rules;
        /// carries `reset_at_ms` when the earliest reset across entries is
        /// known.
        AccountsBlocked => "accounts_blocked",
        /// The settings of the request's project leave no provider that could
        /// serve it. Not timed: only a change of those settings helps.
        ProjectSettings => "project_settings",
        NoneWithoutExtraCost => "none_without_extra_cost",
    }
}

/// Why an account request cannot be served. Unknown reasons remain terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AccountUnservableReason {
    CandidatesDisjoint,
    BoundTierUnavailable,
    StoredStateInvalid,
    AllocatorInvariant,
    NoEligibleAccount,
    /// No eligible account supports the requested exact level on an unbound request.
    RequestedTierUnavailable,
    /// The earlier spending check does not cover this sign-in or cost.
    SpendingPlacementChanged,
    NoneWithoutExtraCost,
    /// An unfamiliar reason, preserved without changing refusal handling.
    #[serde(untagged)]
    Unknown(String),
}

/// Maximum credential ids in each `account_unservable` diagnostic list.
pub const MAX_UNSERVABLE_CREDENTIAL_IDS: usize = 64;

/// Opaque account, model and price choice to echo on a repeated spending check.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String")]
pub struct SpendingChoice(String);

impl SpendingChoice {
    pub fn new(choice: impl Into<String>) -> Result<Self, &'static str> {
        Self::try_from(choice.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SpendingChoice {
    type Error = &'static str;

    fn try_from(choice: String) -> Result<Self, Self::Error> {
        if (1..=256).contains(&choice.len()) && choice.bytes().all(|b| (b' '..=b'~').contains(&b)) {
            Ok(Self(choice))
        } else {
            Err("choice must be 1–256 printable ASCII characters")
        }
    }
}

/// Detail of a transient, untimed [`RefusalCode::SpendingUnsettled`] refusal.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SpendingUnsettled {
    #[serde(
        default = "spending_unsettled_default_retry_ms",
        deserialize_with = "spending_unsettled_retry_ms"
    )]
    pub retry_after_ms: i64,
    pub choice: SpendingChoice,
}

impl SpendingUnsettled {
    /// Forward the owner's delay unchanged. Use the default if it gave no readable delay.
    pub fn new(retry_after_ms: Option<i64>, choice: SpendingChoice) -> Self {
        Self {
            retry_after_ms: retry_after_ms.unwrap_or(SPENDING_UNSETTLED_DEFAULT_RETRY_MS),
            choice,
        }
    }
}

fn spending_unsettled_default_retry_ms() -> i64 {
    SPENDING_UNSETTLED_DEFAULT_RETRY_MS
}

fn spending_unsettled_retry_ms<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<i64, D::Error> {
    Value::deserialize(deserializer).map(|value| {
        value
            .as_i64()
            .unwrap_or(SPENDING_UNSETTLED_DEFAULT_RETRY_MS)
    })
}

/// A refusal body: `{code, message, detail}`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Refusal {
    pub code: RefusalCode,
    pub message: String,
    /// An object on the wire, omitted for `spend_check_unavailable`.
    /// A body that sends `null` or leaves it out decodes as an empty object.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub detail: Map<String, Value>,
}

impl Serialize for Refusal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let with_detail = self.code != RefusalCode::SpendCheckUnavailable;
        let mut body = serializer.serialize_struct("Refusal", if with_detail { 3 } else { 2 })?;
        body.serialize_field("code", &self.code)?;
        body.serialize_field("message", &self.message)?;
        if with_detail {
            body.serialize_field("detail", &self.detail)?;
        }
        body.end()
    }
}

fn null_as_empty<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Map<String, Value>, D::Error> {
    Ok(Option::<Map<String, Value>>::deserialize(deserializer)?.unwrap_or_default())
}

impl Refusal {
    /// A refusal with an empty detail.
    pub fn new(code: RefusalCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: Map::new(),
        }
    }

    /// A refusal whose detail is `detail` encoded as an object.
    pub fn with<D: Serialize>(code: RefusalCode, message: impl Into<String>, detail: &D) -> Self {
        let detail = match serde_json::to_value(detail) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        Self {
            code,
            message: message.into(),
            detail,
        }
    }

    /// `invalid_request {field}`.
    pub fn invalid_request(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::with(
            RefusalCode::InvalidRequest,
            message,
            &FieldDetail {
                field: field.into(),
            },
        )
    }

    /// `invalid_requirements {field}`.
    pub fn invalid_requirements(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::with(
            RefusalCode::InvalidRequirements,
            message,
            &FieldDetail {
                field: field.into(),
            },
        )
    }

    /// `unknown_consumer {consumer}`.
    pub fn unknown_consumer(consumer: impl Into<String>) -> Self {
        let consumer = consumer.into();
        Self::with(
            RefusalCode::UnknownConsumer,
            format!("no consumer {consumer:?} is configured"),
            &UnknownConsumerDetail { consumer },
        )
    }

    /// `consumer_not_owned {consumer}`. Terminal, never timed.
    pub fn consumer_not_owned(consumer: impl Into<String>) -> Self {
        let consumer = consumer.into();
        Self::with(
            RefusalCode::ConsumerNotOwned,
            format!("the caller and its scope do not own consumer {consumer:?}"),
            &ConsumerNotOwnedDetail { consumer },
        )
    }

    /// `pin_unavailable {pin, reason, reset_at_ms?}`.
    pub fn pin_unavailable(
        pin: impl Into<String>,
        reason: PinUnavailableReason,
        reset_at_ms: Option<u64>,
    ) -> Self {
        let pin = pin.into();
        Self::with(
            RefusalCode::PinUnavailable,
            format!("the pin {pin:?} cannot be served: {reason}"),
            &PinUnavailableDetail {
                pin,
                reason,
                reset_at_ms,
            },
        )
    }

    /// `no_route {reason, reset_at_ms?}`.
    pub fn no_route(reason: NoRouteReason, reset_at_ms: Option<u64>) -> Self {
        Self::with(
            RefusalCode::NoRoute,
            format!("no route meets the request: {reason}"),
            &NoRouteDetail {
                reason,
                reset_at_ms,
            },
        )
    }

    /// `unknown_decision`, worded the same whether or not the decision
    /// exists.
    pub fn unknown_decision() -> Self {
        Self::new(
            RefusalCode::UnknownDecision,
            "no such decision for this caller",
        )
    }

    /// `no_engine {filter}`, never timed.
    pub fn no_engine(filter: crate::select_engine::EngineFilter) -> Self {
        Self::with(
            RefusalCode::NoEngine,
            format!("no engine remains after {filter}"),
            &NoEngineDetail::new(filter),
        )
    }

    /// `account_hold {until_ms}`.
    pub fn account_hold(until_ms: u64) -> Self {
        Self::with(
            RefusalCode::AccountHold,
            "the account is held",
            &AccountHoldDetail { until_ms },
        )
    }

    /// `account_pool_exhausted {reset_at_ms?}`.
    pub fn account_pool_exhausted(reset_at_ms: Option<u64>) -> Self {
        Self::with(
            RefusalCode::AccountPoolExhausted,
            "no account has headroom",
            &ResetDetail { reset_at_ms },
        )
    }

    /// `no_other_key {keys_exhausted?}`. It carries no spending limit.
    pub fn no_other_key(detail: &NoOtherKeyDetail) -> Self {
        Self::with(
            RefusalCode::NoOtherKey,
            "no other key can serve the step",
            detail,
        )
    }

    /// Permanent `account_unservable`, never timed or a sign-in pause.
    /// For `candidates_disjoint`, sorts and caps each diagnostic list at 64
    /// credential ids while preserving its full count. Pass ids, never secrets.
    pub fn account_unservable(
        reason: AccountUnservableReason,
        offered_credential_ids: Vec<String>,
        eligible_credential_ids: Vec<String>,
    ) -> Self {
        Self::with(
            RefusalCode::AccountUnservable,
            "the account request cannot be served",
            &AccountUnservableDetail::new(reason, offered_credential_ids, eligible_credential_ids),
        )
    }

    /// `catalog_withdrawn {state: "withdrawn"}`, never timed.
    pub fn catalog_withdrawn() -> Self {
        let mut refusal = Self::new(
            RefusalCode::CatalogWithdrawn,
            "the model list is not trusted now",
        );
        refusal
            .detail
            .insert("state".into(), Value::String("withdrawn".into()));
        refusal
    }

    /// `routing_ambiguous {modules}`: a consumer's own refusal.
    pub fn routing_ambiguous(modules: Vec<String>) -> Self {
        Self::with(
            RefusalCode::RoutingAmbiguous,
            "more than one routing provider is listed",
            &RoutingAmbiguousDetail { modules },
        )
    }

    /// Name the usage limit behind a quota refusal (`pin_unavailable`,
    /// `no_route`, `account_pool_exhausted`) when routing knows it from the
    /// account's observations: `five_hour`, `seven_day`, `monthly` or
    /// `credit`, an open string. Stored as `detail.limit_window`; readers that
    /// don't know the member ignore it. Never set it on other codes.
    pub fn with_limit_window(mut self, window: impl Into<String>) -> Self {
        self.detail
            .insert("limit_window".into(), Value::String(window.into()));
        self
    }

    /// The usage limit a quota refusal names, if any (see
    /// [`Refusal::with_limit_window`]). Absent means unknown.
    pub fn limit_window(&self) -> Option<&str> {
        match self.code.as_str() {
            "pin_unavailable" | "no_route" | "account_pool_exhausted" => {
                self.detail.get("limit_window").and_then(Value::as_str)
            }
            _ => None,
        }
    }

    /// Attach display information to a quota or account reserve refusal.
    /// The caller still rechecks only at [`Self::wait_until_ms`].
    pub fn with_pool_reset(mut self, pool_reset: crate::pool_reset::PoolReset) -> Self {
        self.detail.insert(
            "pool_reset".into(),
            serde_json::to_value(pool_reset).expect("pool reset contains only JSON values"),
        );
        self
    }

    /// Display information, if the refusal carries a well-formed snapshot.
    pub fn pool_reset(&self) -> Option<crate::pool_reset::PoolReset> {
        crate::pool_reset::PoolReset::from_detail(&self.detail)
    }

    /// Say what a `no_route` `concurrency_full` refusal waits for, usually
    /// [`WAITING_FOR_SAVED_RESET`]. Never set it on another refusal. The refusal
    /// stays a wait until `reset_at_ms`, which it must still carry.
    pub fn with_waiting_for(mut self, reason: impl Into<String>) -> Self {
        self.detail
            .insert(WAITING_FOR.into(), Value::String(reason.into()));
        self
    }

    /// What a `no_route` `concurrency_full` refusal waits for, if it says so
    /// (see [`Refusal::with_waiting_for`]). Use it only to tell a person why
    /// they wait: the caller waits until [`Refusal::wait_until_ms`] and asks
    /// again whatever this returns. An unknown value is returned as it came, and
    /// a member that is not a string reads as absent.
    pub fn waiting_for(&self) -> Option<&str> {
        let concurrency_full = self.code == RefusalCode::NoRoute
            && self.detail.get("reason").and_then(Value::as_str)
                == Some(NoRouteReason::ConcurrencyFull.as_str());
        concurrency_full
            .then(|| self.detail.get(WAITING_FOR).and_then(Value::as_str))
            .flatten()
    }

    /// Decode the detail as `D`.
    pub fn detail_as<D: DeserializeOwned>(&self) -> Option<D> {
        serde_json::from_value(Value::Object(self.detail.clone())).ok()
    }

    /// When the refusal's cause ends, if it is timed: `reset_at_ms` for
    /// `pin_unavailable`, `no_route` and `account_pool_exhausted`,
    /// `until_ms` for `account_hold`. `None` for every other code, an
    /// unknown code included, whatever its detail carries.
    pub fn wait_until_ms(&self) -> Option<u64> {
        timed_wait_until_ms(self.code.as_str(), &self.detail)
    }
}

pub(crate) fn timed_wait_until_ms(code: &str, detail: &Map<String, Value>) -> Option<u64> {
    let key = match code {
        "pin_unavailable" | "no_route" | "account_pool_exhausted" => "reset_at_ms",
        "account_hold" => "until_ms",
        _ => return None,
    };
    detail.get(key).and_then(Value::as_u64)
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Refusal {}

/// The detail of `invalid_request` and `invalid_requirements`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDetail {
    /// The member refused: a request member's name, or for
    /// `invalid_requirements` the requirement's name as it was sent.
    pub field: String,
}

/// A search found no other key to offer. Exhaustion is known only if every
/// eligible key has been refused by its own limit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NoOtherKeyDetail {
    #[serde(
        default,
        deserialize_with = "read_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub keys_exhausted: bool,
}

impl NoOtherKeyDetail {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_keys_exhausted(mut self) -> Self {
        self.keys_exhausted = true;
        self
    }
}

fn read_true<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(Value::deserialize(deserializer)? == Value::Bool(true))
}

/// The detail of `unknown_consumer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownConsumerDetail {
    pub consumer: String,
}

/// The detail of the terminal `consumer_not_owned` refusal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerNotOwnedDetail {
    pub consumer: String,
}

/// The reason and timing of `pin_unavailable`. Informative members such as
/// `cause` are intentionally ignored; readers decide how to wait from `reason`
/// and `reset_at_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinUnavailableDetail {
    /// The pin as the request sent it.
    pub pin: String,
    pub reason: PinUnavailableReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at_ms: Option<u64>,
}

/// `detail.reason` of `routing_not_ready` when the settings of the request's
/// project can't be read right now and routing has no saved copy.
pub const ROUTING_NOT_READY_PROJECT_SETTINGS: &str = "project_settings";

/// The reason and timing of `no_route`. Diagnostic members such as `missing`
/// and [`WAITING_FOR`] are intentionally ignored; readers decide how to wait
/// from `reason` and `reset_at_ms`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoRouteDetail {
    pub reason: NoRouteReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at_ms: Option<u64>,
}

/// The filter that emptied a media selection's remaining candidates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NoEngineDetail {
    pub filter: crate::select_engine::EngineFilter,
}

impl NoEngineDetail {
    pub fn new(filter: crate::select_engine::EngineFilter) -> Self {
        Self { filter }
    }
}

/// The detail of `account_unservable`. Credential ids are diagnostics, not secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AccountUnservableDetail {
    pub reason: AccountUnservableReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offered_credential_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eligible_credential_ids: Option<Vec<String>>,
    /// Total before truncation; always present for `candidates_disjoint`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offered_credential_count: Option<u64>,
    /// Total before truncation; always present for `candidates_disjoint`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eligible_credential_count: Option<u64>,
}

impl AccountUnservableDetail {
    /// Sort and cap the diagnostic lists, recording their original lengths.
    /// Lists and counts are omitted for reasons other than `candidates_disjoint`.
    pub fn new(
        reason: AccountUnservableReason,
        mut offered_credential_ids: Vec<String>,
        mut eligible_credential_ids: Vec<String>,
    ) -> Self {
        let disjoint = reason == AccountUnservableReason::CandidatesDisjoint;
        let offered_credential_count = offered_credential_ids.len() as u64;
        let eligible_credential_count = eligible_credential_ids.len() as u64;
        offered_credential_ids.sort();
        eligible_credential_ids.sort();
        offered_credential_ids.truncate(MAX_UNSERVABLE_CREDENTIAL_IDS);
        eligible_credential_ids.truncate(MAX_UNSERVABLE_CREDENTIAL_IDS);
        Self {
            reason,
            offered_credential_ids: disjoint.then_some(offered_credential_ids),
            eligible_credential_ids: disjoint.then_some(eligible_credential_ids),
            offered_credential_count: disjoint.then_some(offered_credential_count),
            eligible_credential_count: disjoint.then_some(eligible_credential_count),
        }
    }
}

impl<'de> Deserialize<'de> for AccountUnservableDetail {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Detail {
            reason: AccountUnservableReason,
            offered_credential_ids: Option<Vec<String>>,
            eligible_credential_ids: Option<Vec<String>>,
            offered_credential_count: Option<u64>,
            eligible_credential_count: Option<u64>,
        }
        let detail = Detail::deserialize(deserializer)?;
        for (ids, count) in [
            (
                &detail.offered_credential_ids,
                detail.offered_credential_count,
            ),
            (
                &detail.eligible_credential_ids,
                detail.eligible_credential_count,
            ),
        ] {
            if detail.reason == AccountUnservableReason::CandidatesDisjoint
                && (ids.is_none() || count.is_none())
            {
                return Err(serde::de::Error::custom(
                    "candidates_disjoint requires both lists and counts",
                ));
            }
            if let Some(ids) = ids {
                if ids.len() > MAX_UNSERVABLE_CREDENTIAL_IDS
                    || count.is_some_and(|count| count < ids.len() as u64)
                {
                    return Err(serde::de::Error::custom(
                        "invalid account_unservable list or count",
                    ));
                }
            }
        }
        Ok(Self {
            reason: detail.reason,
            offered_credential_ids: detail.offered_credential_ids,
            eligible_credential_ids: detail.eligible_credential_ids,
            offered_credential_count: detail.offered_credential_count,
            eligible_credential_count: detail.eligible_credential_count,
        })
    }
}

/// The detail of `auth_required` when the router says what stands in the way. Read it
/// with [`Refusal::detail_as`]: the plain refusal has the detail `{}` and reads as `None`,
/// and so does a cause from a later version. The names in the lists are open sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AuthRequiredDetail {
    /// A condition of the login itself.
    #[non_exhaustive]
    LoginCondition {
        reasons: Vec<String>,
        credential_ids: Vec<String>,
    },
    /// The vault doesn't let the router list groups of keys that the work could use.
    /// Whether such keys exist isn't known.
    #[non_exhaustive]
    KeysWithheld { categories: Vec<String> },
}

impl AuthRequiredDetail {
    pub fn login_condition(reasons: Vec<String>, credential_ids: Vec<String>) -> Self {
        Self::LoginCondition {
            reasons,
            credential_ids,
        }
    }

    pub fn keys_withheld(categories: Vec<String>) -> Self {
        Self::KeysWithheld { categories }
    }
}

/// The detail of `account_hold`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHoldDetail {
    pub until_ms: u64,
}

/// The detail of `account_pool_exhausted`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at_ms: Option<u64>,
}

/// The detail of `routing_ambiguous`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingAmbiguousDetail {
    /// The routing provider modules the catalog lists.
    pub modules: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_window_rides_only_on_quota_refusals_and_never_changes_the_wait() {
        let pool =
            Refusal::account_pool_exhausted(Some(1790000003000)).with_limit_window("five_hour");
        assert_eq!(pool.limit_window(), Some("five_hour"));
        assert_eq!(pool.wait_until_ms(), Some(1790000003000));
        let decoded: Refusal = serde_json::from_value(serde_json::json!(pool)).unwrap();
        assert_eq!(decoded.limit_window(), Some("five_hour"));
        // The typed detail ignores the extra member.
        let route =
            Refusal::no_route(NoRouteReason::QuotaOrCooldown, None).with_limit_window("credit");
        assert_eq!(
            route.detail_as::<NoRouteDetail>().unwrap().reset_at_ms,
            None
        );
        assert_eq!(route.limit_window(), Some("credit"));
        // Absent stays absent, and other codes never report one.
        assert_eq!(Refusal::account_pool_exhausted(None).limit_window(), None);
        assert_eq!(
            Refusal::account_hold(5)
                .with_limit_window("seven_day")
                .limit_window(),
            None
        );
    }

    #[test]
    fn waiting_for_is_read_only_on_concurrency_full_and_never_changes_the_wait() {
        let plain = Refusal::no_route(NoRouteReason::ConcurrencyFull, Some(9));
        assert_eq!(plain.waiting_for(), None);
        // A value from a newer router is kept, not refused.
        for value in [WAITING_FOR_SAVED_RESET, "future_wait"] {
            let refusal = plain.clone().with_waiting_for(value);
            let decoded: Refusal = serde_json::from_value(serde_json::json!(refusal)).unwrap();
            assert_eq!(decoded, refusal);
            assert_eq!(decoded.waiting_for(), Some(value));
            assert_eq!(decoded.wait_until_ms(), plain.wait_until_ms());
            assert_eq!(
                decoded.detail_as::<NoRouteDetail>(),
                plain.detail_as::<NoRouteDetail>()
            );
        }
        let mut malformed = plain;
        malformed
            .detail
            .insert(WAITING_FOR.into(), serde_json::json!(7));
        assert_eq!(malformed.waiting_for(), None);
        assert_eq!(malformed.wait_until_ms(), Some(9));
        for other in [
            Refusal::no_route(NoRouteReason::AccountsBlocked, Some(9)),
            Refusal::account_pool_exhausted(Some(9)),
        ] {
            assert_eq!(
                other
                    .with_waiting_for(WAITING_FOR_SAVED_RESET)
                    .waiting_for(),
                None
            );
        }
    }

    #[test]
    fn account_unservable_round_trips_open_reasons_and_bounded_ids() {
        use crate::refusals::{retry_class, RetryClass};
        use serde_json::json;

        for (reason, wire_reason) in [
            (
                AccountUnservableReason::CandidatesDisjoint,
                "candidates_disjoint",
            ),
            (
                AccountUnservableReason::BoundTierUnavailable,
                "bound_tier_unavailable",
            ),
            (
                AccountUnservableReason::StoredStateInvalid,
                "stored_state_invalid",
            ),
            (
                AccountUnservableReason::AllocatorInvariant,
                "allocator_invariant",
            ),
            (
                AccountUnservableReason::NoEligibleAccount,
                "no_eligible_account",
            ),
            (
                AccountUnservableReason::RequestedTierUnavailable,
                "requested_tier_unavailable",
            ),
            (
                AccountUnservableReason::SpendingPlacementChanged,
                "spending_placement_changed",
            ),
            (
                AccountUnservableReason::Unknown("future_reason".into()),
                "future_reason",
            ),
        ] {
            let mut refusal = Refusal::account_unservable(reason.clone(), vec![], vec![]);
            assert_eq!(refusal.code, RefusalCode::AccountUnservable);
            assert!(RefusalCode::parse("account_unservable").is_known());
            assert_eq!(refusal.detail["reason"], wire_reason);
            if reason == AccountUnservableReason::RequestedTierUnavailable {
                assert_eq!(json!(refusal.detail), json!({"reason": wire_reason}));
            }
            let decoded: Refusal = serde_json::from_value(json!(refusal)).unwrap();
            assert_eq!(decoded, refusal);
            let detail = decoded.detail_as::<AccountUnservableDetail>().unwrap();
            assert_eq!(detail.reason, reason);
            assert_eq!(
                detail.offered_credential_ids.is_some(),
                wire_reason == "candidates_disjoint"
            );
            for key in ["until_ms", "reset_at_ms"] {
                refusal.detail.insert(key.into(), json!(99));
            }
            assert_eq!(refusal.wait_until_ms(), None);
            assert_eq!(
                retry_class("account_unservable", &json!(refusal.detail)),
                RetryClass::Permanent
            );
        }

        let offered: Vec<_> = (0..66).rev().map(|n| format!("offered-{n:03}")).collect();
        let eligible: Vec<_> = (0..65).rev().map(|n| format!("eligible-{n:03}")).collect();
        let refusal = Refusal::account_unservable(
            AccountUnservableReason::CandidatesDisjoint,
            offered,
            eligible,
        );
        let detail = refusal.detail_as::<AccountUnservableDetail>().unwrap();
        assert_eq!(detail.offered_credential_count, Some(66));
        assert_eq!(detail.eligible_credential_count, Some(65));
        assert_eq!(
            detail.offered_credential_ids,
            Some((0..64).map(|n| format!("offered-{n:03}")).collect())
        );
        assert_eq!(
            detail.eligible_credential_ids,
            Some((0..64).map(|n| format!("eligible-{n:03}")).collect())
        );
        assert_eq!(serde_json::to_value(detail).unwrap(), json!(refusal.detail));
    }

    #[test]
    fn account_unservable_rejects_malformed_diagnostics_but_stays_terminal() {
        use crate::refusals::{retry_class, RetryClass};
        use serde_json::json;

        let valid = json!({
            "reason": "candidates_disjoint",
            "offered_credential_ids": ["offered"], "offered_credential_count": 1,
            "eligible_credential_ids": ["eligible"], "eligible_credential_count": 1
        });
        for key in [
            "offered_credential_ids",
            "eligible_credential_ids",
            "offered_credential_count",
            "eligible_credential_count",
        ] {
            let mut invalid = valid.clone();
            invalid.as_object_mut().unwrap().remove(key);
            assert!(
                serde_json::from_value::<AccountUnservableDetail>(invalid).is_err(),
                "missing {key}"
            );
        }
        for (list, count) in [
            ("offered_credential_ids", "offered_credential_count"),
            ("eligible_credential_ids", "eligible_credential_count"),
        ] {
            for (ids, total) in [
                (json!(vec!["id"; 65]), json!(65)),
                (json!(["id"]), json!(0)),
                (json!(["id"]), json!(-1)),
                (json!(["id"]), json!("1")),
            ] {
                let mut invalid = valid.clone();
                invalid[list] = ids;
                invalid[count] = total;
                let refusal = Refusal::with(RefusalCode::AccountUnservable, "unservable", &invalid);
                assert!(
                    refusal.detail_as::<AccountUnservableDetail>().is_none(),
                    "{list}: {invalid}"
                );
                assert_eq!(refusal.wait_until_ms(), None);
                assert_eq!(
                    retry_class("account_unservable", &invalid),
                    RetryClass::Permanent
                );
            }
        }
    }

    #[test]
    fn consumer_not_owned_names_the_consumer_and_is_terminal() {
        let mut refusal = Refusal::consumer_not_owned("example.curate");
        assert_eq!(refusal.code, RefusalCode::ConsumerNotOwned);
        assert_eq!(
            refusal
                .detail_as::<ConsumerNotOwnedDetail>()
                .unwrap()
                .consumer,
            "example.curate"
        );
        refusal
            .detail
            .insert("reset_at_ms".into(), serde_json::json!(99));
        assert_eq!(refusal.wait_until_ms(), None);
    }

    #[test]
    fn an_unknown_code_is_kept_and_never_timed() {
        let refusal: Refusal = serde_json::from_str(
            r#"{"code":"rate_shaped","message":"m","detail":{"reset_at_ms":5}}"#,
        )
        .unwrap();
        assert_eq!(refusal.code, RefusalCode::Other("rate_shaped".into()));
        assert_eq!(refusal.wait_until_ms(), None);
        assert_eq!(
            serde_json::to_string(&refusal).unwrap(),
            r#"{"code":"rate_shaped","message":"m","detail":{"reset_at_ms":5}}"#
        );
    }

    #[test]
    fn account_selection_disabled_is_declared_and_never_timed() {
        let mut refusal: Refusal = serde_json::from_str(
            r#"{"code":"account_selection_disabled","message":"use your own credential","detail":{}}"#,
        )
        .unwrap();
        assert!(refusal.code.is_known());
        assert_eq!(refusal.code.as_str(), "account_selection_disabled");
        assert!(refusal.detail.is_empty());
        assert_eq!(refusal.wait_until_ms(), None);
        for key in ["reset_at_ms", "until_ms"] {
            refusal.detail.insert(key.into(), serde_json::json!(99));
        }
        assert_eq!(refusal.wait_until_ms(), None);
    }

    #[test]
    fn null_or_absent_detail_is_an_empty_object() {
        for body in [
            r#"{"code":"no_route","message":"m"}"#,
            r#"{"code":"no_route","message":"m","detail":null}"#,
        ] {
            let refusal: Refusal = serde_json::from_str(body).unwrap();
            assert!(refusal.detail.is_empty());
            assert_eq!(
                serde_json::to_string(&refusal).unwrap(),
                r#"{"code":"no_route","message":"m","detail":{}}"#
            );
        }
    }

    #[test]
    fn timed_codes_read_their_time() {
        let pin = Refusal::pin_unavailable("p/m", PinUnavailableReason::Cooldown, Some(9));
        assert_eq!(pin.wait_until_ms(), Some(9));
        assert_eq!(
            pin.detail_as::<PinUnavailableDetail>().unwrap().reason,
            PinUnavailableReason::Cooldown
        );
        assert_eq!(Refusal::account_hold(7).wait_until_ms(), Some(7));
        assert_eq!(
            Refusal::no_route(NoRouteReason::AllInadequate, None).wait_until_ms(),
            None
        );
        assert_eq!(Refusal::unknown_decision().wait_until_ms(), None);
    }

    #[test]
    fn unknown_reasons_decode_open() {
        let detail: NoRouteDetail = serde_json::from_str(r#"{"reason":"region_closed"}"#).unwrap();
        assert_eq!(detail.reason, NoRouteReason::Other("region_closed".into()));
        let detail: PinUnavailableDetail =
            serde_json::from_str(r#"{"pin":"p/m","reason":"retired","reset_at_ms":null}"#).unwrap();
        assert_eq!(detail.reason, PinUnavailableReason::Other("retired".into()));
        assert_eq!(detail.reset_at_ms, None);
    }

    #[test]
    fn pin_unavailable_reserve_cause_does_not_change_reason_or_waiting() {
        use serde_json::json;

        for cause in [
            None,
            Some(json!("subscription_reserve")),
            Some(json!("future_cause")),
            Some(json!({"future":true})),
        ] {
            let mut refusal =
                Refusal::pin_unavailable("p/m", PinUnavailableReason::QuotaExhausted, Some(9));
            if let Some(cause) = cause {
                refusal.detail.insert("cause".into(), cause);
            }
            let decoded: PinUnavailableDetail = refusal.detail_as().unwrap();
            assert_eq!(decoded.pin, "p/m");
            assert_eq!(decoded.reason, PinUnavailableReason::QuotaExhausted);
            assert_eq!(decoded.reset_at_ms, Some(9));
            assert_eq!(refusal.wait_until_ms(), Some(9));
            assert_eq!(
                serde_json::to_value(decoded).unwrap(),
                json!({"pin":"p/m", "reason":"quota_exhausted", "reset_at_ms":9})
            );
        }
    }

    #[test]
    fn consumer_codes_are_known_codes() {
        for code in CONSUMER_CODES {
            assert!(RefusalCode::parse(code).is_known(), "{code}");
        }
    }
}
