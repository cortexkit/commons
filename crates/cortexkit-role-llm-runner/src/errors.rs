//! Error codes a runner answers with, carried as the `code` of an `ERROR`
//! frame's body (`{code, message, detail?}`), and the reasons a runner
//! writes into a tool result or a run's terminal.
//!
//! Codes are open strings on the wire: a consumer that meets a code it does
//! not know treats it as a terminal refusal of that one request. Use
//! [`is_retryable_with_detail`] to decide whether to repeat the same request.
//! Separately, [`is_account_wait`] names send refusals and run errors that
//! hold the work for an account or allow moving it to another model, never fail it.
//! Every other refusal is an answer, and retrying it unchanged meets the
//! same refusal.
//!
//! This crate carries no error-body type of its own. The helpers here take
//! the body's `code` and `detail` as found in whatever frame type the
//! caller's transport decodes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sealed::SealedThrough;

/// Named runner-side run error classes. Classes remain open strings.
pub mod run_error_classes {
    /// Plain host-side prompt hand-over failed. The run ends `error`, never
    /// `interrupted` or `cancelled`, with `provider_code: provider_error` and
    /// the existing top-level `cause` naming the failure (an open string).
    /// Emit only after callers' readers accept this class.
    pub const HANDOVER_FAILED: &str = "handover_failed";
    /// A due send waited 300 seconds only for an unreachable host or a host
    /// that failed to start this time, where a later attempt can succeed.
    /// The send was never handed to any host. A run the send started itself
    /// ends `error` with no model step, `provider_code: provider_error` and an
    /// open top-level `cause`. A steer is due from acceptance; only its send
    /// ends, and the shared active run ends only on its host's evidence.
    /// Emit only after callers' readers accept this class and send reason.
    pub const HOST_UNAVAILABLE: &str = "host_unavailable";
    /// A proven never-sent send was refused by the host or its prompt hand-over
    /// process for a reason resending unchanged cannot fix. Its own allocated
    /// run, if any, ends `error` with no model step and an open top-level `cause`.
    /// Use provider code `host_policy_refused` for a managed-policy refusal,
    /// otherwise `provider_error`. Never resend automatically. Emit only after
    /// callers' readers accept this class and send reason.
    pub const HOST_REFUSED: &str = "host_refused";
    /// An accepted send's run never started, because it got no credential from a
    /// reloading credential vault within five minutes (§9). `provider_code` has
    /// the same value and `cause` is the transport's code. Emit only after
    /// callers' readers accept it.
    pub const CREDENTIAL_VAULT_UNAVAILABLE: &str = "credential_vault_unavailable";
    /// A required refresh could not start the session host with its new plan.
    pub const HOST_RELAUNCH_FAILED: &str = "host_relaunch_failed";
}

/// A request field is malformed, unknown, or combined with a field it
/// excludes. `detail.field` names it.
pub const INVALID_PARAMS: &str = "invalid_params";

/// An output-reference id or cursor is unknown on the route's session.
/// Foreign-session ids are deliberately indistinguishable from missing ones.
pub const UNKNOWN_REF: &str = "unknown_ref";

pub fn is_unknown_ref(code: &str) -> bool {
    code == UNKNOWN_REF
}

macro_rules! attachment_codes {
    ($($name:ident, $predicate:ident, $value:literal;)+) => {
        $(pub const $name: &str = $value;
        pub fn $predicate(code: &str) -> bool { code == $name })+
    };
}

attachment_codes! {
    UNKNOWN_SESSION, is_unknown_session, "unknown_session";
    UNKNOWN_UPLOAD, is_unknown_upload, "unknown_upload";
    UPLOAD_NOT_COMMITTED, is_upload_not_committed, "upload_not_committed";
    UPLOAD_GONE, is_upload_gone, "upload_gone";
    UPLOAD_CHUNK_TOO_LARGE, is_upload_chunk_too_large, "upload_chunk_too_large";
    UPLOAD_OFFSET_MISMATCH, is_upload_offset_mismatch, "upload_offset_mismatch";
    UPLOAD_SIZE_MISMATCH, is_upload_size_mismatch, "upload_size_mismatch";
    UPLOAD_SHA256_MISMATCH, is_upload_sha256_mismatch, "upload_sha256_mismatch";
    MEDIA_UNSUPPORTED, is_media_unsupported, "media_unsupported";
    MEDIA_TOO_LARGE, is_media_too_large, "media_too_large";
    UNKNOWN_MEDIA, is_unknown_media, "unknown_media";
}

/// Report only the image limits the committed upload exceeds. Byte limits
/// count the uploaded file's own bytes, not its base64 representation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaTooLargeDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_image_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_image_dimension: Option<u32>,
}

impl MediaTooLargeDetail {
    pub fn new(max_image_bytes: Option<u64>, max_image_dimension: Option<u32>) -> Self {
        Self {
            max_image_bytes,
            max_image_dimension,
        }
    }
}

/// A contiguous append retry resumes at the runner's acknowledged byte count.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct UploadOffsetMismatchDetail {
    pub received: u64,
}

impl UploadOffsetMismatchDetail {
    pub fn new(received: u64) -> Self {
        Self { received }
    }
    pub fn received(&self) -> u64 {
        self.received
    }
}

/// Two providers declare the same command. Detail: `{name, providers}`.
pub const USER_COMMAND_COLLISION: &str = "user_command_collision";
/// The requested command was not made available at admission. Detail: `{command}`.
pub const UNKNOWN_USER_COMMAND: &str = "unknown_user_command";
/// The session holds no invocation under that call key.
pub const UNKNOWN_INVOCATION: &str = "unknown_invocation";
/// The session's plan declares `interactive: false`.
pub const NO_PERSON: &str = "no_person";
/// The runner does not declare the `user_commands` group.
pub const USER_COMMANDS_UNSUPPORTED: &str = "user_commands_unsupported";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UserCommandCollisionDetail {
    pub name: String,
    pub providers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct UnknownUserCommandDetail {
    pub command: String,
}

/// A session input-token cap stopped a tool call before dispatch. Not a
/// retryable request refusal; the run ends in the state of the same name.
pub const BUDGET_EXHAUSTED: &str = "budget_exhausted";

/// A cursor's history version differs from the session's current version.
/// Read a fresh page instead of retrying the stale cursor.
pub const HISTORY_CHANGED: &str = "history_changed";

/// A read would serve a message whose body, rebuilt from the host's store,
/// no longer matches the digest it was first served with (CONTRACT §4.2.1).
/// The runner serves no changed bytes under the active path. It serves that
/// message again only under a raised history_version, so the reader re-reads from the
/// tail. `detail` is [`ServedBytesChangedDetail`].
pub const SERVED_BYTES_CHANGED: &str = "served_bytes_changed";

/// The detail of a `served_bytes_changed` refusal: the first message whose
/// rebuilt body differs. No content or digest is carried.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ServedBytesChangedDetail {
    pub mid: String,
}

impl ServedBytesChangedDetail {
    pub fn new(mid: impl Into<String>) -> Self {
        Self { mid: mid.into() }
    }
}

/// A read's `after_mid` names no message in the active path the read named, or
/// a `session.history` request's `from_mid` or `before_mid` names no
/// message of the session's history.
pub const UNKNOWN_MID: &str = "unknown_mid";

/// The tag selector's call key was not minted by this session's runner.
pub const UNKNOWN_CALL: &str = "unknown_call";
/// The call's request did not show this runner-assigned tag. If the runner
/// cannot establish the part number, it adds
/// `detail.cause: "numbers_unknown"`; readers ignore unknown detail members.
pub const UNKNOWN_TAG: &str = "unknown_tag";

/// A `session.history` cursor no longer names a place in the session's
/// history: a revert or a rewrite removed or changed the entry it was
/// minted next to, or an entry older than it, or the cursor was minted for
/// another session. Never answered with an empty page instead. Terminal:
/// the reader pages again from the newest page or from a `mid` it holds. A
/// cursor that does not parse is `invalid_params` naming `cursor` instead.
///
/// Also a well-formed `session.subscribe` cursor the runner no longer holds:
/// before a store restore, past the high-water, expired by retention, or
/// from another session. On subscribe, discard the cursor, reopen with `live`
/// and read `session.head`; recover the same way from `invalid_params` naming
/// `from`, as older runners use that refusal for an expired resume cursor.
pub const CURSOR_EXPIRED: &str = "cursor_expired";

/// A `session.history` `from_ordinal` or `before_ordinal` names an ordinal
/// the runner never assigned, or one a revert removed. Terminal: the reader
/// seeks to an ordinal it read, or pages by cursor.
pub const UNKNOWN_ORDINAL: &str = "unknown_ordinal";

/// The complete encoded `session.read` reply exceeds the transport frame
/// limit. Terminal: retrying with a smaller `max_bytes` cannot shrink a
/// single message. `detail` is
/// [`ReplyTooLargeDetail`].
pub const REPLY_TOO_LARGE: &str = "reply_too_large";

/// `session.plan_view` has no applied plan. Never answered with placeholder text.
pub const NO_PLAN: &str = "no_plan";
/// The model list is no longer trusted, so no model request was sent (§14.8).
/// Retryable by the caller only: a blocked request never leaves the computer.
pub const CATALOG_WITHDRAWN: &str = "catalog_withdrawn";

/// A person's spending limit was reached and a send with
/// `on_spend_limit: "refuse"` ended instead of waiting (§9.33). Used both as
/// a `session.send` refusal code and as a run error's `provider_code`. Its
/// `detail` is `budget/v1`'s [`cortexkit_role_budget::SpendLimitReached`].
/// Never retryable (`is_retryable` is false) and never an account wait
/// (`is_account_wait` and `is_wait` are false); the prompt may be sent again
/// later only as a new send.
pub const SPEND_LIMIT_REACHED: &str = "spend_limit_reached";

/// Relay a spending-limit detail to the recipient of a send refusal, receipt
/// or run error (§9.33). Older readers may drop the whole detail if it includes
/// a member they do not recognize.
pub fn spend_limit_detail_for_route(
    mut detail: cortexkit_role_budget::SpendLimitReached,
    consumer_capabilities: &[&str],
) -> cortexkit_role_budget::SpendLimitReached {
    detail.keys_exhausted &=
        consumer_capabilities.contains(&cortexkit_role_budget::SPEND_KEYS_EXHAUSTED_CONSUMER);
    detail
}
pub use cortexkit_role_budget::SPENDING_UNSETTLED;
/// A required spending check did not answer before the runner's bound (§9.36).
pub use cortexkit_role_budget::SPEND_CHECK_UNAVAILABLE;
/// The session's billing owner changed. Permanent: paid work needs a new session.
pub const BILLING_OWNER_CHANGED: &str = "billing_owner_changed";
/// The payer's scope is not known yet. Transient; the waiting step was not sent.
pub const SCOPE_PARENT_PENDING: &str = "scope_parent_pending";

/// Detail of a `catalog_withdrawn` refusal (§14.8).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CatalogWithdrawnDetail {
    /// Absent when the list is withdrawn; otherwise a value from [`causes`],
    /// decoded as an open string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

impl CatalogWithdrawnDetail {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cause(mut self, cause: impl Into<String>) -> Self {
        self.cause = Some(cause.into());
        self
    }
}
/// The credential vault holds no active key or sign-in for the provider of the
/// request's model, and the runner can't start one. Nothing was sent. When the
/// vault couldn't be asked, the refusal is [`TRANSIENT`]. Detail:
/// [`ModelUnavailableDetail`].
pub const PROVIDER_NOT_SIGNED_IN: &str = "provider_not_signed_in";
/// The runner's model list has no such model. Nothing was sent. A
/// `session.start` or a plan with such a model is [`INVALID_PARAMS`] with the
/// reason `unsupported_model` instead. Detail: [`ModelUnavailableDetail`].
pub const MODEL_UNKNOWN: &str = "model_unknown";

/// Detail of a `provider_not_signed_in` or `model_unknown` refusal: what the
/// person needs a sign-in for, or has to replace.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelUnavailableDetail {
    pub provider: String,
    /// Always there with `model_unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl ModelUnavailableDetail {
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: None,
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }
}

/// Detail of an [`INVALID_PARAMS`] refusal because the folder of the session's
/// scope can't be opened as a directory on this computer (CONTRACT §9.37).
/// `session.send` and `session.start` answer it. For a queued send it is the
/// `detail` of its run's error, whose `provider_code` is [`INVALID_PARAMS`], too.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct WorkdirMissingDetail {
    /// Always `scope`.
    pub field: String,
    /// Always [`WorkdirMissingDetail::PROBLEM`].
    pub problem: String,
    /// The folder that the scope's live epoch names. Runners from before the
    /// `follows_folder` group leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl WorkdirMissingDetail {
    pub const PROBLEM: &'static str = "workdir_missing";

    pub fn new(path: impl Into<String>) -> Self {
        Self {
            field: "scope".into(),
            problem: Self::PROBLEM.into(),
            path: Some(path.into()),
        }
    }

    /// Reads the detail of an [`INVALID_PARAMS`] refusal or run error. `None`
    /// means that the refusal is about something else.
    pub fn read(detail: &serde_json::Value) -> Option<Self> {
        serde_json::from_value(detail.clone())
            .ok()
            .filter(|detail: &Self| detail.field == "scope" && detail.problem == Self::PROBLEM)
    }
}

/// The complete `session.plan_view` reply exceeds the transport frame limit.
/// The runner refuses the read instead of truncating the plan.
pub const TOO_LARGE: &str = "too_large";

/// Safe identity and size details for a `reply_too_large` refusal. The
/// subject names a message, run or tool call without carrying its content.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReplyTooLargeDetail {
    /// Length of the complete encoded reply frame, including its header.
    pub bytes: u64,
    /// Maximum encoded frame length accepted by the transport:
    /// [`crate::TRANSPORT_FRAME_LIMIT`].
    pub limit: u64,
    pub subject: ReplyTooLargeSubject,
}

impl ReplyTooLargeDetail {
    pub fn new(bytes: u64, limit: u64, subject: ReplyTooLargeSubject) -> Self {
        Self {
            bytes,
            limit,
            subject,
        }
    }
}

/// The indivisible item that made a `session.read` reply too large.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReplyTooLargeSubject {
    /// A raw transcript message, identified by its session and ordinal.
    Message { session: String, ordinal: u64 },
    /// A `run.result` or `run.status` answer for this run, made too large by
    /// its structured-output `value`, which is never cut short.
    Run { run_id: String },
    /// One entry of a run's `run.tool_calls` list, identified by its run and
    /// the model's id for the call (with its `call_key` when it has one,
    /// since a model id need not be unique), made too large by its `args`,
    /// which are never cut short.
    ToolCall {
        run_id: String,
        tool_call_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_key: Option<String>,
    },
}

/// `run.result` or `run.tool_calls` names a run the session does not have.
pub const UNKNOWN_RUN: &str = "unknown_run";

/// A template send names, in a `part_tag` slot, a part the request that
/// would carry it does not show (a compaction dropped it from the view, or
/// a revert removed it). The send has no text, so it is never delivered.
/// `detail` is [`TemplatePartGoneDetail`]. Terminal: the sender recomposes
/// with a part it can see. A runner refuses a send at admission with it
/// when the part is already gone; a queued send whose part goes before it
/// is delivered ends in the terminal send state of the same name
/// (`crate::send::states::TEMPLATE_PART_GONE`), as an expired one ends
/// `expired`.
pub const TEMPLATE_PART_GONE: &str = "template_part_gone";

/// The detail of a `template_part_gone` refusal: the template slot whose
/// part is gone.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct TemplatePartGoneDetail {
    pub slot: String,
}

impl TemplatePartGoneDetail {
    pub fn new(slot: impl Into<String>) -> Self {
        Self { slot: slot.into() }
    }
}

/// A `send.status` names a `send_id` the session has no record of for the
/// caller. Terminal: `send.status` writes nothing, so repeating the same
/// request cannot create the record and meets the same refusal. A malformed
/// request is `invalid_params` instead.
pub const UNKNOWN_SEND: &str = "unknown_send";

/// The runner accepted this send once, and the store that held its receipt was
/// exchanged since, by a restore or its undo. Nobody can say what became of the
/// send. Terminal: it is never delivered again under the same `send_id`.
/// `tool_result_reasons::OUTCOME_UNKNOWN` is the same word in a tool's result.
pub const SEND_OUTCOME_UNKNOWN: &str = "outcome_unknown";

/// The session's context is at or over its ceiling, so the runner will not
/// send the request. It refuses a `session.send` that would start or join a
/// run, writing nothing; a run already in progress that reaches the ceiling
/// at a step boundary ends in the run state of the same name instead
/// (`crate::run::states::CONTEXT_CEILING`). `detail` is
/// [`ContextCeilingDetail`].
///
/// It is not a model or provider failure: a caller that routes between
/// models must not charge backoff to the model or mark it unhealthy for it.
/// A provider's own overflow refusal is different: that run ends `error`
/// with the provider code `context_overflow`.
pub const CONTEXT_CEILING: &str = "context_ceiling";

/// Why the runner stopped at the ceiling: the `cause` of a
/// [`ContextCeilingDetail`]. Decoded as an open string; a consumer treats a
/// cause it does not know as a ceiling stop all the same.
pub mod context_ceiling_causes {
    /// The runner's chosen deadline for the over-limit ride elapsed at the
    /// ceiling without a view that made the request fit.
    pub const VIEW_TIMEOUT: &str = "view_timeout";
    /// The session has no compaction provider (none at setup), or its
    /// provider is unreachable at the ceiling.
    pub const PROVIDER_UNAVAILABLE: &str = "provider_unavailable";
    /// The request cannot fit the window even with the current view applied.
    pub const OVER_WINDOW: &str = "over_window";
    /// Every cause this role documents.
    pub const ALL: &[&str] = &[VIEW_TIMEOUT, PROVIDER_UNAVAILABLE, OVER_WINDOW];
}

/// The detail of a `context_ceiling` refusal, and of a run that ended in
/// the `context_ceiling` state: sizes in tokens, and why the runner stopped.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ContextCeilingDetail {
    /// The model's context window, in tokens.
    pub window: u64,
    /// The runner's estimate of the request's size, in tokens, when it
    /// stopped.
    pub size: u64,
    /// One of [`context_ceiling_causes`]; a cause this crate does not name
    /// is kept as the string received.
    pub cause: String,
}

impl ContextCeilingDetail {
    pub fn new(window: u64, size: u64, cause: impl Into<String>) -> Self {
        Self {
            window,
            size,
            cause: cause.into(),
        }
    }
}

/// The session's transcript has expired. Terminal, never retried. The
/// detail is [`ExpiredDetail`], not an empty never-written-session reply.
pub const EXPIRED: &str = "expired";

/// Detail of the named `expired` answer to a read of an expired session.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ExpiredDetail {
    /// Wall-clock expiry in milliseconds since the Unix epoch, not deletion time.
    pub expired_at_ms: u64,
}

impl ExpiredDetail {
    pub fn new(expired_at_ms: u64) -> Self {
        Self { expired_at_ms }
    }
}

/// Detail of the `invalid_params` refusal a runner returns when the `retention` field of a
/// `session.send` request is out of range.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RetentionInvalidDetail {
    pub field: String,
    /// Present for an above-maximum request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_seconds: Option<u64>,
}

impl RetentionInvalidDetail {
    pub fn new() -> Self {
        Self {
            field: "retention".into(),
            max_seconds: None,
        }
    }
    pub fn with_max_seconds(mut self, max_seconds: u64) -> Self {
        self.max_seconds = Some(max_seconds);
        self
    }
}

impl Default for RetentionInvalidDetail {
    fn default() -> Self {
        Self::new()
    }
}

/// A send reused a `send_id` with a different payload or delivery mode, or
/// a `session.adopt` reused one with another plan. `detail.field` names the
/// first field that differs, for example `delivery` or `plan`.
pub const SEND_ID_REUSE: &str = "send_id_reuse";
/// A selected turn did not name the model the person chose for the session.
pub const SELECTION_CHANGED: &str = "selection_changed";
/// The runner cannot prove the named send was never delivered (§9.39).
pub const REPLACED_SEND_UNPROVEN: &str = "replaced_send_unproven";
/// A promotion request id was reused for another send. Detail: `{field: "send_id"}`.
pub const REQUEST_ID_REUSE: &str = "request_id_reuse";
/// The operation is not supported by this runner or the session's harness.
pub const UNSUPPORTED: &str = "unsupported";

/// A retry of a durably retracted send. Nothing is written and it never starts.
pub const SEND_RETRACTED: &str = "send_retracted";

/// A send whose delivery mode (`queue` when absent) the runner does not
/// declare as a capability group. `detail.delivery` names the mode. Nothing
/// was written, and the send is never delivered in another mode instead.
pub const DELIVERY_UNSUPPORTED: &str = "delivery_unsupported";

/// A send requests a reasoning mode the runner does not serve. A permanent
/// refusal before any run record, naming the mode in `detail.reasoning_mode`.
pub const REASONING_MODE_UNSUPPORTED: &str = "reasoning_mode_unsupported";

/// A send into a session whose last run is paused, other than the paused
/// run's own retry or an interrupt. Nothing was written.
pub const RUN_PAUSED: &str = "run_paused";

/// The caller is not allowed to create or drive the session. Scoped creation
/// requires the owner on a plain scope, excludes the owner on a run scope,
/// and follows the runner's optional flow/run start policy.
pub const SCOPE_OWNER_MISMATCH: &str = "scope_owner_mismatch";

/// A scoped send's attested opener differs from the session's frozen sender.
/// Nothing was written; `detail.field` is `sender`.
pub const SCOPE_SENDER_MISMATCH: &str = "scope_sender_mismatch";
/// A scoped send's flow id differs from the session's frozen flow id.
/// Nothing was written; `detail.field` is `flow_id`.
pub const SCOPE_FLOW_ID_MISMATCH: &str = "scope_flow_id_mismatch";
/// A scoped send's run id differs from the session's frozen run id.
/// Nothing was written; `detail.field` is `run_id`.
pub const SCOPE_RUN_ID_MISMATCH: &str = "scope_run_id_mismatch";
/// A scoped send's agent id differs from the session's frozen agent id.
/// Nothing was written; `detail.field` is `agent_id`.
pub const SCOPE_AGENT_ID_MISMATCH: &str = "scope_agent_id_mismatch";

/// Wire names for scoped-send refusal details, in mismatch precedence order.
pub mod scope_mismatch_fields {
    pub const SENDER: &str = "sender";
    pub const FLOW_ID: &str = "flow_id";
    pub const RUN_ID: &str = "run_id";
    pub const AGENT_ID: &str = "agent_id";
}

/// A scoped send into a session recorded without a scope that cannot adopt
/// the stamped one. `detail` is `no_recorded_principal` or
/// `principal_mismatch {recorded}`.
pub const SCOPE_ADOPTION_REFUSED: &str = "scope_adoption_refused";

/// A send under a scope on a daemon that lacks scopes. Nothing was written.
pub const SCOPE_UNSUPPORTED: &str = "scope_unsupported";

/// Admission could not fetch a required plan item within its deadline.
/// `detail.provider` names it. Nothing was written. Retryable.
pub const FETCH_UNAVAILABLE: &str = "fetch_unavailable";

/// A preset-less system-text item's provider lacks `system-text-default/v1`.
/// `detail.provider` names the module id. Terminal, never timed; nothing is
/// written or forwarded.
pub const SYSTEM_TEXT_PRESET_REQUIRED: &str = "system_text_preset_required";

/// The provider module id whose system-text item still requires a preset.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SystemTextPresetRequiredDetail {
    pub provider: String,
}

impl SystemTextPresetRequiredDetail {
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
        }
    }
}

/// Admission found fetched items that disagree with the plan's composition.
/// `detail.differences` names them. Nothing was written. The starter
/// preflights again and retries once with a new plan, never the same one.
pub const PLAN_STALE: &str = "plan_stale";

/// Admission found tools with the same model-facing name.
/// `detail` is [`ToolNameCollisionDetail`]. Nothing was written.
pub const TOOL_NAME_COLLISION: &str = "tool_name_collision";

/// A later send carried a plan that differs from the session's frozen plan,
/// or a `session.adopt` carried a plan other than the one the runner applied
/// when the host started the session. `detail` is [`PlanDriftDetail`].
/// Nothing was applied. Terminal: never retried with the same request.
pub const PLAN_DRIFT: &str = "plan_drift";

/// The identities of the frozen and sent plans in a `plan_drift` refusal.
/// Identities only, never plan content.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct PlanDriftDetail {
    /// Absent when the session's first episode had no plan, or, on
    /// `session.adopt`, when the runner applied no plan at host start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<String>,
    pub sent: String,
}

impl PlanDriftDetail {
    pub fn new(frozen: Option<String>, sent: impl Into<String>) -> Self {
        Self {
            frozen,
            sent: sent.into(),
        }
    }
}

/// The model-facing name and every provider that offered it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ToolNameCollisionDetail {
    pub name: String,
    pub providers: Vec<String>,
}

/// A steered or queued send whose PreUser hook was unavailable under
/// `on_unavailable: refuse`. Nothing was written.
pub const PRE_USER_UNAVAILABLE: &str = "pre_user_unavailable";

/// The runner could not answer now for a reason that may clear by itself
/// (a provider or store briefly unavailable). Retryable.
pub const TRANSIENT: &str = "transient";

/// The runner's host cannot start sessions until an operator fixes invalid
/// configuration or an unsupported version. Not automatically retryable.
/// `detail.host_error` carries the host's own code. Host start writes nothing.
pub const HOST_UNAVAILABLE: &str = "host_unavailable";

/// The scope's owner has not yet synced the scope after a daemon restart.
/// Retryable, with backoff, within the caller's hold bound.
pub const SCOPE_NOT_SYNCED: &str = "scope_not_synced";

/// A `session.refresh` or `session.refresh_policy` names a policy whose rung
/// the session does not support for a surface the change touches. Refused
/// when the policy is set; nothing was written. `detail` is
/// `session_change::RungUnsupportedDetail`.
pub const RUNG_UNSUPPORTED: &str = "rung_unsupported";

/// A `session.refresh_policy` names a generation that is no longer the
/// pending one, because the runner has since accepted a later refresh.
/// Nothing was written. `detail` is
/// `session_change::PendingSupersededDetail`.
pub const PENDING_SUPERSEDED: &str = "pending_superseded";

/// A `session.refresh_policy` names a generation a prefix rebuild or an
/// append has already applied, so there is no pending change left for the
/// policy to govern. Nothing was written. `detail` is
/// `session_change::AlreadyAppliedDetail`.
pub const ALREADY_APPLIED: &str = "already_applied";

/// A `session.refresh` names a generation at or below the highest one the
/// runner accepted, and is not an identical repeat of an accepted refresh
/// (the same generation, plan identity, policy and `refetch`). `detail` is
/// `session_change::GenerationStaleDetail`. Nothing was written.
pub const GENERATION_STALE: &str = "generation_stale";

/// A `session.refresh` plan names a tool outside the tool set the host fixed
/// when it started (OpenCode registers each tool's name, description and
/// input schema then). A tool is inside only with an identical definition, so
/// a changed description or schema under a kept name is outside too.
/// `detail` is `session_change::ToolOutsideHostSetDetail`. Terminal; nothing
/// was written.
pub const TOOL_OUTSIDE_HOST_SET: &str = "tool_outside_host_set";

/// The refusals only the `session_change` group's ops answer. A refresh can
/// also meet admission's `fetch_unavailable`, `plan_stale` and
/// `tool_name_collision`, and a `send_id` reused with another body meets
/// `send_id_reuse`.
pub const SESSION_CHANGE_CODES: &[&str] = &[
    RUNG_UNSUPPORTED,
    PENDING_SUPERSEDED,
    ALREADY_APPLIED,
    GENERATION_STALE,
    TOOL_OUTSIDE_HOST_SET,
];

/// A first send or adopt omitted a required session policy. Nothing was written.
pub const RETENTION_REQUIRED: &str = "retention_required";
/// A later policy differs from the starter's frozen policy; detail carries `frozen`.
pub const RETENTION_CONFLICT: &str = "retention_conflict";
/// Release is pending. Retryable after deletion, when a send starts a new incarnation.
pub const SESSION_RELEASED: &str = "session_released";
/// An agent-data move released the session here. Not retryable on this computer;
/// the name cannot reincarnate until move-back activation clears the refusal.
/// Optional detail: [`crate::session_retention::SessionHeldElsewhereDetail`].
pub const SESSION_HELD_ELSEWHERE: &str = "session_held_elsewhere";
/// A session move blocks sends to this session without writing anything.
/// Keep the message for retry, and target the new session once the move commits.
pub const SESSION_MOVING: &str = "session_moving";
/// The session's harness has no program on this computer. Nothing was recorded;
/// `message` is a sentence for a person, and `detail.subject.harness` names the
/// harness. Waiting alone doesn't help, but the same request with the same
/// `send_id` or `request_key` goes on once a program is installed.
pub const HARNESS_NOT_INSTALLED: &str = "harness_not_installed";
/// Like [`HARNESS_NOT_INSTALLED`], when the only copy on this computer is known
/// not to work. `message` gives the reason. With [`CAUSE_SWITCHED_OFF`] as
/// `detail.cause`, nothing is broken.
pub const HARNESS_BROKEN: &str = "harness_broken";
/// `detail.cause` of [`HARNESS_BROKEN`] when the person switched the harness off
/// in the settings. The chat goes on once it is switched on again. Other causes
/// can come; read an unknown one as a broken program.
pub const CAUSE_SWITCHED_OFF: &str = "switched_off";
/// Single-session backup is unavailable; detail carries `reason`.
pub const BACKUP_UNSUPPORTED: &str = "backup_unsupported";
/// A conditional `session.release` whose `expect` no longer matches the
/// session's head. Nothing was recorded; read the head again and decide again.
/// Detail: [`crate::session_retention::RevisionChangedDetail`].
pub const REVISION_CHANGED: &str = "revision_changed";
/// A conditional `session.release` while a run is active or paused or a send
/// is queued. Nothing was recorded; read the head again and decide again.
/// Detail: [`crate::session_retention::RunActiveDetail`].
pub const RUN_ACTIVE: &str = "run_active";

/// The fork is unknown, foreign, expired or revoked.
pub const UNKNOWN_FORK: &str = "unknown_fork";
/// The fork has ended; stored answers remain replayable.
pub const FORK_ENDED: &str = "fork_ended";
/// An ask is already in flight on this fork. Retryable.
pub const FORK_BUSY: &str = "fork_busy";
/// A completed ask id was reused with a different question.
pub const ASK_ID_REUSE: &str = "ask_id_reuse";
/// No served base exists, or its exact request bytes cannot be rebuilt.
pub const FORK_BASE_UNAVAILABLE: &str = "fork_base_unavailable";
/// The session or storage cannot serve forks cheaply.
pub const FORK_UNSUPPORTED: &str = "fork_unsupported";
/// Routing cannot currently supply the frozen head credential and tier. Retryable.
pub const FORK_ACCOUNT_HELD: &str = "fork_account_held";
/// Routing permanently refused the fork's admission.
pub const FORK_ACCOUNT_BLOCKED: &str = "fork_account_blocked";
/// `session.stop_all` couldn't make the turn's end durable within its budget. No
/// provider was asked and no reply is stored. Retryable with the same `request_id`,
/// which goes on where this one stopped.
pub const STOP_ALL_TURN_NOT_ENDED: &str = "stop_all_turn_not_ended";
/// A `session.stop_all` that was refused [`STOP_ALL_TURN_NOT_ENDED`] came again,
/// and the session has begun a later turn since. Nothing was stopped; the later
/// turn needs a new request.
pub const STOP_ALL_SUPERSEDED: &str = "stop_all_superseded";

/// A harness move op for a harness this runner doesn't list in `exports` or
/// `imports` (§9.29). Detail: `harness`.
pub const HARNESS_MOVE_UNSUPPORTED: &str = "harness_move_unsupported";
/// A harness move op from a caller other than the session's owner, or a
/// package or media read from anyone but the named reader and the owner.
/// Nothing was read.
pub const HARNESS_MOVE_NOT_PERMITTED: &str = "harness_move_not_permitted";
/// A move `request_key` reused with a different move request.
pub const HARNESS_MOVE_KEY_REUSED: &str = "harness_move_key_reused";
/// `harness_move.export` on a session that isn't frozen and idle. Retryable
/// once `harness_move.freeze` answers `idle: true`.
pub const HARNESS_MOVE_NOT_FROZEN: &str = "harness_move_not_frozen";
/// The export's `through_mid` isn't the session's newest message. Detail:
/// `newest_mid`.
pub const HARNESS_MOVE_SOURCE_ADVANCED: &str = "harness_move_source_advanced";
/// A message has no compaction notice ordinal, so it can't carry
/// `source_entry`; no package was written. Detail: `mid`.
pub const HARNESS_MOVE_ENTRY_UNNUMBERED: &str = "harness_move_entry_unnumbered";
/// A page read or import names a package that is unknown, released, aborted
/// or past its 24 hours.
pub const HARNESS_MOVE_PACKAGE_GONE: &str = "harness_move_package_gone";
/// Import found a digest mismatch, an unknown `format` or a malformed line;
/// nothing was staged. Detail: `reason`, `line?`.
pub const HARNESS_MOVE_PACKAGE_INVALID: &str = "harness_move_package_invalid";
/// Import couldn't reach the source runner to read the package. Retryable
/// with the same request.
pub const HARNESS_MOVE_SOURCE_UNAVAILABLE: &str = "harness_move_source_unavailable";
/// The kept part was deleted, or its chat was (§9.44). Detail: `part`.
pub const KEPT_PART_GONE: &str = "kept_part_gone";
/// A document was asked for a part that can't be read now (§9.44). Detail: `code`.
pub const KEPT_PART_UNREADABLE: &str = "kept_part_unreadable";
/// A read before the document is ready (§9.44). Detail: `retry_after_ms`.
pub const KEPT_PART_NOT_READY: &str = "kept_part_not_ready";
/// The document read isn't the one that the runner has now (§9.44). Detail: `part`.
pub const KEPT_PART_CHANGED: &str = "kept_part_changed";
/// The disk can't hold the document and its work (§9.44). Detail: `needed_bytes`, `free_bytes`.
pub const KEPT_PART_NO_SPACE: &str = "kept_part_no_space";
/// The bytes of a media item no longer exist at the source (§9.29.5).
pub const HARNESS_MOVE_MEDIA_GONE: &str = "harness_move_media_gone";
/// `harness_move.freeze` while an agent-data cut holds the session.
/// Retryable after the agent-data move ends.
pub const HARNESS_MOVE_CONFLICT: &str = "harness_move_conflict";
/// `harness_move.abort` after the coordinator started the new session.
pub const HARNESS_MOVE_STARTED: &str = "harness_move_started";

pub const SEALED_HISTORY_REQUIRED: &str = "sealed_history_required";
pub const SEALED_HISTORY_UNAVAILABLE: &str = "sealed_history_unavailable";
pub const HARNESS_MOVE_NUMBERING_DIFFERS: &str = "harness_move_numbering_differs";
pub const MESSAGE_ID_REPEATED: &str = "message_id_repeated";
pub const UNDO_PAST_SEALED: &str = "undo_past_sealed";
pub const SESSION_LEFT: &str = "session_left";
pub const SESSION_NOT_FROZEN: &str = "session_not_frozen";
pub const SEALED_PART_IN_USE: &str = "sealed_part_in_use";
pub const SEALED_HISTORY_NOT_REQUESTED: &str = "sealed_history_not_requested";
pub const SEALED_PART_UNREADABLE: &str = "sealed_part_unreadable";
pub const SEALED_HISTORY_NOT_CARRIED: &str = "sealed_history_not_carried";
/// The `reason` of `participant_failed` when an incoming part neither equals nor
/// continues what this computer has of it (contract §9.31.7). Not a runner refusal.
pub const SEALED_PART_DIFFERS: &str = "sealed_part_differs";

pub mod sealed_part_reasons {
    pub const KEY_UNAVAILABLE: &str = "key_unavailable";
    pub const IO: &str = "io";
    pub const MISSING: &str = "missing";
    pub const DAMAGED: &str = "damaged";
    pub const UNSUPPORTED: &str = "unsupported";
    pub const MISMATCH: &str = "mismatch";
}

/// A sealed-history refusal's code and optional detail, for the transport's
/// error envelope. The transport supplies the human-readable message.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SealedHistoryRefusal {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl SealedHistoryRefusal {
    fn new(code: &str, detail: Option<Value>) -> Self {
        Self {
            code: code.into(),
            detail,
        }
    }

    pub fn sealed_history_required() -> Self {
        Self::new(SEALED_HISTORY_REQUIRED, None)
    }
    pub fn sealed_history_unavailable(reason: &str) -> Self {
        Self::new(
            SEALED_HISTORY_UNAVAILABLE,
            Some(serde_json::json!({"reason": reason})),
        )
    }
    pub fn harness_move_numbering_differs(source_entry: u64) -> Self {
        Self::new(
            HARNESS_MOVE_NUMBERING_DIFFERS,
            Some(serde_json::json!({"source_entry": source_entry})),
        )
    }
    pub fn message_id_repeated(mid: &str) -> Self {
        Self::new(MESSAGE_ID_REPEATED, Some(serde_json::json!({"mid": mid})))
    }
    pub fn undo_past_sealed(through: &SealedThrough) -> Self {
        Self::new(
            UNDO_PAST_SEALED,
            Some(serde_json::json!({"through": through})),
        )
    }
    pub fn session_left() -> Self {
        Self::new(SESSION_LEFT, None)
    }
    pub fn session_not_frozen() -> Self {
        Self::new(SESSION_NOT_FROZEN, None)
    }
    pub fn sealed_part_in_use() -> Self {
        Self::new(SEALED_PART_IN_USE, None)
    }
    pub fn sealed_history_not_requested(through: &SealedThrough) -> Self {
        Self::new(
            SEALED_HISTORY_NOT_REQUESTED,
            Some(serde_json::json!({"through": through})),
        )
    }
    pub fn sealed_part_unreadable(through: &SealedThrough, reason: &str) -> Self {
        Self::new(
            SEALED_PART_UNREADABLE,
            Some(serde_json::json!({"through": through, "reason": reason})),
        )
    }
    pub fn sealed_history_not_carried() -> Self {
        Self::new(SEALED_HISTORY_NOT_CARRIED, None)
    }

    pub fn is_retryable(&self) -> bool {
        is_retryable_with_detail(&self.code, self.detail.as_ref())
    }
}

/// Send-time account selection could not supply an account. Nothing was sent.
pub const ACCOUNT_SELECTION_REFUSED: &str = "account_selection_refused";
/// The selected account's usage limit is exhausted. Nothing was sent.
pub const ACCOUNT_LIMIT_EXHAUSTED: &str = "account_limit_exhausted";
/// Routing refused the account choice and waiting cannot change it. Final.
pub const ACCOUNT_SELECTION_FINAL: &str = "account_selection_final";
/// Routing's in-flight capacity is occupied. Wait, never fail the work.
pub const CONCURRENCY_FULL: &str = "concurrency_full";

/// Every refusal code this role defines.
pub const CODES: &[&str] = &[
    UNKNOWN_FORK,
    FORK_ENDED,
    FORK_BUSY,
    ASK_ID_REUSE,
    FORK_BASE_UNAVAILABLE,
    FORK_UNSUPPORTED,
    FORK_ACCOUNT_HELD,
    FORK_ACCOUNT_BLOCKED,
    STOP_ALL_TURN_NOT_ENDED,
    STOP_ALL_SUPERSEDED,
    ACCOUNT_SELECTION_REFUSED,
    ACCOUNT_LIMIT_EXHAUSTED,
    ACCOUNT_SELECTION_FINAL,
    CONCURRENCY_FULL,
    RETENTION_REQUIRED,
    RETENTION_CONFLICT,
    SESSION_RELEASED,
    SESSION_HELD_ELSEWHERE,
    SESSION_MOVING,
    HARNESS_NOT_INSTALLED,
    HARNESS_BROKEN,
    BACKUP_UNSUPPORTED,
    REVISION_CHANGED,
    RUN_ACTIVE,
    UNKNOWN_REF,
    UNKNOWN_SESSION,
    UNKNOWN_UPLOAD,
    UPLOAD_NOT_COMMITTED,
    UPLOAD_GONE,
    UPLOAD_CHUNK_TOO_LARGE,
    UPLOAD_OFFSET_MISMATCH,
    UPLOAD_SIZE_MISMATCH,
    UPLOAD_SHA256_MISMATCH,
    MEDIA_UNSUPPORTED,
    MEDIA_TOO_LARGE,
    UNKNOWN_MEDIA,
    USER_COMMAND_COLLISION,
    UNKNOWN_USER_COMMAND,
    UNKNOWN_INVOCATION,
    NO_PERSON,
    USER_COMMANDS_UNSUPPORTED,
    INVALID_PARAMS,
    HISTORY_CHANGED,
    SERVED_BYTES_CHANGED,
    UNKNOWN_MID,
    UNKNOWN_CALL,
    UNKNOWN_TAG,
    CURSOR_EXPIRED,
    UNKNOWN_ORDINAL,
    REPLY_TOO_LARGE,
    NO_PLAN,
    CATALOG_WITHDRAWN,
    SPEND_LIMIT_REACHED,
    SPEND_CHECK_UNAVAILABLE,
    SPENDING_UNSETTLED,
    BILLING_OWNER_CHANGED,
    SCOPE_PARENT_PENDING,
    PROVIDER_NOT_SIGNED_IN,
    MODEL_UNKNOWN,
    TOO_LARGE,
    UNKNOWN_RUN,
    TEMPLATE_PART_GONE,
    UNKNOWN_SEND,
    SEND_OUTCOME_UNKNOWN,
    CONTEXT_CEILING,
    EXPIRED,
    SEND_ID_REUSE,
    SELECTION_CHANGED,
    REPLACED_SEND_UNPROVEN,
    REQUEST_ID_REUSE,
    UNSUPPORTED,
    SEND_RETRACTED,
    DELIVERY_UNSUPPORTED,
    REASONING_MODE_UNSUPPORTED,
    RUN_PAUSED,
    SCOPE_OWNER_MISMATCH,
    SCOPE_SENDER_MISMATCH,
    SCOPE_FLOW_ID_MISMATCH,
    SCOPE_RUN_ID_MISMATCH,
    SCOPE_AGENT_ID_MISMATCH,
    SCOPE_ADOPTION_REFUSED,
    SCOPE_UNSUPPORTED,
    FETCH_UNAVAILABLE,
    SYSTEM_TEXT_PRESET_REQUIRED,
    PLAN_STALE,
    TOOL_NAME_COLLISION,
    PLAN_DRIFT,
    PRE_USER_UNAVAILABLE,
    TRANSIENT,
    HOST_UNAVAILABLE,
    SCOPE_NOT_SYNCED,
    RUNG_UNSUPPORTED,
    PENDING_SUPERSEDED,
    ALREADY_APPLIED,
    GENERATION_STALE,
    TOOL_OUTSIDE_HOST_SET,
    HARNESS_MOVE_UNSUPPORTED,
    HARNESS_MOVE_NOT_PERMITTED,
    HARNESS_MOVE_KEY_REUSED,
    HARNESS_MOVE_NOT_FROZEN,
    HARNESS_MOVE_SOURCE_ADVANCED,
    HARNESS_MOVE_ENTRY_UNNUMBERED,
    HARNESS_MOVE_PACKAGE_GONE,
    HARNESS_MOVE_PACKAGE_INVALID,
    HARNESS_MOVE_SOURCE_UNAVAILABLE,
    HARNESS_MOVE_MEDIA_GONE,
    KEPT_PART_GONE,
    KEPT_PART_UNREADABLE,
    KEPT_PART_NOT_READY,
    KEPT_PART_CHANGED,
    KEPT_PART_NO_SPACE,
    HARNESS_MOVE_CONFLICT,
    HARNESS_MOVE_STARTED,
    SEALED_HISTORY_REQUIRED,
    SEALED_HISTORY_UNAVAILABLE,
    HARNESS_MOVE_NUMBERING_DIFFERS,
    MESSAGE_ID_REPEATED,
    UNDO_PAST_SEALED,
    SESSION_LEFT,
    SESSION_NOT_FROZEN,
    SEALED_PART_IN_USE,
    SEALED_HISTORY_NOT_REQUESTED,
    SEALED_PART_UNREADABLE,
    SEALED_HISTORY_NOT_CARRIED,
];

/// Whether a runner's refusal is retryable with the same request, or a run
/// error's `provider_code` with the same words in a new send. Route
/// refusals the daemon itself classifies as retryable on open (module
/// reloading or warming, target unavailable) are the transport's to judge
/// and are not listed here. This checks only the outer error code; use
/// [`is_retryable_with_detail`] for sealed part reads. Work holds are
/// separate: see [`is_wait`].
pub fn is_retryable(code: &str) -> bool {
    matches!(
        code,
        TRANSIENT
            | FETCH_UNAVAILABLE
            | SCOPE_NOT_SYNCED
            | SESSION_RELEASED
            | SESSION_MOVING
            | FORK_BUSY
            | FORK_ACCOUNT_HELD
            | STOP_ALL_TURN_NOT_ENDED
            | HARNESS_MOVE_NOT_FROZEN
            | HARNESS_MOVE_SOURCE_UNAVAILABLE
            | HARNESS_MOVE_CONFLICT
            | KEPT_PART_NOT_READY
            | CATALOG_WITHDRAWN
            | SPEND_CHECK_UNAVAILABLE
            | SPENDING_UNSETTLED
            | SCOPE_PARENT_PENDING
            | provider_codes::CREDENTIAL_VAULT_UNAVAILABLE
    )
}

/// Retry advice for a full refusal. For an unreadable sealed part, only a
/// temporarily unavailable key or an I/O failure allows a retry. For a plan item
/// that wasn't fetched, the provider's own `retryable` counts where it's given.
pub fn is_retryable_with_detail(code: &str, detail: Option<&Value>) -> bool {
    if code == SEALED_PART_UNREADABLE {
        matches!(
            detail
                .and_then(|detail| detail.get("reason"))
                .and_then(Value::as_str),
            Some(sealed_part_reasons::KEY_UNAVAILABLE | sealed_part_reasons::IO)
        )
    } else if code == FETCH_UNAVAILABLE {
        // A provider that refused the fetch says whether asking again can help.
        detail
            .and_then(|detail| detail.get("retryable"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    } else {
        is_retryable(code)
    }
}

/// Whether a send refusal's outer code or a run error's `provider_code` means
/// waiting for an account, never failing the work. Honor the named time for
/// that account, or use backoff when none is given; a different account may
/// resume at once. A send-time refusal's time binds the whole eligible pool.
/// After a run ends, continue with a new send saying the previous run ended,
/// whether or not any step ran. Repeat the original send only when known not
/// to have begun a run. Unpinned work may move to another model; pinned work
/// waits. Neither `class` nor nested diagnostic detail decides the outcome.
/// Capacity waits are deliberately excluded: a run held for capacity is not
/// held for that account's usage limit. Use [`is_wait`] for all work holds.
pub fn is_account_wait(code: &str) -> bool {
    matches!(code, ACCOUNT_SELECTION_REFUSED | ACCOUNT_LIMIT_EXHAUSTED)
}

/// Whether an admission refusal's outer code or a run error's `provider_code`
/// means wait, never fail the work. Includes account waits and routing capacity;
/// diagnostic detail and error class never decide. Capacity waits retry at the
/// router's reset time; a paused run resumes itself without changing accounts.
pub fn is_wait(code: &str) -> bool {
    is_account_wait(code) || code == CONCURRENCY_FULL
}

/// Shared terminal-error party mapping (§6.1). Only `provider_code` decides;
/// diagnostic classes, status and text never turn an ending into a retry.
pub fn expected_party(error: &crate::run::RunError) -> crate::awaits::AwaitParty {
    use crate::awaits::AwaitParty;
    if is_wait(&error.provider_code) || is_retryable(&error.provider_code) {
        AwaitParty::Caller
    } else if error.provider_code == "auth_required" {
        AwaitParty::Person
    } else {
        AwaitParty::Nobody
    }
}

#[cfg(test)]
#[test]
fn spend_limit_reached_is_terminal_for_the_send_and_names_one_code() {
    assert_eq!(SPEND_LIMIT_REACHED, "spend_limit_reached");
    assert_eq!(
        SPEND_LIMIT_REACHED,
        cortexkit_role_budget::SPEND_LIMIT_REACHED
    );
    assert_eq!(provider_codes::SPEND_LIMIT_REACHED, SPEND_LIMIT_REACHED);
    assert_eq!(crate::send::REASON_SPEND_LIMIT_REACHED, SPEND_LIMIT_REACHED);
    assert!(CODES.contains(&SPEND_LIMIT_REACHED));
    assert!(provider_codes::CODES.contains(&SPEND_LIMIT_REACHED));
    assert!(!is_retryable(SPEND_LIMIT_REACHED));
    assert!(!is_account_wait(SPEND_LIMIT_REACHED));
    assert!(!is_wait(SPEND_LIMIT_REACHED));
}

#[test]
fn provider_error_has_default_party() {
    let error = crate::run::RunError::new(
        "transient",
        "provider failed",
        provider_codes::PROVIDER_ERROR,
    );
    assert_eq!(provider_codes::PROVIDER_ERROR, "provider_error");
    assert_eq!(expected_party(&error), crate::awaits::AwaitParty::Nobody);
    let unknown = crate::run::RunError::new("transient", "provider failed", "unknown");
    assert_eq!(expected_party(&error), expected_party(&unknown));
}

/// Account-wait time under §12's precedence. `since_ms` is the observation
/// time for a relative delay. Unknown, invalid or already-past times are omitted.
pub fn account_wait_next_ms(error: &crate::run::RunError, since_ms: u64) -> Option<u64> {
    let next = match error.retry_after_secs {
        Some(seconds) if seconds.is_finite() && seconds >= 0.0 => {
            Some(since_ms.saturating_add((seconds * 1000.0).ceil() as u64))
        }
        _ => error.resets_at_ms,
    };
    next.filter(|next| *next >= since_ms)
}

/// Build the common terminal-error ending from its observed time. Runners must
/// omit a `next_ms` that has passed by the time they serve the answer.
pub fn ending_awaits(error: &crate::run::RunError, since_ms: u64) -> crate::awaits::RunAwaits {
    let mut wait = crate::awaits::RunAwaits::new(expected_party(error), since_ms);
    if is_wait(&error.provider_code) {
        wait.next_ms = account_wait_next_ms(error, since_ms);
    }
    if wait.party == crate::awaits::AwaitParty::Person {
        wait.person = Some(crate::awaits::AwaitPerson::new(
            crate::awaits::AwaitAction::SignIn,
        ));
    }
    wait
}

/// The field an `invalid_params`, `send_id_reuse`, `request_id_reuse`, or
/// scoped-send mismatch refusal names, or `None` for any other code or a
/// detail without `field`.
pub fn refused_field<'a>(code: &str, detail: Option<&'a Value>) -> Option<&'a str> {
    if !matches!(
        code,
        INVALID_PARAMS
            | SEND_ID_REUSE
            | REQUEST_ID_REUSE
            | SCOPE_SENDER_MISMATCH
            | SCOPE_FLOW_ID_MISMATCH
            | SCOPE_RUN_ID_MISMATCH
            | SCOPE_AGENT_ID_MISMATCH
    ) {
        return None;
    }
    detail?.get("field")?.as_str()
}

/// Reasons a runner writes on a tool call's error result. Where the reason
/// sits inside a message body is the runner's message schema.
pub mod tool_result_reasons {
    /// The tool ran, but its model-visible output was discarded whole.
    pub const TOOL_RESULT_TOO_LARGE: &str = "tool_result_too_large";
    /// The session input-token cap stopped the call before dispatch.
    pub const BUDGET_EXHAUSTED: &str = super::BUDGET_EXHAUSTED;
    /// The call shared a step with a `submit_result` call, which ended the
    /// run before any call of that step was dispatched.
    pub const SKIPPED_AFTER_SUBMIT: &str = "skipped_after_submit";
    /// The session's context reached its ceiling at a step boundary, which
    /// ended the run `context_ceiling` before the call was dispatched.
    pub const CONTEXT_CEILING: &str = super::CONTEXT_CEILING;
    /// The call had a durable dispatch intent and no result when the runner
    /// restarted: it may or may not have run. Never re-dispatched.
    pub const OUTCOME_UNKNOWN: &str = "outcome_unknown";
    /// A PreTool validate hook denied the call.
    pub const PRE_TOOL_DENIED: &str = "pre_tool_denied";
    /// A PreTool hook under `on_unavailable: refuse` was unavailable.
    pub const PRE_TOOL_UNAVAILABLE: &str = "pre_tool_unavailable";
    /// A human declined the call at the approve phase.
    pub const PRE_TOOL_DECLINED: &str = "pre_tool_declined";
    /// The approve-phase question expired under `on_expiry: deny`.
    pub const PRE_TOOL_EXPIRED: &str = "pre_tool_expired";
    /// The call executed, and a PostTool hook under `on_unavailable: refuse`
    /// was unavailable, so its output was withheld.
    pub const POST_TOOL_UNAVAILABLE: &str = "post_tool_unavailable";
    /// The call was never sent: its route closed under a drained scope.
    pub const ROUTE_DRAINED: &str = "route_drained";
    /// The step reached its output limit before the call's arguments were complete.
    pub const ARGUMENTS_INCOMPLETE: &str = "arguments_incomplete";

    /// Every tool-result reason this module names. Runners may define others.
    pub const REASONS: &[&str] = &[
        TOOL_RESULT_TOO_LARGE,
        BUDGET_EXHAUSTED,
        SKIPPED_AFTER_SUBMIT,
        CONTEXT_CEILING,
        OUTCOME_UNKNOWN,
        PRE_TOOL_DENIED,
        PRE_TOOL_UNAVAILABLE,
        PRE_TOOL_DECLINED,
        PRE_TOOL_EXPIRED,
        POST_TOOL_UNAVAILABLE,
        ROUTE_DRAINED,
        ARGUMENTS_INCOMPLETE,
    ];
}

/// Named `cause` values for refusals and run errors. Causes remain open strings
/// so future values can be decoded.
/// Structured `causes` entries are separate; see the crate's top-level `causes` module.
pub mod causes {
    /// The model list is trusted, but it is not the list this run or side
    /// question was prepared with. New work succeeds at once (§14.8).
    pub const MODEL_LIST_REPLACED: &str = "model_list_replaced";
    /// Neither the trust record nor the model catalog can say whether the list
    /// is trusted (§14.8).
    pub const TRUST_RECORD_UNREADABLE: &str = "trust_record_unreadable";

    /// The model list is trusted again, but the runner could not read it yet, so
    /// a new or queued send did not run. The same words can work after a short
    /// wait (§14.8).
    pub const MODEL_LIST_REFRESH_FAILED: &str = "model_list_refresh_failed";
    /// The host cannot read an attachment carried by the send.
    pub const ATTACHMENT_UNREADABLE: &str = "attachment_unreadable";
    /// Invalid host configuration prevents the request.
    pub const HOST_CONFIGURATION_INVALID: &str = "host_configuration_invalid";
    /// The host version is unsupported.
    pub const HOST_VERSION_UNSUPPORTED: &str = "host_version_unsupported";
    /// The host's managed policy, an administrator's setting, forbids the request.
    pub const HOST_POLICY_REFUSED: &str = "host_policy_refused";
    /// The earlier spending check was for a different sign-in or cost. Nothing was sent.
    pub const SPENDING_PLACEMENT_CHANGED: &str = "spending_placement_changed";
}

/// Shared detail for the account-selection send refusals and `concurrency_full`.
/// The outer error code determines whether the caller waits, not this detail.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct AccountSelectionDetail {
    pub routing_code: String,
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_s: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<u64>,
    /// Routing's original detail, opaque to the reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_detail: Option<serde_json::Value>,
    /// An open string describing why the send was refused, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Routing's display snapshot. The caller does not schedule by it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::pool_reset::deserialize_optional"
    )]
    pub pool_reset: Option<crate::pool_reset::PoolReset>,
}

impl AccountSelectionDetail {
    pub fn new(routing_code: impl Into<String>, class: impl Into<String>) -> Self {
        Self {
            routing_code: routing_code.into(),
            class: class.into(),
            retry_after_s: None,
            retry_after_secs: None,
            decision_id: None,
            provider_code: None,
            resets_at_ms: None,
            routing_detail: None,
            cause: None,
            pool_reset: None,
        }
    }

    pub fn with_pool_reset(mut self, pool_reset: crate::pool_reset::PoolReset) -> Self {
        self.pool_reset = Some(pool_reset);
        self
    }

    pub fn with_cause(mut self, cause: impl Into<String>) -> Self {
        self.cause = Some(cause.into());
        self
    }
}

/// `provider_code` values a runner writes on a run that ends `error`
/// because of a provider the session depends on.
pub mod provider_codes {
    /// The provider failed or refused without a more specific named code.
    pub const PROVIDER_ERROR: &str = "provider_error";
    /// The host's managed policy, an administrator's setting, refused the
    /// request. Final, not retried. The policy's own code or name, if any,
    /// goes in `provider_detail_code`.
    pub const HOST_POLICY_REFUSED: &str = "host_policy_refused";
    /// Routing refused the caller's decision (including an expired decision).
    /// No model call or independent account allocation is permitted.
    pub const ROUTING_DECISION_REFUSED: &str = "routing_decision_refused";
    /// was recorded and no model call was made.
    /// A PreUser hook under `on_unavailable: refuse` was unavailable for a
    /// user turn.
    pub const PRE_USER_UNAVAILABLE: &str = "pre_user_unavailable";

    /// The request exceeds the model's context window.
    pub const CONTEXT_OVERFLOW: &str = "context_overflow";
    /// The model provider refused the request for its media and recovery did not
    /// get the step through. A permanent run error, not a context overflow.
    pub const MEDIA_LIMIT_EXCEEDED: &str = "media_limit_exceeded";
    /// The provider's output-token ceiling prevents a complete response.
    pub const OUTPUT_CEILING: &str = "output_ceiling";
    /// Three consecutive steps reached the output limit with an incomplete call.
    pub const OUTPUT_LIMIT: &str = "output_limit";
    /// The runner stopped a loop of identical calls with identical results.
    pub const TOOL_LOOP: &str = "tool_loop";
    /// The provider cut the reply at the persistent-reasoning deadline.
    /// A permanent run error that keeps the partial reply.
    pub const REASONING_DEADLINE: &str = "reasoning_deadline";
    /// The provider's response deadline ended the request.
    pub const RESPONSE_DEADLINE: &str = "response_deadline";
    /// The account's usage limit is exhausted.
    pub const ACCOUNT_LIMIT_EXHAUSTED: &str = super::ACCOUNT_LIMIT_EXHAUSTED;
    /// Routing temporarily refused the account choice. An account wait.
    pub const ACCOUNT_SELECTION_REFUSED: &str = super::ACCOUNT_SELECTION_REFUSED;
    /// Routing refused the account choice and waiting cannot change it. Final.
    pub const ACCOUNT_SELECTION_FINAL: &str = super::ACCOUNT_SELECTION_FINAL;
    pub const CONCURRENCY_FULL: &str = super::CONCURRENCY_FULL;
    /// The model list was withdrawn before the run's next request (§14.8).
    pub const CATALOG_WITHDRAWN: &str = super::CATALOG_WITHDRAWN;
    /// A person's spending limit stopped the run, which asked not to wait
    /// (`on_spend_limit: "refuse"`, §9.33). `detail` carries the `budget/v1`
    /// limit and `cause` is absent. Final for this send; not an account wait.
    pub const SPEND_LIMIT_REACHED: &str = super::SPEND_LIMIT_REACHED;
    pub const SPEND_CHECK_UNAVAILABLE: &str = super::SPEND_CHECK_UNAVAILABLE;
    pub const SPENDING_UNSETTLED: &str = super::SPENDING_UNSETTLED;
    /// The run never started, because it got no credential from a reloading
    /// credential vault within five minutes (§9). Retryable as a new send.
    pub const CREDENTIAL_VAULT_UNAVAILABLE: &str =
        super::run_error_classes::CREDENTIAL_VAULT_UNAVAILABLE;
    /// The session's scope has ended and none has taken its place, so the run
    /// can open no route any more (§9). Final; a new send under a live scope
    /// starts a new run.
    pub const SCOPE_ENDED: &str = "scope_ended";
    pub use super::{BILLING_OWNER_CHANGED, SCOPE_PARENT_PENDING};
    /// The account's billing or spending allowance is exhausted.
    pub const BILLING_EXHAUSTED: &str = "billing_exhausted";
    /// The provider served an account other than the run's frozen account.
    pub const ACCOUNT_CHANGED: &str = "account_changed";
    /// A provider content-policy refusal.
    pub const CYBER_POLICY: &str = "cyber_policy";
    /// A provider content-policy refusal.
    pub const BIO_POLICY: &str = "bio_policy";
    /// A provider content-policy refusal.
    pub const MISALIGNMENT_POLICY_VIOLATION: &str = "misalignment_policy_violation";
    /// The normalized safety finish, a provider policy refusal.
    pub const CONTENT_FILTER: &str = "content_filter";
    /// Access terminated: the seat cannot run.
    pub const ACCESS_TERMINATED_ERROR: &str = "access_terminated_error";
    /// Nobody this computer trusts signed the certificate, usually because a
    /// program or a company network inspects encrypted connections. Final; the
    /// request was never sent.
    pub const TLS_UNTRUSTED: &str = "tls_untrusted";
    /// The certificate has expired, or this computer's clock is wrong. Final;
    /// the request was never sent.
    pub const TLS_EXPIRED: &str = "tls_expired";
    /// The certificate belongs to another address, as behind a Wi-Fi that wants
    /// a sign-in first. Final; the request was never sent.
    pub const TLS_WRONG_HOST: &str = "tls_wrong_host";
    /// The proxy that is set on this computer can't be reached or doesn't
    /// answer. Transient; the request was never sent. The message may name the
    /// proxy's host and port, never a name or password for it.
    pub const PROXY_UNREACHABLE: &str = "proxy_unreachable";
    /// The proxy doesn't connect to this server. Final; the request was never
    /// sent.
    pub const PROXY_REFUSED: &str = "proxy_refused";
    /// The proxy wants a sign-in that it didn't get, such as with the status
    /// 407. Final; the request was never sent.
    pub const PROXY_WANTS_SIGN_IN: &str = "proxy_wants_sign_in";
    /// No active key or sign-in is left for the provider of the run's model.
    /// Final; the request was never sent.
    pub const PROVIDER_NOT_SIGNED_IN: &str = super::PROVIDER_NOT_SIGNED_IN;
    /// The runner's model list has no such model. Final; the request was never
    /// sent.
    pub const MODEL_UNKNOWN: &str = super::MODEL_UNKNOWN;
    /// A queued send's run couldn't start with the session's parameters. Today
    /// that is only a folder that isn't there, with
    /// [`super::WorkdirMissingDetail`]. Final; the request was never sent.
    pub const INVALID_PARAMS: &str = super::INVALID_PARAMS;
    /// Read-only legacy alias. Runners must emit `billing_exhausted` instead.
    pub const INSUFFICIENT_QUOTA: &str = "insufficient_quota";

    /// Normalize recorded legacy codes for consumer decisions, preserving
    /// unknown codes verbatim. This does not rewrite stored run errors.
    pub fn normalize(code: &str) -> &str {
        if code == INSUFFICIENT_QUOTA {
            BILLING_EXHAUSTED
        } else {
            code
        }
    }

    /// Every provider code this role names; providers may define others.
    pub const CODES: &[&str] = &[
        PROVIDER_ERROR,
        HOST_POLICY_REFUSED,
        ROUTING_DECISION_REFUSED,
        PRE_USER_UNAVAILABLE,
        CONTEXT_OVERFLOW,
        MEDIA_LIMIT_EXCEEDED,
        OUTPUT_CEILING,
        OUTPUT_LIMIT,
        TOOL_LOOP,
        REASONING_DEADLINE,
        RESPONSE_DEADLINE,
        ACCOUNT_LIMIT_EXHAUSTED,
        ACCOUNT_SELECTION_REFUSED,
        ACCOUNT_SELECTION_FINAL,
        CONCURRENCY_FULL,
        CATALOG_WITHDRAWN,
        SPEND_LIMIT_REACHED,
        SPEND_CHECK_UNAVAILABLE,
        SPENDING_UNSETTLED,
        CREDENTIAL_VAULT_UNAVAILABLE,
        SCOPE_ENDED,
        BILLING_OWNER_CHANGED,
        SCOPE_PARENT_PENDING,
        PROVIDER_NOT_SIGNED_IN,
        MODEL_UNKNOWN,
        INVALID_PARAMS,
        BILLING_EXHAUSTED,
        ACCOUNT_CHANGED,
        CYBER_POLICY,
        BIO_POLICY,
        MISALIGNMENT_POLICY_VIOLATION,
        CONTENT_FILTER,
        ACCESS_TERMINATED_ERROR,
        TLS_UNTRUSTED,
        TLS_EXPIRED,
        TLS_WRONG_HOST,
        PROXY_UNREACHABLE,
        PROXY_REFUSED,
        PROXY_WANTS_SIGN_IN,
        INSUFFICIENT_QUOTA,
    ];
}

/// A request-wide media limit named in a run error or a compaction ride.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MediaLimit {
    Count,
    LongEdgeAbove,
    RequestBytes,
}

/// Detail for a `media_limit_exceeded` run error when the broken limit is known.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MediaLimitExceededDetail {
    pub limit: MediaLimit,
}

impl MediaLimitExceededDetail {
    pub fn new(limit: MediaLimit) -> Self {
        Self { limit }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectors;

    #[test]
    fn a_refused_fetch_is_repeated_only_where_its_provider_allows_it() {
        let retry =
            |detail: Option<Value>| is_retryable_with_detail(FETCH_UNAVAILABLE, detail.as_ref());
        let refused = |retryable: bool| {
            serde_json::json!({
                "provider": "example", "reason": "refused", "op": "tool.catalog",
                "provider_code": "invalid_answer", "retryable": retryable
            })
        };
        assert!(!retry(Some(refused(false))));
        assert!(retry(Some(refused(true))));
        // A runner that names only the provider, a provider that didn't answer, and
        // a reason that this reader doesn't know: as before.
        assert!(retry(None));
        assert!(retry(Some(serde_json::json!({"provider": "example"}))));
        assert!(retry(Some(
            serde_json::json!({"provider": "example", "reason": "timeout"})
        )));
        assert!(retry(Some(
            serde_json::json!({"provider": "example", "reason": "later", "retryable": "no"})
        )));
    }

    #[test]
    fn media_too_large_is_terminal_and_names_only_exceeded_limits() {
        assert!(CODES.contains(&MEDIA_TOO_LARGE));
        assert!(is_media_too_large("media_too_large"));
        assert!(!is_retryable(MEDIA_TOO_LARGE));
        for (bytes, dimension, expected) in [
            (
                Some(5_000_000),
                None,
                serde_json::json!({"max_image_bytes":5_000_000}),
            ),
            (
                None,
                Some(8192),
                serde_json::json!({"max_image_dimension":8192}),
            ),
            (
                Some(5_000_000),
                Some(8192),
                serde_json::json!({"max_image_bytes":5_000_000,"max_image_dimension":8192}),
            ),
        ] {
            let detail = MediaTooLargeDetail::new(bytes, dimension);
            assert_eq!(serde_json::to_value(&detail).unwrap(), expected);
            assert_eq!(
                serde_json::from_value::<MediaTooLargeDetail>(expected).unwrap(),
                detail
            );
        }
        let file = vectors::load("errors.json");
        let vector = vectors::cases(&file, "codes")
            .iter()
            .find(|case| case["code"] == MEDIA_TOO_LARGE)
            .unwrap();
        assert_eq!(vector["retryable"], false);
        assert_eq!(
            vector["detail"],
            serde_json::to_value(MediaTooLargeDetail::new(Some(5_000_000), Some(8192))).unwrap()
        );
    }

    #[test]
    fn upstream_plan_drift_bytes_round_trip() {
        for name in [
            "refuse-later-send-with-different-plan.json",
            "refuse-later-plan-after-planless-first-episode.json",
        ] {
            let file = vectors::load(name);
            assert_eq!(file["expected"]["code"], PLAN_DRIFT);
            assert!(!is_retryable(PLAN_DRIFT));
            let detail: PlanDriftDetail = vectors::exact_object_round_trip(name, "\"detail\": ", 4);
            assert_eq!(
                detail.frozen.is_some(),
                name == "refuse-later-send-with-different-plan.json"
            );
        }
    }

    #[test]
    fn upstream_tool_name_collision_bytes_round_trip() {
        let name = "refuse-tool-name-collision.json";
        let file = vectors::load(name);
        assert_eq!(file["expected"]["code"], TOOL_NAME_COLLISION);
        let detail: ToolNameCollisionDetail =
            vectors::exact_object_round_trip(name, "\"detail\": ", 4);
        assert_eq!(detail.name, "web_search");
        assert_eq!(detail.providers, ["tool-provider", "owner-module"]);
    }

    #[test]
    fn newly_pinned_provider_codes_and_legacy_alias_are_named() {
        for code in [
            "provider_error",
            "context_overflow",
            "output_ceiling",
            "response_deadline",
            "account_limit_exhausted",
            "billing_exhausted",
            "account_changed",
            "cyber_policy",
            "bio_policy",
            "misalignment_policy_violation",
            "content_filter",
            "access_terminated_error",
            "tls_untrusted",
            "tls_expired",
            "tls_wrong_host",
            "proxy_unreachable",
            "proxy_refused",
            "proxy_wants_sign_in",
            "scope_ended",
            "provider_not_signed_in",
            "model_unknown",
            "insufficient_quota",
        ] {
            assert!(provider_codes::CODES.contains(&code), "{code}");
        }
        assert_eq!(
            provider_codes::normalize("insufficient_quota"),
            "billing_exhausted"
        );
        assert_eq!(
            provider_codes::normalize("billing_exhausted"),
            "billing_exhausted"
        );
        assert_eq!(provider_codes::normalize("future-code"), "future-code");
        assert!(CODES.contains(&"send_retracted"));
        assert!(!is_retryable("send_retracted"));
        assert!(!is_retryable("scope_ended") && !is_wait("scope_ended"));
    }

    #[test]
    fn a_missing_login_and_an_unknown_model_are_final_and_name_what_is_missing() {
        for code in [PROVIDER_NOT_SIGNED_IN, MODEL_UNKNOWN] {
            assert!(CODES.contains(&code) && provider_codes::CODES.contains(&code));
            assert!(!is_retryable(code) && !is_wait(code) && !is_account_wait(code));
        }
        let detail = ModelUnavailableDetail::new("opencode");
        assert_eq!(
            serde_json::to_value(&detail).unwrap(),
            serde_json::json!({"provider": "opencode"})
        );
        assert_eq!(
            serde_json::to_value(detail.with_model("big-model")).unwrap(),
            serde_json::json!({"provider": "opencode", "model": "big-model"})
        );
    }

    #[test]
    fn media_limit_exceeded_run_error_carries_the_limit_only_when_known() {
        use crate::run::RunError;

        let code = provider_codes::MEDIA_LIMIT_EXCEEDED;
        assert_eq!(code, "media_limit_exceeded");
        assert!(provider_codes::CODES.contains(&code));
        let error = RunError::new("permanent", "Media request refused", code)
            .with_provider_detail_code("request_too_big");
        let mut wire = serde_json::json!({
            "class": "permanent",
            "message": "Media request refused",
            "provider_code": "media_limit_exceeded",
            "provider_detail_code": "request_too_big"
        });
        assert_eq!(serde_json::to_value(&error).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<RunError>(wire.clone()).unwrap(),
            error
        );
        for (limit, name) in [
            (MediaLimit::Count, "count"),
            (MediaLimit::LongEdgeAbove, "long_edge_above"),
            (MediaLimit::RequestBytes, "request_bytes"),
        ] {
            let error = error.clone().with_media_limit(limit);
            wire["detail"] = serde_json::json!({"limit": name});
            assert_eq!(serde_json::to_value(&error).unwrap(), wire);
            let decoded = serde_json::from_value::<RunError>(wire.clone()).unwrap();
            assert_eq!(decoded, error);
            assert_eq!(
                decoded.media_limit_detail(),
                Some(MediaLimitExceededDetail::new(limit))
            );
        }
    }

    #[test]
    fn a_run_error_detail_of_another_shape_still_decodes() {
        use crate::run::RunError;

        // A routing refusal carries routing's own detail object; it must
        // decode, keep its detail unchanged, and name no media limit.
        let wire = serde_json::json!({
            "class": "transient",
            "message": "No account is available yet.",
            "provider_code": "account_selection_refused",
            "detail": {"routing_code": "account_pool_exhausted", "class": "capacity",
                       "routing_detail": {"pool": "example-pool"}}
        });
        let error = serde_json::from_value::<RunError>(wire.clone()).unwrap();
        assert_eq!(error.detail, Some(wire["detail"].clone()));
        assert_eq!(error.media_limit_detail(), None);
        assert_eq!(serde_json::to_value(&error).unwrap(), wire);

        // A media error whose detail this crate doesn't know still decodes;
        // only the accessor reports no known limit.
        let unknown = serde_json::json!({
            "class": "permanent",
            "message": "Media request refused",
            "provider_code": "media_limit_exceeded",
            "detail": {"limit": "frames_per_second"}
        });
        let error = serde_json::from_value::<RunError>(unknown).unwrap();
        assert_eq!(error.media_limit_detail(), None);
    }

    #[test]
    fn reply_too_large_is_named_terminal_and_carries_only_safe_details() {
        assert!(CODES.contains(&REPLY_TOO_LARGE));
        assert!(!is_retryable(REPLY_TOO_LARGE));

        let file = vectors::load("reply-too-large.json");
        for case in vectors::cases(&file, "refusals") {
            let refusal = &case["refusal"];
            assert_eq!(refusal["code"], REPLY_TOO_LARGE);
            let detail: ReplyTooLargeDetail =
                serde_json::from_value(refusal["detail"].clone()).unwrap();
            assert_eq!(detail.limit, crate::TRANSPORT_FRAME_LIMIT as u64);
            assert!(detail.bytes > detail.limit);
            assert_eq!(
                serde_json::to_value(detail).unwrap(),
                refusal["detail"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn retryability_matches_the_vectors() {
        let file = vectors::load("errors.json");
        let output_refs = vectors::load("output-refs.json");
        let system_text_default = vectors::load("system-text-default.json");
        let session_retention = vectors::load("session-retention.json");
        let tag_read = vectors::load("tag-read.json");
        let persistent_reasoning = vectors::load("persistent-reasoning.json");
        let cases: Vec<_> = vectors::cases(&file, "codes")
            .iter()
            .chain(vectors::cases(&output_refs, "codes"))
            .chain(vectors::cases(&system_text_default, "codes"))
            .chain(vectors::cases(&session_retention, "codes"))
            .chain(vectors::cases(&tag_read, "codes"))
            .chain(vectors::cases(&persistent_reasoning, "codes"))
            .collect();
        let listed: Vec<&str> = cases
            .iter()
            .map(|case| case["code"].as_str().unwrap())
            .collect();
        // The sealed-history refusals are recorded whole, with their retry advice
        // checked in `tests/sealed_history.rs`.
        let sealed: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../test-vectors/sealed-history-v1/refusals.json"
        ))
        .unwrap();
        for code in CODES {
            assert!(
                listed.contains(code) || sealed.iter().any(|refusal| refusal["code"] == *code),
                "{code} has no vector"
            );
        }
        for case in cases {
            let code = case["code"].as_str().unwrap();
            assert_eq!(
                is_retryable(code),
                case["retryable"].as_bool().unwrap(),
                "{code}"
            );
            assert_eq!(
                is_account_wait(code),
                case["account_wait"].as_bool().unwrap_or(false),
                "{code}"
            );
        }
    }

    #[test]
    fn session_moving_is_retryable_not_an_account_wait() {
        assert_eq!(SESSION_MOVING, "session_moving");
        assert!(CODES.contains(&"session_moving"));
        assert!(is_retryable("session_moving"));
        assert!(!is_account_wait("session_moving"));
    }

    #[test]
    fn a_missing_harness_program_is_final_until_somebody_installs_one() {
        assert_eq!(CAUSE_SWITCHED_OFF, "switched_off");
        for code in ["harness_not_installed", "harness_broken"] {
            assert!(CODES.contains(&code), "{code}");
            assert!(!is_retryable(code), "{code}");
            assert!(!is_account_wait(code), "{code}");
        }
    }

    #[test]
    fn account_wait_is_separate_from_retryable_refusals() {
        assert_eq!(ACCOUNT_SELECTION_REFUSED, "account_selection_refused");
        assert_eq!(ACCOUNT_LIMIT_EXHAUSTED, "account_limit_exhausted");
        for code in ["account_selection_refused", "account_limit_exhausted"] {
            assert!(is_account_wait(code), "{code} must wait for an account");
            assert!(!is_retryable(code), "{code} is not a plain retry");
            assert!(CODES.contains(&code), "{code} must be a known refusal");
        }
        for code in CODES.iter().chain(provider_codes::CODES) {
            if !matches!(
                *code,
                "account_selection_refused" | "account_limit_exhausted"
            ) {
                assert!(!is_account_wait(code), "{code} is not an account wait");
            }
        }
        for code in ["future_refusal", ""] {
            assert!(!is_account_wait(code), "{code:?} is not an account wait");
        }
    }

    #[test]
    fn refused_field_reads_only_field_naming_codes() {
        let detail = serde_json::json!({"field": "delivery"});
        assert_eq!(
            refused_field(SEND_ID_REUSE, Some(&detail)),
            Some("delivery")
        );
        assert_eq!(
            refused_field(INVALID_PARAMS, Some(&detail)),
            Some("delivery")
        );
        assert_eq!(refused_field(UNKNOWN_MID, Some(&detail)), None);
        assert_eq!(refused_field(INVALID_PARAMS, None), None);
    }

    #[test]
    fn scoped_send_mismatches_are_named_terminal_and_expose_their_fields() {
        for (code, field, wire_code, wire_field) in [
            (
                SCOPE_SENDER_MISMATCH,
                scope_mismatch_fields::SENDER,
                "scope_sender_mismatch",
                "sender",
            ),
            (
                SCOPE_FLOW_ID_MISMATCH,
                scope_mismatch_fields::FLOW_ID,
                "scope_flow_id_mismatch",
                "flow_id",
            ),
            (
                SCOPE_RUN_ID_MISMATCH,
                scope_mismatch_fields::RUN_ID,
                "scope_run_id_mismatch",
                "run_id",
            ),
            (
                SCOPE_AGENT_ID_MISMATCH,
                scope_mismatch_fields::AGENT_ID,
                "scope_agent_id_mismatch",
                "agent_id",
            ),
        ] {
            assert_eq!(code, wire_code);
            assert_eq!(field, wire_field);
            assert!(CODES.contains(&code));
            assert!(!is_retryable(code));
            let detail = serde_json::json!({"field": field});
            assert_eq!(refused_field(code, Some(&detail)), Some(wire_field));
            assert_eq!(refused_field(code, None), None);
            assert_eq!(refused_field(code, Some(&serde_json::json!({}))), None);
        }
    }
}

#[cfg(test)]
mod context_ceiling_tests {
    use super::*;
    use crate::{
        run::{RunResult, RunState, RunStatus},
        vectors,
    };

    #[test]
    fn context_ceiling_is_a_terminal_refusal_and_a_non_error_run_state() {
        assert!(CODES.contains(&CONTEXT_CEILING));
        assert!(!is_retryable(CONTEXT_CEILING));
        assert!(!provider_codes::CODES.contains(&CONTEXT_CEILING));
        assert_eq!(tool_result_reasons::CONTEXT_CEILING, CONTEXT_CEILING);
        let file = vectors::load("context-ceiling.json");
        let mut causes = std::collections::BTreeSet::new();
        for case in vectors::cases(&file, "refusals") {
            let name = case["name"].as_str().unwrap();
            assert_eq!(case["refusal"]["code"], CONTEXT_CEILING, "{name}");
            assert_eq!(case["writes"], "nothing", "{name}");
            let detail: ContextCeilingDetail =
                vectors::round_trip(name, &case["refusal"]["detail"]);
            causes.insert(detail.cause);
        }
        for cause in context_ceiling_causes::ALL {
            assert!(causes.contains(*cause), "no refusal vector for {cause}");
        }
        for case in vectors::cases(&file, "results") {
            let name = case["name"].as_str().unwrap();
            let (state, detail) = match case["kind"].as_str().unwrap() {
                "run.result" => {
                    let result: RunResult = vectors::round_trip(name, &case["answer"]);
                    assert!(result.error.is_none(), "{name}");
                    (result.run_state(), result.context_ceiling)
                }
                _ => {
                    let status: RunStatus = vectors::round_trip(name, &case["answer"]);
                    assert!(status.error.is_none(), "{name}");
                    (status.run_state(), status.context_ceiling)
                }
            };
            assert!(state.is_context_ceiling() && state.is_terminal(), "{name}");
            assert!(!state.is_budget_exhausted(), "{name}");
            assert!(detail.is_some(), "{name}");
        }
        for case in vectors::cases(&file, "tolerated") {
            let name = case["name"].as_str().unwrap();
            let detail: ContextCeilingDetail = serde_json::from_value(case["detail"].clone())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(detail.cause, case["detail"]["cause"], "{name}");
        }
        // While held at the ceiling the run is active and waiting, with a
        // deadline, on run.status, session.head and the stream.
        let waiting = &file["waiting"];
        let status: RunStatus = vectors::round_trip("waiting status", &waiting["status"]);
        assert_eq!(status.run_state(), RunState::Active);
        assert_eq!(
            status.reason,
            Some(crate::run::RunReason::ContextCeilingWait)
        );
        assert_eq!(
            status,
            RunStatus::context_ceiling_wait(status.deadline_ms.expect("deadline_ms"))
        );
        let head: crate::read::HeadMeta = vectors::round_trip("waiting head", &waiting["head"]);
        let last = head.last_run_state.unwrap();
        assert_eq!(
            last.reason.as_deref(),
            Some(crate::RUN_REASON_CONTEXT_CEILING_WAIT)
        );
        assert!(!RunState::parse(&last.state).is_terminal());
        let event: crate::subscribe::SubscribeEvent =
            serde_json::from_value(waiting["event"].clone()).unwrap();
        assert_eq!(event.kind, crate::subscribe::kinds::CONTROL);
        assert_eq!(
            waiting["event"]["reason"],
            crate::RUN_REASON_CONTEXT_CEILING_WAIT
        );
        assert_eq!(
            waiting["event"]["deadline_ms"],
            waiting["status"]["deadline_ms"]
        );
        for end in vectors::cases(waiting, "ends") {
            let name = end["name"].as_str().unwrap();
            let status: RunStatus = vectors::round_trip(name, &end["status"]);
            assert!(status.deadline_ms.is_none(), "{name}");
            assert_ne!(
                status.reason,
                Some(crate::run::RunReason::ContextCeilingWait),
                "{name}"
            );
        }
        // A step held for a rewrite ride's answer reads the same way, under
        // its own reason, with the ride's deadline.
        let ride = &file["compaction_waiting"];
        let status: RunStatus = vectors::round_trip("ride status", &ride["status"]);
        let deadline = status.deadline_ms.expect("deadline_ms");
        assert_eq!(status, RunStatus::compaction_wait(deadline));
        assert_eq!(status.runner_wait_until(), Some(deadline));
        let head: crate::read::HeadMeta = vectors::round_trip("ride head", &ride["head"]);
        assert_eq!(
            head.last_run_state.unwrap().reason.as_deref(),
            Some(crate::RUN_REASON_COMPACTION_WAIT)
        );
        assert_eq!(ride["event"]["reason"], crate::RUN_REASON_COMPACTION_WAIT);
        assert_eq!(ride["event"]["deadline_ms"], ride["status"]["deadline_ms"]);
        for end in vectors::cases(ride, "ends") {
            let name = end["name"].as_str().unwrap();
            let status: RunStatus = vectors::round_trip(name, &end["status"]);
            assert_eq!(status.runner_wait_until(), None, "{name}");
        }
        // A provider's own overflow refusal stays a provider failure.
        let overflow: RunResult =
            vectors::round_trip("provider overflow", &file["provider_overflow"]["answer"]);
        assert_eq!(overflow.run_state(), RunState::Error);
        assert!(overflow.context_ceiling.is_none());
        assert_eq!(
            overflow.error.unwrap().provider_code,
            provider_codes::CONTEXT_OVERFLOW
        );
        assert_eq!(
            ContextCeilingDetail::new(1, 2, context_ceiling_causes::OVER_WINDOW),
            serde_json::from_value(serde_json::json!({"window":1,"size":2,"cause":"over_window"}))
                .unwrap()
        );
    }
}

#[cfg(test)]
mod tag_code_tests {
    use super::*;

    #[test]
    fn unknown_send_is_named_and_terminal() {
        assert!(CODES.contains(&UNKNOWN_SEND));
        assert!(!is_retryable(UNKNOWN_SEND));
        assert!(CODES.contains(&SEND_OUTCOME_UNKNOWN));
        assert!(!is_retryable(SEND_OUTCOME_UNKNOWN));
    }
}

#[cfg(test)]
mod retention_tests {
    use super::{is_retryable, ExpiredDetail, CODES, EXPIRED};

    #[test]
    fn expired_is_named_terminal_and_carries_expiry_time() {
        assert!(CODES.contains(&EXPIRED));
        assert!(!is_retryable(EXPIRED));
        let detail = ExpiredDetail::new(1234);
        assert_eq!(
            serde_json::to_value(&detail).unwrap(),
            serde_json::json!({"expired_at_ms":1234})
        );
        assert_eq!(
            serde_json::from_str::<ExpiredDetail>(r#"{"expired_at_ms":1234,"future":true}"#)
                .unwrap(),
            detail
        );
        assert!(serde_json::from_str::<ExpiredDetail>("{}").is_err());
    }
}

#[cfg(test)]
mod catalog_withdrawn_tests {
    use super::*;

    /// Both the refusal and the run error use this code. The caller may send
    /// again, but it is not an account wait and names no time.
    #[test]
    fn a_withdrawn_model_list_is_retryable_by_the_caller_and_never_a_wait() {
        let code = CATALOG_WITHDRAWN;
        assert_eq!(code, "catalog_withdrawn");
        assert!(CODES.contains(&code));
        assert!(provider_codes::CODES.contains(&code));
        assert!(is_retryable(code));
        assert!(!is_wait(code));
        let error = crate::run::RunError::new("transient", "blocked", code);
        assert_eq!(expected_party(&error), crate::awaits::AwaitParty::Caller);
        assert_eq!(ending_awaits(&error, 1000).next_ms, None);

        let vectors = crate::vectors::load("errors.json");
        let entries: Vec<_> = vectors["codes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["code"] == code)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["retryable"], true);
        let contract = include_str!("../CONTRACT.md");
        let rows = contract
            .lines()
            .filter(|line| line.starts_with("| `catalog_withdrawn` |"))
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2, "one refusal row and one run error row");
        assert!(rows[0].ends_with("| **yes** |"), "{}", rows[0]);
    }

    /// The exact answers callers must accept before a runner emits the code.
    #[test]
    fn withdrawn_model_list_samples_agree_on_every_surface() {
        use crate::{
            read::{LastRunError, LastRunState},
            run::{states, RunResult, RunStatus},
            send::{SendReply, SendState, REASON_CATALOG_WITHDRAWN},
            subscribe::SubscribeEvent,
            vectors,
        };
        assert_eq!(REASON_CATALOG_WITHDRAWN, CATALOG_WITHDRAWN);
        let file = vectors::load("catalog-withdrawn.json");
        let refused = vectors::cases(&file, "refused_sends");
        let expected = [
            None,
            Some(causes::TRUST_RECORD_UNREADABLE),
            Some(causes::MODEL_LIST_REFRESH_FAILED),
        ];
        assert_eq!(refused.len(), expected.len());
        for (case, cause) in refused.iter().zip(expected) {
            let name = case["name"].as_str().unwrap();
            assert_eq!(case["code"], CATALOG_WITHDRAWN, "{name}");
            assert_eq!(case["retryable"], is_retryable(CATALOG_WITHDRAWN), "{name}");
            let detail: CatalogWithdrawnDetail = vectors::round_trip(name, &case["detail"]);
            assert_eq!(detail.cause.as_deref(), cause, "{name}");
        }

        let [stale_base] = vectors::cases(&file, "refused_side_questions").as_slice() else {
            panic!("one refused side question");
        };
        assert_eq!(stale_base["code"], CATALOG_WITHDRAWN);
        let detail: CatalogWithdrawnDetail =
            vectors::round_trip("stale base", &stale_base["detail"]);
        assert_eq!(detail.cause.as_deref(), Some(causes::MODEL_LIST_REPLACED));

        let runs = vectors::cases(&file, "runs");
        // The cause, whether a step ran, and whether the send never ran.
        let expected = [
            (None, false, true),
            (None, true, false),
            (Some(causes::MODEL_LIST_REPLACED), true, false),
            (Some(causes::TRUST_RECORD_UNREADABLE), true, false),
            (Some(causes::MODEL_LIST_REFRESH_FAILED), false, true),
        ];
        assert_eq!(runs.len(), expected.len());
        for (case, (cause, stepped, never_ran)) in runs.iter().zip(expected) {
            let name = case["name"].as_str().unwrap();
            let status: RunStatus = vectors::round_trip(name, &case["status"]);
            let result: RunResult = vectors::round_trip(name, &case["result"]);
            let head: LastRunState = vectors::round_trip(name, &case["head"]);
            let event: SubscribeEvent = vectors::round_trip(name, &case["subscribe"]);
            let last: LastRunError = vectors::round_trip(name, &case["last_run_error"]);
            assert_eq!(status.state, states::ERROR, "{name}");
            assert!(status.awaits_consistent() && result.awaits_consistent());
            assert_eq!(status.awaits, head.awaits, "{name}");
            assert_eq!(status.awaits, event.awaits().unwrap(), "{name}");
            assert_eq!(status.error, result.error, "{name}");
            let error = status.error.as_ref().unwrap();
            assert_eq!(error.provider_code, CATALOG_WITHDRAWN, "{name}");
            assert_eq!(last.provider_code.as_deref(), Some(CATALOG_WITHDRAWN));
            assert_eq!(last.class, error.class, "{name}");
            assert_eq!(error.cause.as_deref(), cause, "{name}");
            assert_eq!(last.cause(), cause, "{name}");
            assert_eq!((error.retry_after_secs, error.resets_at_ms), (None, None));
            assert_eq!(
                status.awaits,
                Some(ending_awaits(error, 1_790_000_000_000)),
                "{name}"
            );
            assert_eq!(status.usage.is_some(), stepped, "{name}");
            assert_eq!(status.usage, result.usage, "{name}");
            assert_eq!(case.get("send_status").is_some(), never_ran, "{name}");
            if never_ran {
                let reply: SendReply = vectors::round_trip(name, &case["send_status"]);
                assert_eq!(reply.send_state(), SendState::NotDelivered, "{name}");
                assert_eq!(reply.reason.as_deref(), Some(REASON_CATALOG_WITHDRAWN));
                assert_eq!(reply.run_id.as_deref(), Some(result.run_id.as_str()));
                assert!(reply.delivered.is_none(), "{name}");
            }
        }
    }
}

#[cfg(test)]
mod fork_answer_tests {
    use super::*;

    #[test]
    fn fork_answer_codes_have_vectors_contract_rows_and_retry_advice() {
        let vectors = crate::vectors::load("errors.json");
        let contract = include_str!("../CONTRACT.md");
        for (code, retryable) in [
            ("unknown_fork", false),
            ("fork_ended", false),
            ("fork_busy", true),
            ("ask_id_reuse", false),
            ("fork_base_unavailable", false),
            ("fork_unsupported", false),
            ("fork_account_held", true),
            ("fork_account_blocked", false),
        ] {
            assert!(CODES.contains(&code), "{code}");
            assert_eq!(is_retryable(code), retryable, "{code}");
            let entries: Vec<_> = vectors["codes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| entry["code"] == code)
                .collect();
            assert_eq!(entries.len(), 1, "{code}");
            assert_eq!(entries[0]["retryable"], retryable, "{code}");
            let row = contract
                .lines()
                .find(|line| line.starts_with(&format!("| `{code}` |")))
                .expect(code);
            assert!(
                row.ends_with(if retryable { "| **yes** |" } else { "| no |" }),
                "{row}"
            );
        }
    }
}

#[cfg(test)]
mod harness_move_tests {
    use super::*;

    #[test]
    fn harness_move_codes_have_vectors_contract_rows_and_retry_advice() {
        let vectors = crate::vectors::load("errors.json");
        let contract = include_str!("../CONTRACT.md");
        for (constant, code, retryable) in [
            (HARNESS_MOVE_UNSUPPORTED, "harness_move_unsupported", false),
            (
                HARNESS_MOVE_NOT_PERMITTED,
                "harness_move_not_permitted",
                false,
            ),
            (HARNESS_MOVE_KEY_REUSED, "harness_move_key_reused", false),
            (HARNESS_MOVE_NOT_FROZEN, "harness_move_not_frozen", true),
            (
                HARNESS_MOVE_SOURCE_ADVANCED,
                "harness_move_source_advanced",
                false,
            ),
            (
                HARNESS_MOVE_ENTRY_UNNUMBERED,
                "harness_move_entry_unnumbered",
                false,
            ),
            (
                HARNESS_MOVE_PACKAGE_GONE,
                "harness_move_package_gone",
                false,
            ),
            (
                HARNESS_MOVE_PACKAGE_INVALID,
                "harness_move_package_invalid",
                false,
            ),
            (
                HARNESS_MOVE_SOURCE_UNAVAILABLE,
                "harness_move_source_unavailable",
                true,
            ),
            (HARNESS_MOVE_MEDIA_GONE, "harness_move_media_gone", false),
            (KEPT_PART_GONE, "kept_part_gone", false),
            (KEPT_PART_UNREADABLE, "kept_part_unreadable", false),
            (KEPT_PART_NOT_READY, "kept_part_not_ready", true),
            (KEPT_PART_CHANGED, "kept_part_changed", false),
            (KEPT_PART_NO_SPACE, "kept_part_no_space", false),
            (HARNESS_MOVE_CONFLICT, "harness_move_conflict", true),
            (HARNESS_MOVE_STARTED, "harness_move_started", false),
        ] {
            assert_eq!(constant, code);
            assert!(CODES.contains(&code), "{code}");
            assert_eq!(is_retryable(code), retryable, "{code}");
            assert!(!is_account_wait(code), "{code}");
            let entries: Vec<_> = vectors["codes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|entry| entry["code"] == code)
                .collect();
            assert_eq!(entries.len(), 1, "{code}");
            assert_eq!(entries[0]["retryable"], retryable, "{code}");
            let row = contract
                .lines()
                .find(|line| line.starts_with(&format!("| `{code}` |")))
                .expect(code);
            // A retryable row may say when to retry after the bold yes.
            let retry = row.trim_end_matches('|').rsplit('|').next().unwrap().trim();
            assert_eq!(retry.starts_with("**yes**"), retryable, "{row}");
            assert_eq!(retry == "no", !retryable, "{row}");
        }
    }
}
