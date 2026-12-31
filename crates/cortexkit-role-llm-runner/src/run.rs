//! Run results, status polling and cancellation.
//!
//! Every run reaches exactly one terminal state, and a crash never gives it a
//! second one. `interrupted` (the runner stopped or crashed under the run)
//! is distinct from `cancelled` (a caller asked it to stop).

use serde::{Deserialize, Serialize};

pub use crate::finish::Finish;
pub use crate::structured_output::{SkippedSibling, StructuredOutputResult};
pub use crate::usage::{ModelUsage, RunUsage, StepUsage};

/// Run state names. A state not listed here decodes as [`RunState::Other`],
/// keeping its name, and a consumer treats it as unclassified.
pub mod states {
    /// The run is running.
    pub const ACTIVE: &str = "active";
    /// The run is paused; retrying the send that started it resumes it.
    pub const PAUSED: &str = "paused";
    /// The run ended normally.
    pub const COMPLETED: &str = "completed";
    /// The run ended at its step limit.
    pub const MAX_STEPS: &str = "max_steps";
    /// The session's input-token cap was reached, or usage was unreported.
    pub const BUDGET_EXHAUSTED: &str = "budget_exhausted";
    /// The session's context reached its ceiling at a step boundary, so the
    /// runner sent no further request. Carried with `context_ceiling`
    /// detail; never `error`, because no model or provider failed.
    pub const CONTEXT_CEILING: &str = "context_ceiling";
    /// A caller cancelled the run.
    pub const CANCELLED: &str = "cancelled";
    /// The run ended with an error, carried in `error`.
    pub const ERROR: &str = "error";
    /// The runner stopped or crashed under the run.
    pub const INTERRUPTED: &str = "interrupted";
}

/// A run state, classified. Non-exhaustive: a state the role adds later
/// must not break a consumer's `match`, which keeps a catch-all arm. A state
/// a runner names that this crate does not know decodes as
/// [`RunState::Other`], keeping its name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunState {
    Active,
    Paused,
    Completed,
    MaxSteps,
    /// The session's input-token cap was reached, or usage was unreported.
    BudgetExhausted,
    /// The session's context reached its ceiling at a step boundary.
    ContextCeiling,
    Cancelled,
    Error,
    Interrupted,
    Other(String),
}

impl RunState {
    pub fn parse(state: &str) -> Self {
        match state {
            states::ACTIVE => Self::Active,
            states::PAUSED => Self::Paused,
            states::COMPLETED => Self::Completed,
            states::MAX_STEPS => Self::MaxSteps,
            states::BUDGET_EXHAUSTED => Self::BudgetExhausted,
            states::CONTEXT_CEILING => Self::ContextCeiling,
            states::CANCELLED => Self::Cancelled,
            states::ERROR => Self::Error,
            states::INTERRUPTED => Self::Interrupted,
            other => Self::Other(other.to_owned()),
        }
    }

    /// The state's name as the wire spells it: `parse(state.as_str())`
    /// gives back the same state.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Active => states::ACTIVE,
            Self::Paused => states::PAUSED,
            Self::Completed => states::COMPLETED,
            Self::MaxSteps => states::MAX_STEPS,
            Self::BudgetExhausted => states::BUDGET_EXHAUSTED,
            Self::ContextCeiling => states::CONTEXT_CEILING,
            Self::Cancelled => states::CANCELLED,
            Self::Error => states::ERROR,
            Self::Interrupted => states::INTERRUPTED,
            Self::Other(state) => state,
        }
    }

    pub fn is_budget_exhausted(&self) -> bool {
        matches!(self, Self::BudgetExhausted)
    }

    pub fn is_context_ceiling(&self) -> bool {
        matches!(self, Self::ContextCeiling)
    }

    /// Whether the state is terminal. A state this crate does not know
    /// ([`RunState::Other`]) is not terminal.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed
                | Self::MaxSteps
                | Self::BudgetExhausted
                | Self::ContextCeiling
                | Self::Cancelled
                | Self::Error
                | Self::Interrupted
        )
    }
}

/// Causes of a `budget_exhausted` terminal state, decoded as open strings.
pub mod budget_exhausted_causes {
    pub const LIMIT_REACHED: &str = "limit_reached";
    pub const USAGE_UNREPORTED: &str = "usage_unreported";
}

/// Detail carried by both `run.result` and `run.status` on budget exhaustion.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct BudgetExhaustedDetail {
    pub limit: u64,
    /// Measured input + cache-read + cache-write tokens across the session.
    /// With `usage_unreported`, excludes the unreported step entirely.
    pub spent: u64,
    pub cause: String,
}

impl BudgetExhaustedDetail {
    pub fn new(limit: u64, spent: u64, cause: impl Into<String>) -> Self {
        Self {
            limit,
            spent,
            cause: cause.into(),
        }
    }
}

/// The `run.result` request. Strict on unknown fields: a misspelled
/// `run_id` is refused rather than silently ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunResultRequest {
    pub run_id: String,
}

impl RunResultRequest {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
        }
    }
}

/// The `run.result` answer. Decoded leniently.
///
/// Non-exhaustive so later optional members are additive: use
/// [`RunResult::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunResult {
    pub run_id: String,
    /// Reader-facing ending, only on a terminal error. Absent means no information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaits: Option<crate::awaits::RunAwaits>,
    /// The run's state, one of [`states`]; any other value decodes as a
    /// plain string.
    pub state: String,
    /// Normalized finish of the last model step, on a declaring runner.
    /// Absent means no reason was reported or no model step ran, never stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<Finish>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<BudgetExhaustedDetail>,
    /// Why the run paused or ended. Older readers use this instead of `awaits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// While paused for `spend_limit`, the limit and the id of any approval
    /// card still waiting for the person to decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit: Option<cortexkit_role_budget::SpendLimitReached>,
    /// Why the run waits, paused or ended, in the shared form of
    /// `cortexkit-causes`. Only without `error`: an error has them in its own
    /// `detail`. Kept as sent, so that a list nobody can read never costs the
    /// answer. [`RunResult::causes`] looks in the right place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<serde_json::Value>,
    /// The error of a run that ended `error`, with optional measured details.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RunError>,
    /// The final assistant message of a run that ended `completed`: always
    /// present on a completed run, with `text: ""` when the message has no
    /// text parts. Absent on a run that has not ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_message: Option<FinalMessage>,
    /// On an ended run admitted with `structured_output`: what it produced
    /// and whether that validated. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<StructuredOutputResult>,
    /// On a run that ended `context_ceiling`: the window, the request's size
    /// and the cause. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_ceiling: Option<crate::errors::ContextCeilingDetail>,
    /// The run's token usage (§6.4). A runner that declares `run_usage`
    /// always includes it once the run has ended. Absent means the runner
    /// does not report usage, never zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RunUsage>,
    /// Trailing directives parsed from the final text. Present only on a
    /// completed run whose send asked for them in `directives` (§9.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directives: Option<Vec<crate::directives::Directive>>,
}

impl RunResult {
    pub fn with_awaits(mut self, awaits: crate::awaits::RunAwaits) -> Self {
        self.awaits = Some(awaits);
        self
    }

    /// On a declaring runner every error ending carries the shared mapping;
    /// other states carry none. A false answer means malformed, not a refusal.
    pub fn awaits_consistent(&self) -> bool {
        crate::awaits::ending_consistent(&self.state, self.error.as_ref(), self.awaits.as_ref())
    }

    pub fn new(run_id: impl Into<String>, state: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            awaits: None,
            state: state.into(),
            finish: None,
            detail: None,
            reason: None,
            spend_limit: None,
            causes: None,
            error: None,
            final_message: None,
            structured_output: None,
            context_ceiling: None,
            usage: None,
            directives: None,
        }
    }

    /// The run's `causes` as sent: from the error's `detail` on a run with an
    /// error, else from beside `state`.
    pub fn causes(&self) -> Option<&serde_json::Value> {
        match &self.error {
            Some(error) => error.detail.as_ref()?.get("causes"),
            None => self.causes.as_ref(),
        }
    }

    pub fn with_causes(mut self, causes: serde_json::Value) -> Self {
        self.causes = Some(causes);
        self
    }

    pub fn with_finish(mut self, finish: Finish) -> Self {
        self.finish = Some(finish);
        self
    }

    pub fn with_context_ceiling(mut self, detail: crate::errors::ContextCeilingDetail) -> Self {
        self.context_ceiling = Some(detail);
        self
    }

    pub fn with_directives(mut self, directives: Vec<crate::directives::Directive>) -> Self {
        self.directives = Some(directives);
        self
    }

    pub fn with_usage(mut self, usage: RunUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    pub fn with_structured_output(mut self, structured_output: StructuredOutputResult) -> Self {
        self.structured_output = Some(structured_output);
        self
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn with_spend_limit(mut self, detail: cortexkit_role_budget::SpendLimitReached) -> Self {
        self.spend_limit = Some(detail);
        self
    }

    pub fn with_detail(mut self, detail: BudgetExhaustedDetail) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn with_error(mut self, error: RunError) -> Self {
        self.error = Some(error);
        self
    }

    pub fn with_final_message(mut self, final_message: FinalMessage) -> Self {
        self.final_message = Some(final_message);
        self
    }

    pub fn run_state(&self) -> RunState {
        RunState::parse(&self.state)
    }

    /// Whether `final_message` agrees with the state: present on a
    /// `completed` run (a final message with no text parts still answers,
    /// with `text: ""`), and absent on a run that has not ended (`active`,
    /// `paused`). So an absent `final_message` means only that the run has
    /// not ended, and a consumer can tell "completed with no text" from "no
    /// final message yet". Other terminal states and unknown states are not
    /// constrained. A consumer treats an inconsistent answer as malformed;
    /// it is not a refusal.
    pub fn final_message_consistent(&self) -> bool {
        match self.run_state() {
            RunState::Completed => self.final_message.is_some(),
            RunState::Active | RunState::Paused => self.final_message.is_none(),
            _ => true,
        }
    }
}

/// Durable reasons recorded when sealing an interrupted run (§6.5).
pub mod interrupt_reasons {
    /// The owner stopped a session's turn while its host's liveness was unknown.
    /// The runner sent nothing to that host (CONTRACT §14.4).
    pub const HOST_UNKNOWN: &str = "host_unknown";
    /// The runner sealed the run at a planned stop with a dispatched call
    /// that still had no recorded result.
    pub const RUNNER_SHUTDOWN: &str = "runner_shutdown";
    /// Restarts cut the same step for the third time.
    pub const RESTART_LOOP: &str = "restart_loop";
    /// After process death the runner sealed a run with a possibly dispatched
    /// call that still had no recorded result.
    pub const RUNNER_CRASH: &str = "runner_crash";
    /// The harness host the runner drives exited while the runner itself
    /// stayed up, so the run could not continue.
    pub const HOST_EXITED: &str = "host_exited";
    /// The host aborted the turn while its process kept running.
    pub const HOST_INTERRUPTED: &str = "host_interrupted";
}

/// What a final message's text parts are joined with: nothing. Text parts
/// are concatenated exactly as emitted, so when a provider splits a JSON
/// value across parts, the joined text is that JSON value, byte for byte;
/// any separator would land inside one of its strings.
pub const TEXT_SEPARATOR: &str = "";

/// A final message's `text`: its text parts, in order, joined with
/// [`TEXT_SEPARATOR`]. No parts give `""`.
pub fn join_text_parts<I, S>(parts: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parts
        .into_iter()
        .map(|part| part.as_ref().to_owned())
        .collect::<Vec<_>>()
        .join(TEXT_SEPARATOR)
}

/// A completed run's final assistant message, with its final values.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct FinalMessage {
    pub ordinal: u64,
    pub mid: String,
    /// The message's text parts concatenated in order, with nothing
    /// inserted between them ([`join_text_parts`]). Reasoning parts are
    /// excluded. `""` when the message has no text parts (reasoning only,
    /// or a provider's safety halt).
    pub text: String,
}

/// A run error. Codes and classes are open strings; unknown values are kept.
/// Missing optional members mean not measured, never zero or an empty string.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunError {
    pub class: String,
    pub message: String,
    /// The role code consumers branch on, not the provider's finer diagnostic.
    pub provider_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Diagnostics only: never replaces `provider_code` or decides retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_detail_code: Option<String>,
    /// Routing's refusal code verbatim, diagnostic only; never decides retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_code: Option<String>,
    /// An open string describing why the run ended, when known. Readers keep
    /// unknown values and may omit them from display. See [`crate::errors::causes`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Refusal detail whose shape depends on `provider_code`: the broken limit
    /// for `media_limit_exceeded`, routing's detail for the account-selection
    /// refusals, and so on. Kept as raw JSON so a detail this crate has no type
    /// for never fails the decode of the error; read the media form with
    /// [`RunError::media_limit_detail`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
    /// Which usage limit stopped the run, when the runner knows it: an open
    /// string, today `five_hour`, `seven_day`, `monthly` or `credit` (a
    /// spending or credit wall). Absent means the window is unknown, never
    /// "no limit". Apps use it to name the limit; `resets_at_ms` gives the
    /// time left. See [`limit_windows`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_window: Option<String>,
    /// Routing's display snapshot, independent of this account's timing.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::pool_reset::deserialize_optional"
    )]
    pub pool_reset: Option<crate::pool_reset::PoolReset>,
    /// No model request of this run left the computer. `false` means not
    /// stated: the runner may not know, or be older than the member.
    #[serde(
        default,
        deserialize_with = "crate::run::read_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub nothing_ran: bool,
}

/// Anything but `true` counts as not stated, so a wrong value never costs the
/// rest of the error.
pub(crate) fn read_true<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)? == serde_json::Value::Bool(true))
}

/// Known `limit_window` values. The member is an open string: a reader keeps
/// an unknown value and words it as a plain usage limit.
pub mod limit_windows {
    /// A rolling five-hour usage window.
    pub const FIVE_HOUR: &str = "five_hour";
    /// A rolling seven-day (weekly) usage window.
    pub const SEVEN_DAY: &str = "seven_day";
    /// A monthly usage window.
    pub const MONTHLY: &str = "monthly";
    /// A spending or credit wall that clears when credits renew or are topped
    /// up, not on a fixed window.
    pub const CREDIT: &str = "credit";
}

impl RunError {
    pub fn new(
        class: impl Into<String>,
        message: impl Into<String>,
        provider_code: impl Into<String>,
    ) -> Self {
        Self {
            class: class.into(),
            message: message.into(),
            provider_code: provider_code.into(),
            status: None,
            retry_after_secs: None,
            resets_at_ms: None,
            account_ref: None,
            provider: None,
            reason: None,
            provider_detail_code: None,
            routing_code: None,
            cause: None,
            detail: None,
            limit_window: None,
            pool_reset: None,
            nothing_ran: false,
        }
    }

    /// State that no model request of this run left the computer.
    pub fn with_nothing_ran(mut self) -> Self {
        self.nothing_ran = true;
        self
    }

    pub fn with_pool_reset(mut self, pool_reset: crate::pool_reset::PoolReset) -> Self {
        self.pool_reset = Some(pool_reset);
        self
    }
    pub fn with_limit_window(mut self, window: impl Into<String>) -> Self {
        self.limit_window = Some(window.into());
        self
    }
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }
    pub fn with_retry_after_secs(mut self, seconds: f64) -> Self {
        self.retry_after_secs = Some(seconds);
        self
    }
    pub fn with_resets_at_ms(mut self, ms: u64) -> Self {
        self.resets_at_ms = Some(ms);
        self
    }
    pub fn with_account_ref(mut self, value: impl Into<String>) -> Self {
        self.account_ref = Some(value.into());
        self
    }
    pub fn with_provider(mut self, value: impl Into<String>) -> Self {
        self.provider = Some(value.into());
        self
    }
    pub fn with_reason(mut self, value: impl Into<String>) -> Self {
        self.reason = Some(value.into());
        self
    }
    pub fn with_provider_detail_code(mut self, value: impl Into<String>) -> Self {
        self.provider_detail_code = Some(value.into());
        self
    }
    pub fn with_routing_code(mut self, value: impl Into<String>) -> Self {
        self.routing_code = Some(value.into());
        self
    }
    pub fn with_cause(mut self, value: impl Into<String>) -> Self {
        self.cause = Some(value.into());
        self
    }

    pub fn with_media_limit(mut self, limit: crate::errors::MediaLimit) -> Self {
        let detail = crate::errors::MediaLimitExceededDetail::new(limit);
        self.detail =
            Some(serde_json::to_value(detail).expect("media limit detail serializes to JSON"));
        self
    }

    /// The broken limit of a `media_limit_exceeded` error, when its `detail`
    /// names one this crate knows. `None` for any other code, an absent
    /// detail, or a detail of another shape.
    pub fn media_limit_detail(&self) -> Option<crate::errors::MediaLimitExceededDetail> {
        if self.provider_code != crate::errors::provider_codes::MEDIA_LIMIT_EXCEEDED {
            return None;
        }
        serde_json::from_value(self.detail.clone()?).ok()
    }
}

/// The strict `run.status` request. The session-level form `{}` is optional
/// for runners: declaring `run_status` only promises the run-id form.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RunStatusRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}
impl RunStatusRequest {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = Some(run_id.into());
        self
    }
}

/// The `reason` of an `active` run waiting at its session's context ceiling
/// for a compaction view, with `deadline_ms` beside it on `run.status`. The
/// run is waiting, not stalled; the wait ends in progress (a view arrived)
/// or in the terminal `context_ceiling` state.
pub const RUN_REASON_CONTEXT_CEILING_WAIT: &str = "context_ceiling_wait";

/// The `reason` of an `active` run whose step waits on a rewrite ride
/// under `cortexkit-role-compaction` A9/W5.3 whose answer has been pending for at least
/// [`COMPACTION_WAIT_REPORT_AFTER_MS`], with `deadline_ms` beside it on
/// `run.status`: the absolute time the ride's deadline ends. The wait ends
/// when the ride resolves (an answer, a refusal or the missed deadline), and
/// the reason and deadline go with it.
pub const RUN_REASON_COMPACTION_WAIT: &str = "compaction_wait";

/// The `send_awaits` reason for a pending send held until the runner restarts
/// and starts the send's run.
pub const RUN_REASON_RUNNER_RESTART: &str = "runner_restart";

/// The `send_awaits` reason for a pending send whose run is due but can't get
/// its credential yet, because the credential vault is reloading (§9).
pub const RUN_REASON_CREDENTIAL_VAULT_UNAVAILABLE: &str = "credential_vault_unavailable";

/// How long a rewrite ride's answer is pending before the runner reports the
/// wait as `compaction_wait`, in milliseconds. A ride answered sooner is
/// never reported, so a quick `nothing` never shows.
pub const COMPACTION_WAIT_REPORT_AFTER_MS: u64 = 1_000;

/// Known reasons a run names on `run.status`, `session.head` and stream
/// events: why a paused run is paused, or why an active run is waiting.
/// Also used by `send_awaits` to explain why a pending send is held.
/// Other reasons survive decoding unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum RunReason {
    AuthRequired,
    Restart,
    /// A paused run that no account it may use can serve now. The runner resumes
    /// it by itself, with whichever of them routing gives it first.
    AccountLimit,
    /// A spending limit the person set stopped the run before the next step.
    SpendLimit,
    /// A spending limit may apply but cannot be checked right now.
    SpendCheck,
    /// Earlier spending is not yet available to the budget owner.
    SpendingUnsettled,
    /// Routing capacity is occupied; the runner resumes this same run at the
    /// router's expected free-slot time without moving its held account.
    ConcurrencyFull,
    /// A tool provider holds a dispatched call and answers later.
    ToolHeld,
    /// The runner's or host's retry of a failed model request.
    ProviderRetry,
    /// All accounts are limited; wait for any to come free, then choose again.
    AccountFree,
    /// A provider 429 without a confirmed account limit.
    RateLimited,
    /// A provider capacity backoff (503 or 529), not an account limit.
    ServerBusy,
    /// Waiting for a first quota reading before choosing an account.
    QuotaReading,
    /// Routing told the caller to hold.
    RoutingHold,
    /// An `active` run held at the context ceiling until `deadline_ms`.
    ContextCeilingWait,
    /// An `active` run whose step waits on a rewrite ride until
    /// `deadline_ms`.
    CompactionWait,
    /// A pending send held during a runner restart, before its run starts.
    RunnerRestart,
    /// A pending send whose run can't get its credential yet, because the
    /// credential vault is reloading. Ends at `deadline_ms`.
    CredentialVaultUnavailable,
    /// Waiting for the session owner to wake the session.
    AgentAsleep,
    Unknown(String),
}
impl From<String> for RunReason {
    fn from(value: String) -> Self {
        match value.as_str() {
            "auth_required" => Self::AuthRequired,
            "restart" => Self::Restart,
            "account_limit" => Self::AccountLimit,
            crate::live::run_reasons::SPEND_LIMIT => Self::SpendLimit,
            crate::live::run_reasons::SPEND_CHECK => Self::SpendCheck,
            crate::live::run_reasons::SPENDING_UNSETTLED => Self::SpendingUnsettled,
            "concurrency_full" => Self::ConcurrencyFull,
            "tool_held" => Self::ToolHeld,
            "provider_retry" => Self::ProviderRetry,
            "account_free" => Self::AccountFree,
            "rate_limited" => Self::RateLimited,
            "server_busy" => Self::ServerBusy,
            "quota_reading" => Self::QuotaReading,
            "routing_hold" => Self::RoutingHold,
            RUN_REASON_CONTEXT_CEILING_WAIT => Self::ContextCeilingWait,
            RUN_REASON_COMPACTION_WAIT => Self::CompactionWait,
            RUN_REASON_RUNNER_RESTART => Self::RunnerRestart,
            RUN_REASON_CREDENTIAL_VAULT_UNAVAILABLE => Self::CredentialVaultUnavailable,
            crate::awaits::reasons::AGENT_ASLEEP => Self::AgentAsleep,
            _ => Self::Unknown(value),
        }
    }
}
impl From<RunReason> for String {
    fn from(value: RunReason) -> Self {
        match value {
            RunReason::AuthRequired => "auth_required".into(),
            RunReason::Restart => "restart".into(),
            RunReason::AccountLimit => "account_limit".into(),
            RunReason::SpendLimit => crate::live::run_reasons::SPEND_LIMIT.into(),
            RunReason::SpendCheck => crate::live::run_reasons::SPEND_CHECK.into(),
            RunReason::SpendingUnsettled => crate::live::run_reasons::SPENDING_UNSETTLED.into(),
            RunReason::ConcurrencyFull => "concurrency_full".into(),
            RunReason::ToolHeld => "tool_held".into(),
            RunReason::ProviderRetry => "provider_retry".into(),
            RunReason::AccountFree => "account_free".into(),
            RunReason::RateLimited => "rate_limited".into(),
            RunReason::ServerBusy => "server_busy".into(),
            RunReason::QuotaReading => "quota_reading".into(),
            RunReason::RoutingHold => "routing_hold".into(),
            RunReason::ContextCeilingWait => RUN_REASON_CONTEXT_CEILING_WAIT.into(),
            RunReason::CompactionWait => RUN_REASON_COMPACTION_WAIT.into(),
            RunReason::RunnerRestart => RUN_REASON_RUNNER_RESTART.into(),
            RunReason::CredentialVaultUnavailable => RUN_REASON_CREDENTIAL_VAULT_UNAVAILABLE.into(),
            RunReason::AgentAsleep => crate::awaits::reasons::AGENT_ASLEEP.into(),
            RunReason::Unknown(s) => s,
        }
    }
}

/// A tool-provider call whose final answer will arrive through `late_results`.
/// The provider's reason is open and display-only; it is not a run state.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeldCall {
    pub call_key: String,
    pub tool: String,
    pub provider: String,
    pub reason: String,
    /// When the runner received the held reply, in Unix epoch milliseconds.
    pub held_at_ms: u64,
}

impl HeldCall {
    pub fn new(
        call_key: impl Into<String>,
        tool: impl Into<String>,
        provider: impl Into<String>,
        reason: impl Into<String>,
        held_at_ms: u64,
    ) -> Self {
        Self {
            call_key: call_key.into(),
            tool: tool.into(),
            provider: provider.into(),
            reason: reason.into(),
            held_at_ms,
        }
    }

    pub fn call_key(&self) -> &str {
        &self.call_key
    }
    pub fn tool(&self) -> &str {
        &self.tool
    }
    pub fn provider(&self) -> &str {
        &self.provider
    }
    pub fn reason(&self) -> &str {
        &self.reason
    }
    pub fn held_at_ms(&self) -> u64 {
        self.held_at_ms
    }
}

/// A model-step phase in `run.status`. Later values keep their wire spelling.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum RunStatusStepPhase {
    /// The model request was sent, but no provider record has arrived.
    AwaitingResponse,
    /// Provider records are arriving.
    Streaming,
    /// The step's tool calls are being run.
    RunningTools,
    /// Between steps, in a wait described by the run's reason and deadline.
    Waiting,
    /// A phase this version does not classify.
    Unknown(String),
}

impl RunStatusStepPhase {
    pub fn parse(value: &str) -> Self {
        Self::from(value.to_owned())
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::AwaitingResponse => "awaiting_response",
            Self::Streaming => "streaming",
            Self::RunningTools => "running_tools",
            Self::Waiting => "waiting",
            Self::Unknown(value) => value,
        }
    }
}

impl From<String> for RunStatusStepPhase {
    fn from(value: String) -> Self {
        match value.as_str() {
            "awaiting_response" => Self::AwaitingResponse,
            "streaming" => Self::Streaming,
            "running_tools" => Self::RunningTools,
            "waiting" => Self::Waiting,
            _ => Self::Unknown(value),
        }
    }
}

impl From<RunStatusStepPhase> for String {
    fn from(value: RunStatusStepPhase) -> Self {
        match value {
            RunStatusStepPhase::Unknown(value) => value,
            known => known.as_str().to_owned(),
        }
    }
}

/// An active run's current model step on a runner declaring `step_liveness`.
/// Times are in Unix-epoch milliseconds. Unknown members are ignored (§6.7).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunStatusStep {
    pub phase: RunStatusStepPhase,
    /// The last provider record, including keepalives. Absent before the first record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_at_ms: Option<u64>,
    /// When the attempt fails if no record arrives. Present while awaiting or streaming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_deadline_ms: Option<u64>,
    /// When the attempt fails if no content arrives. Present while awaiting or streaming.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_deadline_ms: Option<u64>,
}

impl RunStatusStep {
    pub fn new(phase: RunStatusStepPhase) -> Self {
        Self {
            phase,
            last_event_at_ms: None,
            idle_deadline_ms: None,
            content_deadline_ms: None,
        }
    }

    pub fn with_last_event_at_ms(mut self, at_ms: u64) -> Self {
        self.last_event_at_ms = Some(at_ms);
        self
    }

    pub fn with_idle_deadline_ms(mut self, deadline_ms: u64) -> Self {
        self.idle_deadline_ms = Some(deadline_ms);
        self
    }

    pub fn with_content_deadline_ms(mut self, deadline_ms: u64) -> Self {
        self.content_deadline_ms = Some(deadline_ms);
        self
    }
}

/// The lenient run-id `run.status` answer. Session-level answers may use a
/// runner's own schema. An unknown run answers only `{state: "unknown"}`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunStatus {
    pub state: String,
    /// Reader-facing wait or terminal error ending; absent means no information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaits: Option<crate::awaits::RunAwaits>,
    /// Normalized finish of the last model step, on a declaring runner.
    /// Absent means no reason was reported or no model step ran, never stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<Finish>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<BudgetExhaustedDetail>,
    /// Kept beside `awaits` until the next breaking release, once every reader reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<RunReason>,
    /// Exactly what `run.result` carries for the same paused run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit: Option<cortexkit_role_budget::SpendLimitReached>,
    /// Earliest automatic resume time, in Unix-epoch milliseconds, while
    /// paused for `account_limit`, when the runner knows one. May slightly
    /// follow an account's reset for scheduling. Kept beside
    /// `awaits` until the next breaking release, once every reader reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_not_before_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RunError>,
    /// On an ended run, `None` means delivery could not be determined; an
    /// empty list means checked and clean. Absent on a non-terminal run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undelivered_steers: Option<Vec<String>>,
    /// Exactly what `run.result` carries for the same run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<StructuredOutputResult>,
    /// Exactly what `run.result` carries for the same run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_ceiling: Option<crate::errors::ContextCeilingDetail>,
    /// When the run is in a wait the runner owns and ends by itself, in
    /// milliseconds since the Unix epoch: on an `active` or `paused` run,
    /// whatever its `reason` (`context_ceiling_wait` is one such wait). A
    /// watchdog treats the run as healthy until then
    /// ([`RunStatus::runner_wait_until`]).
    /// Kept beside `awaits` until the next breaking release, once every reader reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    /// Calls awaiting a tool-provider late answer. Empty lists are omitted,
    /// preserving older status bytes. A nonempty list protects the run from
    /// progress watchdogs without a deadline, independently of `deadline_ms`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_calls: Vec<HeldCall>,
    /// The run's token usage so far (§6.4). A runner that declares
    /// `run_usage` always includes it once a step of the run has completed,
    /// and may include it earlier with `steps: 0`. Absent means not
    /// reported, never zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RunUsage>,
    /// Trailing directives parsed from the final text. Present only on a
    /// completed run whose send asked for them in `directives` (§9.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directives: Option<Vec<crate::directives::Directive>>,
    /// Present on an active run that has begun a model step, on a runner
    /// declaring `step_liveness`. A `step` this type can't decode reads as
    /// absent: runners that don't declare the group may send their own `step`
    /// object, without `phase`, and it is theirs to ignore (§6.7).
    #[serde(
        default,
        deserialize_with = "deserialize_step",
        skip_serializing_if = "Option::is_none"
    )]
    pub step: Option<RunStatusStep>,
    /// While this run follows the session but still uses a different selection.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::head_selection::read_optional"
    )]
    pub model_change: Option<crate::head_selection::ModelChange>,
}

fn deserialize_step<'de, D>(deserializer: D) -> Result<Option<RunStatusStep>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}
impl RunStatus {
    pub fn with_model_change(mut self, change: crate::head_selection::ModelChange) -> Self {
        self.model_change = Some(change);
        self
    }
    pub fn with_step(mut self, step: RunStatusStep) -> Self {
        self.step = Some(step);
        self
    }

    pub fn with_awaits(mut self, awaits: crate::awaits::RunAwaits) -> Self {
        self.awaits = Some(awaits);
        self
    }

    /// Bounded fields and the runner-owned deadline agree with the legacy
    /// fields. A false answer means malformed, not a refusal.
    pub fn awaits_consistent(&self) -> bool {
        crate::awaits::status_consistent(
            &self.state,
            self.reason.as_ref(),
            self.deadline_ms,
            self.resume_not_before_ms,
            self.error.as_ref(),
            self.awaits.as_ref(),
        )
    }

    pub fn new(state: impl Into<String>) -> Self {
        Self {
            state: state.into(),
            awaits: None,
            finish: None,
            detail: None,
            reason: None,
            spend_limit: None,
            resume_not_before_ms: None,
            error: None,
            undelivered_steers: None,
            structured_output: None,
            context_ceiling: None,
            deadline_ms: None,
            held_calls: Vec::new(),
            usage: None,
            directives: None,
            step: None,
            model_change: None,
        }
    }
    /// An `active` run waiting at the context ceiling until `deadline_ms`.
    pub fn context_ceiling_wait(deadline_ms: u64) -> Self {
        let mut status = Self::new(states::ACTIVE).with_reason(RunReason::ContextCeilingWait);
        status.deadline_ms = Some(deadline_ms);
        status
    }
    /// An `active` run whose step waits on a rewrite ride until
    /// `deadline_ms`, the absolute time the ride's deadline ends.
    pub fn compaction_wait(deadline_ms: u64) -> Self {
        Self::new(states::ACTIVE)
            .with_reason(RunReason::CompactionWait)
            .with_deadline_ms(deadline_ms)
    }
    pub fn with_deadline_ms(mut self, deadline_ms: u64) -> Self {
        self.deadline_ms = Some(deadline_ms);
        self
    }
    pub fn with_held_calls(mut self, held_calls: Vec<HeldCall>) -> Self {
        self.held_calls = held_calls;
        self
    }
    pub fn held_calls(&self) -> &[HeldCall] {
        &self.held_calls
    }
    /// Whether a held tool call makes this a runner-owned wait with no
    /// deadline. Owner-requested cancellation or interruption is still allowed.
    pub fn is_held_wait(&self) -> bool {
        !self.held_calls.is_empty()
    }
    pub fn with_finish(mut self, finish: Finish) -> Self {
        self.finish = Some(finish);
        self
    }

    pub fn with_context_ceiling(mut self, detail: crate::errors::ContextCeilingDetail) -> Self {
        self.context_ceiling = Some(detail);
        self
    }
    pub fn with_structured_output(mut self, structured_output: StructuredOutputResult) -> Self {
        self.structured_output = Some(structured_output);
        self
    }
    pub fn with_reason(mut self, reason: RunReason) -> Self {
        self.reason = Some(reason);
        self
    }

    pub fn with_spend_limit(mut self, detail: cortexkit_role_budget::SpendLimitReached) -> Self {
        self.spend_limit = Some(detail);
        self
    }
    pub fn with_resume_not_before_ms(mut self, resume_not_before_ms: u64) -> Self {
        self.resume_not_before_ms = Some(resume_not_before_ms);
        self
    }
    pub fn with_detail(mut self, detail: BudgetExhaustedDetail) -> Self {
        self.detail = Some(detail);
        self
    }
    pub fn with_error(mut self, error: RunError) -> Self {
        self.error = Some(error);
        self
    }
    pub fn with_undelivered_steers(mut self, steers: Vec<String>) -> Self {
        self.undelivered_steers = Some(steers);
        self
    }
    pub fn with_directives(mut self, directives: Vec<crate::directives::Directive>) -> Self {
        self.directives = Some(directives);
        self
    }

    pub fn with_usage(mut self, usage: RunUsage) -> Self {
        self.usage = Some(usage);
        self
    }
    /// When an `active` or `paused` run carries `deadline_ms`: the run is in
    /// a wait the runner owns and ends by itself, and this is the time (in
    /// milliseconds since the Unix epoch) before which a watchdog or owner
    /// must not nudge, stop or end it. Whatever the run's `reason` is: a
    /// caller recognizes the wait by `deadline_ms` alone. `None` for any
    /// other run, and for a run without `deadline_ms`. After the returned
    /// time has passed, this deadline no longer protects the run. A nonempty
    /// `held_calls` list protects it independently, with no deadline.
    pub fn runner_wait_until(&self) -> Option<u64> {
        matches!(self.state.as_str(), states::ACTIVE | states::PAUSED)
            .then_some(self.deadline_ms)
            .flatten()
    }
    pub fn run_state(&self) -> RunState {
        RunState::parse(&self.state)
    }
}

/// Known cancellation points. Requests decode these as open strings.
pub mod cancel_at {
    /// Cancel immediately; the default when `at` is absent.
    pub const NOW: &str = "now";
    /// Finish the current model step and its tool batch, then cancel.
    pub const STEP_BOUNDARY: &str = "step_boundary";
}

/// Why a run is cancelled. Open: any other word may appear on the wire, and
/// means the same as no reason to a runner that doesn't know it.
pub mod cancel_reason {
    /// A person stopped this run, or the agent that it works for. The runner
    /// passes the word on in `tool.withdraw`, so that a question which still
    /// waits for this run's call closes, too.
    pub const PERSON_STOPPED: &str = "person_stopped";
}

/// Stop the named active or paused run, under the session owner's scope.
///
/// Non-exhaustive so a later optional field is additive: build one with
/// [`RunCancelRequest::new`] and the `with_*` setters.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunCancelRequest {
    pub run_id: String,
    /// Cancellation point: `now` or `step_boundary` ([`cancel_at`]). Send this
    /// field only if the runner's discovery answer lists the value in
    /// `role.describe.run_cancel.at`; older runners would ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Why the run is cancelled ([`cancel_reason`]). A program that cancels by
    /// its own rules leaves it out. Older runners ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
impl RunCancelRequest {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            at: None,
            reason: None,
        }
    }

    pub fn with_at(mut self, at: impl Into<String>) -> Self {
        self.at = Some(at.into());
        self
    }

    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// Whether a person's stop is behind this cancellation.
    pub fn is_person_stop(&self) -> bool {
        self.reason.as_deref() == Some(cancel_reason::PERSON_STOPPED)
    }

    /// Omission preserves immediate cancellation.
    pub fn at(&self) -> &str {
        self.at.as_deref().unwrap_or(cancel_at::NOW)
    }
}

/// A JSON string. `Ack` accepts cancellation, but does not determine which
/// terminal wins a race. Unknown replies do not confirm cancellation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum RunCancelReply {
    Ack,
    NotActive,
    Unknown(String),
}
impl From<String> for RunCancelReply {
    fn from(value: String) -> Self {
        match value.as_str() {
            "ack" => Self::Ack,
            "not_active" => Self::NotActive,
            _ => Self::Unknown(value),
        }
    }
}
impl From<RunCancelReply> for String {
    fn from(value: RunCancelReply) -> Self {
        match value {
            RunCancelReply::Ack => "ack".into(),
            RunCancelReply::NotActive => "not_active".into(),
            RunCancelReply::Unknown(s) => s,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A runner-owned wait is read from `deadline_ms` on an `active` or
    /// `paused` run, whatever its `reason`; never on an ended run, and never
    /// from `reason` alone.
    #[test]
    fn a_runner_owned_wait_is_recognized_by_its_deadline() {
        assert_eq!(
            RunStatus::context_ceiling_wait(7).runner_wait_until(),
            Some(7)
        );
        assert_eq!(RunStatus::compaction_wait(8).runner_wait_until(), Some(8));
        // A wait kind this crate does not name is still a wait.
        let unnamed = RunStatus::new(states::ACTIVE)
            .with_reason(RunReason::from("some_later_wait".to_owned()))
            .with_deadline_ms(9);
        assert_eq!(unnamed.runner_wait_until(), Some(9));
        let paused = RunStatus::new(states::PAUSED).with_deadline_ms(11);
        assert_eq!(paused.runner_wait_until(), Some(11));
        // A paused run waiting for a caller's retry carries no deadline.
        let retry = RunStatus::new(states::PAUSED).with_reason(RunReason::AuthRequired);
        assert_eq!(retry.runner_wait_until(), None);
        // The reason alone is display text, never a wait.
        let reason_only = RunStatus::new(states::ACTIVE).with_reason(RunReason::ContextCeilingWait);
        assert_eq!(reason_only.runner_wait_until(), None);
        for ended in [
            states::COMPLETED,
            states::CONTEXT_CEILING,
            "some_later_state",
        ] {
            let status = RunStatus::new(ended).with_deadline_ms(5);
            assert_eq!(status.runner_wait_until(), None, "{ended}");
        }
    }

    #[test]
    fn every_named_state_round_trips_through_its_own_variant() {
        for name in [
            states::ACTIVE,
            states::PAUSED,
            states::COMPLETED,
            states::MAX_STEPS,
            states::BUDGET_EXHAUSTED,
            states::CONTEXT_CEILING,
            states::CANCELLED,
            states::ERROR,
            states::INTERRUPTED,
        ] {
            let state = RunState::parse(name);
            assert!(
                !matches!(state, RunState::Other(_)),
                "{name} decoded as Other"
            );
            assert_eq!(state.as_str(), name);
            assert_eq!(RunState::parse(state.as_str()), state, "{name}");
        }
        assert_eq!(
            RunState::parse(states::BUDGET_EXHAUSTED),
            RunState::BudgetExhausted
        );
        assert!(
            RunState::BudgetExhausted.is_budget_exhausted()
                && RunState::BudgetExhausted.is_terminal()
        );
        assert!(
            RunState::ContextCeiling.is_context_ceiling() && RunState::ContextCeiling.is_terminal()
        );
        let vendor = RunState::parse("vendor_state");
        assert_eq!(vendor, RunState::Other("vendor_state".into()));
        assert_eq!(vendor.as_str(), "vendor_state");
        assert!(!vendor.is_terminal());
    }
    use crate::{errors, vectors};

    #[test]
    fn run_error_absent_members_are_not_measured_and_bytes_are_pinned() {
        // These wire bytes were pinned before cause was added, in 0.8.42.
        let bytes = r#"{"class":"future-class","message":"failed","provider_code":"future-code"}"#;
        let error: RunError = serde_json::from_str(bytes).unwrap();
        assert_eq!(
            error,
            RunError::new("future-class", "failed", "future-code")
        );
        assert_eq!(error.status, None);
        assert_eq!(error.retry_after_secs, None);
        assert_eq!(error.resets_at_ms, None);
        assert_eq!(error.account_ref, None);
        assert_eq!(error.provider, None);
        assert_eq!(error.reason, None);
        assert_eq!(error.provider_detail_code, None);
        assert_eq!(error.cause, None);
        assert_eq!(serde_json::to_string(&error).unwrap(), bytes);
        let full = RunError::new("transient", "limited", "billing_exhausted")
            .with_status(429)
            .with_retry_after_secs(0.5)
            .with_resets_at_ms(1234)
            .with_account_ref("account-1")
            .with_provider("provider-1")
            .with_reason("limit")
            .with_provider_detail_code("diagnostic");
        let full_bytes = r#"{"class":"transient","message":"limited","provider_code":"billing_exhausted","status":429,"retry_after_secs":0.5,"resets_at_ms":1234,"account_ref":"account-1","provider":"provider-1","reason":"limit","provider_detail_code":"diagnostic"}"#;
        assert_eq!(serde_json::to_string(&full).unwrap(), full_bytes);
        assert_eq!(serde_json::from_str::<RunError>(full_bytes).unwrap(), full);
        for bytes in [
            r#"{"message":"m","provider_code":"c"}"#,
            r#"{"class":"c","provider_code":"p"}"#,
            r#"{"class":"c","message":"m"}"#,
        ] {
            assert!(serde_json::from_str::<RunError>(bytes).is_err());
        }
        assert!(serde_json::from_str::<RunError>(
            r#"{"class":"c","message":"m","provider_code":"p","future":true}"#
        )
        .is_ok());
    }

    #[test]
    fn run_error_cause_round_trips_known_and_unknown_strings_byte_for_byte() {
        for (cause, bytes) in [
            (
                "signed_reasoning_rejected",
                r#"{"class":"permanent","message":"rejected","provider_code":"request_invalid","status":400,"cause":"signed_reasoning_rejected"}"#,
            ),
            (
                "future_cause",
                r#"{"class":"permanent","message":"rejected","provider_code":"request_invalid","status":400,"cause":"future_cause"}"#,
            ),
        ] {
            let error: RunError = serde_json::from_str(bytes).unwrap();
            assert_eq!(error.cause.as_deref(), Some(cause));
            assert_eq!(serde_json::to_string(&error).unwrap(), bytes);
            assert_eq!(
                error,
                RunError::new("permanent", "rejected", "request_invalid")
                    .with_status(400)
                    .with_cause(cause)
            );
        }
    }

    #[test]
    fn a_runs_causes_are_read_where_the_contract_puts_them() {
        let list = serde_json::json!([{"code": "example.waits", "group": "wait"}]);
        let paused = RunResult::new("run-1", states::PAUSED).with_causes(list.clone());
        let sent = serde_json::to_value(&paused).unwrap();
        assert_eq!(sent["causes"], list);
        assert_eq!(paused.causes(), Some(&list));

        let failed: RunResult = serde_json::from_value(serde_json::json!({
            "run_id": "run-1",
            "state": "error",
            "error": {
                "class": "permanent", "message": "no", "provider_code": "provider_error",
                "detail": {"causes": list},
            },
            "causes": "somewhere else",
        }))
        .unwrap();
        assert_eq!(failed.causes(), Some(&list));

        let plain = serde_json::to_value(RunResult::new("run-1", states::PAUSED)).unwrap();
        assert!(plain.get("causes").is_none());
    }

    #[test]
    fn host_unavailable_error_class_and_causes_round_trip() {
        for cause in ["host_unreachable", "host_start_failed", "future_cause"] {
            let wire = serde_json::json!({
                "class": "host_unavailable",
                "message": "host unavailable for 300 seconds before hand-over",
                "provider_code": "provider_error",
                "cause": cause
            });
            let error: RunError = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(
                error.class,
                crate::errors::run_error_classes::HOST_UNAVAILABLE
            );
            assert_eq!(
                error.provider_code,
                crate::errors::provider_codes::PROVIDER_ERROR
            );
            assert_eq!(error.cause.as_deref(), Some(cause));
            assert_eq!(serde_json::to_value(&error).unwrap(), wire);
            assert_eq!(
                error,
                RunError::new(
                    crate::errors::run_error_classes::HOST_UNAVAILABLE,
                    "host unavailable for 300 seconds before hand-over",
                    crate::errors::provider_codes::PROVIDER_ERROR
                )
                .with_cause(cause)
            );
        }
    }

    #[test]
    fn a_vault_that_stayed_unreachable_ends_the_run_with_one_retryable_code() {
        use crate::errors::{self, provider_codes, run_error_classes};
        let code = provider_codes::CREDENTIAL_VAULT_UNAVAILABLE;
        assert_eq!(code, "credential_vault_unavailable");
        assert_eq!(code, run_error_classes::CREDENTIAL_VAULT_UNAVAILABLE);
        assert_eq!(code, crate::send::REASON_CREDENTIAL_VAULT_UNAVAILABLE);
        assert_eq!(code, RUN_REASON_CREDENTIAL_VAULT_UNAVAILABLE);
        assert!(provider_codes::CODES.contains(&code));
        assert!(errors::is_retryable(code) && !errors::is_wait(code));

        let file = crate::vectors::load("run-result.json");
        let case = crate::vectors::cases(&file, "answers")
            .iter()
            .find(|case| case["answer"]["error"]["provider_code"] == code)
            .unwrap();
        let result: RunResult = serde_json::from_value(case["answer"].clone()).unwrap();
        let error = result.error.unwrap();
        assert_eq!(
            (error.class.as_str(), error.provider_code.as_str()),
            (code, code)
        );
        assert_eq!(error.cause.as_deref(), Some("module_reloading"));
        assert_eq!(
            result.awaits.unwrap().party,
            crate::awaits::AwaitParty::Caller
        );
    }

    #[test]
    fn host_refused_error_class_and_causes_round_trip() {
        for (cause, provider_code) in [
            (
                crate::errors::causes::ATTACHMENT_UNREADABLE,
                "provider_error",
            ),
            (
                crate::errors::causes::HOST_CONFIGURATION_INVALID,
                "provider_error",
            ),
            (
                crate::errors::causes::HOST_VERSION_UNSUPPORTED,
                "provider_error",
            ),
            (
                crate::errors::causes::HOST_POLICY_REFUSED,
                "host_policy_refused",
            ),
            ("future_cause", "provider_error"),
        ] {
            let wire = serde_json::json!({
                "class": "host_refused",
                "message": "host refused the send before any model request carried its words",
                "provider_code": provider_code,
                "cause": cause
            });
            let error: RunError = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(error.class, crate::errors::run_error_classes::HOST_REFUSED);
            assert_eq!(error.provider_code, provider_code);
            assert_eq!(error.cause.as_deref(), Some(cause));
            assert_eq!(serde_json::to_value(&error).unwrap(), wire);
            assert_eq!(
                error,
                RunError::new(
                    crate::errors::run_error_classes::HOST_REFUSED,
                    "host refused the send before any model request carried its words",
                    provider_code
                )
                .with_cause(cause)
            );
        }
        assert_eq!(
            crate::errors::provider_codes::HOST_POLICY_REFUSED,
            "host_policy_refused"
        );
        assert!(crate::errors::provider_codes::CODES
            .contains(&crate::errors::provider_codes::HOST_POLICY_REFUSED));
    }

    #[test]
    fn handover_failed_error_class_and_causes_round_trip() {
        for cause in [
            "host_unreachable",
            "nothing_written",
            "no_stdin",
            "host_exited",
            "future_cause",
        ] {
            let wire = serde_json::json!({
                "class": "handover_failed",
                "message": "prompt hand-over failed",
                "provider_code": "provider_error",
                "cause": cause
            });
            let error: RunError = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(
                error.class,
                crate::errors::run_error_classes::HANDOVER_FAILED
            );
            assert_eq!(error.cause.as_deref(), Some(cause));
            assert_eq!(serde_json::to_value(&error).unwrap(), wire);
            assert_eq!(
                error,
                RunError::new(
                    crate::errors::run_error_classes::HANDOVER_FAILED,
                    "prompt hand-over failed",
                    crate::errors::provider_codes::PROVIDER_ERROR
                )
                .with_cause(cause)
            );
        }
    }

    #[test]
    fn run_status_wire_bytes_open_reason_and_unknown_run() {
        for (request, bytes) in [
            (RunStatusRequest::new(), "{}"),
            (
                RunStatusRequest::new().with_run_id("r1"),
                r#"{"run_id":"r1"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&request).unwrap(), bytes);
            assert_eq!(
                serde_json::from_str::<RunStatusRequest>(bytes).unwrap(),
                request
            );
        }
        let error = serde_json::from_str::<RunStatusRequest>(r#"{"runId":"r1"}"#).unwrap_err();
        assert!(error.to_string().contains("runId"));
        let unknown = RunStatus::new("unknown");
        assert_eq!(
            serde_json::to_string(&unknown).unwrap(),
            r#"{"state":"unknown"}"#
        );
        assert!(!unknown.run_state().is_terminal());
        assert_eq!(
            serde_json::from_str::<RunStatus>(r#"{"state":"unknown","future":true}"#).unwrap(),
            unknown
        );
        let full = RunStatus::new("error")
            .with_reason(RunReason::Unknown("future-reason".into()))
            .with_error(RunError::new("permanent", "failed", "future-code"))
            .with_undelivered_steers(vec!["send-1".into(), "send-2".into()]);
        let bytes = r#"{"state":"error","reason":"future-reason","error":{"class":"permanent","message":"failed","provider_code":"future-code"},"undelivered_steers":["send-1","send-2"]}"#;
        assert_eq!(serde_json::to_string(&full).unwrap(), bytes);
        assert_eq!(serde_json::from_str::<RunStatus>(bytes).unwrap(), full);
        let clean = RunStatus::new("completed").with_undelivered_steers(vec![]);
        assert_eq!(
            serde_json::to_string(&clean).unwrap(),
            r#"{"state":"completed","undelivered_steers":[]}"#
        );
        assert_ne!(
            clean.undelivered_steers,
            RunStatus::new("completed").undelivered_steers
        );
        for (bytes, reason) in [
            (r#""auth_required""#, RunReason::AuthRequired),
            (r#""restart""#, RunReason::Restart),
        ] {
            assert_eq!(serde_json::from_str::<RunReason>(bytes).unwrap(), reason);
            assert_eq!(serde_json::to_string(&reason).unwrap(), bytes);
        }
    }

    #[test]
    fn run_cancel_wire_bytes_and_unknown_reply() {
        let request = RunCancelRequest::new("r1");
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"run_id":"r1"}"#
        );
        assert_eq!(
            serde_json::from_str::<RunCancelRequest>(r#"{"run_id":"r1","future":true}"#).unwrap(),
            request
        );
        assert!(serde_json::from_str::<RunCancelRequest>("{}").is_err());
        for (bytes, reply) in [
            (r#""ack""#, RunCancelReply::Ack),
            (r#""not_active""#, RunCancelReply::NotActive),
            (r#""future""#, RunCancelReply::Unknown("future".into())),
        ] {
            assert_eq!(
                serde_json::from_str::<RunCancelReply>(bytes).unwrap(),
                reply
            );
            assert_eq!(serde_json::to_string(&reply).unwrap(), bytes);
        }
    }

    #[test]
    fn run_cancel_vectors_preserve_bytes_defaults_and_open_points() {
        let file = vectors::load("run-cancel.json");
        for case in vectors::cases(&file, "canonical") {
            let name = case["name"].as_str().unwrap();
            let request: RunCancelRequest = vectors::round_trip(name, &case["params"]);
            assert_eq!(request.at(), case["at"].as_str().unwrap(), "{name}");
            assert_eq!(
                request.is_person_stop(),
                case["person_stop"] == true,
                "{name}"
            );
            assert_eq!(
                serde_json::to_string(&request).unwrap(),
                case["bytes"].as_str().unwrap(),
                "{name}"
            );
        }
        for case in vectors::cases(&file, "edges") {
            let name = case["name"].as_str().unwrap();
            let initial: RunResult = vectors::round_trip(name, &case["initial"]);
            let terminal: RunResult = vectors::round_trip(name, &case["terminal"]);
            assert!(terminal.run_state().is_terminal(), "{name}");
            assert!(terminal.final_message_consistent(), "{name}");
            let requests = case["requests"].as_array().unwrap();
            let answers = case["answers"].as_array().unwrap();
            assert_eq!(requests.len(), answers.len(), "{name}");
            for (params, answer) in requests.iter().zip(answers) {
                let request: RunCancelRequest = vectors::round_trip(name, params);
                let reply: RunCancelReply = vectors::round_trip(name, answer);
                assert_eq!(request.run_id, initial.run_id, "{name}");
                assert_eq!(request.run_id, terminal.run_id, "{name}");
                assert!(
                    matches!(reply, RunCancelReply::Ack | RunCancelReply::NotActive),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn run_result_vectors_decode_and_round_trip() {
        let file = vectors::load("run-result.json");
        for case in vectors::cases(&file, "requests") {
            vectors::round_trip::<RunResultRequest>(
                case["name"].as_str().unwrap(),
                &case["request"],
            );
        }
        for case in vectors::cases(&file, "refused_requests") {
            assert!(
                serde_json::from_value::<RunResultRequest>(case["request"].clone()).is_err(),
                "{}",
                case["name"]
            );
        }
        for case in vectors::cases(&file, "answers") {
            let name = case["name"].as_str().unwrap();
            let result: RunResult = vectors::round_trip(name, &case["answer"]);
            assert_eq!(
                result.run_state().is_terminal(),
                case["terminal"].as_bool().unwrap(),
                "{name}"
            );
            assert!(result.final_message_consistent(), "{name}");
        }
        for case in vectors::cases(&file, "refusals") {
            assert_eq!(case["refusal"]["code"], errors::UNKNOWN_RUN);
        }
    }

    #[test]
    fn a_completed_run_always_answers_its_final_message() {
        let file = vectors::load("run-result.json");
        for case in vectors::cases(&file, "inconsistent") {
            let name = case["name"].as_str().unwrap();
            let result: RunResult = serde_json::from_value(case["answer"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!result.final_message_consistent(), "{name}");
        }
    }

    #[test]
    fn text_parts_are_joined_with_nothing_inserted() {
        let file = vectors::load("run-result.json");
        for case in vectors::cases(&file, "text_joins") {
            let name = case["name"].as_str().unwrap();
            let parts: Vec<&str> = case["parts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|part| part.as_str().unwrap())
                .collect();
            assert_eq!(join_text_parts(&parts), case["text"], "{name}");
        }
    }

    #[test]
    fn unknown_states_are_not_terminal_and_interrupted_is_not_cancelled() {
        assert_eq!(
            RunState::parse("vendor_state"),
            RunState::Other("vendor_state".into())
        );
        assert!(!RunState::parse("vendor_state").is_terminal());
        assert_ne!(
            RunState::parse(states::INTERRUPTED),
            RunState::parse(states::CANCELLED)
        );
        let result = RunResult::new("r1", states::COMPLETED).with_final_message(FinalMessage {
            ordinal: 4,
            mid: "m4".into(),
            text: "done".into(),
        });
        let encoded = serde_json::to_value(&result).unwrap();
        assert_eq!(
            serde_json::from_value::<RunResult>(encoded).unwrap(),
            result
        );
    }
}

#[cfg(test)]
mod held_calls_tests {
    use super::*;
    use crate::vectors;

    #[test]
    fn held_status_vectors_pin_bytes_and_wait_lifecycle() {
        for name in [
            "run_status.held.json",
            "run_status.held_after_late.json",
            "run_status.held_absent.json",
        ] {
            let bytes = vectors::file(name).unwrap();
            let status: RunStatus = serde_json::from_str(bytes).unwrap();
            assert_eq!(
                format!("{}\n", serde_json::to_string(&status).unwrap()),
                bytes,
                "{name}"
            );
            assert_eq!(status.is_held_wait(), name == "run_status.held.json");
        }
        let absent = RunStatus::new(states::ACTIVE).with_held_calls(vec![]);
        assert_eq!(
            serde_json::to_string(&absent).unwrap(),
            "{\"state\":\"active\"}"
        );
        let held = HeldCall::new(
            "carrier:held-1",
            "approve",
            "approval-provider",
            "consent",
            1790000000000,
        );
        assert_eq!(held.call_key(), "carrier:held-1");
        assert_eq!(held.tool(), "approve");
        assert_eq!(held.provider(), "approval-provider");
        assert_eq!(held.reason(), "consent");
        assert_eq!(held.held_at_ms(), 1790000000000);
        let status = absent.with_held_calls(vec![held]).with_deadline_ms(1);
        assert!(status.is_held_wait());
        assert_eq!(status.held_calls().len(), 1);
        assert_eq!(status.runner_wait_until(), Some(1));
        let unknown: RunStatus = serde_json::from_value(serde_json::json!({
            "state":"active", "held_calls":[{"call_key":"k", "tool":"t", "provider":"p", "reason":"future_reason", "held_at_ms":2, "future":true}]
        })).unwrap();
        assert_eq!(unknown.held_calls()[0].reason(), "future_reason");
    }
}

#[cfg(test)]
mod input_cap_tests {
    use super::*;
    use crate::{errors, vectors};

    #[test]
    fn input_cap_result_vectors_preserve_detail_and_open_states() {
        let file = vectors::load("input-token-cap-results.json");
        let mut causes = std::collections::BTreeSet::new();
        for case in vectors::cases(&file, "canonical") {
            let result: RunResult = vectors::round_trip("result", &case["result"]);
            let status: RunStatus = vectors::round_trip("status", &case["status"]);
            assert_eq!(result.detail, status.detail);
            assert!(result.run_state().is_budget_exhausted());
            assert!(status.run_state().is_terminal());
            assert_eq!(result.run_state(), RunState::BudgetExhausted);
            causes.insert(result.detail.unwrap().cause);
        }
        assert_eq!(
            causes,
            [
                budget_exhausted_causes::LIMIT_REACHED.into(),
                budget_exhausted_causes::USAGE_UNREPORTED.into()
            ]
            .into()
        );
        assert!(!RunState::parse("future_budget_state").is_terminal());
        assert_eq!(errors::BUDGET_EXHAUSTED, states::BUDGET_EXHAUSTED);
        assert_eq!(
            errors::tool_result_reasons::BUDGET_EXHAUSTED,
            states::BUDGET_EXHAUSTED
        );
        assert!(!errors::is_retryable(errors::BUDGET_EXHAUSTED));
        let detail = BudgetExhaustedDetail::new(10, 10, budget_exhausted_causes::LIMIT_REACHED);
        assert_eq!(
            RunResult::new("r1", states::BUDGET_EXHAUSTED)
                .with_detail(detail.clone())
                .detail,
            Some(detail.clone())
        );
        assert_eq!(
            RunStatus::new(states::BUDGET_EXHAUSTED)
                .with_detail(detail.clone())
                .detail,
            Some(detail)
        );
    }
}

#[cfg(test)]
mod interrupt_reason_tests {
    use super::*;
    use crate::{read::LastRunState, vectors};

    #[test]
    fn interrupted_reasons_decode_open_without_guessing_absence() {
        let file = vectors::load("interrupt-reasons.json");
        for raw in vectors::cases(&file, "results") {
            let result: RunResult = vectors::round_trip("interrupted reason", raw);
            let status: RunStatus = serde_json::from_value(raw.clone()).unwrap();
            let last: LastRunState = serde_json::from_value(raw.clone()).unwrap();
            assert_eq!(status.reason.map(String::from), result.reason);
            assert_eq!(last.reason, result.reason);
        }
        assert_eq!(
            file["results"][0]["reason"],
            interrupt_reasons::RUNNER_SHUTDOWN
        );
        assert_eq!(
            file["results"][1]["reason"],
            interrupt_reasons::RUNNER_CRASH
        );
        let old: RunResult = serde_json::from_value(file["results"][2].clone()).unwrap();
        assert_eq!(old.reason, None);
        assert_eq!(
            file["results"][4]["reason"],
            interrupt_reasons::RESTART_LOOP
        );
    }

    #[test]
    fn host_interrupted_sample_preserves_reason_in_result_and_status() {
        let file = vectors::load("host-interrupted.json");
        let result: RunResult = vectors::round_trip("run.result", &file["run_result"]);
        let status: RunStatus = serde_json::from_value(file["run_status"].clone()).unwrap();

        assert_eq!(result.run_state(), RunState::Interrupted);
        assert_eq!(status.run_state(), RunState::Interrupted);
        assert_eq!(
            result.reason.as_deref(),
            Some(interrupt_reasons::HOST_INTERRUPTED)
        );
        assert_eq!(
            serde_json::to_value(&status).unwrap()["reason"],
            interrupt_reasons::HOST_INTERRUPTED
        );
    }
}
