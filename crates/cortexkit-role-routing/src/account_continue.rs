//! Opt-in `route.account_for` continuation of a run paused on an account limit.
//! The legacy account request and reply remain unchanged; dispatch this mode
//! only after checking `role.describe.capabilities`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    account::{parse_card, AccountCard, ADMISSION_ID_MAX_CHARS, CONVERSATION_KEY_MAX_CHARS},
    capabilities,
    describe::RoleDescribe,
    errors::{Refusal, RefusalCode, WAITING_FOR, WAITING_FOR_SAVED_RESET},
    limits::ResolvedLimits,
    members::Members,
};

/// `limit_window` of a run paused for sign-in.
pub const SIGNED_OUT: &str = "signed_out";
/// `limit_window` of a run whose pay-per-use key has no credit left.
pub const BILLING_EXHAUSTED: &str = "billing_exhausted";

/// The unavailable public account and the original evidence for it. Field types
/// match `observe::AccountObserveRequest`: public ids and windows are strings,
/// and observation/reset times are unsigned Unix milliseconds. `retry_after_s`
/// is an optional unsigned duration in seconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ExhaustedAccount {
    pub credential_id: String,
    /// The public account id (`served_account_id` in an observation).
    pub account: String,
    /// `five_hour` or `seven_day`, or [`SIGNED_OUT`] or [`BILLING_EXHAUSTED`] with its
    /// declared capability.
    pub limit_window: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_s: Option<u64>,
    pub observed_at_ms: u64,
}

impl ExhaustedAccount {
    pub fn new(
        credential_id: impl Into<String>,
        account: impl Into<String>,
        limit_window: impl Into<String>,
        observed_at_ms: u64,
    ) -> Self {
        Self {
            credential_id: credential_id.into(),
            account: account.into(),
            limit_window: limit_window.into(),
            pool: None,
            resets_at_ms: None,
            retry_after_s: None,
            observed_at_ms,
        }
    }

    pub fn with_pool(mut self, pool: impl Into<String>) -> Self {
        self.pool = Some(pool.into());
        self
    }

    pub fn with_resets_at_ms(mut self, resets_at_ms: u64) -> Self {
        self.resets_at_ms = Some(resets_at_ms);
        self
    }

    pub fn with_retry_after_s(mut self, retry_after_s: u64) -> Self {
        self.retry_after_s = Some(retry_after_s);
        self
    }
}

/// The `mode` of a continue request: a closed set with one value, so any
/// other mode is `invalid_request {field: "mode"}`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContinueMode {
    /// Ask for another account after the run's account was exhausted.
    Continue,
}

/// A fresh `selection_id` asks for a fresh eligibility check. Transport retries
/// keep the id; asking again after a hold uses a new one.
/// Provider, auth method, model and owner scope come only from the previous
/// decision, never from new caller-supplied selection hints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContinueRequest {
    /// The owner's daemon-stamped session scope is a head scope. Send only
    /// with `account_head_turn`; routers trust this only from attested runners.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head_turn: bool,
    pub mode: ContinueMode,
    pub run_id: String,
    pub admission_id: String,
    pub conversation_key: String,
    /// The current select decision, or an account decision from this admission
    /// when the run was admitted without selection or has already continued.
    pub previous_decision_id: String,
    pub exhausted: ExhaustedAccount,
    pub selection_id: String,
    /// `never` when nobody waits at a spending limit. Send only to a router declaring
    /// `account_for_card` and `account_continue_billing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<AccountCard>,
    /// On a repeated selection, echo the first `spending_unsettled` refusal's choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<crate::errors::SpendingChoice>,
}

impl ContinueRequest {
    pub fn new(
        run_id: impl Into<String>,
        admission_id: impl Into<String>,
        conversation_key: impl Into<String>,
        previous_decision_id: impl Into<String>,
        exhausted: ExhaustedAccount,
        selection_id: impl Into<String>,
    ) -> Self {
        Self {
            mode: ContinueMode::Continue,
            head_turn: false,
            run_id: run_id.into(),
            admission_id: admission_id.into(),
            conversation_key: conversation_key.into(),
            previous_decision_id: previous_decision_id.into(),
            exhausted,
            selection_id: selection_id.into(),
            card: None,
            choice: None,
        }
    }

    /// Whether two parsed requests ask the same question. A router checks this
    /// before replaying the answer cached under a runner's `selection_id`;
    /// a changed question is `invalid_request` naming `selection_id` and must
    /// not replace the first answer.
    pub fn same_question(&self, other: &Self) -> bool {
        // A choice or a card word concerns a new grant but cannot change a recorded answer.
        self.head_turn == other.head_turn
            && self.run_id == other.run_id
            && self.admission_id == other.admission_id
            && self.conversation_key == other.conversation_key
            && self.previous_decision_id == other.previous_decision_id
            && self.exhausted == other.exhausted
    }

    /// Set whether the owner's daemon-stamped session scope is a head scope.
    pub fn with_head_turn(mut self, head_turn: bool) -> Self {
        self.head_turn = head_turn;
        self
    }

    /// Say that a spending limit must not file a card for this run.
    pub fn with_card(mut self, card: AccountCard) -> Self {
        self.card = Some(card);
        self
    }

    pub fn with_choice(mut self, choice: crate::errors::SpendingChoice) -> Self {
        self.choice = Some(choice);
        self
    }
}

/// One reservation, linked to the previous decision for pricing and task records.
/// The first `route.report` under the offered decision marks it used; otherwise
/// the router releases it at `valid_until_ms`.
///
/// The offer can name the account the run is already on: a reading taken after
/// the refusal showed the exhausted window at most half used, so the limit was
/// reset early. A runner accepts it like any other offer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContinueOffer {
    pub credential_id: String,
    pub account: String,
    pub decision_id: String,
    pub valid_until_ms: u64,
    /// Context and output limits for the offered account's sign-in method,
    /// sent with `resolved_limits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Box<ResolvedLimits>>,
    /// The router expects this choice to cost extra on top of the plan.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paid_credits: bool,
}

impl ContinueOffer {
    pub fn new(
        credential_id: impl Into<String>,
        account: impl Into<String>,
        decision_id: impl Into<String>,
        valid_until_ms: u64,
    ) -> Self {
        Self {
            credential_id: credential_id.into(),
            account: account.into(),
            decision_id: decision_id.into(),
            valid_until_ms,
            limits: None,
            paid_credits: false,
        }
    }

    pub fn with_limits(mut self, limits: ResolvedLimits) -> Self {
        self.limits = Some(Box::new(limits));
        self
    }

    pub fn with_paid_credits(mut self) -> Self {
        self.paid_credits = true;
        self
    }
}

/// No compatible account right now. An absent wake time is unknown, not now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContinueHold {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    pub routing_code: String,
    pub detail: Value,
    /// Display information for a quota or reserve hold, not a wake time.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::pool_reset::deserialize_optional"
    )]
    pub pool_reset: Option<crate::pool_reset::PoolReset>,
}

impl ContinueHold {
    pub fn new(routing_code: impl Into<String>, detail: Value) -> Self {
        Self {
            until_ms: None,
            routing_code: routing_code.into(),
            detail,
            pool_reset: None,
        }
    }

    pub fn with_pool_reset(mut self, pool_reset: crate::pool_reset::PoolReset) -> Self {
        self.pool_reset = Some(pool_reset);
        self
    }

    pub fn with_until_ms(mut self, until_ms: u64) -> Self {
        self.until_ms = Some(until_ms);
        self
    }

    /// Hold a continuation for a few seconds while a saved reset of a usage
    /// limit is being used. The runner keeps the run and asks again at
    /// `until_ms` with a new `selection_id`. `until_ms` is at least one second
    /// ahead.
    pub fn saved_reset(until_ms: u64) -> Self {
        Self::new(
            RefusalCode::AccountPoolExhausted.as_str(),
            serde_json::json!({ (WAITING_FOR): WAITING_FOR_SAVED_RESET }),
        )
        .with_until_ms(until_ms)
    }

    /// What an `account_pool_exhausted` hold waits for, if it says so: usually
    /// [`WAITING_FOR_SAVED_RESET`]. Use it only to tell a person why the run
    /// waits; the runner treats the hold as any other whatever this returns. An
    /// unknown value is returned as it came, and a member that is not a string
    /// reads as absent.
    pub fn waiting_for(&self) -> Option<&str> {
        (self.routing_code == RefusalCode::AccountPoolExhausted.as_str())
            .then(|| self.detail.get(WAITING_FOR).and_then(Value::as_str))
            .flatten()
    }

    /// Hold a continuation at a user-set budget limit rather than account quota.
    pub fn spend_limit(
        detail: &cortexkit_role_budget::SpendLimitReached,
    ) -> serde_json::Result<Self> {
        Ok(Self::new(
            crate::errors::SPEND_LIMIT_REACHED,
            serde_json::to_value(detail)?,
        )
        .with_until_ms(detail.limit.resets_at_ms))
    }
}

/// A terminal refusal to switch for this pause, not a transport failure. A
/// later pause of the same run may ask again with a new selection id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ContinueRefusal {
    pub routing_code: String,
    pub detail: Value,
}

impl ContinueRefusal {
    pub fn new(routing_code: impl Into<String>, detail: Value) -> Self {
        Self {
            routing_code: routing_code.into(),
            detail,
        }
    }
}

/// Exactly one continuation outcome, tagged on the wire by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContinueAnswer {
    Offer(ContinueOffer),
    Hold(ContinueHold),
    Refuse(ContinueRefusal),
}

impl ContinueAnswer {
    /// Only a hold with a known wake time is timed. Never substitute zero or
    /// the current time for an unknown reset.
    pub fn wait_until_ms(&self) -> Option<u64> {
        match self {
            Self::Hold(hold) => hold.until_ms,
            _ => None,
        }
    }
}

/// Decode the opt-in request. A non-declaring router refuses `mode` exactly
/// as the legacy parser refuses an unknown mode. Authorization and binding to
/// the runner's durable pause and currently used decision are the router's checks.
/// `warm_credential` and `fork_of` belong only to admission mode.
/// Other unread members are the router's own refusal check under contract §2,
/// as with the legacy parsers.
pub fn parse_continue_request(
    params: &Value,
    describe: &RoleDescribe,
) -> Result<ContinueRequest, Refusal> {
    parse_continue_request_with_consumers(params, describe, &[])
}

/// Decode a continuation with the router's groups and the caller's route words.
pub fn parse_continue_request_with_consumers(
    params: &Value,
    describe: &RoleDescribe,
    consumer_capabilities: &[&str],
) -> Result<ContinueRequest, Refusal> {
    let members = Members::of(params)?;
    for field in ["cost", "other_key"] {
        if members.object.get(field).is_some_and(|v| !v.is_null()) {
            return Err(members.refuse(field, format!("{field} is only valid on admit")));
        }
    }
    if members.object.get("fork_of").is_some_and(|v| !v.is_null()) {
        return Err(members.refuse("fork_of", "fork_of is only valid on admit"));
    }
    if !describe.serves(capabilities::ACCOUNT_CONTINUE) {
        return Err(members.refuse("mode", "continue is not a declared mode"));
    }
    if members
        .object
        .get("warm_credential")
        .is_some_and(|v| !v.is_null())
    {
        return Err(members.refuse("warm_credential", "warm_credential is only valid on admit"));
    }
    let mode: ContinueMode = members.required("mode")?;
    let exhausted_value: Value = members.required("exhausted")?;
    let exhausted = parse_exhausted(&exhausted_value, describe).map_err(|mut refusal| {
        if let Some(field) = refusal.detail.get_mut("field") {
            *field = Value::String(format!("exhausted.{}", field.as_str().unwrap_or("params")));
        }
        refusal
    })?;
    let card = parse_card(&members, &describe.capabilities)?;
    if card.is_some() && !describe.serves(capabilities::ACCOUNT_CONTINUE_BILLING) {
        return Err(members.refuse("card", "account_continue_billing is not declared"));
    }
    Ok(ContinueRequest {
        card,
        head_turn: crate::account::parse_head_turn(&members, &describe.capabilities)?,
        mode,
        run_id: members.text("run_id", None)?,
        admission_id: members.text("admission_id", Some(ADMISSION_ID_MAX_CHARS))?,
        conversation_key: members.text("conversation_key", Some(CONVERSATION_KEY_MAX_CHARS))?,
        previous_decision_id: members.text("previous_decision_id", None)?,
        exhausted,
        selection_id: members.text("selection_id", Some(ADMISSION_ID_MAX_CHARS))?,
        choice: crate::account::parse_choice(&members, consumer_capabilities)?,
    })
}

fn parse_exhausted(value: &Value, describe: &RoleDescribe) -> Result<ExhaustedAccount, Refusal> {
    let members = Members::of(value)?;
    let limit_window = members.text("limit_window", None)?;
    let timeless = match limit_window.as_str() {
        "five_hour" | "seven_day" => false,
        SIGNED_OUT if describe.serves(capabilities::ACCOUNT_CONTINUE_SIGNED_OUT) => true,
        BILLING_EXHAUSTED if describe.serves(capabilities::ACCOUNT_CONTINUE_BILLING) => true,
        _ => return Err(members.refuse("limit_window", "expected a declared continuation window")),
    };
    if timeless {
        for field in ["resets_at_ms", "retry_after_s", "pool"] {
            if members.object.contains_key(field) {
                return Err(members.refuse(field, format!("must be absent for {limit_window}")));
            }
        }
    }
    Ok(ExhaustedAccount {
        credential_id: members.text("credential_id", None)?,
        account: members.text("account", None)?,
        limit_window,
        pool: members.pool()?,
        resets_at_ms: members.optional("resets_at_ms")?,
        retry_after_s: members.optional("retry_after_s")?,
        observed_at_ms: members.required("observed_at_ms")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exhausted_credit_is_not_a_continuation_quota_window() {
        let refusal = parse_exhausted(
            &json!({
                "credential_id": "credential-copper",
                "account": "account-copper",
                "limit_window": "credit",
                "observed_at_ms": 100
            }),
            &RoleDescribe::new(vec![], false),
        )
        .unwrap_err();
        assert_eq!(refusal.code, RefusalCode::InvalidRequest);
        assert_eq!(refusal.detail["field"], "limit_window");
    }

    #[test]
    fn exhausted_quota_windows_keep_optional_reset_evidence() {
        for window in ["five_hour", "seven_day"] {
            let exhausted = parse_exhausted(
                &json!({
                    "credential_id": "credential-copper",
                    "account": "account-copper",
                    "limit_window": window,
                    "observed_at_ms": 100
                }),
                &RoleDescribe::new(vec![], false),
            )
            .unwrap();
            assert_eq!(exhausted.limit_window, window);
            assert_eq!(exhausted.resets_at_ms, None);
            assert_eq!(exhausted.retry_after_s, None);
        }
    }
}
