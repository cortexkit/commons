//! `session.send` from the session's owner: steer, queue and interrupt.
//!
//! A runner that declares `steer` or `queue` accepts an owner's prompt with
//! the matching `delivery` mode. One idempotency key, `send_id`, covers
//! every mode, and the mode is part of the send's identity:
//!
//! - the same `send_id` with the same payload and mode is answered with the
//!   existing state, so a retry looks like success;
//! - the same `send_id` with a different payload or mode is refused
//!   `send_id_reuse`, naming the field that differs.
//!
//! The runner replies only after the record
//! holding the message and its `send_id` (and, for a steered or queued
//! prompt, its PreUser output) is durable.
//!
//! The first send of a session admits it; its reply carries the admission
//! facts ([`SendReply::baseline`]).

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::{awaits::RunAwaits, baseline::Baseline};

/// Steer delivery receipt states.
pub mod delivered_as {
    /// Delivered: added to the running turn at a step boundary.
    pub const STEP: &str = "step";
    /// Delivered: started or carried by a turn (`ref` is the `run_id`). A
    /// send that starts its run right away carries it from the moment that
    /// run exists.
    pub const TURN: &str = "turn";
    /// Accepted, not yet delivered, still deliverable.
    pub const PENDING: &str = "pending";
    /// Accepted, but delivery cannot be confirmed; the owner records
    /// `outcome_unknown` and never re-sends.
    pub const UNKNOWN: &str = "unknown";
}

/// A steer delivery state, classified. Non-exhaustive: a state the role adds
/// later must not break a consumer's `match`, which keeps a catch-all arm.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeliveredAs {
    Step,
    Turn,
    Pending,
    Unknown,
    Other(String),
}

impl DeliveredAs {
    pub fn parse(s: &str) -> Self {
        match s {
            delivered_as::STEP => Self::Step,
            delivered_as::TURN => Self::Turn,
            delivered_as::PENDING => Self::Pending,
            delivered_as::UNKNOWN => Self::Unknown,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Step => delivered_as::STEP,
            Self::Turn => delivered_as::TURN,
            Self::Pending => delivered_as::PENDING,
            Self::Unknown => delivered_as::UNKNOWN,
            Self::Other(s) => s.as_str(),
        }
    }
}

/// A steer delivery receipt.
///
/// An unknown `as` value decodes as itself rather than failing.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Delivered {
    /// One of [`delivered_as`]; any other value decodes as a plain string.
    #[serde(rename = "as")]
    pub r#as: String,
    /// The run id when `as` is `turn`. For `step`, the `mid` that `session.read`
    /// serves for the stored message, or for the row with the carrying result of
    /// a tool-result ride. Required for `step`, including on a runner without
    /// `run_ops`; only a ride leaves it out until that row is stored.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    /// For a tool-result ride, the carrying result's runner call identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_key: Option<String>,
    /// The other runner that minted the carrying call's key, only with `call_identity`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
}

impl Delivered {
    pub fn new(r#as: impl Into<String>) -> Self {
        Self {
            r#as: r#as.into(),
            r#ref: None,
            call_key: None,
            call_carrier: None,
        }
    }

    pub fn with_ref(mut self, r#ref: impl Into<String>) -> Self {
        self.r#ref = Some(r#ref.into());
        self
    }

    pub fn with_call_key(mut self, call_key: impl Into<String>) -> Self {
        self.call_key = Some(call_key.into());
        self
    }

    /// Name the other runner that minted the carrying call's key.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    pub fn r#as(&self) -> DeliveredAs {
        DeliveredAs::parse(&self.r#as)
    }

    /// Whether the steer was delivered (`step` or `turn`).
    pub fn is_delivered(&self) -> bool {
        matches!(self.r#as(), DeliveredAs::Step | DeliveredAs::Turn)
    }
}

/// The `field` a refusal names for an unknown delivery mode, or for a
/// `send_id` reused with another mode.
pub const DELIVERY_FIELD: &str = "delivery";

/// The `session.send` member carrying the caller's id for the user message
/// the send creates, and the `field` its refusals name.
pub const CLIENT_MESSAGE_ID_FIELD: &str = "client_message_id";

/// The `session.send` member naming what a run does at a person's spending
/// limit (§9.33), and the `field` its `invalid_params` and `send_id_reuse`
/// refusals name.
pub const ON_SPEND_LIMIT_FIELD: &str = "on_spend_limit";

/// The `session.send` member `wait_for_account: true` (CONTRACT §9.35), and
/// the `field` its malformed-value `invalid_params` refusals name.
pub use crate::wait_for_account::WAIT_FOR_ACCOUNT_FIELD;

/// How a prompt is delivered when a run is already active.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// The next turn after the running one. The default.
    Queue,
    /// Added to the running turn at its next step boundary, after any
    /// pending tool result, never between a call and its result. With no run
    /// active, a plain send.
    Steer,
    /// Written durably first; then the running turn is cancelled (it ends
    /// `cancelled`) and the message starts. A running tool call is taken back
    /// and not waited for; it isn't sent again.
    Interrupt,
}

impl Delivery {
    /// The mode's string in a request's `delivery`, which is also the name of
    /// the capability group a runner declares to accept it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queue => crate::capabilities::QUEUE,
            Self::Steer => crate::capabilities::STEER,
            Self::Interrupt => crate::capabilities::INTERRUPT,
        }
    }
}

/// What a run started by a `session.send` does when a person's spending limit
/// is reached (`on_spend_limit`, CONTRACT §9.33). Closed on the wire: a value
/// outside the two words is refused `invalid_params` naming `on_spend_limit`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OnSpendLimit {
    /// Pause for `spend_limit` and wait for the person, as without the member.
    /// Absent `on_spend_limit` means this.
    #[default]
    Wait,
    /// End instead of waiting: never pause for `spend_limit`, refuse before
    /// the first model step or end the run `error` with `spend_limit_reached`.
    Refuse,
}

impl OnSpendLimit {
    /// The word `on_spend_limit` carries on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wait => "wait",
            Self::Refuse => "refuse",
        }
    }
}

/// The `detail` of a `delivery_unsupported` refusal for `delivery`, either a
/// legacy mode string or the ordered list as it was sent.
pub fn delivery_unsupported_detail(delivery: impl Serialize) -> Value {
    serde_json::json!({ DELIVERY_FIELD: delivery })
}

/// `delivery` on the wire: a legacy mode string, or the ordered list of
/// the `delivery_order` group.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
enum WireDelivery {
    Mode(Delivery),
    Order(Vec<crate::delivery_order::Mode>),
}

/// Decode `delivery` as a mode string or a mode list, reading JSON `null`
/// as absent. Anything else, an unknown mode, an empty list or a list
/// naming a mode twice is refused with a message naming `delivery`.
fn deserialize_delivery<'de, D>(deserializer: D) -> Result<Option<WireDelivery>, D::Error>
where
    D: Deserializer<'de>,
{
    let refused = |value: &Value| {
        serde::de::Error::custom(format!(
            "{DELIVERY_FIELD} must be \"queue\", \"steer\" or \"interrupt\", or a non-empty \
             list of distinct delivery_order modes; got {value}"
        ))
    };
    let value = match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    if value.is_array() {
        let modes: Vec<crate::delivery_order::Mode> =
            serde_json::from_value(value.clone()).map_err(|_| refused(&value))?;
        let mut distinct = modes.clone();
        distinct.sort();
        distinct.dedup();
        if modes.is_empty() || distinct.len() != modes.len() {
            return Err(refused(&value));
        }
        return Ok(Some(WireDelivery::Order(modes)));
    }
    serde_json::from_value(value.clone())
        .map(|mode| Some(WireDelivery::Mode(mode)))
        .map_err(|_| refused(&value))
}

/// Routing's account namespace, not the vendor names used for a model call.
/// Names follow routing's non-empty string rule, without further restrictions.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "WireAccountRoute")]
#[non_exhaustive]
pub struct AccountRoute {
    pub provider: String,
    pub model: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAccountRoute {
    provider: String,
    model: String,
}

impl AccountRoute {
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
        }
    }

    /// Validate before accepting or writing a send, including constructed values.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.provider.is_empty() || self.model.is_empty() {
            return Err("account_route");
        }
        Ok(())
    }
}

impl TryFrom<WireAccountRoute> for AccountRoute {
    type Error = &'static str;

    fn try_from(wire: WireAccountRoute) -> Result<Self, Self::Error> {
        let route = Self::new(wire.provider, wire.model);
        route.check()?;
        Ok(route)
    }
}

fn deserialize_account_route<'de, D>(deserializer: D) -> Result<Option<AccountRoute>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    AccountRoute::deserialize(deserializer)
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format!("account_route: {error}")))
}

/// The wire shape of a `session.send` request, which [`SendRequest`] is
/// decoded from and encoded to, so `delivery` takes either form in one
/// field.
#[derive(Clone, Deserialize, Serialize)]
struct WireSendRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<Vec<crate::attachments::ContentPart>>,
    send_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_session_class"
    )]
    session_class: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_on_spend_limit"
    )]
    on_spend_limit: Option<OnSpendLimit>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wait_for_account::deserialize_wait_for_account"
    )]
    wait_for_account: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_delivery"
    )]
    delivery: Option<WireDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan: Option<Map<String, Value>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::cache::deserialize_optional"
    )]
    cache: Option<crate::cache::Cache>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_retention"
    )]
    retention: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::session_retention::deserialize_optional"
    )]
    retention_policy: Option<crate::session_retention::RetentionPolicy>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::service_tier::deserialize_request"
    )]
    service_tier: Option<crate::service_tier::ServiceTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_mode: Option<ReasoningMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route_decision_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_account_route"
    )]
    account_route: Option<AccountRoute>,
    #[serde(flatten)]
    runner_params: Map<String, Value>,
}

impl From<WireSendRequest> for SendRequest {
    fn from(wire: WireSendRequest) -> Self {
        let (delivery, delivery_order) = match wire.delivery {
            None => (None, None),
            Some(WireDelivery::Mode(mode)) => (Some(mode), None),
            Some(WireDelivery::Order(modes)) => (None, Some(modes)),
        };
        Self {
            prompt: wire.prompt,
            content: wire.content,
            send_id: wire.send_id,
            session_class: wire.session_class,
            on_spend_limit: wire.on_spend_limit,
            wait_for_account: wire.wait_for_account,
            delivery,
            delivery_order,
            plan: wire.plan,
            cache: wire.cache,
            retention: wire.retention,
            retention_policy: wire.retention_policy,
            service_tier: wire.service_tier,
            reasoning_mode: wire.reasoning_mode,
            route_decision_id: wire.route_decision_id,
            account_route: wire.account_route,
            runner_params: wire.runner_params,
        }
    }
}

impl From<SendRequest> for WireSendRequest {
    fn from(mut request: SendRequest) -> Self {
        if request.runner_params.get("notice") == Some(&Value::Bool(false)) {
            request.runner_params.remove("notice");
        }
        if request.runner_params.get("yield") == Some(&Value::Bool(false)) {
            request.runner_params.remove("yield");
        }
        if request.runner_params.get("keep") == Some(&Value::Bool(false)) {
            request.runner_params.remove("keep");
        }
        let delivery = match (request.delivery_order, request.delivery) {
            (Some(modes), _) => Some(WireDelivery::Order(modes)),
            (None, mode) => mode.map(WireDelivery::Mode),
        };
        Self {
            prompt: request.prompt,
            content: request.content,
            send_id: request.send_id,
            session_class: request.session_class,
            on_spend_limit: request.on_spend_limit,
            wait_for_account: request.wait_for_account,
            delivery,
            plan: request.plan,
            cache: request.cache,
            retention: request.retention,
            retention_policy: request.retention_policy,
            service_tier: request.service_tier,
            reasoning_mode: request.reasoning_mode,
            route_decision_id: request.route_decision_id,
            account_route: request.account_route,
            runner_params: request.runner_params,
        }
    }
}

fn valid_session_class(label: &str) -> bool {
    (1..=32).contains(&label.len())
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
}

fn deserialize_session_class<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let label = String::deserialize(deserializer)
        .map_err(|_| serde::de::Error::custom("invalid_params: session_class must be a string"))?;
    if !valid_session_class(&label) {
        return Err(serde::de::Error::custom(
            "invalid_params: session_class must match [a-z0-9_-]{1,32}",
        ));
    }
    Ok(Some(label))
}

// Reading through `Option` would accept JSON `null` as absent; the contract
// allows only an absent member, "wait" or "refuse".
fn deserialize_on_spend_limit<'de, D>(deserializer: D) -> Result<Option<OnSpendLimit>, D::Error>
where
    D: Deserializer<'de>,
{
    OnSpendLimit::deserialize(deserializer)
        .map(Some)
        .map_err(|_| {
            serde::de::Error::custom(
                "invalid_params: on_spend_limit must be \"wait\" or \"refuse\"",
            )
        })
}

fn deserialize_retention<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    crate::strict::optional(deserializer, "retention", "u64 seconds")
}

/// Role budget fields. Existing runner-specific values are kept verbatim;
/// only runners advertising `input_token_cap` apply the closed-member check.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Budget {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_input_cap"
    )]
    pub max_input_tokens: Option<u64>,
    #[serde(flatten)]
    pub runner_params: Map<String, Value>,
}

fn deserialize_input_cap<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    let value: u64 = Deserialize::deserialize(deserializer).map_err(|_| {
        serde::de::Error::custom("budget.max_input_tokens must be a u64 of at least 1")
    })?;
    if value == 0 {
        return Err(serde::de::Error::custom(
            "budget.max_input_tokens must be at least 1",
        ));
    }
    Ok(Some(value))
}

impl Budget {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_input_tokens(mut self, limit: u64) -> Self {
        self.max_input_tokens = Some(limit);
        self
    }

    /// Validate before writing a send. `frozen` is the existing session cap;
    /// `None` means unlimited, including sessions first sent without a cap.
    /// Returns the field for an `invalid_params` refusal. Non-advertisers
    /// retain their previous rules for other budget members.
    pub fn check(&self, advertised: bool, frozen: Option<u64>) -> Result<(), String> {
        if let Some(limit) = self.max_input_tokens {
            if !advertised || limit == 0 || frozen.is_some_and(|old| limit > old) {
                return Err("budget.max_input_tokens".into());
            }
        }
        if advertised {
            for member in self.runner_params.keys() {
                if !matches!(
                    member.as_str(),
                    "nudges" | "finalize_at_tool_calls" | "finalize_text"
                ) {
                    return Err(format!("budget.{member}"));
                }
            }
            if let Some(nudges) = self.runner_params.get("nudges").and_then(Value::as_array) {
                for (index, nudge) in nudges.iter().enumerate() {
                    if let Some(members) = nudge.as_object() {
                        for member in members.keys() {
                            if !matches!(member.as_str(), "at_tool_calls" | "text") {
                                return Err(format!("budget.nudges[{index}].{member}"));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// A per-run reasoning mode. Unknown wire strings are preserved for readers,
/// but a runner cannot admit a mode it does not serve.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum ReasoningMode {
    Persistent,
    Other(String),
}

impl ReasoningMode {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Persistent => "persistent",
            Self::Other(mode) => mode,
        }
    }
}

impl From<String> for ReasoningMode {
    fn from(mode: String) -> Self {
        match mode.as_str() {
            "persistent" => Self::Persistent,
            _ => Self::Other(mode),
        }
    }
}

impl From<ReasoningMode> for String {
    fn from(mode: ReasoningMode) -> Self {
        match mode {
            ReasoningMode::Persistent => "persistent".into(),
            ReasoningMode::Other(mode) => mode,
        }
    }
}

/// A send-time reasoning mode refusal. Use [`Self::detail`] inside the
/// error body, not beside its `code`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReasoningModeProblem {
    WithEffort,
    ToolsDisabled,
    Unsupported(ReasoningMode),
}

impl ReasoningModeProblem {
    pub fn code(&self) -> &'static str {
        match self {
            Self::WithEffort | Self::ToolsDisabled => crate::errors::INVALID_PARAMS,
            Self::Unsupported(_) => crate::errors::REASONING_MODE_UNSUPPORTED,
        }
    }

    pub fn detail(&self) -> Value {
        match self {
            Self::WithEffort | Self::ToolsDisabled => {
                serde_json::json!({"field": "reasoning_mode"})
            }
            Self::Unsupported(mode) => {
                serde_json::json!({"class": "permanent", "reasoning_mode": mode.as_str()})
            }
        }
    }
}

/// The role's fields of a `session.send` request.
///
/// Lenient on unknown fields: a runner's own send parameters (model,
/// generation settings and the like) ride beside these and are kept in
/// [`SendRequest::runner_params`]. The `delivery` VALUE is strict: an
/// unknown mode is refused naming `delivery`, never read as `queue`.
///
/// Non-exhaustive so later optional members are additive: build one with
/// [`SendRequest::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(from = "WireSendRequest", into = "WireSendRequest")]
#[non_exhaustive]
pub struct SendRequest {
    /// The prompt text: required and non-empty except for a template send
    /// (whose text the runner renders, with no `prompt` member), or a
    /// non-template send with non-empty `content` to a runner declaring
    /// `media_only_send` ([`Self::check_prompt_for`]). An absent or empty
    /// prompt on that media-only send adds no stored text part.
    pub prompt: Option<String>,
    /// Ordered committed upload references, rendered after the prompt.
    /// Send only to a runner declaring `attachments`.
    pub content: Option<Vec<crate::attachments::ContentPart>>,
    /// The idempotency key. The owner derives it from what it delivers,
    /// never from the attempt.
    pub send_id: String,
    /// Opaque storage/backup/cost label, never authority or model input.
    /// Send only to a runner declaring `session_class`. See
    /// [`Self::check_session_class`] for freezing and undeclared handling.
    pub session_class: Option<String>,
    /// What the run this send starts does at a person's spending limit.
    /// Absent means [`OnSpendLimit::Wait`]. Send only to a runner declaring
    /// `on_spend_limit` (§9.33).
    pub on_spend_limit: Option<OnSpendLimit>,
    /// Keep a message no account can take yet until an account can take it
    /// (§9.35). Only `Some(true)` or `None` is valid: `false`, `null` and
    /// every other wire value are refused `invalid_params` naming
    /// `wait_for_account` at decode. With it `send_id` is required. A repeat
    /// of an accepted `send_id` keeps the first send's state and stored
    /// member, so this is not part of `send_id` payload identity. Send only
    /// to a runner declaring `wait_for_account`.
    pub wait_for_account: Option<bool>,
    /// A legacy mode string. Absent means [`Delivery::Queue`], unless the
    /// wire `delivery` was a list, which is [`Self::delivery_order`].
    pub delivery: Option<Delivery>,
    /// The ordered list of the `delivery_order` group, carried on the wire
    /// as an array in `delivery` itself. A runner without the group refuses
    /// it naming `delivery` ([`Self::check_delivery_order`]), and an older
    /// runner's strict decode of `delivery` refuses an array the same way,
    /// so a list never goes out as a legacy `queue` by mistake. At most one
    /// of `delivery` and `delivery_order` is set.
    pub delivery_order: Option<Vec<crate::delivery_order::Mode>>,
    /// The session's fetch plan, carried verbatim when the runner declares
    /// `plans`. The first send establishes the session's plan and freezes its
    /// fetched manifest. An identical later repeat does not fetch again;
    /// a different plan is refused as `plan_drift` so an ordinary send cannot
    /// replace the session's frozen manifest.
    pub plan: Option<Map<String, Value>>,
    /// Cache policy for a planless session, fixed by its creating send.
    /// Continuations omit it, even when repeating the same value.
    pub cache: Option<crate::cache::Cache>,
    /// Whole-session retention in seconds. Frozen on the first send;
    /// subsequent sends may only shorten it. Absent initially means forever.
    pub retention: Option<u64>,
    /// Per-session storage policy, sent only with the `session_retention` group.
    pub retention_policy: Option<crate::session_retention::RetentionPolicy>,
    /// Fixed by the send starting a run. Absent means standard for a new run,
    /// and inherits the run's level when steering or queueing into that run.
    pub service_tier: Option<crate::service_tier::ServiceTier>,
    /// Explicit per-run mode, absent for ordinary reasoning. The runner's
    /// own reasoning effort parameters remain in [`Self::runner_params`].
    pub reasoning_mode: Option<ReasoningMode>,
    /// A caller's routing decision, fixed for the run. Runners obtaining
    /// accounts from routing forward it as `route.account_for.decision_id`
    /// with the account route's names, or this run's own names when absent.
    /// Other runners ignore forwarding
    /// and reporting, but still freeze the setting for joining sends.
    pub route_decision_id: Option<String>,
    /// Routing's provider and model for account admission, fixed for the run.
    /// Send only with `account_route` for a method listed in `routed_accounts`.
    pub account_route: Option<AccountRoute>,
    /// The runner's own send parameters, kept as received.
    pub runner_params: Map<String, Value>,
}

impl SendRequest {
    pub fn with_session_class(mut self, label: impl Into<String>) -> Self {
        self.session_class = Some(label.into());
        self
    }

    /// Validate syntax and, for a declaring runner, the session's frozen label.
    /// Return `session_class` for an `invalid_params` refusal. An unlabelled
    /// session always accepts a valid label; the runner may adopt and freeze it
    /// or ignore it. A non-declaring runner ignores every valid label, stores
    /// and freezes nothing, and never refuses a later different valid value.
    /// This helper does not store or adopt a label.
    pub fn check_session_class(
        &self,
        advertised: bool,
        frozen: Option<&str>,
    ) -> Result<(), &'static str> {
        if let Some(label) = self.session_class.as_deref() {
            if !valid_session_class(label)
                || (advertised && frozen.is_some_and(|frozen| frozen != label))
            {
                return Err("session_class");
            }
        }
        Ok(())
    }

    /// Protect a notice carrying a person's words from automatic compaction drops.
    /// Send only to a runner declaring `notice_keep`; false serializes as absent.
    pub fn with_keep(mut self, keep: bool) -> Self {
        self.runner_params.insert("keep".into(), Value::Bool(keep));
        self
    }

    /// Validate before any write, using identities from the daemon-attested route,
    /// never body fields. Runners must use this helper, not duplicate its checks.
    /// Persist the returned value beside the notice mark. Explicit agent drops
    /// remain allowed; only the scope owner may prevent automatic drops.
    pub fn check_notice_keep(
        &self,
        declared: bool,
        scope_owner: Option<&str>,
        attested_sender: &str,
    ) -> Result<bool, &'static str> {
        let Some(raw) = self.runner_params.get("keep") else {
            return Ok(false);
        };
        if !declared {
            return Err("keep");
        }
        let keep = raw.as_bool().ok_or("keep")?;
        if !keep {
            return Ok(false);
        }
        if self.runner_params.get("notice") != Some(&Value::Bool(true))
            || scope_owner != Some(attested_sender)
        {
            return Err("keep");
        }
        // A ride belongs to a tool part: keeping it would also pin that tool's
        // output. Protected notices need their own independently droppable entry.
        if self
            .delivery_order
            .as_ref()
            .is_some_and(|modes| modes.contains(&crate::delivery_order::Mode::ToolResult))
        {
            return Err("delivery");
        }
        Ok(true)
    }

    /// Carry another agent's words. Send only with `message_marks` declared.
    pub fn with_speaks_for(mut self, speaks_for: crate::message_marks::SpeaksFor) -> Self {
        self.runner_params.insert(
            "speaks_for".into(),
            serde_json::to_value(speaks_for).unwrap(),
        );
        self
    }

    /// Mark an automatic message. Combining it with agent words requires
    /// `notice_with_speaks_for`. False is serialized as absent.
    pub fn with_notice(mut self, notice: bool) -> Self {
        self.runner_params
            .insert("notice".into(), Value::Bool(notice));
        self
    }

    /// Validate marks before any write, using only daemon-attested identities.
    /// Returns the field of an `invalid_params` refusal, or normalized sidecars.
    pub fn message_marks(
        &self,
        advertised: bool,
        scope_owner: Option<&str>,
        sender: &str,
    ) -> Result<crate::message_marks::MessageMarks, &'static str> {
        crate::message_marks::check(&self.runner_params, advertised, scope_owner, sender)
    }

    /// Validate marks using both describe groups before writing any state.
    pub fn message_marks_with_notice_speaks_for(
        &self,
        advertised: bool,
        notice_with_speaks_for: bool,
        scope_owner: Option<&str>,
        sender: &str,
    ) -> Result<crate::message_marks::MessageMarks, &'static str> {
        crate::message_marks::check_with_notice_speaks_for(
            &self.runner_params,
            advertised,
            notice_with_speaks_for,
            scope_owner,
            sender,
        )
    }

    pub fn check_compaction_item(&self) -> Result<(), &'static str> {
        self.plan
            .as_ref()
            .map_or(Ok(()), crate::compaction::check_plan)
    }
    pub fn with_route_decision_id(mut self, decision_id: impl Into<String>) -> Self {
        self.route_decision_id = Some(decision_id.into());
        self
    }

    pub fn with_account_route(mut self, route: AccountRoute) -> Self {
        self.account_route = Some(route);
        self
    }

    /// Validate names and the active run's frozen account route. `None` means
    /// no active run; `Some(None)` means a run started without an account route.
    /// An omitted value inherits; an explicit different value cannot replace it.
    pub fn check_account_route(
        &self,
        running: Option<Option<&AccountRoute>>,
    ) -> Result<(), &'static str> {
        if let Some(requested) = &self.account_route {
            requested.check()?;
            if let Some(frozen) = running {
                if Some(requested) != frozen {
                    return Err("account_route");
                }
            }
        }
        Ok(())
    }

    /// Validate against the active run's frozen setting. `None` means no active
    /// run; `Some(None)` means an active run started without a decision;
    /// `Some(Some(id))` names its decision. An omitted request value inherits.
    /// Any explicit different value returns `route_decision_id`, regardless
    /// of whether the runner obtains accounts from routing.
    pub fn check_route_decision_id(
        &self,
        running: Option<Option<&str>>,
    ) -> Result<(), &'static str> {
        if let (Some(requested), Some(frozen)) = (self.route_decision_id.as_deref(), running) {
            if Some(requested) != frozen {
                return Err("route_decision_id");
            }
        }
        Ok(())
    }
    /// Set an explicit request level, including standard. Only None is omitted
    /// on the wire, so an explicit standard cannot inherit a running run's tier.
    pub fn with_service_tier(mut self, tier: crate::service_tier::ServiceTier) -> Self {
        self.service_tier = Some(tier);
        self
    }

    /// Validate before any model call. Pass no map for a runner that does not
    /// declare the group, and the run's fixed tier only for a send into that run.
    pub fn check_service_tier(
        &self,
        running: Option<crate::service_tier::ServiceTier>,
        wire: &str,
        declared: Option<&crate::service_tier::ServiceTiers>,
    ) -> Result<crate::service_tier::ServiceTier, crate::service_tier::TierProblem> {
        crate::service_tier::check_send(self.service_tier, running, wire, declared)
    }

    pub fn with_reasoning_mode(mut self, mode: ReasoningMode) -> Self {
        self.reasoning_mode = Some(mode);
        self
    }

    /// Validate before writing a run record. `effort_requested` means the send
    /// explicitly sets a runner-defined effort parameter, not a runner default.
    /// Pass the runner's `persistent_reasoning` declaration and the catalog fact
    /// for the served model and plane. `required_tools_disabled` means the
    /// effective `tools: []` setting disables tools needed by persistent mode.
    pub fn check_reasoning_mode(
        &self,
        effort_requested: bool,
        declared: bool,
        model_and_plane_support: bool,
        required_tools_disabled: bool,
    ) -> Result<(), ReasoningModeProblem> {
        match &self.reasoning_mode {
            None => Ok(()),
            Some(_) if effort_requested => Err(ReasoningModeProblem::WithEffort),
            Some(ReasoningMode::Persistent) if declared && model_and_plane_support => {
                if required_tools_disabled {
                    Err(ReasoningModeProblem::ToolsDisabled)
                } else {
                    Ok(())
                }
            }
            Some(mode) => Err(ReasoningModeProblem::Unsupported(mode.clone())),
        }
    }

    /// Validate the plan's output-reference opt-in before any durable write.
    pub fn check_output_refs(&self, advertised: bool) -> Result<(), &'static str> {
        match &self.plan {
            Some(plan) => crate::output_refs::check_plan(&Value::Object(plan.clone()), advertised),
            None => Ok(()),
        }
    }
    pub fn with_content(mut self, content: Vec<crate::attachments::ContentPart>) -> Self {
        self.content = Some(content);
        self
    }

    pub fn content(&self) -> Option<&[crate::attachments::ContentPart]> {
        self.content.as_deref()
    }

    /// A send of `prompt`.
    pub fn new(prompt: impl Into<String>, send_id: impl Into<String>) -> Self {
        Self {
            prompt: Some(prompt.into()),
            content: None,
            send_id: send_id.into(),
            session_class: None,
            on_spend_limit: None,
            wait_for_account: None,
            delivery: None,
            delivery_order: None,
            plan: None,
            cache: None,
            retention: None,
            retention_policy: None,
            service_tier: None,
            reasoning_mode: None,
            route_decision_id: None,
            account_route: None,
            runner_params: Map::new(),
        }
    }

    /// A template send built from `order`: it carries no `prompt`, sends
    /// `order.modes` as the list in `delivery`, and puts `order`'s
    /// `dedupe_key`, `expires_at_ms` and `template` in `runner_params`.
    pub fn template(
        send_id: impl Into<String>,
        order: &crate::delivery_order::DeliveryOrder,
    ) -> Self {
        let mut request = Self::new(String::new(), send_id).with_delivery_order(order);
        request.prompt = None;
        request
    }

    /// The prompt, or `""` for a send without one.
    pub fn prompt_text(&self) -> &str {
        self.prompt.as_deref().unwrap_or_default()
    }

    /// The `invalid_params` field for a send whose `prompt` does not match
    /// its kind, or `Ok`. A send naming a `template` (a list member, read
    /// from `runner_params`) carries no `prompt` at all: the runner renders
    /// its one text, and a `prompt` beside it, even an empty one, would be a
    /// second text. Every other send carries a non-empty `prompt`. Refusals
    /// name `template`, since the template decides which shape the send must
    /// have. This keeps the strict rule for runners without `media_only_send`;
    /// declaring runners use [`Self::check_prompt_for`] instead.
    pub fn check_prompt(&self) -> Result<(), &'static str> {
        self.check_prompt_for(false)
    }

    /// Like [`Self::check_prompt`], but a runner declaring `media_only_send`
    /// accepts a non-template send with non-empty `content` and an absent or
    /// empty `prompt`. A template send still carries no `prompt` at all.
    pub fn check_prompt_for(&self, media_only_send: bool) -> Result<(), &'static str> {
        let template = self
            .runner_params
            .contains_key(crate::delivery_order::TEMPLATE_FIELD);
        let prompt = self.prompt.as_deref().is_some_and(|text| !text.is_empty());
        let ok = if template {
            self.prompt.is_none()
        } else {
            prompt
                || (media_only_send && self.content.as_ref().is_some_and(|parts| !parts.is_empty()))
        };
        if ok {
            Ok(())
        } else {
            Err(crate::delivery_order::TEMPLATE_FIELD)
        }
    }

    /// A legacy mode string, replacing any list.
    pub fn with_delivery(mut self, delivery: Delivery) -> Self {
        self.delivery = Some(delivery);
        self.delivery_order = None;
        self
    }

    pub fn with_plan(mut self, plan: Map<String, Value>) -> Self {
        self.plan = Some(plan);
        self
    }

    pub fn with_cache(mut self, cache: crate::cache::Cache) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Validate cache shape before acceptance on a `cache_policy` runner.
    /// `creating` describes the session, not whether this send starts a run.
    /// Zone recognition remains the runner's responsibility.
    pub fn check_cache(&self, creating: bool) -> Result<(), crate::cache::ErrorBody> {
        if let Some(cache) = &self.cache {
            if !creating || self.plan.is_some() {
                return Err(crate::cache::ErrorBody::invalid_params(
                    "cache",
                    "cache is only allowed on a planless session's creating send",
                ));
            }
            crate::cache::check_send(cache)?;
        }
        if let Some(plan) = &self.plan {
            crate::cache::check_plan(plan)?;
        }
        Ok(())
    }

    pub fn with_retention(mut self, seconds: u64) -> Self {
        self.retention = Some(seconds);
        self
    }

    pub fn with_retention_policy(
        mut self,
        policy: crate::session_retention::RetentionPolicy,
    ) -> Self {
        self.retention_policy = Some(policy);
        self
    }

    /// Replace the raw `runner_params["budget"]` value with this budget.
    pub fn with_budget(mut self, budget: Budget) -> Self {
        self.runner_params.insert(
            "budget".into(),
            serde_json::to_value(budget).expect("Budget contains only JSON values"),
        );
        self
    }

    /// Read a typed budget without moving or changing its raw value in
    /// `runner_params`. Returns the field path for an `invalid_params` refusal;
    /// decoding a send alone leaves legacy runner parameters untouched.
    pub fn budget(&self) -> Result<Option<Budget>, String> {
        let Some(raw) = self.runner_params.get("budget") else {
            return Ok(None);
        };
        let members = raw.as_object().ok_or_else(|| "budget".to_owned())?;
        if let Some(limit) = members.get("max_input_tokens") {
            if limit.as_u64().is_none_or(|limit| limit == 0) {
                return Err("budget.max_input_tokens".into());
            }
        }
        serde_json::from_value(raw.clone())
            .map(Some)
            .map_err(|_| "budget".into())
    }

    /// Read the positive model-response limit without changing raw parameters.
    /// An error is the offending path for an `invalid_params` refusal.
    pub fn max_steps(&self) -> Result<Option<u64>, String> {
        self.positive_limit("stop_when", "max_steps")
    }

    /// Read the positive per-response output cap, preserving the raw value.
    pub fn max_output_tokens(&self) -> Result<Option<u64>, String> {
        self.positive_limit("generation", "max_output_tokens")
    }

    /// Read the finite sampling temperature in 0..=2, preserving the raw value.
    /// An error is the offending path for an `invalid_params` refusal.
    pub fn temperature(&self) -> Result<Option<f64>, String> {
        let Some(raw) = self.runner_params.get("generation") else {
            return Ok(None);
        };
        let object = raw.as_object().ok_or_else(|| "generation".to_owned())?;
        object.get("temperature").map_or(Ok(None), |value| {
            value
                .as_f64()
                .filter(|temperature| temperature.is_finite() && (0.0..=2.0).contains(temperature))
                .map(Some)
                .ok_or_else(|| "generation.temperature".to_owned())
        })
    }

    fn positive_limit(&self, parent: &str, member: &str) -> Result<Option<u64>, String> {
        let Some(raw) = self.runner_params.get(parent) else {
            return Ok(None);
        };
        let object = raw.as_object().ok_or_else(|| parent.to_owned())?;
        object.get(member).map_or(Ok(None), |value| {
            value
                .as_u64()
                .filter(|limit| *limit > 0)
                .map(Some)
                .ok_or_else(|| format!("{parent}.{member}"))
        })
    }

    /// Whether `tools` explicitly requests no tools. Absence is `None`;
    /// a non-empty, runner-specific list is `Some(false)`. A non-list names `tools`.
    pub fn no_tools(&self) -> Result<Option<bool>, String> {
        self.runner_params.get("tools").map_or(Ok(None), |value| {
            value
                .as_array()
                .map(|tools| Some(tools.is_empty()))
                .ok_or_else(|| "tools".to_owned())
        })
    }

    /// Set `stop_when.max_steps`, preserving other `stop_when` members.
    pub fn with_max_steps(mut self, limit: u64) -> Self {
        self.set_limit("stop_when", "max_steps", limit);
        self
    }

    /// Set `generation.max_output_tokens`, preserving other generation settings.
    pub fn with_max_output_tokens(mut self, limit: u64) -> Self {
        self.set_limit("generation", "max_output_tokens", limit);
        self
    }

    /// Set `generation.temperature`, preserving other generation settings.
    /// Non-finite values become JSON null and are refused by [`Self::temperature`].
    pub fn with_temperature(mut self, temperature: f64) -> Self {
        let raw = self
            .runner_params
            .entry("generation")
            .or_insert_with(|| Value::Object(Map::new()));
        if !raw.is_object() {
            *raw = Value::Object(Map::new());
        }
        raw.as_object_mut()
            .expect("generation is an object")
            .insert("temperature".into(), Value::from(temperature));
        self
    }

    fn set_limit(&mut self, parent: &str, member: &str, limit: u64) {
        let raw = self
            .runner_params
            .entry(parent)
            .or_insert_with(|| Value::Object(Map::new()));
        if !raw.is_object() {
            *raw = Value::Object(Map::new());
        }
        raw.as_object_mut()
            .expect("limit parent is an object")
            .insert(member.into(), Value::from(limit));
    }

    /// Read the requested directive names without altering their wire bytes.
    /// Invalid values name `directives` for an `invalid_params` refusal.
    pub fn directives(&self) -> Result<Option<Vec<crate::directives::DirectiveName>>, String> {
        let Some(raw) = self.runner_params.get("directives") else {
            return Ok(None);
        };
        let names: Vec<crate::directives::DirectiveName> =
            serde_json::from_value(raw.clone()).map_err(|_| "directives".to_owned())?;
        if names
            .iter()
            .enumerate()
            .any(|(i, name)| names[..i].contains(name))
        {
            return Err("directives".into());
        }
        Ok(Some(names))
    }

    /// Set the requested names, which the runner freezes at admission,
    /// preserving all other parameters.
    pub fn with_directives(mut self, names: Vec<crate::directives::DirectiveName>) -> Self {
        self.runner_params.insert(
            "directives".into(),
            serde_json::to_value(names).expect("directive names serialize"),
        );
        self
    }

    /// Check a joining steer against its run's frozen names. An omitted member
    /// inherits the run's value, like the run limits (§9.3.1).
    pub fn check_directives(
        &self,
        frozen: &[crate::directives::DirectiveName],
    ) -> Result<(), String> {
        if self.directives()?.is_some_and(|names| names != frozen) {
            Err("directives".into())
        } else {
            Ok(())
        }
    }

    /// Offer no tools, including plan tools and host built-ins.
    pub fn with_no_tools(mut self) -> Self {
        self.runner_params
            .insert("tools".into(), Value::Array(vec![]));
        self
    }

    /// Replace the raw `runner_params["structured_output"]` value with this
    /// request. The member stays in `runner_params`, as it arrives on the wire.
    pub fn with_structured_output(
        mut self,
        structured_output: crate::structured_output::StructuredOutput,
    ) -> Self {
        self.runner_params.insert(
            crate::structured_output::FIELD.into(),
            serde_json::to_value(structured_output)
                .expect("StructuredOutput contains only JSON values"),
        );
        self
    }

    /// Read a typed `structured_output` without moving or changing its raw
    /// value in `runner_params`. `Ok(None)` when the send carries none. On a
    /// malformed value, returns the field path of the `invalid_params`
    /// refusal: `structured_output` for a non-object, `structured_output.mode`
    /// for a missing or unknown mode, `structured_output.name` for a name
    /// outside `[a-z0-9_]{1,48}`, `structured_output.schema` for a schema
    /// that is not an object, references outside its document, names a
    /// dialect other than draft 2020-12, or exceeds 65,536 JCS bytes, and
    /// `structured_output.<member>` for an unknown member. Checks that depend
    /// on the runner and the session are
    /// [`StructuredOutput::check`](crate::structured_output::StructuredOutput::check).
    pub fn structured_output(
        &self,
    ) -> Result<Option<crate::structured_output::StructuredOutput>, String> {
        self.runner_params
            .get(crate::structured_output::FIELD)
            .map(crate::structured_output::decode)
            .transpose()
    }

    /// Validate retention before writing anything. `previous` is `None`
    /// for a new session record and `Some(frozen_retention)` for an existing one,
    /// including `Some(None)` for one first sent without retention. Absence
    /// on a later send preserves the current policy, never resets it.
    /// Resolve expiry of the previous session record before this check.
    /// Pass `None` for `limits` when the capability group is undeclared,
    /// even if an undeclared limits object was supplied in discovery.
    pub fn check_retention(
        &self,
        limits: Option<&crate::describe::Retention>,
        previous: Option<Option<u64>>,
    ) -> Result<(), crate::errors::RetentionInvalidDetail> {
        use crate::errors::RetentionInvalidDetail;
        let Some(seconds) = self.retention else {
            return Ok(());
        };
        let Some(limits) = limits else {
            return Err(RetentionInvalidDetail::new());
        };
        if seconds == 0 {
            return Err(RetentionInvalidDetail::new());
        }
        if seconds > limits.max_seconds {
            return Err(RetentionInvalidDetail::new().with_max_seconds(limits.max_seconds));
        }
        if let Some(frozen) = previous {
            if frozen.is_none_or(|value| seconds > value) {
                return Err(RetentionInvalidDetail::new());
            }
        }
        Ok(())
    }

    pub fn with_runner_params(mut self, runner_params: Map<String, Value>) -> Self {
        self.runner_params = runner_params;
        self
    }

    /// Set `client_message_id`, the caller's own id for the user message
    /// this send creates. Send it only to a runner declaring the
    /// `client_message_id` group.
    pub fn with_client_message_id(mut self, id: impl Into<String>) -> Self {
        self.runner_params
            .insert(CLIENT_MESSAGE_ID_FIELD.into(), Value::String(id.into()));
        self
    }

    /// The send's `client_message_id`, read from `runner_params` without
    /// moving it: `Ok(None)` when absent, and `Err` with the field of an
    /// `invalid_params` refusal for a value that is not 1 to 64 characters
    /// of `[A-Za-z0-9_-]`, or for any value on a runner whose module-level
    /// capabilities (`declared`) lack the `client_message_id` group.
    pub fn client_message_id<S: AsRef<str>>(
        &self,
        declared: &[S],
    ) -> Result<Option<&str>, &'static str> {
        let Some(raw) = self.runner_params.get(CLIENT_MESSAGE_ID_FIELD) else {
            return Ok(None);
        };
        let declares = declared
            .iter()
            .any(|name| name.as_ref() == crate::capabilities::CLIENT_MESSAGE_ID);
        match raw.as_str() {
            Some(id) if declares && crate::display::client_message_id_valid(id) => Ok(Some(id)),
            _ => Err(CLIENT_MESSAGE_ID_FIELD),
        }
    }

    /// Whether a re-send of a recorded send carries the same
    /// `client_message_id` the first send did (`recorded`), absence
    /// included. A re-send under the same `send_id` with another id, or
    /// with one added or dropped, is refused `send_id_reuse` naming
    /// `client_message_id`.
    pub fn same_client_message_id(&self, recorded: Option<&str>) -> bool {
        self.runner_params
            .get(CLIENT_MESSAGE_ID_FIELD)
            .and_then(Value::as_str)
            == recorded
    }

    /// Set `on_spend_limit`. Send it only to a runner declaring the
    /// `on_spend_limit` group (§9.33).
    pub fn with_on_spend_limit(mut self, value: OnSpendLimit) -> Self {
        self.on_spend_limit = Some(value);
        self
    }

    /// The requested spending-limit handling, with absence read as
    /// [`OnSpendLimit::Wait`].
    pub fn on_spend_limit(&self) -> OnSpendLimit {
        self.on_spend_limit.unwrap_or_default()
    }

    /// Whether a re-send under the same `send_id` asks for the same
    /// `on_spend_limit` as the recorded send (`recorded`), with absence
    /// counting as [`OnSpendLimit::Wait`] on either side. `false` means the
    /// `send_id` is reused with another value, refused `send_id_reuse` naming
    /// `on_spend_limit` ([`ON_SPEND_LIMIT_FIELD`], §9.33).
    pub fn same_on_spend_limit(&self, recorded: Option<OnSpendLimit>) -> bool {
        self.on_spend_limit() == recorded.unwrap_or_default()
    }

    /// Set or clear `wait_for_account` (§9.35). `true` sets the member to
    /// `Some(true)` (`wait_for_account: true` on the wire). `false` clears it
    /// to absent, because `wait_for_account: false` is never a valid wire
    /// value. Send only to a runner declaring `wait_for_account`.
    pub fn with_wait_for_account(mut self, value: bool) -> Self {
        self.wait_for_account = value.then_some(true);
        self
    }

    /// Whether the send asks to wait for an account (`Some(true)`).
    pub fn wait_for_account(&self) -> bool {
        self.wait_for_account == Some(true)
    }

    /// Validate a built request's `wait_for_account` rules before writing.
    /// Returns `Err` with the `invalid_params` field: `wait_for_account` for a
    /// directly assigned `Some(false)`, `send_id` for an empty `send_id`
    /// with the member set. Wire decoding checks both already.
    pub fn check_wait_for_account(&self) -> Result<(), &'static str> {
        crate::wait_for_account::check(self)
    }

    /// The delivery mode, with absence read as [`Delivery::Queue`].
    pub fn delivery(&self) -> Delivery {
        self.delivery.unwrap_or(Delivery::Queue)
    }

    /// The request's delivery mode if `declared` (a runner's module-level
    /// capabilities) includes its group, or the mode to refuse as
    /// `delivery_unsupported` ([`delivery_unsupported_detail`]). An
    /// undeclared mode is refused, never delivered as another mode.
    pub fn check_delivery<S: AsRef<str>>(&self, declared: &[S]) -> Result<Delivery, Delivery> {
        let delivery = self.delivery();
        if declared
            .iter()
            .any(|name| name.as_ref() == delivery.as_str())
        {
            Ok(delivery)
        } else {
            Err(delivery)
        }
    }

    /// Refuse a plan-bearing send with `invalid_params {field: "plan"}`
    /// unless the runner's module-level capabilities declare `plans`; only
    /// then are plan members such as `reply_method` and `turn_end_word`
    /// checked against their own groups.
    /// A request without a plan passes, regardless of the declaration.
    pub fn check_plan<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        if self.plan.is_some()
            && !declared
                .iter()
                .any(|name| name.as_ref() == crate::capabilities::PLANS)
        {
            return Err("plan");
        }
        if let Some(plan) = &self.plan {
            crate::reply_method::check_plan(plan, declared)?;
            crate::turn_end_word::check_plan(plan, declared)?;
            crate::answer_check::check_plan(plan, declared)?;
        }
        self.check_fork_callers(declared)
    }

    /// Validate fork admission policy before fetching or storing the plan.
    /// Without `fork_answer`, the plan member is kept uninterpreted.
    pub fn check_fork_callers<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        self.plan.as_ref().map_or(Ok(()), |plan| {
            crate::fork_answer::check_plan(plan, declared)
        })
    }

    /// Check succession before the other plan checks, so malformed or
    /// undeclared `succeeds` names its indexed field and writes nothing.
    pub fn check_sender_succession<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        match &self.plan {
            Some(plan) => crate::sender_succession::check_plan(plan, declared),
            None => Ok(()),
        }
    }
    /// Validate group-only sender marks before decoding senders or storing a plan.
    pub fn check_call_yield<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        self.plan
            .as_ref()
            .map_or(Ok(()), |plan| crate::call_yield::check_plan(plan, declared))
    }
    /// Set or clear the urgent hand-back request. False is equivalent to absent.
    pub fn with_yield(mut self, requested: bool) -> Self {
        if requested {
            self.runner_params.insert("yield".into(), Value::Bool(true));
        } else {
            self.runner_params.remove("yield");
        }
        self
    }

    /// Validate urgent hand-back before any write. Pass the route's attested
    /// sender, the session's scope owner, and the admitted plan's senders.
    /// A true result triggers the existing call-yield machinery only while an
    /// active step waits on eligible calls; notice and speaker marks are checked
    /// separately and do not suppress this trigger.
    pub fn check_notice_yield<S: AsRef<str>>(
        &self,
        declared: &[S],
        scope_owner: Option<&str>,
        attested_sender: &str,
        senders: &[crate::delivery_order::PlanSender],
    ) -> Result<bool, String> {
        if let Some(plan) = &self.plan {
            crate::call_yield::check_plan_for_owner(plan, declared, scope_owner)?;
        }
        match self.runner_params.get("yield") {
            None | Some(Value::Bool(false)) => return Ok(false),
            Some(Value::Bool(true)) => {}
            _ => return Err("yield".into()),
        }
        let delivery = self
            .delivery_order
            .as_ref()
            .map(|modes| serde_json::to_value(modes).expect("delivery modes serialize"))
            .unwrap_or_else(|| Value::String(self.delivery().as_str().into()));
        if !declared
            .iter()
            .any(|group| group.as_ref() == crate::capabilities::NOTICE_YIELD)
            || !senders
                .iter()
                .any(|sender| sender.module == attested_sender && sender.yields)
            || !crate::call_yield::is_steer(&delivery)
        {
            return Err("yield".into());
        }
        Ok(true)
    }
    /// Check attribution before decoding senders or writing admission state.
    pub fn check_sender_attribution<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), String> {
        self.plan.as_ref().map_or(Ok(()), |plan| {
            crate::attribution::check_plan(plan, declared)
        })
    }

    /// The `delivery_order` send: its list (the array in `delivery`) with the
    /// members that ride beside it (`dedupe_key`, `expires_at_ms`,
    /// `template`, read from `runner_params` without moving them). `Ok(None)`
    /// for a send without a list. On a malformed send, the field of the
    /// `invalid_params` refusal: a member sent without a list (with a string
    /// or absent `delivery`) is refused naming that member, because an older
    /// runner would ignore it, while it refuses the whole send when the list
    /// rides in `delivery`. The `prompt` must match the send's kind
    /// ([`Self::check_prompt`]), or the send is refused naming `template`.
    pub fn delivery_order(
        &self,
    ) -> Result<Option<crate::delivery_order::DeliveryOrder>, &'static str> {
        self.delivery_order_for(false)
    }

    /// Like [`Self::delivery_order`], validating the prompt with
    /// [`Self::check_prompt_for`] for a runner's `media_only_send` declaration.
    pub fn delivery_order_for(
        &self,
        media_only_send: bool,
    ) -> Result<Option<crate::delivery_order::DeliveryOrder>, &'static str> {
        let order = crate::delivery_order::DeliveryOrder::decode(
            self.delivery_order.as_deref(),
            &self.runner_params,
        )?;
        if order.is_some() {
            self.check_prompt_for(media_only_send)?;
        }
        Ok(order)
    }

    /// A runner that does not declare `delivery_order` (in `declared`, its
    /// module-level capabilities) refuses a send whose `delivery` is a list
    /// with `invalid_params` naming `delivery`, as an older runner's strict
    /// decode does: it never delivers the list as a legacy mode. A runner
    /// declaring the group passes this list-form check and then validates the
    /// members with [`Self::delivery_order`] and their declarations with
    /// [`crate::delivery_order::Mode::is_declared_by`], including any describe narrowing.
    pub fn check_delivery_order<S: AsRef<str>>(&self, declared: &[S]) -> Result<(), &'static str> {
        let declares = declared
            .iter()
            .any(|name| name.as_ref() == crate::capabilities::DELIVERY_ORDER);
        if self.delivery_order.is_some() && !declares {
            Err(DELIVERY_FIELD)
        } else {
            Ok(())
        }
    }

    /// Make this a `delivery_order` send: `order`'s list in `delivery`
    /// (replacing any legacy mode) and its members in `runner_params`.
    pub fn with_delivery_order(mut self, order: &crate::delivery_order::DeliveryOrder) -> Self {
        for member in crate::delivery_order::MEMBERS {
            self.runner_params.remove(*member);
        }
        self.delivery = None;
        self.delivery_order = Some(order.modes.clone());
        self.runner_params.extend(order.to_members());
        self
    }
}

/// Send reply states. A decoder keeps any other value as a plain string
/// rather than failing.
pub mod states {
    /// The message is in a running turn: `run_id` names the run that
    /// carries it.
    pub const ACTIVE: &str = "active";
    /// The run that carried the message has ended, with `reason`.
    pub const FINISHED: &str = "finished";
    /// The send is durable and not yet delivered: queued behind a run or
    /// awaiting hand-over to the host. It may carry the allocated `run_id`.
    /// Callers follow it through `session.send_status`, `run.status` and the
    /// event stream, and never infer a running turn from it. Nothing requires
    /// a hand-over attempt before answering: the reply follows the durable sync.
    pub const PENDING: &str = "pending";
    /// The run is paused; `pause_reason` may explain why.
    pub const PAUSED: &str = "paused";
    /// A `delivery_order` send replaced, while still queued and undelivered,
    /// by a later send from the same sender with the same `dedupe_key`.
    /// Terminal: it is never delivered. A re-send of its `send_id` answers
    /// this state.
    pub const SUPERSEDED: &str = "superseded";
    /// A `delivery_order` send dropped, undelivered, at its `expires_at_ms`.
    /// Terminal: it is never delivered. A re-send of its `send_id` answers
    /// this state.
    pub const EXPIRED: &str = "expired";
    /// A `delivery_order` template send whose `part_tag` slot names a part
    /// the request that would carry it does not show. Terminal: it is never
    /// delivered. A re-send of its `send_id` answers this state, with `slot`
    /// naming the slot (`crate::errors::TEMPLATE_PART_GONE`).
    pub const TEMPLATE_PART_GONE: &str = "template_part_gone";
    /// The send's words never ran and can no longer run. Proven from the
    /// runner's durable record or a typed answer from the prompt hand-over
    /// process, and retired in the same write so they can never land later.
    /// Terminal for its `send_id`, with a required open `reason` and no
    /// `delivered` receipt. Unproven delivery stays `delivered.as: unknown`.
    /// Except for [`super::REASON_HOST_REFUSED`], callers retry as a new send
    /// on a backoff, so a new send must be able to succeed later. A proven
    /// never-sent, repeatable host refusal instead uses that reason and must
    /// not be resent automatically. Other repeatable failures keep the
    /// ordinary receipt.
    pub const NOT_DELIVERED: &str = "not_delivered";
}

/// Host-side hand-over was tried and failed when the send's run was due,
/// with durable proof or a typed answer from the prompt hand-over process
/// that the prompt never reached the host. The run ends `error` with its own
/// class and cause; this reason stays coarse. While the run is due, the
/// runner may retry under the same `send_id` only if every earlier attempt
/// provably never left the runner or its prompt hand-over process. It reports
/// `not_delivered` only once it stops trying. An unavailable host instead
/// keeps the send queued and `pending` until the [`REASON_HOST_UNAVAILABLE`]
/// deadline.
pub const REASON_HANDOVER_FAILED: &str = "handover_failed";
/// An older word for a start that routing refused. Readers still know it; a runner
/// writes [`REASON_START_REFUSED`] instead, whose run error says whether waiting helps.
pub const REASON_ROUTING_REFUSED: &str = "routing_refused";
/// The model list was withdrawn when the send's run was due, so no request left
/// the computer (§14.8). The words may be sent again as a new send.
pub const REASON_CATALOG_WITHDRAWN: &str = "catalog_withdrawn";
/// The send's own run was refused before its first step; the run error says why.
pub const REASON_START_REFUSED: &str = "start_refused";
/// The send's run was due but got no credential from a reloading credential
/// vault within [`CREDENTIAL_VAULT_WAIT_MS`], so it never started and never will
/// (§9). The words may be sent again as a new send. Emit only after callers'
/// readers accept this reason.
pub const REASON_CREDENTIAL_VAULT_UNAVAILABLE: &str = "credential_vault_unavailable";
/// How long an accepted send waits for a reloading credential vault, counted
/// from the first failure in the send's durable record.
pub const CREDENTIAL_VAULT_WAIT_MS: u64 = 300_000;
/// The send still waited when its conversation moved to another session, so it
/// never ran and never will (§9.29.3). The words may be sent again as a new send
/// to the new session. Emit only after callers' readers accept this reason.
pub const REASON_SESSION_MOVED: &str = "session_moved";
/// A person's spending limit was reached before the send's run started, and
/// the send carried `on_spend_limit: "refuse"` (§9.33). Its run ends `error`
/// without a model step, with code `spend_limit_reached` and the `budget/v1`
/// limit detail. The prompt may be sent again later as a new send. Emit only
/// after callers' readers (the code reading the send's reply) accept this
/// reason: older readers resend unknown reasons automatically.
pub const REASON_SPEND_LIMIT_REACHED: &str = "spend_limit_reached";
/// A pending send ended before delivery because spending limits could not be checked.
pub const REASON_SPEND_CHECK_UNAVAILABLE: &str = crate::errors::SPEND_CHECK_UNAVAILABLE;
/// Earlier spending couldn't be checked before the send's deadline.
pub const REASON_SPENDING_UNSETTLED: &str = crate::errors::SPENDING_UNSETTLED;
/// A selected turn's model no longer matched the session's choice when due.
pub const REASON_SELECTION_CHANGED: &str = crate::errors::SELECTION_CHANGED;
/// The send was never delivered because the session's billing owner changed.
pub const REASON_BILLING_OWNER_CHANGED: &str = crate::errors::BILLING_OWNER_CHANGED;
/// A send that never reached a host timed out waiting for the payer's scope.
pub const REASON_SCOPE_PARENT_PENDING: &str = crate::errors::SCOPE_PARENT_PENDING;
/// A handed prompt was provably never used and can no longer run. The send's
/// own run took no model step, and the runner's record of every request proves
/// none carried the words, including in other runs. Withdrawal was acknowledged,
/// or the host holding the words is proven gone and its stored history lacks
/// them. Emit only after callers' readers accept this reason.
pub const REASON_WITHDRAWN: &str = "withdrawn";
/// A due send held only by an unreachable host or a host that failed to start
/// this time, where a later attempt can succeed. After 300 seconds from the
/// later of acceptance and becoming due, it ends `not_delivered`. Compute the
/// deadline from durable timestamps so a runner restart preserves it. The send
/// must never have been handed to any host, and is retired in the same durable
/// write. A steer is due from acceptance; only its send ends, not the shared
/// active run, which ends only on its host's evidence. A run the send started
/// itself ends `error` with no model step. Emit only after callers' readers
/// accept this reason and run-error class.
pub const REASON_HOST_UNAVAILABLE: &str = "host_unavailable";
/// The host or its prompt hand-over process refused the send for a reason
/// that resending the same words unchanged cannot fix. Durable proof or a
/// typed hand-over answer shows no model request carried the words; retire
/// the send in the same durable write. Its own allocated run, if any, ends
/// `error` with no model step, class `host_refused` and an open top-level
/// `cause`. Use provider code `host_policy_refused` for a managed-policy
/// refusal, otherwise `provider_error`. Callers show it as not sent with the
/// run's error and never resend automatically. Only a new send after a change
/// may send the words again. Emit only after callers' readers accept this
/// reason and class: older readers resend unknown reasons on every backoff.
pub const REASON_HOST_REFUSED: &str = "host_refused";

/// A send state, classified without rejecting a runner's additional states.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SendState {
    Active,
    Finished,
    Pending,
    Paused,
    Superseded,
    Expired,
    TemplatePartGone,
    NotDelivered,
    Unknown(String),
}
impl SendState {
    pub fn parse(value: &str) -> Self {
        match value {
            states::ACTIVE => Self::Active,
            states::FINISHED => Self::Finished,
            states::PENDING => Self::Pending,
            states::PAUSED => Self::Paused,
            states::SUPERSEDED => Self::Superseded,
            states::EXPIRED => Self::Expired,
            states::TEMPLATE_PART_GONE => Self::TemplatePartGone,
            states::NOT_DELIVERED => Self::NotDelivered,
            other => Self::Unknown(other.into()),
        }
    }
}

/// The `session.send` reply. Decoded leniently.
///
/// Non-exhaustive so later optional members are additive: use
/// [`SendReply::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[non_exhaustive]
pub struct SendReply {
    /// One of [`states`]; any other value decodes as a plain string. A
    /// delivered steer uses the run's `active` or `finished` state; `step` is
    /// a value of `Delivered::as`, never a state.
    pub state: String,
    /// On a delivered `step` receipt, required when the runner declares
    /// `run_ops` and absent when it does not. The `Delivered::ref` remains
    /// required either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// The id of a queued submission, on a `pending` reply. Opaque: a caller
    /// never derives a run id from it. Once delivered, `run_id`, when present,
    /// names the run that carried the send; a runner without `run_ops` omits it
    /// for a delivered `step` receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<String>,
    /// Required and decoded open for `not_delivered`; unknown reasons survive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A paused reply's reason, distinct from the run's terminal `reason`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<String>,
    /// On the reply to the send that admitted the session: what was frozen,
    /// read from the record the runner wrote. A retry of that send with the
    /// same `send_id` gets the same facts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<Baseline>,
    /// Steer delivery receipt, when applicable. For a delivered send: `step`
    /// has the stored row as `ref` and includes `run_id` only when the runner
    /// declares `run_ops`; `turn` has the run as `ref` and its `run_id` names
    /// the run it started; `unknown` includes `run_id` when the runner knows
    /// the run it was handed to. A `step` receipt always has a `ref`. These
    /// three are durable: a restart never turns them back into `pending` or
    /// absent.
    ///
    /// A send that starts a run right away (a plain send to an idle session,
    /// an `interrupt` send, or a `delivery` list for which the runner chose
    /// `idle_start`) carries `turn`, with `run_id` that run, from the moment
    /// the run exists, on the first reply as on `send.status`. A send that
    /// joins a running run as a steer carries no receipt (or `pending`) until
    /// it reaches a step, then `step`. So a reply without a final receipt
    /// means the send has not reached the model yet, never that a run it
    /// started is underway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered: Option<Delivered>,
    /// What holds a `pending` send before its run starts. Absent means no
    /// information. It must not be present on any other send state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_awaits: Option<RunAwaits>,
    /// On a `template_part_gone` reply: the template slot whose part the
    /// carrying request did not show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    /// Opaque detail of a refused send, or of a `not_delivered` one with the reason
    /// [`REASON_SPEND_LIMIT_REACHED`] (the `detail` of `budget/v1`; §9.33). Ignore it on
    /// other replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

impl<'de> Deserialize<'de> for SendReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            state: String,
            run_id: Option<String>,
            submission_id: Option<String>,
            reason: Option<String>,
            pause_reason: Option<String>,
            baseline: Option<Baseline>,
            delivered: Option<Delivered>,
            send_awaits: Option<RunAwaits>,
            slot: Option<String>,
            detail: Option<serde_json::Value>,
        }
        let wire = Wire::deserialize(deserializer)?;
        if wire.state == states::NOT_DELIVERED {
            if wire.reason.is_none() {
                return Err(serde::de::Error::custom("not_delivered requires reason"));
            }
            if wire.delivered.is_some() {
                return Err(serde::de::Error::custom(
                    "not_delivered requires delivered to be absent",
                ));
            }
        }
        if wire.state != states::PENDING && wire.send_awaits.is_some() {
            return Err(serde::de::Error::custom(
                "send_awaits is only allowed on a pending reply",
            ));
        }
        if wire.send_awaits.as_ref().is_some_and(|wait| {
            wait.reason == Some(crate::run::RunReason::AgentAsleep)
                && !matches!(
                    wait,
                    RunAwaits {
                        party: crate::awaits::AwaitParty::Person,
                        next_ms: None,
                        deadline_ms: None,
                        attempt: None,
                        person: None,
                        message: None,
                        ..
                    }
                )
        }) {
            return Err(serde::de::Error::custom(
                "send_awaits with agent_asleep must name the person and since_ms without other wait fields",
            ));
        }
        Ok(Self {
            state: wire.state,
            run_id: wire.run_id,
            submission_id: wire.submission_id,
            reason: wire.reason,
            pause_reason: wire.pause_reason,
            baseline: wire.baseline,
            delivered: wire.delivered,
            send_awaits: wire.send_awaits,
            slot: wire.slot,
            detail: wire.detail,
        })
    }
}

impl SendReply {
    pub fn new(state: impl Into<String>) -> Self {
        Self {
            state: state.into(),
            run_id: None,
            submission_id: None,
            reason: None,
            pause_reason: None,
            baseline: None,
            delivered: None,
            send_awaits: None,
            slot: None,
            detail: None,
        }
    }

    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = Some(run_id.into());
        self
    }

    pub fn with_submission_id(mut self, submission_id: impl Into<String>) -> Self {
        self.submission_id = Some(submission_id.into());
        self
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn with_pause_reason(mut self, reason: impl Into<String>) -> Self {
        self.pause_reason = Some(reason.into());
        self
    }

    pub fn send_state(&self) -> SendState {
        SendState::parse(&self.state)
    }

    pub fn with_baseline(mut self, baseline: Baseline) -> Self {
        self.baseline = Some(baseline);
        self
    }

    pub fn with_delivered(mut self, delivered: Delivered) -> Self {
        self.delivered = Some(delivered);
        self
    }

    /// Records a wait on a `pending` reply.
    pub fn with_send_awaits(mut self, send_awaits: RunAwaits) -> Self {
        self.send_awaits = Some(send_awaits);
        self
    }

    pub fn with_slot(mut self, slot: impl Into<String>) -> Self {
        self.slot = Some(slot.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{errors, vectors};

    #[test]
    fn fork_answer_does_not_swallow_unknown_send_members() {
        let raw = serde_json::json!({
            "prompt": "q", "send_id": "s", "future_runner_setting": {"nested": [1, true]}
        });
        let request: SendRequest = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(
            request.runner_params["future_runner_setting"],
            raw["future_runner_setting"]
        );
        assert_eq!(
            serde_json::to_value(request).unwrap()["future_runner_setting"],
            raw["future_runner_setting"]
        );
    }

    #[test]
    fn paused_send_bytes_preserve_pause_reason_and_open_states() {
        let absent = SendReply::new(states::PAUSED);
        assert_eq!(
            serde_json::to_string(&absent).unwrap(),
            r#"{"state":"paused"}"#
        );
        let full = absent.with_run_id("r1").with_pause_reason("future-pause");
        let bytes = r#"{"state":"paused","run_id":"r1","pause_reason":"future-pause"}"#;
        assert_eq!(serde_json::to_string(&full).unwrap(), bytes);
        assert_eq!(serde_json::from_str::<SendReply>(bytes).unwrap(), full);
        assert_eq!(full.send_state(), SendState::Paused);
        let future = serde_json::from_str::<SendReply>(r#"{"state":"future"}"#).unwrap();
        assert_eq!(future.send_state(), SendState::Unknown("future".into()));
        let request = serde_json::from_str::<SendRequest>(
            r#"{"prompt":"p","send_id":"s","mark":"runner-owned"}"#,
        )
        .unwrap();
        assert_eq!(request.runner_params["mark"], "runner-owned");
    }

    #[test]
    fn send_vectors_decode_and_round_trip() {
        let file = vectors::load("send.json");
        for case in vectors::cases(&file, "requests") {
            let name = case["name"].as_str().unwrap();
            let request: SendRequest = vectors::round_trip(name, &case["request"]);
            let delivery = serde_json::to_value(request.delivery()).unwrap();
            assert_eq!(delivery, case["delivery"], "{name}");
        }
        for case in vectors::cases(&file, "refused_requests") {
            let name = case["name"].as_str().unwrap();
            let field = case["field"].as_str().unwrap();
            let error =
                serde_json::from_value::<SendRequest>(case["request"].clone()).expect_err(name);
            assert!(error.to_string().contains(field), "{name}: {error}");
        }
        for case in vectors::cases(&file, "replies") {
            let name = case["name"].as_str().unwrap();
            let reply: SendReply = vectors::round_trip(name, &case["reply"]);
            assert_eq!(
                reply.baseline.is_some(),
                case["admitted"].as_bool().unwrap(),
                "{name}"
            );
            if name == "steer delivered as step without run_id" {
                assert_eq!(reply.state, "active", "{name}");
                assert_eq!(reply.run_id, None, "{name}");
                let delivered = reply.delivered.as_ref().expect("step receipt");
                assert_eq!(delivered.r#as(), DeliveredAs::Step, "{name}");
                assert_eq!(delivered.r#ref.as_deref(), Some("row-43"), "{name}");
            }
        }
        for case in vectors::cases(&file, "malformed_replies") {
            let name = case["name"].as_str().unwrap();
            let field = case["field"].as_str().unwrap();
            let error = serde_json::from_value::<SendReply>(case["reply"].clone()).expect_err(name);
            assert!(error.to_string().contains(field), "{name}: {error}");
        }
        for case in vectors::cases(&file, "refusals") {
            let name = case["name"].as_str().unwrap();
            let code = case["refusal"]["code"].as_str().unwrap();
            assert_eq!(
                errors::is_retryable(code),
                case["retryable"].as_bool().unwrap(),
                "{name}"
            );
            if let Some(field) = case["field"].as_str() {
                assert_eq!(
                    errors::refused_field(code, case["refusal"].get("detail")),
                    Some(field),
                    "{name}"
                );
            }
        }
    }

    /// Each `send-receipts.json` sample decodes and round-trips as a
    /// `SendRequest` and two `SendReply`s, and states the rule it samples: an
    /// immediate start names the run it started as its turn on both answers;
    /// a list steer has no final receipt before its step and a step receipt
    /// after it.
    #[test]
    fn send_receipt_vectors_follow_the_receipt_rules() {
        use crate::{delivery_order::Mode, describe::steer_receipt};

        let file = vectors::load("send-receipts.json");
        let answers = |case: &Value| -> (SendRequest, [SendReply; 2]) {
            let name = case["name"].as_str().unwrap();
            let request: SendRequest = serde_json::from_value(case["request"].clone())
                .unwrap_or_else(|e| panic!("{name}: request: {e}"));
            let send = vectors::round_trip(&format!("{name}: send"), &case["send"]);
            let status = vectors::round_trip(&format!("{name}: send_status"), &case["send_status"]);
            (request, [send, status])
        };
        let starts = vectors::cases(&file, "immediate_starts");
        assert_eq!(starts.len(), 3);
        let mut deliveries = Vec::new();
        for case in starts {
            let name = case["name"].as_str().unwrap();
            let run = case["run"].as_str().unwrap();
            let (request, replies) = answers(case);
            deliveries.push((request.delivery(), request.delivery_order.clone()));
            for reply in replies {
                assert!(
                    matches!(reply.send_state(), SendState::Active | SendState::Finished),
                    "{name}: {reply:?}"
                );
                assert_eq!(reply.run_id.as_deref(), Some(run), "{name}");
                let delivered = reply.delivered.as_ref().expect("a turn receipt");
                assert_eq!(delivered.r#as(), DeliveredAs::Turn, "{name}");
                assert_eq!(delivered.r#ref.as_deref(), Some(run), "{name}");
            }
        }
        let list = Some(vec![Mode::Steer, Mode::IdleStart]);
        assert_eq!(
            deliveries,
            [
                (Delivery::Queue, None),
                (Delivery::Interrupt, None),
                (Delivery::Queue, list.clone()),
            ]
        );
        let before = vectors::cases(&file, "steer_before_step");
        assert_eq!(before.len(), 2);
        for case in before {
            let name = case["name"].as_str().unwrap();
            let confirm = case["steer_receipt"] == steer_receipt::CONFIRM;
            let (request, replies) = answers(case);
            assert_eq!(request.delivery_order, list, "{name}");
            for reply in replies {
                assert_eq!(reply.send_state(), SendState::Pending, "{name}");
                assert!(reply.submission_id.is_some(), "{name}");
                assert!(reply.run_id.is_none(), "{name}");
                match reply.delivered.as_ref().map(Delivered::r#as) {
                    None => assert!(!confirm, "{name}: the confirm sample says pending"),
                    Some(DeliveredAs::Pending) => {
                        assert!(confirm, "{name}: a guaranteed runner never answers pending")
                    }
                    Some(other) => panic!("{name}: final receipt {other:?} before the step"),
                }
            }
        }
        let after = vectors::cases(&file, "steer_after_step");
        assert_eq!(after.len(), 2);
        for case in after {
            let name = case["name"].as_str().unwrap();
            let joined = case["run_ops"]
                .as_bool()
                .unwrap()
                .then(|| case["joined"].as_str().unwrap());
            let (request, replies) = answers(case);
            assert_eq!(request.delivery_order, list, "{name}");
            assert_eq!(
                replies[0], replies[1],
                "{name}: send_status answers as a re-send"
            );
            for reply in replies {
                assert!(
                    matches!(reply.send_state(), SendState::Active | SendState::Finished),
                    "{name}"
                );
                assert_eq!(reply.run_id.as_deref(), joined, "{name}");
                let delivered = reply.delivered.as_ref().expect("a step receipt");
                assert_eq!(delivered.r#as(), DeliveredAs::Step, "{name}");
                assert!(delivered.r#ref.is_some(), "{name}");
            }
        }
    }

    #[test]
    fn send_awaits_runner_restart_constructor_matches_vector() {
        let file = vectors::load("send.json");
        let case = vectors::cases(&file, "replies")
            .iter()
            .find(|case| case["name"] == "send pending during runner restart")
            .unwrap();
        let reply = SendReply::new(states::PENDING)
            .with_run_id("run-restart-1")
            .with_submission_id("sub-restart-1")
            .with_send_awaits(RunAwaits::runner_restart(
                1_700_000_000_000,
                1_700_000_060_000,
            ));
        assert_eq!(serde_json::to_value(&reply).unwrap(), case["reply"]);
        assert_eq!(
            serde_json::from_value::<SendReply>(case["reply"].clone()).unwrap(),
            reply
        );
    }

    #[test]
    fn send_awaits_credential_vault_constructor_matches_vector() {
        for (file, name) in [
            (
                "send.json",
                "send pending while the credential vault reloads",
            ),
            (
                "send-status.json",
                "still pending while the credential vault reloads",
            ),
        ] {
            let file = vectors::load(file);
            let case = vectors::cases(&file, "replies")
                .iter()
                .find(|case| case["name"] == name)
                .expect(name);
            let reply = SendReply::new(states::PENDING)
                .with_run_id("run-vault-1")
                .with_submission_id("sub-vault-1")
                .with_send_awaits(RunAwaits::credential_vault_unavailable(1_700_000_000_000));
            assert_eq!(
                serde_json::to_value(&reply).unwrap(),
                case["reply"],
                "{name}"
            );
        }
    }

    #[test]
    fn pending_and_not_delivered_reply_vectors_preserve_meaning() {
        let file = vectors::load("send.json");
        let replies: Vec<SendReply> = vectors::cases(&file, "replies")
            .iter()
            .map(|case| vectors::round_trip(case["name"].as_str().unwrap(), &case["reply"]))
            .collect();
        let pending = replies
            .iter()
            .find(|reply| reply.state == states::PENDING && reply.run_id.is_some())
            .expect("a pending idle-session send can already name its allocated run");
        assert_eq!(pending.send_state(), SendState::Pending);
        assert!(pending.submission_id.is_some());
        assert!(pending.delivered.is_none());
        for reason in [
            REASON_HANDOVER_FAILED,
            REASON_HOST_UNAVAILABLE,
            REASON_HOST_REFUSED,
            REASON_ROUTING_REFUSED,
            REASON_CREDENTIAL_VAULT_UNAVAILABLE,
            REASON_SESSION_MOVED,
            "future_refusal",
        ] {
            let reply = replies
                .iter()
                .find(|reply| reply.reason.as_deref() == Some(reason))
                .expect(reason);
            assert_eq!(reply.send_state(), SendState::NotDelivered);
            assert!(reply.delivered.is_none());
        }
        let future: SendReply = serde_json::from_str(
            r#"{"state":"future_state","reason":"future_reason","extra":true}"#,
        )
        .unwrap();
        assert_eq!(
            future.send_state(),
            SendState::Unknown("future_state".into())
        );
        assert_eq!(future.reason.as_deref(), Some("future_reason"));
    }

    #[test]
    fn on_spend_limit_decodes_strictly_and_omits_absent() {
        use serde_json::json;

        for bad in [
            json!(null),
            json!(1),
            json!(true),
            json!([]),
            json!({}),
            json!(""),
            json!("REFUSE"),
            json!("later"),
            json!("ask"),
        ] {
            let error = serde_json::from_value::<SendRequest>(json!({
                "prompt": "summarize", "send_id": "send-1", "on_spend_limit": bad
            }))
            .expect_err("malformed on_spend_limit must be refused");
            let message = error.to_string();
            assert!(message.contains("invalid_params"), "{bad}: {message}");
            assert!(message.contains(ON_SPEND_LIMIT_FIELD), "{bad}: {message}");
        }

        for (value, word, expected) in [
            (OnSpendLimit::Wait, "wait", OnSpendLimit::Wait),
            (OnSpendLimit::Refuse, "refuse", OnSpendLimit::Refuse),
        ] {
            assert_eq!(value.as_str(), word);
            let wire = json!({
                "prompt": "summarize", "send_id": "send-1",
                "on_spend_limit": word, "model": "example-model"
            });
            let request: SendRequest = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(request.on_spend_limit, Some(expected));
            assert_eq!(request.on_spend_limit(), expected);
            assert!(!request.runner_params.contains_key(ON_SPEND_LIMIT_FIELD));
            assert_eq!(serde_json::to_value(&request).unwrap(), wire);
            assert_eq!(
                SendRequest::new("summarize", "send-1").with_on_spend_limit(expected),
                {
                    let mut without_model = request.clone();
                    without_model.runner_params.remove("model");
                    without_model
                }
            );
        }

        let absent = SendRequest::new("summarize", "send-2");
        assert_eq!(absent.on_spend_limit, None);
        assert_eq!(absent.on_spend_limit(), OnSpendLimit::Wait);
        assert!(serde_json::to_value(&absent)
            .unwrap()
            .get(ON_SPEND_LIMIT_FIELD)
            .is_none());
        assert_eq!(
            serde_json::from_value::<SendRequest>(json!({"prompt":"summarize","send_id":"send-2"}))
                .unwrap(),
            absent
        );
    }

    #[test]
    fn on_spend_limit_retry_identity_counts_absent_as_wait() {
        use OnSpendLimit::{Refuse, Wait};
        for (sent, recorded, same) in [
            (None, None, true),
            (None, Some(Wait), true),
            (Some(Wait), None, true),
            (Some(Wait), Some(Wait), true),
            (Some(Refuse), Some(Refuse), true),
            (None, Some(Refuse), false),
            (Some(Wait), Some(Refuse), false),
            (Some(Refuse), None, false),
            (Some(Refuse), Some(Wait), false),
        ] {
            let mut send = SendRequest::new("summarize", "send-1");
            send.on_spend_limit = sent;
            assert_eq!(
                send.same_on_spend_limit(recorded),
                same,
                "{sent:?} vs {recorded:?}"
            );
        }
    }

    #[test]
    fn spend_limit_reached_reason_round_trips_without_delivery() {
        let bytes = r#"{"state":"not_delivered","run_id":"run-9","reason":"spend_limit_reached"}"#;
        let reply: SendReply = serde_json::from_str(bytes).unwrap();
        assert_eq!(reply.send_state(), SendState::NotDelivered);
        assert_eq!(reply.reason.as_deref(), Some(REASON_SPEND_LIMIT_REACHED));
        assert!(reply.delivered.is_none());
        assert_eq!(serde_json::to_string(&reply).unwrap(), bytes);
        assert_eq!(
            serde_json::to_string(
                &SendReply::new(states::NOT_DELIVERED)
                    .with_run_id("run-9")
                    .with_reason(REASON_SPEND_LIMIT_REACHED)
            )
            .unwrap(),
            bytes
        );
    }

    #[test]
    fn a_persons_no_stands_in_the_receipt_and_in_the_runs_error() {
        let sample = vectors::load("on-spend-limit.json");
        let case = &sample["declined_before_a_step"];
        let receipt: SendReply = serde_json::from_value(case["send_status"].clone()).unwrap();
        assert_eq!(receipt.send_state(), SendState::NotDelivered);
        assert_eq!(receipt.reason.as_deref(), Some(REASON_SPEND_LIMIT_REACHED));
        assert_eq!(serde_json::to_value(&receipt).unwrap(), case["send_status"]);
        for detail in [
            receipt.detail.as_ref().unwrap(),
            &case["run_result"]["error"]["detail"],
        ] {
            assert_eq!(detail["limit"]["reason"], "declined");
        }
        assert!(case["run_result"].get("usage").is_none());
    }

    #[test]
    fn withdrawn_reason_round_trips_with_no_delivery_receipt() {
        let bytes = r#"{"state":"not_delivered","run_id":"run-8","reason":"withdrawn"}"#;
        let reply: SendReply = serde_json::from_str(bytes).unwrap();
        assert_eq!(reply.send_state(), SendState::NotDelivered);
        assert_eq!(reply.reason.as_deref(), Some(REASON_WITHDRAWN));
        assert!(reply.delivered.is_none());
        assert_eq!(serde_json::to_string(&reply).unwrap(), bytes);
        assert_eq!(
            serde_json::to_string(
                &SendReply::new(states::NOT_DELIVERED)
                    .with_run_id("run-8")
                    .with_reason(REASON_WITHDRAWN)
            )
            .unwrap(),
            bytes
        );
    }

    #[test]
    fn host_unavailable_reason_round_trips_with_no_delivery_receipt() {
        let bytes = r#"{"state":"not_delivered","run_id":"run-8","reason":"host_unavailable"}"#;
        let reply: SendReply = serde_json::from_str(bytes).unwrap();
        assert_eq!(reply.send_state(), SendState::NotDelivered);
        assert_eq!(reply.reason.as_deref(), Some(REASON_HOST_UNAVAILABLE));
        assert!(reply.delivered.is_none());
        assert_eq!(serde_json::to_string(&reply).unwrap(), bytes);
        assert_eq!(
            serde_json::to_string(
                &SendReply::new(states::NOT_DELIVERED)
                    .with_run_id("run-8")
                    .with_reason(REASON_HOST_UNAVAILABLE)
            )
            .unwrap(),
            bytes
        );
    }

    #[test]
    fn host_refused_reason_round_trips_with_no_delivery_receipt() {
        let bytes = r#"{"state":"not_delivered","run_id":"run-8","reason":"host_refused"}"#;
        let reply: SendReply = serde_json::from_str(bytes).unwrap();
        assert_eq!(reply.send_state(), SendState::NotDelivered);
        assert_eq!(reply.reason.as_deref(), Some(REASON_HOST_REFUSED));
        assert!(reply.delivered.is_none());
        assert_eq!(serde_json::to_string(&reply).unwrap(), bytes);
        assert_eq!(
            serde_json::to_string(
                &SendReply::new(states::NOT_DELIVERED)
                    .with_run_id("run-8")
                    .with_reason(REASON_HOST_REFUSED)
            )
            .unwrap(),
            bytes
        );
    }

    #[test]
    fn not_delivered_requires_reason_and_no_delivered_receipt() {
        for wire in [
            serde_json::json!({"state": "not_delivered"}),
            serde_json::json!({"state": "not_delivered", "reason": null}),
        ] {
            let error = serde_json::from_value::<SendReply>(wire).unwrap_err();
            assert!(error.to_string().contains("reason"), "{error}");
        }
        let error = serde_json::from_value::<SendReply>(serde_json::json!({
            "state": "not_delivered", "reason": "handover_failed",
            "delivered": {"as": "unknown"}
        }))
        .unwrap_err();
        assert!(error.to_string().contains("delivered"), "{error}");
    }

    #[test]
    fn undeclared_delivery_modes_are_refused_by_name() {
        let file = vectors::load("send.json");
        for case in vectors::cases(&file, "delivery_checks") {
            let name = case["name"].as_str().unwrap();
            let request: SendRequest = vectors::round_trip(name, &case["request"]);
            let declared: Vec<&str> = case["declares"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap())
                .collect();
            match (request.check_delivery(&declared), case.get("refusal")) {
                (Ok(_), None) => {}
                (Err(mode), Some(refusal)) => {
                    assert_eq!(refusal["code"], errors::DELIVERY_UNSUPPORTED, "{name}");
                    assert_eq!(
                        delivery_unsupported_detail(mode),
                        refusal["detail"],
                        "{name}"
                    );
                    assert!(!errors::is_retryable(errors::DELIVERY_UNSUPPORTED));
                }
                (outcome, refusal) => panic!("{name}: {outcome:?} against {refusal:?}"),
            }
        }
    }

    #[test]
    fn a_plan_is_refused_without_the_plans_group() {
        let file = vectors::load("plans.json");
        for case in vectors::cases(&file, "admission_checks") {
            let name = case["name"].as_str().unwrap();
            let request: SendRequest = vectors::round_trip(name, &case["request"]);
            if let Some(reply) = case.get("reply") {
                vectors::round_trip::<SendReply>(name, reply);
            }
            let declared: Vec<&str> = case["declares"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c.as_str().unwrap())
                .collect();
            match (request.check_plan(&declared), case.get("refusal")) {
                (Ok(()), None) => {}
                (Err(field), Some(refusal)) => {
                    assert_eq!(refusal["code"], errors::INVALID_PARAMS, "{name}");
                    assert_eq!(
                        errors::refused_field(errors::INVALID_PARAMS, refusal.get("detail")),
                        Some(field),
                        "{name}"
                    );
                }
                (outcome, refusal) => panic!("{name}: {outcome:?} against {refusal:?}"),
            }
        }
    }

    #[test]
    fn frozen_plan_vectors_round_trip() {
        // Round-trip first/later send requests, baseline replies and drift
        // details. This wire crate has no runner fetch/freeze implementation,
        // so these vectors do not test comparing plans across sends.
        let file = vectors::load("plans.json");
        for case in vectors::cases(&file, "frozen_cases") {
            let name = case["name"].as_str().unwrap();
            vectors::round_trip::<SendRequest>(name, &case["first_send"]);
            vectors::round_trip::<SendRequest>(name, &case["later_send"]);
            vectors::round_trip::<crate::baseline::BaselineReply>(name, &case["baseline"]);
            if let Some(refusal) = case.get("refusal") {
                assert_eq!(refusal["code"], errors::PLAN_DRIFT, "{name}");
                vectors::round_trip::<errors::PlanDriftDetail>(name, &refusal["detail"]);
            }
        }
    }

    #[test]
    fn runner_params_ride_beside_the_role_fields() {
        let raw = serde_json::json!({
            "prompt": "hi",
            "send_id": "s-1",
            "delivery": "steer",
            "model": {"id": "m"}
        });
        let request: SendRequest = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(request.delivery(), Delivery::Steer);
        assert_eq!(request.runner_params["model"]["id"], "m");
        assert_eq!(serde_json::to_value(&request).unwrap(), raw);
        assert_eq!(SendRequest::new("hi", "s-2").delivery(), Delivery::Queue);
    }

    #[test]
    fn steer_delivery_receipt_vectors_decode_and_round_trip() {
        let file = vectors::load("send.json");
        let mut tested_as = std::collections::BTreeSet::new();
        let mut tested_with_ref = 0;
        let mut tested_without_ref = 0;
        for case in vectors::cases(&file, "replies") {
            let name = case["name"].as_str().unwrap();
            let reply: SendReply = vectors::round_trip(name, &case["reply"]);
            if let Some(delivered) = &reply.delivered {
                tested_as.insert(delivered.r#as.clone());
                if delivered.r#ref.is_some() {
                    tested_with_ref += 1;
                } else {
                    tested_without_ref += 1;
                }
            }
        }
        assert!(tested_as.contains(delivered_as::STEP));
        assert!(tested_as.contains(delivered_as::TURN));
        assert!(tested_as.contains(delivered_as::PENDING));
        assert!(tested_as.contains(delivered_as::UNKNOWN));
        assert!(tested_as.contains("future_delivery"));
        assert_eq!(tested_with_ref, 6);
        assert_eq!(tested_without_ref, 4);
    }

    #[test]
    fn open_decoding_of_unknown_as_preserves_value() {
        let raw = serde_json::json!({
            "state": "active",
            "delivered": {
                "as": "custom_extension",
                "ref": "ext-99"
            }
        });
        let reply: SendReply = serde_json::from_value(raw.clone()).unwrap();
        let delivered = reply.delivered.as_ref().unwrap();
        assert_eq!(delivered.r#as, "custom_extension");
        assert_eq!(delivered.r#ref.as_deref(), Some("ext-99"));
        assert_eq!(
            delivered.r#as(),
            DeliveredAs::Other("custom_extension".into())
        );
        assert!(!delivered.is_delivered());
        let encoded = serde_json::to_value(&reply).unwrap();
        assert_eq!(encoded, raw);
    }
}

#[cfg(test)]
mod retention_tests {
    use super::SendRequest;
    use crate::describe::Retention;
    use serde_json::json;

    #[test]
    fn retention_is_a_role_field_and_round_trips() {
        let request: SendRequest = serde_json::from_value(
            json!({"prompt":"p", "send_id":"s", "retention":3, "model":"m"}),
        )
        .unwrap();
        assert_eq!(request.retention, Some(3));
        assert!(!request.runner_params.contains_key("retention"));
        assert_eq!(serde_json::to_value(&request).unwrap()["retention"], 3);
        for bad in [json!(-1), json!(1.5), json!("3"), json!(true)] {
            let error = serde_json::from_value::<SendRequest>(
                json!({"prompt":"p", "send_id":"s", "retention":bad}),
            )
            .unwrap_err();
            assert!(error.to_string().contains("u64"), "{error}");
            assert!(error.to_string().contains("retention"), "{error}");
        }
    }

    #[test]
    fn retention_validation_freezes_and_only_shortens() {
        let limits = Retention::new(10, 500);
        let send = |value| SendRequest::new("p", "s").with_retention(value);
        assert!(send(10).check_retention(Some(&limits), None).is_ok());
        assert!(send(5)
            .check_retention(Some(&limits), Some(Some(10)))
            .is_ok());
        assert!(send(5)
            .check_retention(Some(&limits), Some(Some(5)))
            .is_ok());
        assert_eq!(
            send(6)
                .check_retention(Some(&limits), Some(Some(5)))
                .unwrap_err()
                .field,
            "retention"
        );
        assert!(send(1).check_retention(Some(&limits), Some(None)).is_err());
        assert!(send(1).check_retention(None, None).is_err());
        assert!(send(0).check_retention(Some(&limits), None).is_err());
        assert_eq!(
            send(11)
                .check_retention(Some(&limits), None)
                .unwrap_err()
                .max_seconds,
            Some(10)
        );
        assert!(SendRequest::new("p", "s")
            .check_retention(None, Some(Some(5)))
            .is_ok());
    }
}

#[cfg(test)]
mod input_cap_tests {
    use super::*;
    use crate::{errors, vectors};

    #[test]
    fn legacy_budget_stays_in_runner_params_byte_for_byte() {
        let file = vectors::load("input-token-cap.json");
        let case = &file["legacy_budget"];
        let expected_bytes = case["budget_bytes"].as_str().unwrap().as_bytes();
        let request: SendRequest = vectors::round_trip("legacy budget", &case["params"]);
        // Legacy consumers read this exact map entry, not the typed accessor.
        assert_eq!(
            serde_json::to_vec(&request.runner_params["budget"]).unwrap(),
            expected_bytes
        );
        let budget = request.budget().unwrap().unwrap();
        assert_eq!(budget.max_input_tokens, None);
        assert_eq!(budget.runner_params["finalize_text"], "x");
        assert_eq!(
            budget.runner_params["nudges"],
            serde_json::json!([{"at_tool_calls":1,"text":"hint"}])
        );
        assert_eq!(serde_json::to_vec(&budget).unwrap(), expected_bytes);
        assert_eq!(
            serde_json::to_vec(&request.runner_params["budget"]).unwrap(),
            expected_bytes
        );
    }

    #[test]
    fn with_budget_replaces_raw_value_without_duplicate_keys() {
        let mut request = SendRequest::new("prompt", "key");
        assert_eq!(request.budget().unwrap(), None);
        request
            .runner_params
            .insert("budget".into(), serde_json::json!({"finalize_text":"old"}));
        let budget = Budget::new().with_max_input_tokens(7);
        let request = request.with_budget(budget.clone());
        assert_eq!(request.budget().unwrap(), Some(budget));
        assert_eq!(
            request.runner_params["budget"],
            serde_json::json!({"max_input_tokens":7})
        );
        let encoded = serde_json::to_string(&request).unwrap();
        assert_eq!(encoded.matches("\"budget\":").count(), 1, "{encoded}");
        assert!(!encoded.contains("old"));
    }

    #[test]
    fn input_cap_send_vectors_accept_and_refuse_by_field() {
        let file = vectors::load("input-token-cap.json");
        for case in vectors::cases(&file, "accept") {
            let request: SendRequest =
                vectors::round_trip(case["name"].as_str().unwrap(), &case["params"]);
            request
                .budget()
                .unwrap()
                .unwrap()
                .check(
                    case["advertised"].as_bool().unwrap(),
                    case["frozen"].as_u64(),
                )
                .unwrap();
        }
        for case in vectors::cases(&file, "refuse") {
            let field = case["error"]["detail"]["field"].as_str().unwrap();
            assert_eq!(case["error"]["code"], errors::INVALID_PARAMS);
            let request: SendRequest =
                vectors::round_trip(case["name"].as_str().unwrap(), &case["params"]);
            let result = request.budget().and_then(|budget| {
                budget.unwrap().check(
                    case["advertised"].as_bool().unwrap(),
                    case["frozen"].as_u64(),
                )
            });
            assert_eq!(result, Err(field.into()), "{}", case["name"]);
        }
        assert!(Budget::new()
            .with_max_input_tokens(0)
            .check(true, None)
            .is_err());
        assert!(SendRequest::new("prompt", "key")
            .with_budget(Budget::new().with_max_input_tokens(1))
            .budget()
            .unwrap()
            .is_some());
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn media_only_send_accepts_content_without_prompt_only_when_declared() {
        let content = [crate::attachments::ContentPart::upload(
            "invented-photo-upload",
        )];
        for prompt in [None, Some("")] {
            let mut wire = json!({"content": content, "send_id": "media-send"});
            if let Some(prompt) = prompt {
                wire["prompt"] = json!(prompt);
            }
            let request: SendRequest = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(request.check_prompt_for(true), Ok(()));
            assert_eq!(request.check_prompt_for(false), Err("template"));
            assert_eq!(request.check_prompt(), Err("template"));

            wire["delivery"] = json!(["idle_start"]);
            let request: SendRequest = serde_json::from_value(wire).unwrap();
            assert!(request.delivery_order_for(true).unwrap().is_some());
            assert_eq!(request.delivery_order_for(false), Err("template"));
            assert_eq!(request.delivery_order(), Err("template"));
        }
    }

    #[test]
    fn media_only_send_still_requires_text_or_content() {
        for prompt in [None, Some("")] {
            for content in [None, Some(Vec::<crate::attachments::ContentPart>::new())] {
                let mut wire = json!({"send_id": "empty-send"});
                if let Some(prompt) = prompt {
                    wire["prompt"] = json!(prompt);
                }
                if let Some(content) = content {
                    wire["content"] = json!(content);
                }
                let request: SendRequest = serde_json::from_value(wire).unwrap();
                assert_eq!(request.check_prompt_for(true), Err("template"));
                assert_eq!(request.check_prompt_for(false), Err("template"));
                assert_eq!(request.check_prompt(), Err("template"));
            }
        }
    }

    #[test]
    fn media_only_send_does_not_relax_template_prompt_rule() {
        for prompt in [None, Some(""), Some("words")] {
            let mut wire = json!({
                "send_id": "template-media-send", "delivery": ["idle_start"],
                "template": {"id": "photo", "digest": "invented-digest"},
                "content": [crate::attachments::ContentPart::upload("invented-photo-upload")]
            });
            if let Some(prompt) = prompt {
                wire["prompt"] = json!(prompt);
            }
            let request: SendRequest = serde_json::from_value(wire).unwrap();
            let expected = if prompt.is_none() {
                Ok(())
            } else {
                Err("template")
            };
            for declared in [false, true] {
                assert_eq!(request.check_prompt_for(declared), expected);
                assert_eq!(request.delivery_order_for(declared).map(|_| ()), expected);
            }
            assert_eq!(request.check_prompt(), expected);
            assert_eq!(request.delivery_order().map(|_| ()), expected);
        }
    }

    #[test]
    fn only_a_template_send_omits_its_prompt() {
        let plain: SendRequest =
            serde_json::from_value(json!({"prompt": "hi", "send_id": "s"})).unwrap();
        assert_eq!(plain.check_prompt(), Ok(()));
        assert_eq!(plain.prompt_text(), "hi");
        for request in [
            json!({"send_id": "s"}),
            json!({"prompt": "", "send_id": "s"}),
        ] {
            let request: SendRequest = serde_json::from_value(request).unwrap();
            assert_eq!(
                request.check_prompt(),
                Err(crate::delivery_order::TEMPLATE_FIELD)
            );
        }
        let template = json!({"id": "t", "digest": "d"});
        let bare: SendRequest = serde_json::from_value(
            json!({"send_id": "s", "delivery": ["steer"], "template": template}),
        )
        .unwrap();
        assert_eq!(bare.check_prompt(), Ok(()));
        assert_eq!(serde_json::to_value(&bare).unwrap().get("prompt"), None);
        for prompt in ["", "words"] {
            let carrying: SendRequest = serde_json::from_value(
                json!({"prompt": prompt, "send_id": "s", "delivery": ["steer"], "template": template}),
            )
            .unwrap();
            assert_eq!(
                carrying.check_prompt(),
                Err(crate::delivery_order::TEMPLATE_FIELD),
                "{prompt:?}"
            );
        }
    }
}

#[cfg(test)]
mod run_parameter_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn run_parameter_vectors_preserve_bytes_and_name_refusals() {
        let file = crate::vectors::load("run-parameters.json");
        let request: SendRequest = crate::vectors::round_trip("run parameters", &file["send"]);
        assert_eq!(request.max_steps(), Ok(Some(2)));
        assert_eq!(request.max_output_tokens(), Ok(Some(16)));
        assert_eq!(request.temperature(), Ok(Some(0.25)));
        assert_eq!(request.no_tools(), Ok(Some(true)));
        assert_eq!(
            serde_json::to_string(&request.runner_params).unwrap(),
            file["runner_params_bytes"].as_str().unwrap()
        );
        for case in file["refuse"].as_array().unwrap() {
            let request: SendRequest =
                crate::vectors::round_trip("malformed run parameter", &case["params"]);
            let field = if request.runner_params.contains_key("stop_when") {
                request.max_steps().unwrap_err()
            } else if request.runner_params.contains_key("generation") {
                if request.runner_params["generation"]
                    .get("temperature")
                    .is_some()
                {
                    request.temperature().unwrap_err()
                } else {
                    request.max_output_tokens().unwrap_err()
                }
            } else {
                request.no_tools().unwrap_err()
            };
            assert_eq!(case["error"]["code"], crate::errors::INVALID_PARAMS);
            assert_eq!(field, case["error"]["detail"]["field"].as_str().unwrap());
        }
    }

    #[test]
    fn run_parameter_groups_are_independent_and_require_send() {
        let file = crate::vectors::load("run-parameters-describe.json");
        let groups = [
            crate::capabilities::MAX_STEPS,
            crate::capabilities::MAX_OUTPUT_TOKENS,
            crate::capabilities::TEMPERATURE,
            crate::capabilities::NO_TOOLS,
        ];
        for group in groups {
            let mut description = file.clone();
            description["capabilities"] = json!([group]);
            assert!(crate::describe::check_describe(&description).is_ok());
            description["majors"][0]["ops"] = json!(["role.describe", "session.baseline"]);
            assert!(crate::describe::check_describe(&description).is_err());
        }
        assert!(crate::describe::check_describe(&file).is_ok());
    }

    #[test]
    fn run_parameters_round_trip_byte_for_byte() {
        let bytes = br#"{"generation":{"max_output_tokens":16,"temperature":0.25},"stop_when":{"max_steps":2,"other":"kept"},"tools":[],"vendor":{"x":true}}"#;
        let raw: Map<String, Value> = serde_json::from_slice(bytes).unwrap();
        let request = SendRequest::new("hello", "limits").with_runner_params(raw);
        let wire = serde_json::to_vec(&request).unwrap();
        let decoded: SendRequest = serde_json::from_slice(&wire).unwrap();
        assert_eq!(decoded.max_steps(), Ok(Some(2)));
        assert_eq!(decoded.max_output_tokens(), Ok(Some(16)));
        assert_eq!(decoded.temperature(), Ok(Some(0.25)));
        assert_eq!(decoded.no_tools(), Ok(Some(true)));
        assert_eq!(serde_json::to_vec(&decoded.runner_params).unwrap(), bytes);
        assert_eq!(serde_json::to_vec(&decoded).unwrap(), wire);
    }

    #[test]
    fn run_parameter_builders_preserve_siblings_and_replace_single_values() {
        let request = SendRequest::new("hello", "limits").with_runner_params(
            json!({"stop_when":{"other":true},"generation":{"temperature":0.5},"tools":["native"]})
                .as_object().unwrap().clone(),
        ).with_max_steps(2).with_max_output_tokens(16).with_no_tools();
        assert_eq!(
            request.runner_params,
            json!({
                "stop_when":{"other":true,"max_steps":2},
                "generation":{"temperature":0.5,"max_output_tokens":16},"tools":[]
            })
            .as_object()
            .unwrap()
            .clone()
        );
        assert_eq!(request.max_steps(), Ok(Some(2)));
        assert_eq!(request.max_output_tokens(), Ok(Some(16)));
        assert_eq!(request.no_tools(), Ok(Some(true)));
    }

    #[test]
    fn temperature_accepts_inclusive_range_and_preserves_raw_numbers() {
        for value in [json!(0), json!(0.25), json!(2)] {
            let raw = json!({"generation": {"temperature": value}});
            let request = SendRequest::new("sample", "temperature")
                .with_runner_params(raw.as_object().unwrap().clone());
            assert_eq!(request.temperature(), Ok(value.as_f64()));
            assert_eq!(request.runner_params["generation"], raw["generation"]);
        }
        let request = SendRequest::new("sample", "absent").with_max_output_tokens(16);
        assert_eq!(request.temperature(), Ok(None));
    }

    #[test]
    fn temperature_refuses_malformed_values_by_field_without_changing_them() {
        for value in [
            json!(-0.1),
            json!(2.5),
            json!("0.25"),
            json!(null),
            json!(true),
            json!([]),
            json!({}),
        ] {
            let raw = json!({"generation": {"temperature": value}});
            let request = SendRequest::new("sample", "bad-temperature")
                .with_runner_params(raw.as_object().unwrap().clone());
            assert_eq!(request.temperature(), Err("generation.temperature".into()));
            assert_eq!(request.runner_params["generation"], raw["generation"]);
        }
        for generation in [json!(null), json!([]), json!("bad"), json!(1)] {
            let request = SendRequest::new("sample", "bad-generation").with_runner_params(
                json!({"generation": generation})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            assert_eq!(request.temperature(), Err("generation".into()));
            assert_eq!(request.runner_params["generation"], generation);
        }
        // JSON cannot represent non-finite numbers; the builder retains them
        // as null so admission still reports the temperature field as invalid.
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let request = SendRequest::new("sample", "non-finite").with_temperature(value);
            assert_eq!(request.temperature(), Err("generation.temperature".into()));
            assert_eq!(
                request.runner_params["generation"]["temperature"],
                Value::Null
            );
        }
    }

    #[test]
    fn temperature_builders_preserve_generation_siblings_in_either_order() {
        let base = SendRequest::new("sample", "siblings").with_runner_params(
            json!({"generation":{"vendor":"kept"}})
                .as_object()
                .unwrap()
                .clone(),
        );
        let expected =
            json!({"generation":{"vendor":"kept","max_output_tokens":16,"temperature":0.25}});
        for request in [
            base.clone()
                .with_max_output_tokens(16)
                .with_temperature(0.5)
                .with_temperature(0.25),
            base.with_temperature(0.25).with_max_output_tokens(16),
        ] {
            assert_eq!(request.runner_params, *expected.as_object().unwrap());
            assert_eq!(request.temperature(), Ok(Some(0.25)));
            assert_eq!(request.max_output_tokens(), Ok(Some(16)));
        }
        let request = SendRequest::new("sample", "replace-parent")
            .with_runner_params(json!({"generation":null}).as_object().unwrap().clone())
            .with_temperature(0.25);
        assert_eq!(request.temperature(), Ok(Some(0.25)));
    }

    #[test]
    fn run_parameter_accessors_name_malformed_values_without_changing_them() {
        for (parent, member) in [
            ("stop_when", "max_steps"),
            ("generation", "max_output_tokens"),
        ] {
            for value in [
                json!(0),
                json!(-1),
                json!(1.5),
                json!(null),
                json!("2"),
                json!(true),
                json!(18446744073709551616.0),
            ] {
                let raw = json!({parent: {member: value}});
                let request: SendRequest = serde_json::from_value(
                    json!({"prompt":"hi", "send_id":"bad", parent: raw[parent]}),
                )
                .unwrap();
                let result = if parent == "stop_when" {
                    request.max_steps()
                } else {
                    request.max_output_tokens()
                };
                assert_eq!(result, Err(format!("{parent}.{member}")));
                assert_eq!(request.runner_params[parent], raw[parent]);
            }
            let request = SendRequest::new("hi", "bad")
                .with_runner_params(json!({parent: null}).as_object().unwrap().clone());
            let result = if parent == "stop_when" {
                request.max_steps()
            } else {
                request.max_output_tokens()
            };
            assert_eq!(result, Err(parent.into()));
        }
        let absent = SendRequest::new("hi", "absent");
        assert_eq!(absent.max_steps(), Ok(None));
        assert_eq!(absent.max_output_tokens(), Ok(None));
        assert_eq!(absent.temperature(), Ok(None));
        assert_eq!(absent.no_tools(), Ok(None));
        for value in [json!(null), json!({}), json!(false), json!("none")] {
            let request = SendRequest::new("hi", "bad")
                .with_runner_params(json!({"tools":value}).as_object().unwrap().clone());
            assert_eq!(request.no_tools(), Err("tools".into()));
        }
        let request = SendRequest::new("hi", "specific")
            .with_runner_params(json!({"tools":["native"]}).as_object().unwrap().clone());
        assert_eq!(request.no_tools(), Ok(Some(false)));
    }
}

#[cfg(test)]
mod routing_decision_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routing_decision_is_typed_round_trips_and_is_fixed_for_every_run() {
        let wire = json!({"prompt":"p","send_id":"s","route_decision_id":"chosen","service_tier":"standard","custom":true});
        let request: SendRequest = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(request.route_decision_id.as_deref(), Some("chosen"));
        assert!(!request.runner_params.contains_key("route_decision_id"));
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
        assert_eq!(request.check_route_decision_id(None), Ok(()));
        assert_eq!(
            request.check_route_decision_id(Some(Some("chosen"))),
            Ok(())
        );
        assert_eq!(
            request.check_route_decision_id(Some(Some("other"))),
            Err("route_decision_id")
        );
        assert_eq!(
            request.check_route_decision_id(Some(None)),
            Err("route_decision_id")
        );
        assert_eq!(
            SendRequest::new("p", "s").check_route_decision_id(Some(Some("chosen"))),
            Ok(())
        );
        assert_eq!(
            SendRequest::new("p", "s")
                .with_route_decision_id("chosen")
                .route_decision_id,
            Some("chosen".into())
        );
        assert!(serde_json::from_value::<SendRequest>(
            json!({"prompt":"p","send_id":"s","route_decision_id":3})
        )
        .is_err());
    }
}
