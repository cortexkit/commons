//! `route.account_for`: which account a runner uses for a model call on a
//! provider whose accounts the routing provider allocates.
//!
//! Only runner modules call it. The caller comes from the route, never the
//! body. A request is idempotent on `admission_id`: the same id and body
//! returns the first answer, and a different body is `admission_conflict`.
//! Bodies are compared after [`AccountForRequest::normalized`], so a member
//! left out and the same member sent with its default value are the same
//! body.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{errors::Refusal, limits::ResolvedLimits, members::Members};

/// The longest `conversation_key`, in characters.
pub const CONVERSATION_KEY_MAX_CHARS: usize = 256;
/// The longest `admission_id`, in characters.
pub const ADMISSION_ID_MAX_CHARS: usize = 128;
/// The default `hold_wait_max_s`.
pub const DEFAULT_HOLD_WAIT_MAX_S: u64 = 900;

open_set! {
    /// What the runner asks for.
    pub enum AccountMode {
        /// A first admission for the conversation (the default).
        Admit => "admit",
        /// Extend the current pin.
        Renew => "renew",
        /// A different account after the current one failed.
        Reassign => "reassign",
    }
}

open_set! {
    /// Why the provider chose the account, for logs. A reader never acts on
    /// it.
    pub enum AccountReasonCode {
        /// The conversation's account affinity kept its account.
        Affinity => "affinity",
        /// The request's `decision_id` decided it.
        Decision => "decision",
        /// The request's `requested_account` was honoured.
        RequestedAccount => "requested_account",
        /// The account with the most headroom.
        Headroom => "headroom",
        /// The current pin was renewed.
        Renewed => "renewed",
        /// A different account replaced one that failed.
        Reassigned => "reassigned",
    }
}

/// The pin a `renew` or `reassign` expects to replace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedPin {
    pub id: String,
    pub generation: u64,
}

/// One account the runner can use now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAccount {
    pub account_id: String,
    pub credential_id: String,
}

/// The accounts the runner can use now. When present, the provider picks
/// only from this list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidates {
    pub view_digest: String,
    pub accounts: Vec<CandidateAccount>,
}

/// A hint from an explicit pin; `account_id` wins when both are present.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestedAccount {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
}

/// An earlier admission whose exact account and credential a fork must use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ForkOf {
    pub admission_id: String,
}

impl ForkOf {
    pub fn new(admission_id: impl Into<String>) -> Self {
        Self {
            admission_id: admission_id.into(),
        }
    }
}

/// Whether a spending limit may file a card for this question. The one value; any other
/// is refused naming `card`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AccountCard {
    /// Nobody waits for the answer, so nobody should get a card about it.
    Never,
}

/// A provisional admission for another key of the same provider, model and tier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OtherKey {
    /// The run's present admission, not the new question's `admission_id`.
    pub admission_id: String,
    /// Distinct credential ids already refused by their own limit for this step.
    pub limited_keys: Vec<String>,
}

/// The most key refusals a runner can carry in one step's search.
pub const MAX_LIMITED_KEYS: usize = 64;

impl OtherKey {
    pub fn new(admission_id: impl Into<String>, limited_keys: Vec<String>) -> Self {
        Self {
            admission_id: admission_id.into(),
            limited_keys,
        }
    }
}

/// The `route.account_for` request.
/// Build with [`Self::new`] and the `with_*` setters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccountForRequest {
    /// The owner's daemon-stamped session scope is a head scope. Send only
    /// with `account_head_turn`; routers trust this only from attested runners.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head_turn: bool,
    /// Send only to a router declaring `service_tier`; absence means standard.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::service_tier::deserialize_request"
    )]
    pub service_tier: Option<crate::service_tier::ServiceTier>,
    /// The call about to be made.
    pub provider: String,
    pub model: String,
    /// The model the conversation's account affinity is bound to; defaults
    /// to `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affinity_model: Option<String>,
    /// The runner's stable conversation id. One key stays on one account
    /// while that account is healthy.
    pub conversation_key: String,
    /// The idempotency key.
    pub admission_id: String,
    /// Defaults to `admit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<AccountMode>,
    /// Required for `renew` and `reassign`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_pin: Option<ExpectedPin>,
    /// Defaults to 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_input_bytes: Option<u64>,
    /// Defaults to false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_input_estimated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Candidates>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_account: Option<RequestedAccount>,
    /// Last-used public vault credential id, considered only on a fresh admit.
    /// Send only to a router declaring `account_warm_credential`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_credential: Option<String>,
    /// Use an earlier admission's exact account and credential on admit only.
    /// Send only to a router declaring `account_fork_of`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_of: Option<ForkOf>,
    /// The longest the runner waits out a short hold instead of being
    /// refused; defaults to [`DEFAULT_HOLD_WAIT_MAX_S`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_wait_max_s: Option<u64>,
    /// A `route.select` decision to honour instead of deciding twice.
    /// Honoured only from the runner module that decision named, and only
    /// for that decision's provider and model; otherwise `unknown_decision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
    /// Prefer an eligible account other than the parent's, falling back to
    /// the parent's account when no other is eligible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_conversation_key: Option<String>,
    /// The requested model's quota pool, as the runner names it. Absent
    /// means the account is a single pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    /// Send only to a router declaring `account_for_card`. It never changes which account
    /// is chosen and isn't part of the body that a repeated `admission_id` is compared by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<AccountCard>,
    /// On a repeated question of any mode, echo the first `spending_unsettled` refusal's choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<crate::errors::SpendingChoice>,
    /// Cost restriction on an admission with no decision id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<crate::cost::Cost>,
    /// Send only with `account_for_other_key` or `media_other_key`. Compare this member when a
    /// request repeats an admission id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_key: Option<OtherKey>,
    /// The whole first model request, including cached input. Send only with `account_first_step`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_input_tokens: Option<u64>,
    /// The part of `request_input_tokens` expected to be read from the cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_cache_read_tokens: Option<u64>,
    /// The runner's stable run id, as it is named to the budget owner on each step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

impl AccountForRequest {
    /// An `admit` request with nothing optional.
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        conversation_key: impl Into<String>,
        admission_id: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            head_turn: false,
            service_tier: None,
            model: model.into(),
            affinity_model: None,
            conversation_key: conversation_key.into(),
            admission_id: admission_id.into(),
            mode: None,
            expected_pin: None,
            initial_input_bytes: None,
            initial_input_estimated: None,
            candidates: None,
            requested_account: None,
            warm_credential: None,
            fork_of: None,
            hold_wait_max_s: None,
            decision_id: None,
            parent_conversation_key: None,
            pool: None,
            card: None,
            choice: None,
            cost: None,
            other_key: None,
            request_input_tokens: None,
            expected_cache_read_tokens: None,
            run_id: None,
        }
    }

    /// Set the model used for conversation account affinity.
    pub fn with_affinity_model(mut self, affinity_model: impl Into<String>) -> Self {
        self.affinity_model = Some(affinity_model.into());
        self
    }

    /// Set whether the owner's daemon-stamped session scope is a head scope.
    pub fn with_head_turn(mut self, head_turn: bool) -> Self {
        self.head_turn = head_turn;
        self
    }

    /// Set the admission mode.
    pub fn with_mode(mut self, mode: AccountMode) -> Self {
        self.mode = Some(mode);
        self
    }

    pub fn with_choice(mut self, choice: crate::errors::SpendingChoice) -> Self {
        self.choice = Some(choice);
        self
    }

    /// Set the pin a renewal or reassignment expects to replace.
    pub fn with_expected_pin(mut self, expected_pin: ExpectedPin) -> Self {
        self.expected_pin = Some(expected_pin);
        self
    }

    /// Set the input size in bytes.
    pub fn with_initial_input_bytes(mut self, initial_input_bytes: u64) -> Self {
        self.initial_input_bytes = Some(initial_input_bytes);
        self
    }

    /// Set whether the input size is estimated.
    pub fn with_initial_input_estimated(mut self, initial_input_estimated: bool) -> Self {
        self.initial_input_estimated = Some(initial_input_estimated);
        self
    }

    /// Set the accounts the runner can use now.
    pub fn with_candidates(mut self, candidates: Candidates) -> Self {
        self.candidates = Some(candidates);
        self
    }

    /// Set the explicit account hint.
    pub fn with_requested_account(mut self, requested_account: RequestedAccount) -> Self {
        self.requested_account = Some(requested_account);
        self
    }

    /// Hint the credential last used before routing held conversation affinity.
    pub fn with_warm_credential(mut self, credential_id: impl Into<String>) -> Self {
        self.warm_credential = Some(credential_id.into());
        self
    }

    /// Require the account and credential of an earlier admission.
    pub fn with_fork_of(mut self, fork_of: ForkOf) -> Self {
        self.fork_of = Some(fork_of);
        self
    }

    /// Set the longest time the runner will wait out a hold, in seconds.
    pub fn with_hold_wait_max_s(mut self, hold_wait_max_s: u64) -> Self {
        self.hold_wait_max_s = Some(hold_wait_max_s);
        self
    }

    /// Set the selection decision to honor instead of deciding twice.
    pub fn with_decision_id(mut self, decision_id: impl Into<String>) -> Self {
        self.decision_id = Some(decision_id.into());
        self
    }

    /// Set the parent conversation whose account should be avoided if possible.
    pub fn with_parent_conversation_key(
        mut self,
        parent_conversation_key: impl Into<String>,
    ) -> Self {
        self.parent_conversation_key = Some(parent_conversation_key.into());
        self
    }

    /// Set the quota pool the requested model draws from.
    pub fn with_pool(mut self, pool: impl Into<String>) -> Self {
        self.pool = Some(pool.into());
        self
    }

    /// Say whether a spending limit may file a card for this question.
    pub fn with_card(mut self, card: AccountCard) -> Self {
        self.card = Some(card);
        self
    }

    pub fn with_cost(mut self, cost: crate::cost::Cost) -> Self {
        self.cost = Some(cost);
        self
    }

    pub fn with_other_key(mut self, other_key: OtherKey) -> Self {
        self.other_key = Some(other_key);
        self
    }

    pub fn with_request_input_tokens(mut self, tokens: u64) -> Self {
        self.request_input_tokens = Some(tokens);
        self
    }

    pub fn with_expected_cache_read_tokens(mut self, tokens: u64) -> Self {
        self.expected_cache_read_tokens = Some(tokens);
        self
    }

    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = Some(run_id.into());
        self
    }

    /// The mode, with its default applied.
    pub fn mode(&self) -> AccountMode {
        self.mode.clone().unwrap_or(AccountMode::Admit)
    }

    /// The request with canonical defaults, for comparing bodies that share
    /// an `admission_id`. Standard tier is represented by absence so legacy
    /// normalized requests do not gain a new wire member. Absent warm
    /// credentials and fork parents stay absent; present values participate
    /// in comparison. `card` says who waits for the answer, and `choice`
    /// constrains a new grant. Neither changes the question.
    pub fn normalized(&self) -> Self {
        let mut normalized = self.clone();
        normalized.card = None;
        normalized.choice = None;
        normalized.service_tier = normalized.service_tier.filter(|tier| !tier.is_standard());
        normalized
            .affinity_model
            .get_or_insert_with(|| self.model.clone());
        normalized.mode = Some(self.mode());
        if self.request_input_tokens.is_some() {
            normalized.initial_input_bytes = None;
        } else {
            normalized.initial_input_bytes.get_or_insert(0);
        }
        normalized.initial_input_estimated.get_or_insert(false);
        normalized
            .hold_wait_max_s
            .get_or_insert(DEFAULT_HOLD_WAIT_MAX_S);
        normalized
    }

    /// Whether `other` is the same body as this one, defaults applied.
    pub fn same_body(&self, other: &Self) -> bool {
        self.normalized() == other.normalized()
    }

    pub fn with_service_tier(mut self, tier: crate::service_tier::ServiceTier) -> Self {
        self.service_tier = Some(tier);
        self
    }
}

/// The admission the answer belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admission {
    /// The request's `admission_id`.
    pub id: String,
    /// The admission's state, as the provider names it.
    pub state: String,
}

/// The account to use, named by public id only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub provider: String,
    pub account_id: String,
    pub credential_id: String,
    /// How the account signs in, as the provider names it.
    pub method: String,
}

/// The conversation's pin to the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccountPin {
    pub id: String,
    pub generation: u64,
    pub affinity_expires_at_ms: u64,
    pub admission_valid_until_ms: u64,
    /// The runner renews before this.
    pub lease_valid_until_ms: u64,
    pub mode: AccountMode,
}

impl AccountPin {
    pub fn new(
        id: impl Into<String>,
        generation: u64,
        affinity_expires_at_ms: u64,
        admission_valid_until_ms: u64,
        lease_valid_until_ms: u64,
        mode: AccountMode,
    ) -> Self {
        Self {
            id: id.into(),
            generation,
            affinity_expires_at_ms,
            admission_valid_until_ms,
            lease_valid_until_ms,
            mode,
        }
    }
}

/// Why the provider chose the account, for logs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReason {
    pub code: AccountReasonCode,
    /// The decision behind the allocation: the request's `decision_id` when
    /// it carried one, otherwise the provider's own id for this choice.
    pub decision_id: String,
    pub policy_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_fetched_at_ms: Option<u64>,
    pub quota_age_band: String,
}

/// A budget reservation placed for an admission on a pay-per-use sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BudgetHold {
    pub hold_id: String,
    pub expires_at_ms: u64,
    /// The module id of the budget owner that gave the hold. It goes to no other
    /// module. Without it the hold is from before 0.10.21; see [`Self::owner`].
    #[serde(
        default,
        deserialize_with = "hold_owner",
        skip_serializing_if = "Option::is_none"
    )]
    pub owner: Option<String>,
    /// The amount the owner was asked to reserve for the first step alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_step_nanos: Option<u64>,
}

/// Only a missing owner means a hold from before owners were named. `null` or a
/// text that can't be a module id would otherwise send the hold to `astrocyte`,
/// which may never have seen it.
fn hold_owner<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Option<String>, D::Error> {
    let owner = String::deserialize(reader)?;
    let names_a_module = (1..=255).contains(&owner.len())
        && !matches!(owner.as_str(), "." | "..")
        && !owner
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'));
    if names_a_module {
        Ok(Some(owner))
    } else {
        Err(serde::de::Error::custom("the owner isn't a module id"))
    }
}

impl BudgetHold {
    pub fn new(hold_id: impl Into<String>, expires_at_ms: u64) -> Self {
        Self {
            hold_id: hold_id.into(),
            expires_at_ms,
            owner: None,
            first_step_nanos: None,
        }
    }

    pub fn with_owner(mut self, owner: impl Into<String>) -> Self {
        self.owner = Some(owner.into());
        self
    }

    pub fn with_first_step_nanos(mut self, amount: u64) -> Self {
        self.first_step_nanos = Some(amount);
        self
    }

    /// The budget owner that this hold belongs to. The only one that had been
    /// released before holds named theirs is `astrocyte`.
    pub fn owner(&self) -> &str {
        self.owner.as_deref().unwrap_or("astrocyte")
    }
}

/// The `route.account_for` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AccountForAnswer {
    pub admission: Admission,
    pub account: Account,
    pub pin: AccountPin,
    pub reason: AccountReason,
    /// Readers preserve any string value, including unfamiliar tiers.
    /// Explicit tier requests always receive the chosen level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier_chosen: Option<String>,
    /// Absent when no hold was placed, not evidence that no limit applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_hold: Option<BudgetHold>,
    /// The router expects this choice to cost extra on top of the plan.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paid_credits: bool,
    /// Context and output limits for the admitted account's sign-in method,
    /// sent with `resolved_limits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<ResolvedLimits>,
    /// Echoed only when this admission request itself carried `cost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<String>,
}

impl AccountForAnswer {
    pub fn new(
        admission: Admission,
        account: Account,
        pin: AccountPin,
        reason: AccountReason,
    ) -> Self {
        Self {
            admission,
            account,
            pin,
            reason,
            service_tier_chosen: None,
            budget_hold: None,
            paid_credits: false,
            limits: None,
            cost: None,
        }
    }

    pub fn with_service_tier_chosen(mut self, tier: crate::service_tier::ServiceTier) -> Self {
        self.service_tier_chosen = Some(tier.as_str().into());
        self
    }

    pub fn with_budget_hold(mut self, hold: BudgetHold) -> Self {
        self.budget_hold = Some(hold);
        self
    }

    pub fn with_paid_credits(mut self) -> Self {
        self.paid_credits = true;
        self
    }

    pub fn with_limits(mut self, limits: ResolvedLimits) -> Self {
        self.limits = Some(limits);
        self
    }

    pub fn with_cost(mut self, cost: crate::cost::Cost) -> Self {
        self.cost = Some(cost.as_str().into());
        self
    }

    /// Check the answer's echo before working under a directly requested restriction.
    pub fn matches_requested_cost(&self, request: &AccountForRequest) -> bool {
        crate::cost::check_echo(request.cost, self.cost.as_deref())
    }
}

/// Validate and decode `route.account_for` params. A bad member is
/// `invalid_request` naming it: `renew` and `reassign` without
/// `expected_pin` name `expected_pin`, and a mode this crate does not name
/// names `mode`.
pub fn parse_account_for_request(params: &Value) -> Result<AccountForRequest, Refusal> {
    parse_account_for_request_serving::<&str>(params, &[])
}

/// Capability-aware admission. Undeclared `warm_credential`, `fork_of`, `head_turn` and
/// `card` members and the `account_first_step` members are refused by name.
/// Without `service_tier`,
/// preserve the legacy parser's treatment of that unknown member: ignore it.
pub fn parse_account_for_request_serving<C: AsRef<str>>(
    params: &Value,
    capabilities: &[C],
) -> Result<AccountForRequest, Refusal> {
    parse_account_for_request_with_consumers(params, capabilities, &[])
}

/// Decode an account request with the router's groups and the caller's route words.
pub fn parse_account_for_request_with_consumers<C: AsRef<str>>(
    params: &Value,
    capabilities: &[C],
    consumer_capabilities: &[&str],
) -> Result<AccountForRequest, Refusal> {
    let members = Members::of(params)?;
    let cost = crate::cost::parse(&members, capabilities)?;
    let mode = members.optional("mode")?;
    let first_step = parse_first_step(&members, capabilities, mode.as_ref())?;
    let other_key = parse_other_key(&members, capabilities)?;
    let fork_of: Option<ForkOf> = members.optional("fork_of")?;
    if let Some(fork_of) = &fork_of {
        if !capabilities
            .iter()
            .any(|cap| cap.as_ref() == crate::capabilities::ACCOUNT_FORK_OF)
        {
            return Err(members.refuse("fork_of", "account_fork_of is not declared"));
        }
        if fork_of.admission_id.is_empty()
            || fork_of.admission_id.chars().count() > ADMISSION_ID_MAX_CHARS
        {
            return Err(members.refuse("fork_of", "fork_of admission_id is invalid"));
        }
        if members
            .optional::<AccountMode>("mode")?
            .is_some_and(|mode| mode != AccountMode::Admit)
        {
            return Err(members.refuse("fork_of", "fork_of is only valid on admit"));
        }
        for field in [
            "requested_account",
            "warm_credential",
            "parent_conversation_key",
            "candidates",
        ] {
            if members.object.get(field).is_some_and(|v| !v.is_null()) {
                return Err(members.refuse("fork_of", format!("fork_of excludes {field}")));
            }
        }
    }
    let warm_credential = members.optional_text("warm_credential", None)?;
    if warm_credential.is_some()
        && !capabilities
            .iter()
            .any(|cap| cap.as_ref() == crate::capabilities::ACCOUNT_WARM_CREDENTIAL)
    {
        return Err(members.refuse("warm_credential", "account_warm_credential is not declared"));
    }
    if warm_credential.is_some()
        && members
            .optional::<AccountMode>("mode")?
            .is_some_and(|mode| mode != AccountMode::Admit)
    {
        return Err(members.refuse("warm_credential", "warm_credential is only valid on admit"));
    }
    let request = AccountForRequest {
        head_turn: parse_head_turn(&members, capabilities)?,
        service_tier: if capabilities
            .iter()
            .any(|cap| cap.as_ref() == crate::capabilities::SERVICE_TIER)
        {
            crate::service_tier::parse_member(members.object.get("service_tier"))?
        } else {
            None
        },
        provider: members.text("provider", None)?,
        model: members.text("model", None)?,
        affinity_model: members.optional_text("affinity_model", None)?,
        conversation_key: members.text("conversation_key", Some(CONVERSATION_KEY_MAX_CHARS))?,
        admission_id: members.text("admission_id", Some(ADMISSION_ID_MAX_CHARS))?,
        mode,
        expected_pin: members.optional("expected_pin")?,
        initial_input_bytes: if first_step.input_tokens.is_none() {
            members.optional("initial_input_bytes")?
        } else {
            None
        },
        initial_input_estimated: members.optional("initial_input_estimated")?,
        candidates: members.optional("candidates")?,
        requested_account: members.optional("requested_account")?,
        warm_credential,
        fork_of,
        hold_wait_max_s: members.optional("hold_wait_max_s")?,
        decision_id: members.optional_text("decision_id", None)?,
        parent_conversation_key: members
            .optional_text("parent_conversation_key", Some(CONVERSATION_KEY_MAX_CHARS))?,
        pool: members.pool()?,
        card: parse_card(&members, capabilities)?,
        choice: parse_choice(&members, consumer_capabilities)?,
        cost,
        other_key,
        request_input_tokens: first_step.input_tokens,
        expected_cache_read_tokens: first_step.cache_read_tokens,
        run_id: first_step.run_id,
    };
    if request.cost.is_some()
        && (request.decision_id.is_some() || request.mode() != AccountMode::Admit)
    {
        return Err(members.refuse(
            "cost",
            "cost is only valid on admission without decision_id",
        ));
    }
    if request.other_key.is_some() && request.mode() != AccountMode::Admit {
        return Err(members.refuse("other_key", "other_key is only valid on admit"));
    }
    match request.mode() {
        AccountMode::Admit => {}
        AccountMode::Renew | AccountMode::Reassign => {
            if request.expected_pin.is_none() {
                return Err(
                    members.refuse("expected_pin", "renew and reassign require expected_pin")
                );
            }
        }
        other => {
            return Err(members.refuse("mode", format!("{other} is not a mode")));
        }
    }
    Ok(request)
}

#[derive(Default)]
struct FirstStep {
    input_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    run_id: Option<String>,
}

fn parse_first_step<C: AsRef<str>>(
    members: &Members<'_>,
    capabilities: &[C],
    mode: Option<&AccountMode>,
) -> Result<FirstStep, Refusal> {
    let fields = [
        "request_input_tokens",
        "expected_cache_read_tokens",
        "run_id",
    ];
    let Some(field) = fields
        .into_iter()
        .find(|field| members.object.contains_key(*field))
    else {
        return Ok(FirstStep::default());
    };
    if !capabilities
        .iter()
        .any(|cap| cap.as_ref() == crate::capabilities::ACCOUNT_FIRST_STEP)
    {
        return Err(members.refuse(field, "account_first_step is not declared"));
    }
    if members
        .object
        .get("other_key")
        .is_some_and(|value| !value.is_null())
    {
        return Err(members.refuse(
            "request_input_tokens",
            "other_key excludes first-step pricing",
        ));
    }
    if mode.is_some_and(|mode| *mode != AccountMode::Admit) {
        return Err(members.refuse(field, "first-step pricing is only valid on admit"));
    }
    if field != "request_input_tokens" {
        return Err(members.refuse(field, "this member requires request_input_tokens"));
    }

    let input_tokens = members.required::<u64>("request_input_tokens")?;
    if input_tokens == 0 {
        return Err(members.refuse(
            "request_input_tokens",
            "request_input_tokens must be positive",
        ));
    }
    let cache_read_tokens = members
        .object
        .contains_key("expected_cache_read_tokens")
        .then(|| members.required::<u64>("expected_cache_read_tokens"))
        .transpose()?;
    if cache_read_tokens.is_some_and(|count| count > input_tokens) {
        return Err(members.refuse(
            "expected_cache_read_tokens",
            "cache read tokens exceed the input",
        ));
    }
    let run_id = members
        .object
        .contains_key("run_id")
        .then(|| members.required::<String>("run_id"))
        .transpose()?;
    if run_id.as_ref().is_some_and(|id| {
        // The budget owner reads the same id on the run's later steps.
        id.is_empty() || id.chars().take(513).count() > 512 || id.chars().any(char::is_control)
    }) {
        return Err(members.refuse(
            "run_id",
            "run_id must have 1 to 512 characters without controls",
        ));
    }
    Ok(FirstStep {
        input_tokens: Some(input_tokens),
        cache_read_tokens,
        run_id,
    })
}

fn parse_other_key<C: AsRef<str>>(
    members: &Members<'_>,
    capabilities: &[C],
) -> Result<Option<OtherKey>, Refusal> {
    let Some(value) = members.object.get("other_key").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let declared = |group: &str| capabilities.iter().any(|cap| cap.as_ref() == group);
    // A router with only the media group looks at the decision and refuses the member for a run.
    let media = declared(crate::capabilities::MEDIA_OTHER_KEY);
    for group in [
        crate::capabilities::ACCOUNT_FOR_OTHER_KEY,
        crate::capabilities::ACCOUNT_FOR_CARD,
    ] {
        if !media && !declared(group) {
            return Err(members.refuse("other_key", format!("other_key requires {group}")));
        }
    }
    let fields = value
        .as_object()
        .ok_or_else(|| members.refuse("other_key", "other_key must be an object"))?;
    let nested = Members {
        object: fields,
        refuse: |field, message| Refusal::invalid_request(format!("other_key.{field}"), message),
    };
    let admission_id = nested.text("admission_id", Some(ADMISSION_ID_MAX_CHARS))?;
    let limited_keys: Vec<String> = nested.required("limited_keys")?;
    let mut seen = std::collections::BTreeSet::new();
    if !(1..=MAX_LIMITED_KEYS).contains(&limited_keys.len())
        || limited_keys
            .iter()
            .any(|id| id.is_empty() || !seen.insert(id))
    {
        return Err(nested.refuse(
            "limited_keys",
            "expected 1 to 64 distinct non-empty credential ids",
        ));
    }
    Ok(Some(OtherKey::new(admission_id, limited_keys)))
}

pub(crate) fn parse_choice(
    members: &Members<'_>,
    consumer_capabilities: &[&str],
) -> Result<Option<crate::errors::SpendingChoice>, Refusal> {
    if members.object.contains_key("choice") {
        if !crate::accepts_spending_unsettled(consumer_capabilities) {
            return Err(members.refuse(
                "choice",
                "the route does not declare the three spending-check words",
            ));
        }
        return members.required("choice").map(Some);
    }
    Ok(None)
}

/// A router that doesn't read `card` must not pass over it: it would file the card that
/// the runner asked it not to file.
pub(crate) fn parse_card<C: AsRef<str>>(
    members: &Members<'_>,
    capabilities: &[C],
) -> Result<Option<AccountCard>, Refusal> {
    let card = members.optional("card")?;
    if card.is_some()
        && !capabilities
            .iter()
            .any(|cap| cap.as_ref() == crate::capabilities::ACCOUNT_FOR_CARD)
    {
        return Err(members.refuse("card", "account_for_card is not declared"));
    }
    Ok(card)
}

pub(crate) fn parse_head_turn<C: AsRef<str>>(
    members: &Members<'_>,
    capabilities: &[C],
) -> Result<bool, Refusal> {
    if members
        .object
        .get("head_turn")
        .is_some_and(|v| !v.is_null())
        && !capabilities
            .iter()
            .any(|cap| cap.as_ref() == crate::capabilities::ACCOUNT_HEAD_TURN)
    {
        return Err(members.refuse("head_turn", "account_head_turn is not declared"));
    }
    Ok(members.optional("head_turn")?.unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn minimal() -> Value {
        json!({
            "provider": "example-subscription",
            "model": "model-c",
            "conversation_key": "conversation-1",
            "admission_id": "admission-1"
        })
    }

    #[test]
    fn defaults_make_the_same_body() {
        let bare = parse_account_for_request(&minimal()).unwrap();
        let mut explicit = minimal();
        explicit["mode"] = json!("admit");
        explicit["initial_input_bytes"] = json!(0);
        explicit["hold_wait_max_s"] = json!(900);
        explicit["affinity_model"] = json!("model-c");
        explicit["decision_id"] = Value::Null;
        let explicit = parse_account_for_request(&explicit).unwrap();
        assert!(bare.same_body(&explicit));
        let mut other = minimal();
        other["conversation_key"] = json!("conversation-2");
        assert!(!bare.same_body(&parse_account_for_request(&other).unwrap()));
    }

    #[test]
    fn renew_needs_expected_pin_and_unknown_modes_are_refused() {
        let mut renew = minimal();
        renew["mode"] = json!("renew");
        let refusal = parse_account_for_request(&renew).unwrap_err();
        assert_eq!(refusal.detail["field"], "expected_pin");
        renew["expected_pin"] = json!({"id": "pin-1", "generation": 1});
        assert!(parse_account_for_request(&renew).is_ok());
        let mut unknown = minimal();
        unknown["mode"] = json!("borrow");
        assert_eq!(
            parse_account_for_request(&unknown).unwrap_err().detail["field"],
            "mode"
        );
    }

    #[test]
    fn bounds_are_refused_by_name() {
        let mut long = minimal();
        long["conversation_key"] = json!("k".repeat(257));
        assert_eq!(
            parse_account_for_request(&long).unwrap_err().detail["field"],
            "conversation_key"
        );
        let mut long = minimal();
        long["admission_id"] = json!("a".repeat(129));
        assert_eq!(
            parse_account_for_request(&long).unwrap_err().detail["field"],
            "admission_id"
        );
        let mut empty = minimal();
        empty["model"] = json!("");
        assert_eq!(
            parse_account_for_request(&empty).unwrap_err().detail["field"],
            "model"
        );
    }

    #[test]
    fn an_unknown_reason_code_decodes() {
        let reason: AccountReason = serde_json::from_value(json!({
            "code": "warm_spare",
            "decision_id": "d",
            "policy_version": "1",
            "quota_fetched_at_ms": null,
            "quota_age_band": "fresh"
        }))
        .unwrap();
        assert_eq!(reason.code, AccountReasonCode::Other("warm_spare".into()));
        assert_eq!(reason.quota_fetched_at_ms, None);
    }

    #[test]
    fn a_hold_names_its_budget_owner_or_is_from_before() {
        let old: BudgetHold =
            serde_json::from_value(json!({"hold_id": "h", "expires_at_ms": 1})).unwrap();
        assert_eq!(
            (old.owner(), old.clone()),
            ("astrocyte", BudgetHold::new("h", 1))
        );
        assert_eq!(
            serde_json::to_value(&old).unwrap(),
            json!({"hold_id": "h", "expires_at_ms": 1})
        );
        let named = old.with_owner("another");
        assert_eq!(named.owner(), "another");
        assert_eq!(
            serde_json::to_value(&named).unwrap(),
            json!({"hold_id": "h", "expires_at_ms": 1, "owner": "another"})
        );
    }

    #[test]
    fn an_owner_that_names_no_module_is_no_old_hold() {
        for owner in [
            json!(null),
            json!(""),
            json!(7),
            json!(".."),
            json!("a/b"),
            json!("a\nb"),
            json!("a".repeat(256)),
        ] {
            let hold = json!({"hold_id": "h", "expires_at_ms": 1, "owner": owner});
            assert!(
                serde_json::from_value::<BudgetHold>(hold).is_err(),
                "{owner}"
            );
        }
    }
}
