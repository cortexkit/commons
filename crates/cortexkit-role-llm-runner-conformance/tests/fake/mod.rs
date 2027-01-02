//! A reference in-process runner, used ONLY to test the suite.
//!
//! Conformance runs against real runners. This fake exists so the suite's
//! own tests can show that each case passes a runner that keeps the
//! contract and fails one that breaks it, so it must be no more capable than
//! a real runner. The property it models:
//!
//! > A runner that hosts sessions from a durable log of records (start,
//! > send, assistant step, dispatch intent, tool result, terminal), rebuilds
//! > every session from that log on restart, and resumes what was cut: a
//! > call with an intent and no result is closed `outcome_unknown` and its
//! > run sealed `interrupted`; a step without an intent either resumes or
//! > is sealed `interrupted`, according to the test's recovery policy.
//!
//! It runs a session's run synchronously inside the request that starts it,
//! stopping only at a call the scripted tool provider holds. Everything it
//! knows reaches the suite only as replies on a route. Its kills are fault
//! hooks inside one process, so it reports [`KillMechanism::FaultHook`];
//! `claim_process_kill` makes it report a real process kill instead, which
//! it is not, so the tests can reach the verdicts that need one.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use async_trait::async_trait;
use cortexkit_role_llm_runner_conformance::{
    harness::{
        Harness, HarnessError, KillMechanism, KillPoint, KillReport, PointDeclaration, RouteStamp,
        Trigger,
    },
    wire::{
        adopt::{check_drift, AdoptReply, AdoptRequest, PLAN_FIELD},
        awaits::{AwaitParty, RunAwaits},
        baseline::{Baseline, BaselineItem, BaselineReply},
        capabilities as groups,
        content_digest::content_digest,
        delivery_order::{self as order, DeliveryOrder, Mode},
        describe::{Major, Retention, RoleDescribe},
        errors, ops, points,
        read::{
            HeadMeta, LastRunState, ReadMessage, ReadMode, ReadPage, ReadRequest, RunAttribution,
            ToolCallAttribution,
        },
        retract::{RetractReply, RetractRequest},
        run::{FinalMessage, RunResult, RunResultRequest, RunState, RunUsage, StepUsage},
        send::{
            delivered_as, delivery_unsupported_detail, states as send_states, Delivered, Delivery,
            OnSpendLimit, SendReply, SendRequest, CLIENT_MESSAGE_ID_FIELD, DELIVERY_FIELD,
            ON_SPEND_LIMIT_FIELD,
        },
        session_change::check_send_drift,
        structured_output::{SkippedSibling, StructuredOutputResult, SUBMIT_RESULT_TOOL},
        subscribe::{SubscribeFrom, SubscribeRequest},
        PROVIDES,
    },
    AccountWaitCause, Capability, LlmRunnerSubject, ModelRequestObservation,
    ModelToolResultObservation, PlanSenderIdentity, Reply, RouteFailure, RunnerRoute, Script,
    ScriptedPart, ScriptedToolCall, ScriptedToolOutcome, SpendLimitPoint, SubscribeOutcome,
    SCRIPTED_TOOL,
};
use serde_json::{json, Map, Value};
use subc_protocol::ErrorBody;

mod attachments;
mod attribution;
mod cache_policy;
mod call_yield;
mod plan_view;
mod reply_method;
mod sealed_first;
mod session_outline;
pub use call_yield::{CancelWithdrawBehavior, Mode as CallYieldFixture};
pub type CallYieldSnapshot = call_yield::Snapshot;
mod billing_owner;
pub mod block_order;
mod call_outcomes;
mod display;
mod follows_folder;
mod fork_answer;
mod held_calls;
mod history;
mod history_intake;
mod host_start;
mod joined_sends;
mod keep_warm;
mod large;
mod live_ids;
mod log;
mod media;
mod message_senders;
pub mod native_empty;
mod not_delivered;
mod notices;
mod on_spend_limit;
mod output_refs;
mod plan_mid_run_apply;
mod post_tool_hooks;
mod spend_check_wait;
mod spending_key;
mod spending_unsettled;
pub mod subscribe_lanes;
pub use post_tool_hooks::HookFault;
mod promote;
mod refusal_causes;
mod rich_ui;
mod run_reads;
mod saved_output;
pub use saved_output::SaveFault;
mod sealed_formats;
mod send_identity;
mod service_tier;
mod session_change;
mod shared;
mod step_events;
mod step_refs;
pub use step_refs::StepRefFault;
pub mod kept_items;
mod stop_all;
mod stopped_usage;
mod system_text_default;
mod tag_read;
mod tool_routes;
mod turn_end_stamp;
mod user_commands;
mod wait_for_account;
use display::{
    anthropic_assistant, anthropic_shaped, gemini_steps_profiled, live_events, profiled,
    result_text,
};
pub use fork_answer::ForkDefect;
pub use history::LineageDefect;
pub use service_tier::ServiceTierDefect;
use shared::Shared;
pub use tool_routes::CallStepDefect;

pub const TOOL_MODULE: &str = "fake.tools";
/// The module id (and route principal) of the sender the delivery-order
/// cases name in a session plan's `senders` member.
pub const SENDER_MODULE: &str = "fake.sender";
/// How long the fake holds a run at the context ceiling before its bound.
const CEILING_WAIT_MS: u64 = 300_000;
/// How far one `pause` moves the clock rewrite rides are timed by.
const RIDE_TICK_MS: u64 = 50;
/// The sessions of the two cases that compare what the runner published with
/// what it had stored: a step's event, and a call's outcome. Every other case
/// would only wait for the disk.
const DURABLE_BEFORE_PUBLICATION: [&str; 2] = ["cf-step-events-", "cf-display-call-outcomes-"];
pub const RETENTION_MAX: u64 = 4;
const RETENTION_DELETE_MS: u64 = 100;
// Self-tests neutralize this switch to prove their named failure assertions
// observe the deliberate runner defects rather than a precomputed verdict.
const RETENTION_DEFECTS_ENABLED: bool = true;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DirectiveDefect {
    #[default]
    None,
    In,
    Note,
    Off,
    MaxSteps,
    Cancelled,
    Unrequested,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetentionDefect {
    #[default]
    None,
    Ignore,
    Empty,
    Timestamp,
    ReuseLineage,
    Inherit,
    ShortenIgnored,
    ShortenReplaces,
    EqualRefused,
    LengthenAccepted,
    LateOptInAccepted,
    ZeroAccepted,
    AboveMaxAccepted,
    MaxDetailMissing,
    WithoutGroupIgnored,
    ExpireHeld,
    ClockNotRestarted,
    /// Moves its retention clock forward but never deletes a session's content once it expires.
    NeverPurge,
    TombstoneForgotten,
    PromptLeak,
    ToolLeak,
    Status,
}
const DEFAULT_MAX_BYTES: u64 = 64 * 1024;
/// The provider and model the fake reports every step's usage under.
const FAKE_PROVIDER: &str = "scripted";
const FAKE_RUNNER: &str = "runner-a";
const FAKE_HARNESS: &str = "harness-a";
const FAKE_MODEL: &str = "scripted-model";
const MAXIMUM_MAX_BYTES: u64 = 1024 * 1024;
const DEFAULT_LIMIT: u64 = 100;
const MAXIMUM_LIMIT: u64 = 1000;

fn new_incarnation() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS entropy for the fake's durable log identity");
    format!("{:032x}", u128::from_be_bytes(bytes))
}
const READ_FIELDS: &[&str] = &[
    "ordinals",
    "include_display_facts",
    "include_rich_ui",
    "include_reply_method",
    "include_turn_end_word",
    "media",
    "tool_media",
    "from_ordinal",
    "after_mid",
    "history_version",
    "limit",
    "max_bytes",
    "include_originals",
    "view",
];

/// Deliberately wrong turn receipts, each confined to the sessions of the
/// one receipt case it breaks. Without one, those sessions answer as the
/// contract asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendTurnReceipt {
    /// A plain send that starts a run leaves `delivered` out.
    ImmediateOmitted,
    /// A plain send that starts a run names another run as its turn.
    ImmediateWrongRun,
    /// `session.send_status` of a plain send that started a run leaves
    /// `delivered` out, while the send's own reply carries it.
    ImmediateStatusOmitted,
    /// An `interrupt` send that starts a run is answered `as: step`.
    InterruptStep,
    /// A `[steer, idle_start]` list that starts a run leaves `delivered` out.
    IdleStartOmitted,
    /// A `[steer, idle_start]` list waiting for a running run's next step is
    /// already answered `as: step`.
    SteerStepBeforeDelivery,
    ResendEarlierRun,
    StatusEarlierRun,
}

/// The sessions of the plain immediate-start receipt case.
const IMMEDIATE_SEND_SESSION: &str = "cf-immediate-send-turn-receipt-";
/// The sessions of the interrupt immediate-start receipt case.
const IMMEDIATE_INTERRUPT_SESSION: &str = "cf-immediate-interrupt-turn-receipt-";
/// The sessions of the `[steer, idle_start]` immediate-start receipt case.
const IMMEDIATE_LIST_SESSION: &str = "cf-immediate-idle-start-turn-receipt-";
/// The sessions of the case whose list steer waits for a step.
const STEER_BEFORE_STEP_SESSION: &str = "cf-steer-list-receipt-waits-for-step-";

/// Which answer to a `delivery_order` send is being built.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OrderedAnswer {
    /// The reply to the send itself.
    First,
    /// The reply to a re-send of the same `send_id`.
    Resend,
    /// The `session.send_status` answer.
    Status,
}

mod session_hold;
mod spend_declined;

fn queues_plain_sends(session: &str) -> bool {
    session.starts_with("cf-queued-send-turn-receipt-")
        || session.contains("stop_all_holds_queued_send")
        || session.starts_with("cf-session-hold-")
        || session.starts_with("cf-start-refused-")
        || session.starts_with("cf-follows_folder_missing_queued-")
        || session.starts_with("cf-follows_folder_head_barrier_queued_start-")
        || session.starts_with("cf-billing_owner_queued-")
        || session.starts_with("cf-wait_for_account")
        || session.starts_with("cf-spend_declined_next_send-")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdoptPendingFault {
    ReplyWithEffective,
    RefuseAccepted,
    ApplyOnAdopt,
    DropOnAdopt,
    DriftAgainstEffective,
}

/// Fixture configuration and deliberate defects. Defect fields make the
/// fake violate a rule a case must catch; declaration fields advertise groups.
#[derive(Clone, Copy, Debug, Default)]
pub struct Defects {
    pub call_step: Option<CallStepDefect>,
    pub serves_describe: Option<&'static str>,
    /// Serve `session.stop_all`, `"none"` for the contract and any other word for a defect.
    pub stop_all: Option<&'static str>,
    pub session_hold: Option<&'static str>,
    /// Break one promotion decision, admission, durable replay or queue move.
    pub promote: Option<&'static str>,
    /// Break receipt discovery, request validation, lookup or ownership.
    pub call_input_receipt: Option<&'static str>,
    /// Break the terminal pre-delivery failure or parked-queue contract.
    pub not_delivered: Option<&'static str>,
    pub awaits_malformed: bool,
    pub awaits_head_disagrees: bool,
    pub awaits_wrong_ending: bool,
    pub awaits_on_completed: bool,
    pub awaits_wrong_deadline: bool,
    pub cache_policy: Option<&'static str>,
    pub session_class: Option<(&'static str, &'static str)>,
    /// (case name, fault) breaking one `on_spend_limit` rule on that case's sessions only.
    pub on_spend_limit: Option<(&'static str, &'static str)>,
    pub spending_key: Option<&'static str>,
    pub spend_declined: Option<&'static str>,
    /// The run itself asks for the money, after the words are in the chat.
    pub declined_words_in_chat: bool,
    pub spend_check_wait: Option<(&'static str, &'static str)>,
    pub spending_unsettled: Option<(&'static str, &'static str)>,
    /// Break one rule of the refused-send causes fixture.
    pub refusal_causes: Option<&'static str>,
    /// (case name, fault) breaking one `wait_for_account` rule on that case's sessions only.
    pub wait_for_account: Option<(&'static str, &'static str)>,
    pub plan_view: Option<(&'static str, &'static str)>,
    pub turn_end_word: Option<(&'static str, &'static str)>,
    pub reply_method: Option<(&'static str, &'static str)>,
    pub turn_end_stamp: Option<(&'static str, &'static str)>,
    pub keep_warm: Option<(&'static str, &'static str)>,
    pub fork: ForkDefect,
    pub history_intake_fixture: bool,
    pub history_intake: Option<&'static str>,
    pub history_intake_legacy: bool,
    pub follows_folder_fixture: bool,
    pub follows_folder: Option<(&'static str, &'static str)>,
    pub follows_folder_rule: Option<&'static str>,
    pub billing_owner_fixture: bool,
    pub no_billing_unscoped_routes: bool,
    pub no_billing_spending_peer: bool,
    pub billing_owner: Option<(&'static str, &'static str)>,
    /// Enable the optional stable-prefix plan-note fixture.
    pub plan_notes_fixture: bool,
    /// Deliberate plan-note contract violation, selected by the kit self-tests.
    pub plan_notes: Option<&'static str>,
    pub plan_mid_run_apply_fixture: bool,
    pub plan_mid_run_apply_declared: bool,
    pub plan_mid_run_apply: Option<&'static str>,
    pub no_mid_run_apply: bool,
    pub notices: Option<&'static str>,
    pub cleared_ride: Option<&'static str>,
    pub attribution: Option<&'static str>,
    pub routed_accounts_no_call: Option<&'static str>,
    pub spending_placement_fresh_loses_cause: bool,
    pub spending_placement_resumed_waits: bool,
    pub spending_placement_route_open: Option<&'static str>,
    pub account_route_vendor_names: bool,
    pub account_route_change_accepted: bool,
    pub head_selection: Option<&'static str>,
    pub compaction_preset_missing_accepted: bool,
    pub compaction_change_fixture: bool,
    pub compaction_change_send_fields_fixture: bool,
    pub compaction_change: Option<&'static str>,
    pub marker_hides_reads: bool,
    pub missing_history_version: bool,
    pub stale_cursor_accepted: bool,
    pub subscribe_foreign_cursor_invalid_params: bool,
    pub subscribe_malformed_from_accepted: bool,
    pub zero_skips_first: bool,
    pub missing_incarnation: bool,
    pub decision_change_accepted: bool,
    pub canonical_send_status_missing: bool,
    pub oversized_result_truncated: bool,
    pub oversized_result_repeated: bool,
    /// Under the cut: store the kept text without the note.
    pub cut_without_note: bool,
    /// Under the cut: record one more omitted line than the cut left out.
    pub cut_lines_omitted_off: bool,
    /// Under the cut: drop a cut error result's code.
    pub cut_error_loses_code: bool,
    /// Under the cut: append the note to a cut refusal message without a
    /// line break.
    pub cut_refusal_note_inline: bool,
    /// Under the cut: store the note part without its leading `\n`, so the
    /// note no longer starts its own line where parts are joined without a
    /// separator.
    pub cut_note_part_without_line_break: bool,
    /// The adapter's `cut_tool_result` doesn't report the stored note part.
    pub cut_note_part_unreported: bool,
    /// Under the cut: serve display tool results without their `cut`.
    pub cut_display_missing: bool,
    /// The scripted provider can't send a `tool-result/v1` error reply or a
    /// legacy failed reply.
    pub error_result_unscriptable: bool,
    /// Under the host's limit: `host_error_limit` reports no limit.
    pub host_limit_unreported: bool,
    pub host_success_limit_ignored: bool,
    /// Under the host's limit: cut a legacy failed body to the shared limits
    /// only.
    pub host_legacy_shared_only: bool,
    /// Under the host's limit: measure the legacy wrapper instead of the output.
    pub host_legacy_measures_wrapper: bool,
    /// Copy the program data into another field of the raw model request.
    pub program_data_leaks_raw: bool,
    /// Send program data as separate rendered text outside the tool result.
    pub program_data_leaks_rendered: bool,
    /// Replace empty or invalid selected content with the JSON wrapper.
    pub program_data_fallback_to_wrapper: bool,
    pub program_data_unmarked_as_standalone: bool,
    pub program_data_invalid_text: Option<&'static str>,
    pub program_data_invalid_text_varies: bool,
    pub native_empty: Option<native_empty::Mode>,
    /// Simulate a model protocol whose tool results are only text.
    pub program_data_text_only: Option<&'static str>,
    /// Under the host's limit: cut a refusal's plain message to the limit,
    /// though the host receives it rendered.
    pub host_refusal_unrendered: bool,
    /// Under the host's limit: hand the host a refusal's plain message, so
    /// `render_refusal_for_host` returns `None`.
    pub host_refusal_plain: bool,
    pub declare_message_senders: bool,
    pub message_marks: Option<&'static str>,
    pub notice_keep: Option<&'static str>,
    pub tag_read: Option<&'static str>,
    pub message_senders_omit: bool,
    pub sender_read_missing: bool,
    pub send_id_missing: bool,
    pub send_id_read_wrong: bool,
    pub send_id_history_wrong: bool,
    pub send_id_unkeyed_internal: bool,
    pub send_id_unkeyed: Option<&'static str>,
    pub message_senders_owner: bool,
    pub message_senders_late: bool,
    pub message_senders_no_observer: bool,
    pub message_senders_model: bool,
    pub message_senders_no_client_id: bool,
    pub message_senders_join_only: bool,
    pub live_ids_without_opt_in: bool,
    pub block_order: Option<block_order::Defect>,
    pub subscribe_lanes: Option<subscribe_lanes::Fault>,
    pub block_order_declares_no_stored_resets: bool,
    pub block_order_omits_stored_reset: bool,
    pub block_order_declares_no_unstored_resets: bool,
    pub block_order_omits_unstored_reset: bool,
    pub live_ids_started_before_storage: bool,
    pub live_ids_rekey_mismatch: bool,
    pub live_ids_after_storage: bool,
    pub live_ids_no_reset: bool,
    pub live_ids_no_fixture: bool,
    pub live_ids_store_at_end: bool,
    pub tool_input_name_json_on_continuation: Option<&'static str>,
    pub finish_first_step: bool,
    pub finish_length_as_stop: bool,
    pub step_liveness_missing_deadline: bool,
    pub cut_call_dispatched_with_complete_sibling: bool,
    pub consecutive_cuts_ignored: bool,
    pub runner_cap_ignored: bool,
    pub finish_without_model_step: bool,
    pub finish_status_omitted: bool,
    /// Reports `length` only for a run that sent a caller cap, treating the
    /// provider's own output limit as a natural stop.
    pub finish_length_only_with_cap: bool,
    pub succession: Option<&'static str>,
    pub read_display_facts: Option<&'static str>,
    /// Serve `part_orders` beside replies: `"served"` only with display facts,
    /// `"default_leak"` also on a default read.
    pub part_orders: Option<&'static str>,
    /// Enable `display_reasoning` facts beside replies of supported shared
    /// profile bodies; one named defect mode breaks a `display_reasoning` rule.
    pub display_reasoning: Option<&'static str>,
    pub refreshed_senders_wait_for_next_run: bool,
    pub declare_app_readers: bool,
    /// A conformant closed default read admission. For an existing session
    /// whose plan has no `readers` list, the request handler's read-admission
    /// guard refuses non-owners `scope_owner_mismatch`. It doesn't close every
    /// read API, nor the separate subscription path; a `readers` list takes
    /// precedence.
    pub closed_default_reads: bool,
    pub scoped_start_hook_unavailable: bool,
    pub flow_start_hook_unavailable: bool,
    pub frozen_plan_senders_accepted: Option<&'static str>,
    pub alternate_empty_identity: bool,
    pub empty_identity_disagrees: bool,
    pub scoped_start_admits_carrier: bool,
    pub scoped_start_writes_before_refusal: bool,
    pub app_readers_reject_listed: bool,
    pub app_readers_admit_unlisted: bool,
    /// A read that the runner's admission doesn't know, so that it refuses a listed reader.
    pub app_readers_forgotten_read: Option<&'static str>,
    pub app_readers_reader_can_send: bool,
    /// A runner that breaks the read admission of `run.result` and
    /// `run.tool_calls` in the named way.
    pub run_reads: Option<&'static str>,
    /// The runner's waits can name an account: `valid` hides it from callers
    /// who may not see it, any other value is a fault. The name of an
    /// operation means that only this operation doesn't hide it.
    pub awaited_account: Option<&'static str>,
    /// Declare `sealed_history` and `harness_move`, and name the formats:
    /// `valid`, or with the fault that the mode names.
    pub sealed_formats: Option<&'static str>,
    pub sealed_first: Option<&'static str>,
    pub session_outline: Option<&'static str>,
    pub service_tier: ServiceTierDefect,
    pub declare_retract_own_send: bool,
    pub retract_sender_refused: bool,
    pub retract_any_non_owner: bool,
    pub retract_identity_from_request: bool,
    pub retract_unqualified_lookup: bool,
    pub declare_run_cancel_by_interrupt: bool,
    pub declare_refresh_relaunch: bool,
    pub cancel_sender_without_interrupt: bool,
    pub cancel_sender_non_now: bool,
    pub cancel_sender_other_session: bool,
    pub relaunch_rewrites_history: bool,
    pub relaunch_keeps_old_tools: bool,
    pub head_error_on_completed: bool,
    pub head_error_on_fresh: bool,
    pub head_error_on_paused: bool,
    pub send_run_id_pending_polls: Option<usize>,
    pub head_error_retry_rounded: bool,
    pub head_error_class_wrong: bool,
    pub head_error_provider_code_wrong: bool,
    pub head_error_provider_code_omitted: bool,
    pub head_error_cause_wrong: bool,
    pub head_error_reset_wrong: bool,
    pub head_error_without_state: bool,
    pub head_error_omitted: bool,
    pub step_events_duplicate: bool,
    pub step_events_wrong_position: bool,
    pub step_events_missing_attempt_id: bool,
    pub step_events_wrong_attempt_id: bool,
    pub step_events_before_durability: bool,
    pub step_events_no_evidence: bool,
    pub step_events_content_member: Option<&'static str>,
    pub step_events_malformed_rewrite_member: Option<(&'static str, &'static str)>,
    pub step_events_fallback: Option<&'static str>,
    pub step_events_wrong_publisher: bool,
    pub system_text_default_invents_preset: bool,
    pub system_text_facts_rewrites: bool,
    pub system_text_facts_ignores_opt_in: bool,
    pub system_text_facts_accepts_malformed: bool,
    pub system_text_facts_refuses: bool,
    pub system_text_host_facts_malformed: bool,
    pub system_text_default_ignores_catalog: bool,
    pub incarnation_changes_on_cut: bool,
    pub incarnation_reused_on_recreation: bool,
    pub head_sender_ignores_caller: bool,
    pub head_sender_grant_for_unnamed_caller: bool,
    pub head_sender_owner_absent: bool,
    pub head_sender_omitted: bool,
    pub head_sender_a_idle_start: bool,
    pub head_fallback_until: Option<&'static str>,
    pub declare_head_fallback: bool,
    pub head_backup_since_ms: Option<u64>,
    pub declare_head_backup: bool,
    pub session_usage_sum_wrong: bool,
    pub session_usage_since_wrong: bool,
    pub session_usage_reset_on_rewind: bool,
    pub session_usage_unknown_zero: bool,
    pub head_model_from_plan: bool,
    pub head_model_variant_conflict: bool,
    pub output_refs: Option<&'static str>,
    pub shown_part_numbers_missing: bool,
    pub held_calls_never_listed: bool,
    pub held_calls_stale: bool,
    pub held_calls_event_missing: bool,
    pub held_calls_event_wrong_key: bool,
    pub held_calls_event_stale: bool,
    pub held_calls_event_empty: bool,
    pub attachments: &'static str,
    pub undelivered_upload: Option<&'static str>,
    /// Store attachment media in the runner's own schema as a `data:` URL
    /// `file` part, with no digest anywhere in the stored message.
    pub attachments_store_data_url: bool,
    pub media: Option<&'static str>,
    pub user_command: Option<&'static str>,
    /// The lineage, read-bound, view-start, history and cost breaks.
    pub lineage: LineageDefect,
    /// Continue to a new model step after a boundary cancellation.
    pub cancel_starts_next_step: bool,
    /// Accept an unlisted cancellation point instead of refusing it.
    pub cancel_accepts_unlisted_at: bool,
    /// Keep waiting for the step boundary when a second cancel asks for
    /// `now`, instead of cancelling immediately.
    pub cancel_ignores_escalation: bool,
    pub cancel_withdraw: Option<CancelWithdrawBehavior>,
    pub cancel_predates_person_stopped: bool,
    /// Omit run attribution from messages whose run is recorded.
    pub attribution_missing_run: bool,
    pub system_prefix_row: bool,
    pub no_attachment_mime_pair: bool,
    pub no_text_only_attachment_model: bool,
    pub no_adopt_host_sessions: bool,
    pub no_complete_cut_sibling: bool,
    /// Mark the first message final, even before a durable terminal exists.
    pub attribution_wrong_final: bool,
    /// Mark a running run's newest message final before its terminal is durable.
    pub attribution_running_final: bool,
    /// Only an assistant message can be final, losing a tool-result terminal.
    pub attribution_assistant_only_final: bool,
    /// Invent a run for a historical record with no run identity.
    pub attribution_invent_run: bool,
    pub attribution_fixture_missing: bool,
    pub attribution_cannot_hold_unattributable: bool,
    /// A read with no cursor answers the oldest page instead of the newest.
    pub tail_returns_oldest: bool,
    /// A call's key is minted from the model's tool_call_id, so a model id
    /// used in two steps gets the same key twice.
    pub call_key_from_model_id: bool,
    /// Recovery cancels a run whose dispatch intent was left unanswered.
    pub cancel_cut_runs: bool,
    /// Recovery seals at the selected point even though no dispatch is unanswered.
    pub seal_recoverable_crash_at: Option<&'static str>,
    pub crash_reason_missing: bool,
    /// Resumption invokes a never-sent call twice, breaking at-most-once dispatch.
    pub dispatch_twice_on_resume: bool,
    /// A step holding `submit_result` still invokes its sibling calls at the
    /// scripted tool provider before the run ends.
    pub structured_output_dispatches_siblings: bool,
    pub structured_output_dispatches_after_submit: bool,
    pub structured_output_buffers_siblings: bool,
    pub structured_output_session_omission_accepted: bool,
    pub structured_output_host_unsupported: bool,
    pub structured_output_claims_host_unsupported: bool,
    pub structured_output_hides_host_unsupported: bool,
    /// Add a group to `role.describe` but not to the subject's capabilities.
    pub claim_unserved_group: Option<&'static str>,
    /// A guaranteed runner falsely answers pending for a steer send.
    pub guaranteed_steer_pending: bool,
    /// Answer `pending` to a steer sent into a running turn held by a tool
    /// call, though a guaranteed runner must never answer `pending`.
    pub held_steer_pending: bool,
    /// Answer `pending` only to the re-send of a steer into a held turn; the
    /// first answer stays correct.
    pub held_steer_retry_pending: bool,
    /// Return a different delivery receipt on the re-send of a steer into a
    /// held turn than on its first answer.
    pub held_steer_retry_unstable: bool,
    /// End the held turn before answering a steer into it, so the steer is
    /// answered while no run is in progress.
    pub held_steer_ends_run: bool,
    /// Omit the receipt on the final re-send after the held run ends.
    pub held_steer_final_absent: bool,
    /// Supply a receipt during the hold, then change its reference after release.
    pub held_steer_after_release_unstable: bool,
    /// A re-send of a delivered steer changes its receipt.
    pub resend_steer_unstable: bool,
    pub send_turn_receipt: Option<SendTurnReceipt>,
    /// Name the wrong thing in the `ref` of step receipts.
    pub step_ref: Option<StepRefFault>,
    /// Answer a steer into a running turn with `state: "step"` instead of
    /// the turn's `active` or `finished` state.
    pub steer_reply_state_step: bool,
    /// Every answer to a send names a submission_id of its own, so a retry
    /// names another one than the send was answered with.
    pub retry_new_submission_id: bool,
    /// Compare the raw retry model with the accepted model after adding defaults,
    /// or let a retry change the model without refusing it.
    pub first_send_plan_retry: Option<&'static str>,
    /// In the retry reply cases, answer the send with `delivered: step` and
    /// its retries with `pending`: a receipt moving backward.
    pub retry_delivered_step_then_pending: bool,
    /// In the retry reply cases, answer the send with `delivered: unknown`
    /// and its retries with `step`: a final receipt changing.
    pub retry_delivered_unknown_then_step: bool,
    /// A send_id reused with another prompt or delivery mode is answered as
    /// a retry of the first send, writing nothing, instead of refused
    /// `send_id_reuse`.
    pub reuse_accepted: bool,
    /// Once a queued send's run has ended, its second retry is answered
    /// `active` while the first was answered `finished`: two retries that
    /// differ in state after nothing could have moved.
    pub retry_state_moves_after_end: bool,
    /// `session.adopt` writes a user message into the transcript, which an
    /// adoption must never do.
    pub adopt_writes_message: bool,
    /// A deliberately incorrect implementation of opening or replaying adoption.
    pub adopt_open: Option<&'static str>,
    pub adopt_import: Option<(&'static str, &'static str)>,
    pub adopt_pending: Option<AdoptPendingFault>,
    pub apply_refresh_before_adoption: bool,
    /// Opt in to host start; `faithful` serves the contract, other values
    /// select one isolated host-start defect.
    pub host_start: Option<&'static str>,
    /// `session.adopt` from a caller other than the recorded owner takes the
    /// session over instead of being refused `scope_owner_mismatch`.
    pub adopt_takes_over_owner: bool,
    /// Embedded numbering results omit the stored call id, while their fixtures
    /// retain the marker, exercising part lookup by marker instead of identity.
    pub tags_marker_only_results: bool,
    /// A turn the host starts creates no run: nothing answers it on
    /// `run.result`, `run.status` or the stream.
    pub host_turns_without_run: bool,
    /// A template send whose `part_tag` slot names a part the session does
    /// not show is accepted, the slot rendered as written.
    pub order_template_part_gone_accepted: bool,
    /// `run.tool_calls` lists a run's calls in reverse dispatch order.
    pub run_tool_calls_reversed: bool,
    /// A provider error or a lost tool reply ends the run as interrupted.
    pub tool_outcome_interrupts_run: bool,
    /// A `delivery_order` list without `idle_start` starts a run on an idle
    /// session.
    pub order_starts_runs_without_idle_start: bool,
    /// A template send's slots are substituted without validation, so an
    /// out-of-range value renders and goes out as system text.
    pub order_template_slots_unchecked: bool,
    /// A datetime template renders its raw Unix seconds instead of UTC text.
    pub order_datetime_unformatted: bool,
    /// A `delivery_order` send from a module the plan does not name is
    /// admitted.
    pub order_admits_any_sender: bool,
    /// A send with the same `dedupe_key` queues beside the earlier one
    /// instead of replacing it.
    pub order_dedupe_keeps_both: bool,
    /// `expires_at_ms` is ignored: an expired send is still delivered.
    pub order_expiry_ignored: bool,
    /// The last possible mode of a list wins instead of the first.
    pub order_last_possible_mode: bool,
    pub order_before_staging: bool,
    /// A runner without the `delivery_order` group accepts a list in
    /// `delivery`, delivering it as a legacy `queue`.
    pub order_list_accepted_without_group: bool,
    /// A list member (`template`, `dedupe_key`, `expires_at_ms`) beside a
    /// string or absent `delivery` is ignored instead of refused.
    pub order_members_without_list_accepted: bool,
    /// Queue a list even when none of its modes is declared by the runner.
    pub order_undeclared_modes_queued: bool,
    /// Use capability groups alone, ignoring the advertised mode restriction.
    pub order_modes_ignored: bool,
    /// A template send carrying `"prompt": ""` is accepted as if it carried
    /// no prompt, instead of refused naming `template`.
    pub order_template_with_empty_prompt_accepted: bool,
    /// `session.read` serves the host's live record, so a host-side metadata
    /// change shows up in an entry's bytes under the same lineage.
    pub read_serves_live_host_metadata: bool,
    /// A run's `usage` reports `reasoning_tokens` as `0` when no step
    /// reported any, at the top and in every `by_model` entry, instead of
    /// leaving the total absent.
    pub usage_absent_reasoning_as_zero: bool,
    pub stopped_usage_model_omits_estimated: bool,
    pub stopped_event_duplicates_estimate: bool,
    pub no_model_stream_hold: bool,
    /// Bill reasoning as extra output by adding it to the step's output
    /// count, as a runner that reads it as an addition rather than a
    /// breakdown would.
    pub usage_reasoning_added_to_output: bool,
    /// Emit only the five-minute cache-write part, omitting the one-hour part.
    pub usage_partial_cache_write_split: bool,
    /// Emit both cache-write parts with a sum greater than the total.
    pub usage_non_summing_cache_write_split: bool,
    /// Apply the cache-write split defect to each model rather than the run.
    pub usage_model_cache_write_split: bool,
    /// After a restart, `send.status` answers a queued send that was
    /// delivered before it `pending` again, as a status kept only in memory
    /// would; a re-send still answers from the durable record.
    pub send_status_pending_after_restart: bool,
    /// A queued send delivered as a steer is answered `delivered: {as:
    /// step, ref}` without `run_id` even though the runner declares `run_ops`,
    /// on a re-send and on `send.status`.
    pub delivered_steer_without_run_id: bool,
    /// A planned-stop seal deliberately omits its durable reason.
    pub interrupt_shutdown_reason_missing: bool,
    pub interrupt_after_draining: bool,
    pub shutdown_send_awaits: Option<&'static str>,
    /// Sibling call positions are reversed without changing the listed calls.
    pub run_tool_calls_positions_swapped: bool,
    /// An open call falsely claims a stored result location.
    pub run_tool_calls_open_result_ordinal: bool,
    /// Embed results in the requesting message; keep it unreadable until every
    /// tool returns so reads never expose a message that will change.
    pub run_tool_calls_embedded_results: bool,
    /// A finished requesting message loses the arguments its listed call names.
    pub run_tool_calls_omit_finished_arguments: bool,
    /// Serve open requesting messages without arguments, then restore them
    /// after the tool returns, changing content that readers already saw.
    pub run_tool_calls_open_message_without_arguments: bool,
    pub directives: DirectiveDefect,
    /// The model-response limit is ignored.
    pub max_steps_ignored: bool,
    /// The max_steps terminal is written without its pending calls' results.
    pub max_steps_unsealed: bool,
    /// A `session.refresh` with the `immediately` rung applies inside the
    /// run that is running, so its next step sees the new tools.
    pub refresh_applies_mid_run: bool,
    /// A `session.refresh` answers `run_in_progress: false` while a run is
    /// running.
    pub refresh_hides_running_run: bool,
    /// A `session.refresh` answers `applies_from_next_run: true` whatever
    /// its rung, though a rung whose point is not met waits.
    pub refresh_claims_next_run: bool,
    /// The `immediately` rung waits for a rebuild like the other rungs.
    pub immediately_waits_for_rebuild: bool,
    /// Not a defect: the session's baseline states only the `immediately`
    /// rung, as a runner that applies every change at the next run would.
    pub states_only_immediately: bool,
    /// An identical repeat of a refresh is refused `generation_stale`.
    pub refresh_repeat_refused: bool,
    pub kept_items: Option<kept_items::KeptItemsFault>,
    /// A refresh at or below the accepted generation is accepted.
    pub refresh_stale_accepted: bool,
    /// The host's tool set is checked by name only, so a changed
    /// definition under a kept name is accepted.
    pub host_set_by_name_only: bool,
    /// `session.flush_prefix` never applies the pending change.
    pub flush_ignored: bool,
    /// `session.flush_prefix` applies the pending change inside the run
    /// that is running.
    pub flush_applies_mid_run: bool,
    /// A step that reaches the limit ends the run `max_steps` even when it
    /// asked for no tool call, or called `submit_result`, instead of
    /// completing it.
    pub max_steps_on_final_step: bool,
    /// The requested output maximum is not passed to the scripted model.
    pub max_output_tokens_ignored: bool,
    /// A temperature sent without an output cap is not passed to the model.
    pub temperature_ignored: bool,
    /// A temperature is lost when it shares generation with an output cap.
    pub temperature_with_output_cap_lost: bool,
    /// Malformed temperatures are accepted instead of refused.
    pub temperature_invalid_accepted: bool,
    /// Empty tools leaves the plan's tools offered to the model.
    pub no_tools_ignored: bool,
    /// A later tools member on a plan session is silently ignored.
    pub late_plan_tools_ignored: bool,
    /// A display row of an assistant message whose stored body names no
    /// model is served without `model`.
    pub display_drops_model: bool,
    /// Exercise the display projection case using wrapped Pi journal bodies.
    pub display_pi_profile: bool,
    /// Incorrectly relabel Pi tool-result runtime rows as user rows.
    pub display_pi_wrong_role: bool,
    /// Exercise decoded OpenCode 2 bodies, including system notices.
    pub display_opencode_v2_profile: bool,
    /// Incorrectly relabel OpenCode 2 system notices as user rows.
    pub display_opencode_v2_wrong_role: bool,
    /// Exercise the projection check using Gemini agent steps.
    pub display_gemini_steps_profile: bool,
    /// Incorrectly use Gemini's native user role for a tool-result row.
    pub display_gemini_steps_wrong_role: bool,
    /// Host marks/codes with matching read facts, or deliberately invalid marks,
    /// projection text, read-fact keys, roles or agreement between the two forms.
    pub display_host: Option<&'static str>,
    pub model_fallback: Option<&'static str>,
    /// Valid `reply_model` on assistant read entries (or deliberately invalid
    /// value, role or default-read leak when named by the mode).
    pub reply_model: Option<&'static str>,
    /// Serve `live_id` on replies and `joined_sends` on user messages, right
    /// (`valid`) or with the fault that the mode names.
    pub joined_sends: Option<&'static str>,
    /// Serve native bodies and display rows without naming a shared profile.
    pub display_no_profile: bool,
    /// A cut keeps exactly its bound's bytes, splitting a character and
    /// patching the split with U+FFFD.
    pub display_cut_lossy: bool,
    /// A cut payload is served without `arguments_truncated` or `truncated`.
    pub display_cut_unflagged: bool,
    /// A display read without `limits` is cut by the apps' limits.
    pub display_default_limits: bool,
    /// While a model step is held, the display page serves a row for it.
    pub display_in_progress_row: bool,
    /// The default `session.read` entry of a user message carries the
    /// send's `client_message_id` inside its body.
    pub client_id_in_read: bool,
    /// A re-send under the same `send_id` with another `client_message_id`
    /// is answered as a retry.
    pub client_id_reuse_accepted: bool,
    /// No `tool_finished` event is written.
    pub live_tool_finished_missing: bool,
    /// No `run_finished` event is written.
    pub live_run_finished_missing: bool,
    /// A call replayed from history stored without times gets the time its
    /// record was replayed at as `started_at` and `finished_at`, instead of
    /// leaving both out.
    pub live_tool_time_invented: bool,
    /// A newly attached stream gets no replay of the step in flight.
    pub live_attach_skips_replay: bool,
    /// Live attach omits the current step's durable controls.
    pub live_attach_skips_controls: bool,
    /// Live attach also replays controls from earlier steps.
    pub live_attach_earlier_controls: bool,
    /// Live attach puts durable controls after the display snapshot.
    pub live_attach_controls_after_snapshot: bool,
    /// Live attach replays durable history even when idle.
    pub live_attach_idle_replays: bool,
    /// Display frames carry a `seq` of their own, apart from control frames.
    pub live_seq_per_lane: bool,
    /// A run a `queue` send started names an id the runner made for its
    /// queue in `run_started.send_id`, not the send's own `send_id`.
    pub run_cause_internal_id: bool,
    /// A run a later `queue` send started (any but the admitting send)
    /// carries no `send_id` on `run_started`.
    pub run_cause_omitted_after_admission: bool,
    /// A run an interrupt started names the interrupted run's send in
    /// `run_started.send_id`, not the interrupting send.
    pub run_cause_names_interrupted: bool,
    /// A plan-named sender's `interrupt` is admitted without the entry's
    /// `interrupt` grant.
    pub order_interrupt_grant_ignored: bool,
    /// `interrupt` stays the owner's: a plan-named sender's interrupt is
    /// refused even with the grant.
    pub order_interrupt_owner_only: bool,
    /// A plan-named sender's string `queue` or `steer` is refused
    /// `scope_owner_mismatch`, as if only lists came from named senders.
    pub order_named_sender_strings_refused: bool,
    /// The default `session.read` entry of a user message carries the
    /// sender's module as `sender`.
    pub sender_in_read: bool,
    /// Display entries and live tool events leave out every call's
    /// `call_key`.
    pub call_identity_omits_key: bool,
    pub call_outcomes: Option<&'static str>,
    /// Import discards the source key and mints another one.
    pub call_identity_import_remints_key: bool,
    /// Local calls incorrectly name the serving runner as their carrier.
    pub call_identity_own_carrier: bool,
    /// Imported calls omit their minting runner's carrier.
    pub call_identity_drops_carrier: bool,
    /// The adapter does not implement the imported-call seed hook.
    pub call_identity_no_import_hook: bool,
    /// Display entries and live tool events carry a sibling call's
    /// `call_key` instead of their own.
    pub call_identity_swaps_keys: bool,
    /// `schema_pin` is computed from the catalog as it stands when read,
    /// instead of the pin recorded at dispatch.
    pub call_identity_pin_from_catalog: bool,
    /// A call denied before dispatch carries the catalog's current pin.
    pub call_identity_pin_on_denied: bool,
    /// Live tool events leave out every call's `call_key`; display history
    /// rows keep it.
    pub call_identity_live_omits_key: bool,
    /// Live tool events carry a sibling call's `call_key`; display history
    /// rows carry the call's own.
    pub call_identity_live_swaps_keys: bool,
    /// Live tool events of a denied call carry the catalog's current pin;
    /// display history rows carry none.
    pub call_identity_live_pin_on_denied: bool,
    /// Cap stored output-reference fixture results at the given byte length,
    /// then append the given note.
    pub output_refs_tool_result_cap: Option<(usize, &'static str)>,
    /// Report the original provider result's byte length and SHA-256 in
    /// output-reference metadata, even when the stored result is capped.
    pub output_refs_uncapped_metadata: bool,
    /// Store snapshot fixture results after another tagged text part.
    pub output_refs_result_after_text: bool,
    /// A run whose rich UI plan carries no stamp is stamped all the same.
    pub rich_ui_stamps_unstamped_run: bool,
    /// Every surface serves another valid stamp than the one fetched.
    pub rich_ui_wrong_value: bool,
    /// The first of a stamped run's assistant messages is left unstamped on
    /// display rows and opt-in read entries.
    pub rich_ui_skips_an_assistant_row: bool,
    /// The user display rows of a stamped run carry its stamp.
    pub rich_ui_on_user_rows: bool,
    /// The user `session.read` entries of a stamped run carry its stamp.
    pub rich_ui_read_on_user_entry: bool,
    /// `session.read` entries carry the stamp without `include_rich_ui`.
    pub rich_ui_read_without_opt_in: bool,
    /// `session.head` never carries `last_run_rich_ui`.
    pub rich_ui_head_omitted: bool,
    /// `session.head` carries the latest stamp any run had, not the last run's.
    pub rich_ui_head_leftover: bool,
    /// `session.head` uses the last stored step's stamp instead of the current plan's.
    pub rich_ui_head_from_step: bool,
    /// Two different stamps in one plan are admitted, the first one kept.
    pub rich_ui_conflict_accepted: bool,
    pub upfront_filters_tools: bool,
    pub upfront_accepts_stale: bool,
}

/// What the subject and every module incarnation share: the scripted model
/// and the scripted tool provider live outside the runner, so they survive
/// its kills.
struct World {
    post_tool_hooks: post_tool_hooks::State,
    saved_output: saved_output::State,
    serves_reads: AtomicUsize,
    pre_delivery_next: Mutex<BTreeMap<String, String>>,
    pre_step_refusals: Mutex<BTreeSet<String>>,
    spend_limits: Mutex<BTreeMap<String, on_spend_limit::ArmedLimit>>,
    decline_budget_peers:
        Mutex<BTreeMap<String, cortexkit_role_llm_runner_conformance::CardWithdrawalBudgetPeer>>,
    spend_checks: Mutex<BTreeMap<String, spend_check_wait::Fixture>>,
    unsettled_checks: Mutex<BTreeMap<String, spending_unsettled::Fixture>>,
    wait_account: Mutex<wait_for_account::Fixture>,
    spend_limit_refuse_at_send: bool,
    tool_input_cap: Option<usize>,
    tool_input_refusals: Arc<AtomicUsize>,
    call_yield: call_yield::State,
    fork_ingress: Mutex<fork_answer::Ingress>,
    intakes: Mutex<BTreeMap<String, history_intake::Intake>>,
    folders: Mutex<BTreeMap<String, follows_folder::Fixture>>,
    billing_scopes: Mutex<BTreeMap<String, billing_owner::Fixture>>,
    billing_route_generation: AtomicU64,
    routing_peers:
        Mutex<BTreeMap<String, cortexkit_role_llm_runner_conformance::RecordingRoutingPeer>>,
    routed_methods: Vec<String>,
    host_created_at: Mutex<BTreeMap<(String, String), u64>>,
    read_tool_times: Mutex<BTreeMap<String, Vec<cortexkit_role_llm_runner::read::ToolTime>>>,
    /// Reads that served a `live_id` under the `live_id_lost_later` fault.
    joined_reads: AtomicUsize,
    step_event_policy: cortexkit_role_llm_runner::step_events::StepEvents,
    step_publications: Mutex<
        BTreeMap<String, Vec<cortexkit_role_llm_runner_conformance::step_events::PublishedStep>>,
    >,
    system_text_default: Mutex<BTreeMap<String, system_text_default::Provider>>,
    kept_items: Mutex<BTreeMap<String, kept_items::Catalog>>,
    held_replies: Mutex<BTreeMap<String, held_calls::HeldReply>>,
    /// Held-release provider fixtures, by session.
    held_releases: Mutex<BTreeMap<String, held_calls::HeldRelease>>,
    /// Host entries every session holds before the runner numbered
    /// anything, unless the hook seeded another count for it.
    /// Each session's history in the host before the runner numbered
    /// anything: the host's own storage, outside the runner's log.
    host_prefixes: Mutex<BTreeMap<String, Vec<history::HostEntry>>>,
    /// Sessions whose host history ends in a cut the host made before the
    /// runner adopted them.
    host_cuts: Mutex<BTreeSet<String>>,
    user_commands: Mutex<user_commands::Commands>,
    retention_defect: RetentionDefect,
    retention_delete_ms: u64,
    epoch: tokio::time::Instant,
    retention_clock_advanced_ms: AtomicU64,
    held_paused: bool,
    advertise_status: bool,
    cancel_step_boundary: bool,
    defects: Defects,
    /// Store media the way a runner whose own schema keeps it inline does,
    /// as a `data:` URL `file` part that carries the digest nowhere.
    data_url_media: bool,
    queue_receipt_pending_then_unknown: bool,
    first_answer_pending: bool,
    pending_opening_send: bool,
    steer_receipt_confirm: bool,
    omit_first_steer_receipt: bool,
    early_held_steer_receipt: Option<Delivered>,
    early_idle_turn_receipt: bool,
    held_steer_receipts: Mutex<Vec<Option<Delivered>>>,
    /// Counts invalid answers produced by the held-turn steer defects,
    /// so a test can prove its defect actually took effect.
    held_steer_break_answers: AtomicUsize,
    groups: Vec<String>,
    delivery_order_modes: Option<Vec<String>>,
    scripts: Mutex<BTreeMap<String, Script>>,
    model_calls: Mutex<BTreeSet<(String, String, usize)>>,
    /// What each session's scripted route reports about schema-constrained
    /// output, as a catalog row would; a missing entry is not stated.
    structured_output_support: Mutex<BTreeMap<String, Option<bool>>>,
    /// Every model request the scripted model received, per session.
    model_requests: Mutex<BTreeMap<String, Vec<ModelRequestObservation>>>,
    native_empty: Mutex<native_empty::Capture>,
    service_tier_sessions: Mutex<BTreeSet<String>>,
    pending_model_holds: Mutex<BTreeSet<String>>,
    capless_models: Mutex<BTreeSet<String>>,
    held_models: Mutex<BTreeMap<String, String>>,
    stop_all: Mutex<BTreeMap<String, stop_all::Log>>,
    staging_holds: Mutex<BTreeSet<String>>,
    invocations: Mutex<BTreeMap<String, usize>>,
    tool_route_calls: tool_routes::ProviderCalls,
    tool_outcomes: Mutex<BTreeMap<String, ScriptedToolOutcome>>,
    held: Mutex<BTreeSet<String>>,
    released: Mutex<BTreeSet<String>>,
    /// Every `session.read` and `session.head` request received, served or
    /// not.
    transcript_calls: Mutex<BTreeMap<String, usize>>,
    /// Every `run.result` request received, served or not.
    run_result_calls: AtomicUsize,
    /// Every `session.adopt` request received, served or not.
    adopt_calls: AtomicUsize,
    /// Whether the scripted route supports a turn-scoped system message.
    turn_system: bool,
    /// The runner applies llm-runner §11.3.1's cut instead of the discard.
    cuts_results: bool,
    /// The host's limit for failed results the runner cuts them to
    /// (llm-runner §11.3.1), measuring refusals as [`render_refusal`]
    /// renders them; `None` when the runner applies only the shared limits.
    host_limit: Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit>,
    host_success_limit: Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit>,
    turn_system_cleared: Mutex<bool>,
    /// Sessions whose next model request waits at the context ceiling.
    ceiling_holds: Mutex<BTreeSet<String>>,
    /// The model each session's requests go to, when switched from the
    /// fake's own.
    models: Mutex<BTreeMap<String, String>>,
    /// The prompt-cache lifetime each session's requests carry.
    observed_cache_lifetimes: Mutex<BTreeMap<String, Option<u64>>>,
    warm_sessions: Mutex<BTreeMap<String, keep_warm::State>>,
    warm_now: AtomicU64,
    cache_policy_zone: String,
    /// Sessions whose next model answer streams this many parts and holds.
    stream_holds: Mutex<BTreeMap<String, usize>>,
    /// The step in flight of each session whose answer is held mid-stream:
    /// the `mid` its message will have, and the parts streamed so far.
    in_flight: Mutex<BTreeMap<String, (String, Vec<ScriptedPart>)>>,
    /// How many `run.result` reads of an ended run still answer `active`,
    /// modelling a runner that reports the run as ended only a moment after
    /// the send returns.
    late_seal_reads: AtomicUsize,
    /// The clock rewrite rides are timed by, in milliseconds: the scripted
    /// provider's delay and the ride's deadline both count on it. Each
    /// `pause` of the subject moves it [`RIDE_TICK_MS`].
    ride_clock: AtomicU64,
    /// Shared with [`FakeSubject::current_case`].
    current_case: Arc<Mutex<Option<&'static str>>>,
    /// Shared with [`FakeSubject::route_calls`].
    route_calls: RouteCalls,
    /// The pin the scripted tool provider's catalog gives the scripted tool
    /// for a session once `change_tool_definition` changed it; otherwise
    /// the dispatched fixture definition's.
    tool_pins: Mutex<BTreeMap<String, String>>,
    /// The `schema_pin` each call arrived at the scripted tool provider
    /// with, by its arguments.
    dispatched_pins: Mutex<BTreeMap<String, Option<String>>>,
    /// The arguments of the calls the runner denies before dispatch.
    denied: Mutex<BTreeSet<String>>,
    /// The stamp (or JSON `null`) each scripted system-text provider of a
    /// session's rich UI plan answers, in plan order.
    rich_ui_answers: Mutex<BTreeMap<String, Vec<Value>>>,
    /// The stamp (or `null`) a session's next run's plan carries once the
    /// adapter replanned it.
    rich_ui_replans: Mutex<BTreeMap<String, Value>>,
    /// Sessions whose waits for a person name an account.
    awaited_accounts: Mutex<BTreeSet<String>>,
    /// The move that freezes each session, by session name.
    moves: Mutex<BTreeMap<String, String>>,
    test_seals: Mutex<BTreeMap<String, sealed_first::Seal>>,
}

/// Route requests in arrival order: the case marked current when each
/// arrived, and its method.
pub type RouteCalls = Arc<Mutex<Vec<(Option<&'static str>, String)>>>;

/// Apply the runner's cut (llm-runner §11.3.1) to a result record before it is
/// stored, recording what it left out as the record's `cut`. A string result
/// is a legacy body; an `error` is a refusal, or a `tool-result/v1` error reply
/// or a legacy failed reply when its `format` says so. The fake joins a
/// reply's text parts with `\n`. With a `host_limit`, failed results are cut
/// to it too, a refusal measured as [`render_refusal`] renders it.
fn cut_result(
    record: &mut Value,
    defects: &Defects,
    host_limit: Option<&cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit>,
    host_success_limit: Option<&cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit>,
) {
    use cortexkit_role_llm_runner::tool_result_limit as limit;
    use cortexkit_role_tool_provider::result::{ContentPart, ToolResult};

    // The reply's text parts joined with `\n`, and its last part: the note
    // part as the fake stores it.
    let joined = |reply: &ToolResult| {
        let mut texts: Vec<&str> = reply
            .content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        if defects.cut_note_part_without_line_break {
            if let Some(note) = texts.last_mut() {
                *note = note.trim_start_matches('\n');
            }
        }
        let note_part = texts.last().map(|note| (*note).to_owned());
        if defects.cut_without_note {
            texts.pop();
        }
        (texts.join("\n"), note_part)
    };
    let mut stored_note_part = None;
    let content = &mut record["content"];
    let cut = if let Some(text) = content.as_str() {
        let selected = json!(text);
        let cut = match host_success_limit {
            Some(host) if !defects.host_success_limit_ignored => {
                limit::cut_legacy_for_host(&selected, host)
            }
            _ => limit::cut_legacy(&selected),
        };
        let Some((reply, cut)) = cut else {
            return;
        };
        let (text, note_part) = joined(&reply);
        *content = json!(text);
        stored_note_part = note_part;
        cut
    } else if let Some(error) = content.get_mut("error") {
        let Some(mut message) = error["message"].as_str().map(str::to_owned) else {
            return;
        };
        if error["format"] == "tool-result/v1" {
            let code = error["code"].as_str().unwrap_or_default().to_owned();
            let mut reply = ToolResult::new(vec![ContentPart::text(message)]).with_error(code);
            let cut = match host_limit {
                Some(host) => limit::cut_for_host(&mut reply, host),
                None => limit::cut(&mut reply),
            };
            let Some(cut) = cut else {
                return;
            };
            let (text, note_part) = joined(&reply);
            error["message"] = json!(text);
            stored_note_part = note_part;
            if defects.cut_error_loses_code {
                error.as_object_mut().unwrap().remove("code");
            }
            cut
        } else if error["format"] == "legacy" {
            let selected = if defects.host_legacy_measures_wrapper && error.get("body").is_some() {
                // Reproduce the old bug before the helper can reject the envelope.
                Value::String(error["body"].to_string())
            } else {
                json!(message)
            };
            let cut = match host_limit {
                Some(host) if !defects.host_legacy_shared_only => {
                    limit::cut_legacy_for_host(&selected, host)
                }
                _ => limit::cut_legacy(&selected),
            };
            let Some((reply, cut)) = cut else {
                return;
            };
            let (text, note_part) = joined(&reply);
            error["message"] = json!(text);
            stored_note_part = note_part;
            cut
        } else {
            let cut = match host_limit {
                None => limit::cut_refusal(&mut message),
                Some(host) if defects.host_refusal_unrendered || defects.host_refusal_plain => {
                    limit::cut_refusal_for_host(&mut message, host)
                }
                Some(host) => {
                    limit::cut_refusal_for_host_rendered(&mut message, host, render_refusal)
                }
            };
            let Some(cut) = cut else {
                return;
            };
            if defects.cut_refusal_note_inline {
                message = message.replacen("\n[The runner cut", "[The runner cut", 1);
            }
            error["message"] = json!(message);
            cut
        }
    } else {
        return;
    };
    let lines_omitted = cut.lines_omitted + usize::from(defects.cut_lines_omitted_off);
    record["cut"] = json!({"lines_omitted": lines_omitted, "bytes_omitted": cut.bytes_omitted});
    if let Some(note_part) = stored_note_part {
        record["note_part"] = json!(note_part);
    }
}

/// How the fake hands a refusal to its host when it cuts to the host's limit:
/// a JSON object holding the code, the message and the outcome, so escaping
/// and the object make the text the host measures longer than the message.
fn render_refusal(message: &str) -> String {
    json!({"code": "provider_error", "message": message, "outcome": "provider_error"}).to_string()
}

/// Select the fake's legacy `output` string or its envelope's text parts.
fn legacy_text(body: &Value) -> Option<String> {
    if let Some(text) = body.get("output").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    let texts = body
        .get("content")?
        .as_array()?
        .iter()
        .map(|part| {
            (part["type"] == "text")
                .then(|| part["text"].as_str())
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    Some(texts.join("\n"))
}

const NO_LEGACY_CONTENT: &str = "Tool returned no model-facing content.";

impl World {
    fn adopt_import_fault(&self) -> Option<&'static str> {
        let (case, fault) = self.defects.adopt_import?;
        (*self.current_case.lock().unwrap() == Some(case)).then_some(fault)
    }

    fn now(&self) -> u64 {
        1_790_000_000_000
            + self.epoch.elapsed().as_millis() as u64
            + self.retention_clock_advanced_ms.load(Ordering::SeqCst)
    }
    fn serves(&self, group: &str) -> bool {
        self.groups.iter().any(|served| served == group)
    }

    /// The pin the scripted tool provider's catalog gives the scripted tool
    /// for `session` now.
    fn catalog_pin(&self, session: &str) -> String {
        self.tool_pins
            .lock()
            .unwrap()
            .get(session)
            .cloned()
            .unwrap_or_else(|| {
                cortexkit_role_llm_runner_conformance::call_identity::DISPATCHED_DEFINITION
                    .schema_pin
                    .to_owned()
            })
    }

    fn declares_mode(&self, mode: Mode) -> bool {
        let mut describe = RoleDescribe::default().with_capabilities(self.groups.clone());
        if !self.defects.order_modes_ignored {
            describe.delivery_order_modes = self.delivery_order_modes.clone();
        }
        mode.is_declared_by(&describe)
    }

    fn invoke(&self, arguments: &Value) -> Option<Value> {
        self.dispatch_tool(arguments)
            .expect("this scripted call has no provider fault configured")
    }

    /// Count receipt at the scripted provider before answering, holding or
    /// cutting off the call.
    fn dispatch_tool(&self, arguments: &Value) -> Result<Option<Value>, ScriptedToolOutcome> {
        let key = large::encoded(arguments);
        *self
            .invocations
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default() += 1;
        if let Some(outcome) = self.tool_outcomes.lock().unwrap().get(&key) {
            return Err(outcome.clone());
        }
        let scripts = self.scripts.lock().unwrap();
        let Some(call) = scripts
            .values()
            .flat_map(|script| script.tool_calls())
            .find(|call| &call.arguments == arguments)
        else {
            return Ok(None);
        };
        if call.hold && !self.released.lock().unwrap().contains(&key) {
            self.held.lock().unwrap().insert(key);
            return Ok(None);
        }
        Ok(Some(call.result.clone()))
    }

    fn result_of(&self, arguments: &Value) -> Value {
        self.scripts
            .lock()
            .unwrap()
            .values()
            .flat_map(|script| script.tool_calls())
            .find(|call| &call.arguments == arguments)
            .map(|call| call.result.clone())
            .unwrap_or(Value::Null)
    }
}

struct Killed;

#[derive(Clone, Debug)]
struct Msg {
    reply_method: Option<reply_method::ReplyMethod>,
    /// `None` for an entry that no run under a plan wrote.
    turn_end_word: Option<cortexkit_role_llm_runner::turn_end_stamp::TurnEndStamp>,
    rich_ui: Option<Value>,
    marks: cortexkit_role_llm_runner::message_marks::MessageMarks,
    notices: Vec<cortexkit_role_llm_runner::read::NoticeFact>,
    attribution: Option<String>,
    completed_at: Option<u64>,
    ordinal: u64,
    mid: String,
    body: Value,
    /// The host's own copy, written at its save seam rather than on read.
    host_body: Value,
    run_id: String,
    /// The keys of the calls an assistant message carries, in order.
    calls: Vec<String>,
    /// For an entry written by a delivered `delivery_order` send: the mode
    /// it went out in, as the entry's `delivered_as`.
    delivered_as: Option<Value>,
    /// When the record that wrote the message was committed.
    written_at: u64,
    /// The `client_message_id` of the send that wrote this user message,
    /// kept beside its body.
    client_message_id: Option<String>,
    /// The route principal whose send wrote this user message, kept beside
    /// its body; `None` for a turn the host started.
    sender: Option<String>,
    send_id: Option<String>,
}

/// A `session.send` carrying a `delivery_order` list that the fake
/// accepted, queued until a boundary where one of its modes is possible.
#[derive(Clone, Debug)]
struct Queued {
    attribution: Option<String>,
    send_id: String,
    sender: String,
    text: String,
    modes: Vec<Mode>,
    dedupe_key: Option<String>,
    expires_at_ms: Option<u64>,
    /// The text is a plan template's rendering.
    system: bool,
    /// The request as received, for idempotency.
    request: Value,
    /// `pending`, `delivered`, `superseded`, `retracted`, `not_delivered` or `expired`.
    state: String,
    /// When the send began waiting on the durable idle queue.
    wait_since_ms: u64,
    /// Reason of a `not_delivered` queue end.
    not_delivered_reason: Option<String>,
    /// Once delivered: how, and into which run.
    delivery: Option<QueuedDelivery>,
}

/// How a queued `delivery_order` send was delivered, as its re-send answers
/// it: `step` with the stored row for a send that went into a running run,
/// `turn` with the run for one that started a run.
#[derive(Clone, Debug)]
struct QueuedDelivery {
    r#as: &'static str,
    r#ref: String,
    run_id: String,
}

#[derive(Clone, Debug)]
struct SendRec {
    prompt: String,
    delivery: String,
    plan_model: Option<Value>,
    run_id: String,
    row_id: String,
    steered_into_running: bool,
    admitted: bool,
    resend_count: usize,
    client_message_id: Option<String>,
    on_spend_limit: Option<OnSpendLimit>,
    not_delivered_reason: Option<String>,
    retention_policy: Option<cortexkit_role_llm_runner::session_retention::RetentionPolicy>,
    marks: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug)]
struct RunRec {
    awaits: Option<cortexkit_role_llm_runner::awaits::RunAwaits>,
    spending_choice: Option<String>,
    route_decision_id: Option<String>,
    account_route: Option<cortexkit_role_llm_runner::send::AccountRoute>,
    directives: Vec<cortexkit_role_llm_runner::directives::DirectiveName>,
    max_steps: Option<u64>,
    max_output_tokens: Option<u64>,
    consecutive_cuts: usize,
    temperature: Option<f64>,
    service_tier: Option<cortexkit_role_llm_runner::service_tier::ServiceTier>,
    finish: Option<cortexkit_role_llm_runner::finish::Finish>,
    no_tools: bool,
    run_id: String,
    state: String,
    reason: Option<String>,
    on_spend_limit: OnSpendLimit,
    spend_limit: Option<Value>,
    final_ordinal: Option<u64>,
    final_text: Option<String>,
    error: Option<Value>,
    detail: Option<Value>,
    cancel_requested: bool,
    cancel_at: String,
    /// The run's frozen structured-output request with its enforcement, from
    /// the send that started it.
    structured_output: Option<Value>,
    /// The structured output its terminal record carries.
    structured_output_result: Option<Value>,
    /// The `{window, size, cause}` detail of a run that ended in the
    /// `context_ceiling` state.
    ceiling: Option<Value>,
    /// What the scripted model reported for the run's completed steps.
    usage: RunUsage,
    /// The rich UI stamp the plan carried when the run started, or `None`.
    rich_ui: Option<Value>,
    last_reply_method: Option<reply_method::ReplyMethod>,
}

#[derive(Clone, Debug)]
struct CallRec {
    call_carrier: Option<String>,
    tool_call_id: String,
    arguments: Value,
    run_id: String,
    intent: bool,
    result: bool,
    /// The pin of the definition the call was dispatched against, recorded
    /// on its dispatch intent; `None` for a call never dispatched.
    schema_pin: Option<String>,
    /// The runner refused the call before dispatch.
    denied: bool,
}

#[derive(Clone, Debug)]
struct UserCommandRec {
    call_key: String,
    command: String,
    input: String,
    answer: Option<Value>,
    status: Option<Value>,
}

#[derive(Clone, Debug, Default)]
struct Sess {
    billing_owner: Option<cortexkit_role_llm_runner::BillingOwner>,
    billing_refused: bool,
    imported: bool,
    call_outcomes: Shared<BTreeMap<String, call_outcomes::Finish>>,
    pending_call_results: Shared<BTreeMap<String, Value>>,
    pre_delivery: Shared<BTreeMap<String, Value>>,
    tag_read_requests: BTreeMap<String, tag_read::Snapshot>,
    opened_by_adopt: bool,
    frozen_opener: Option<String>,
    number_offset: u64,
    moved_head: Option<cortexkit_role_llm_runner::read::HeadCut>,
    incarnation: Option<String>,
    session_usage: Option<cortexkit_role_llm_runner::usage::SessionUsage>,
    head_model: Option<cortexkit_role_llm_runner::read::HeadModel>,
    plan_model: Option<cortexkit_role_llm_runner::head_selection::PlanModel>,
    pending_head_model: Option<cortexkit_role_llm_runner::head_selection::PlanModel>,
    output_refs: output_refs::State,
    output_refs_enabled: bool,
    has_compaction_item: bool,
    compaction_item: Option<Value>,
    attachment_accepts: Option<bool>,
    ever_served: bool,
    standalone_handed_off: bool,
    retention: Option<u64>,
    input_cap: Option<u64>,
    input_spent: u64,
    input_unreported: bool,
    last_activity: u64,
    expired_at: Option<u64>,
    deleted: bool,
    owner: String,
    lineage: String,
    /// The identity of the plan the session runs under: the one the host
    /// applied at start, or the one the first send admitted.
    plan_digest: Option<String>,
    /// Every answered `session.adopt`, by `send_id`: the request and the
    /// reply an exact repeat replays.
    adopts: Shared<BTreeMap<String, (Value, Value)>>,
    host_starts: Shared<BTreeMap<String, (Value, Value)>>,
    /// The session's admitted tool set, from the first send's plan.
    tools: Vec<String>,
    routed_tool_item: Option<Value>,
    /// Whole-member JCS bytes fixed by the first admitted send, including
    /// the JCS bytes for JSON `null` when that send omitted structured output.
    session_structured_output_jcs: Option<Vec<u8>>,
    session_class: Option<String>,
    messages: Shared<Vec<Msg>>,
    sends: Shared<BTreeMap<String, SendRec>>,
    runs: Shared<Vec<RunRec>>,
    calls: Shared<BTreeMap<String, CallRec>>,
    user_commands: Shared<BTreeMap<String, UserCommandRec>>,
    /// The kind of every record, in order: the durable control events.
    events: Shared<Vec<String>>,
    /// The session's name, which a marker's checkpoint key names.
    name: String,
    /// Messages, as they were written, that a recovery dropped or rewrote
    /// when it moved the session to a new lineage. Never read or resolved,
    /// except when `Defects::resolve_left_lineage_tags` is set.
    left: Shared<Vec<Msg>>,
    /// The non-owner senders the session's admitted plan names.
    senders: Vec<order::PlanSender>,
    readers: Option<Vec<String>>,
    /// Accepted `delivery_order` sends, keyed by sender and `send_id`, and
    /// those keys in arrival order.
    ordered: Shared<BTreeMap<String, Queued>>,
    promotions: Shared<BTreeMap<String, Value>>,
    queue: Shared<Vec<String>>,
    turn_hold: Option<(
        cortexkit_role_llm_runner::session_hold::SessionHoldState,
        u64,
    )>,
    /// Host-side metadata changes made outside the role.
    host_meta: u64,
    /// The run waiting at the context ceiling, and the time its wait ends
    /// (milliseconds since the Unix epoch).
    ceiling_wait: Option<(String, u64)>,
    /// What the `session_change` group's records built.
    change: Shared<session_change::ChangeState>,
    /// The current lineage's first ordinal: the latest cut's first retained
    /// ordinal, or 0.
    first_ordinal: u64,
    /// Every cut still in the ancestry, oldest first.
    cuts: Shared<Vec<history::CutRec>>,
    /// The ordinal of `messages[0]`: above 0 only after seeding moved the
    /// history behind a cut into `archive`.
    base: u64,
    /// Seeded messages behind the latest cut, kept out of `messages` so a
    /// step never touches them; only `session.history` reads them.
    archive: Shared<Vec<Msg>>,
    /// The history version: raised at every lineage change but a cut.
    history_version: u64,
    intake_finished: bool,
    /// The typed live events each record maps onto, by the record's index
    /// in `events`.
    live: Shared<Vec<(usize, Value)>>,
    /// Status bodies frozen at their durable record positions, not rebuilt
    /// from the current held-call state when a subscription replays them.
    held_status_events: Shared<BTreeMap<usize, Map<String, Value>>>,
    /// The session was admitted with a rich UI plan (`plan.system_texts`).
    rich_ui_plan: bool,
    /// The rich UI stamp the session's current plan carries, which each run
    /// freezes when it starts.
    rich_ui: Option<Value>,
}

impl Sess {
    fn run(&self, run_id: &str) -> Option<&RunRec> {
        self.runs.iter().find(|run| run.run_id == run_id)
    }

    fn run_mut(&mut self, run_id: &str) -> Option<&mut RunRec> {
        self.runs.iter_mut().find(|run| run.run_id == run_id)
    }

    /// The message at `ordinal`.
    fn at_mut(&mut self, ordinal: u64) -> &mut Msg {
        // A message normally sits at its ordinal's distance from the base; a
        // rewind can leave a gap or repeat an ordinal, and then the first
        // message with it counts.
        let slot = ordinal.saturating_sub(self.base) as usize;
        let expected = self
            .messages
            .get(slot)
            .is_some_and(|m| m.ordinal == ordinal)
            && (slot == 0 || self.messages[slot - 1].ordinal < ordinal);
        let at = if expected {
            Some(slot)
        } else {
            self.messages.iter().position(|m| m.ordinal == ordinal)
        };
        &mut self.messages[at.expect("a pushed message is held")]
    }

    fn push(&mut self, body: Value, run_id: &str, calls: Vec<String>) -> u64 {
        let ordinal = self.base + self.messages.len() as u64;
        self.messages.push(Msg {
            reply_method: None,
            turn_end_word: None,
            rich_ui: None,
            marks: Default::default(),
            notices: Vec::new(),
            attribution: None,
            completed_at: None,
            ordinal,
            mid: format!("{}.m{ordinal}", self.lineage),
            host_body: body.clone(),
            body,
            run_id: run_id.to_owned(),
            calls,
            delivered_as: None,
            written_at: 0,
            client_message_id: None,
            sender: None,
            send_id: None,
        });
        ordinal
    }
}

fn rendered_texts(sess: &Sess) -> Vec<String> {
    sess.messages
        .iter()
        .filter(|message| message.ordinal >= sess.first_ordinal)
        .flat_map(|message| {
            if message.body["role"] == "tool" {
                return vec![result_text(&message.body["content"])];
            }
            media::parts(&message.body)
                .into_iter()
                .filter_map(|(_, part)| {
                    part.as_str()
                        .or_else(|| part["text"].as_str())
                        .map(str::to_owned)
                })
                .collect()
        })
        .collect()
}

fn model_tool_results(sess: &Sess, text_only: Option<&str>) -> Vec<ModelToolResultObservation> {
    sess.messages
        .iter()
        .filter(|message| message.ordinal >= sess.first_ordinal && message.body["role"] == "tool")
        .filter_map(|message| {
            let id = message.body["tool_call_id"].as_str()?;
            let content = &message.body["content"];
            let error = &content["error"];
            let has_data = message.body.get("program_data").is_some();
            let is_error = match text_only {
                None => !error.is_null(),
                Some("wire_error") => has_data,
                _ => false,
            };
            let code = if text_only.is_none() || (text_only == Some("wire_code") && has_data) {
                error["code"].as_str().map(str::to_owned)
            } else {
                None
            };
            Some(ModelToolResultObservation::new(
                id,
                is_error,
                code,
                error["message"]
                    .as_str()
                    .map_or_else(|| result_text(content), str::to_owned),
            ))
        })
        .collect()
}

fn part_numbers(sess: &Sess) -> BTreeMap<(String, String), u64> {
    let mut numbers = BTreeMap::new();
    if !sess.has_compaction_item {
        return numbers;
    }
    let mut next = sess.number_offset + 1;
    for message in sess.archive.iter().chain(&sess.messages) {
        for (key, _) in media::parts(&message.body) {
            numbers.insert((message.mid.clone(), key), next);
            next += 1;
        }
    }
    numbers
}

fn point_of(kind: &str) -> &'static str {
    match kind {
        "start" => points::ADMITTED,
        "send" => points::SEND_RECORDED,
        "step" => points::STEP_RECORDED,
        "intent" => points::DISPATCH_INTENT,
        "result" => points::TOOL_RESULT_RECORDED,
        "terminal" => points::TERMINAL,
        "tombstone" => points::RETENTION_TOMBSTONED,
        "user_command_forwarded" => points::USER_COMMAND_FORWARDED,
        _ => "",
    }
}

fn refuse(code: &str, detail: Option<Value>) -> Reply {
    let mut body = ErrorBody::new(code, format!("refused: {code}"));
    body.detail = detail;
    Reply::Error(body)
}

fn invalid(field: &str) -> Reply {
    refuse(errors::INVALID_PARAMS, Some(json!({ "field": field })))
}

// Scope ownership uses principals; plan sender grants name bare module ids.
fn sender_module(principal: &str) -> &str {
    principal.strip_prefix("reserved:").unwrap_or(principal)
}

fn check_sender_modules(plan: &Map<String, Value>) -> Result<(), String> {
    if let Some(senders) = plan.get("senders").and_then(Value::as_array) {
        for (index, sender) in senders.iter().enumerate() {
            if sender["module"]
                .as_str()
                .is_some_and(|module| module.starts_with("reserved:"))
            {
                return Err(format!("plan.senders[{index}].module"));
            }
        }
    }
    Ok(())
}

fn respond<T: serde::Serialize>(value: T) -> Reply {
    Reply::Response(serde_json::to_value(value).expect("fake replies serialize"))
}

fn plan_digest(plan: &Map<String, Value>) -> String {
    content_digest(&Value::Object(plan.clone()))
}

fn baseline() -> Baseline {
    let mut capabilities = Map::new();
    capabilities.insert(groups::session::MID_SESSION_APPENDS.into(), json!(true));
    Baseline::new(
        vec![BaselineItem::new(TOOL_MODULE, "item-digest-1")],
        "composition-1",
        vec![SCRIPTED_TOOL.to_owned()],
    )
    .with_session_capabilities(capabilities)
}

/// One running incarnation: its log on disk and what it rebuilt from it.
pub struct Module {
    folder_epochs: Mutex<BTreeMap<String, follows_folder::Epoch>>,
    forks: Mutex<fork_answer::Store>,
    attachments: Mutex<attachments::Store>,
    /// Store a sent upload as a `data:` URL `file` part, the way a runner
    /// that keeps media inline in its own schema does, instead of the
    /// default stored media block.
    data_url_media: bool,
    world: Arc<World>,
    log: PathBuf,
    alive: AtomicBool,
    kill_hook: Mutex<Option<String>>,
    hook_fired: AtomicBool,
    sessions: Arc<Mutex<BTreeMap<String, Sess>>>,
    call_outcomes_stale_seen: Mutex<BTreeSet<(String, String)>>,
    // Deferred idle starts, recording whether a head poll has seen the old run.
    succession_idle_starts: Mutex<BTreeMap<String, bool>>,
    /// The queued sends that were already answered after their delivery.
    delivered_answers: Mutex<BTreeSet<String>>,
    /// Request tracing, not session state: distinguish attempted explicit
    /// starts from the legacy fixtures' implicitly existing host sessions.
    host_start_attempts: Mutex<BTreeSet<String>>,
    sender_observer: Mutex<Option<message_senders::Observer>>,
    subscriptions: Mutex<Vec<subscribe_lanes::Client>>,
    /// Serialize user-command reservation with forwarding so concurrent retries
    /// cannot both pass the durable lookup before the invocation key is recorded.
    user_command_gate: Mutex<()>,
    /// The module was opened over a log an earlier incarnation wrote: it is
    /// a restart.
    replayed: AtomicBool,
}

impl Module {
    fn selection(
        &self,
        plan: &Map<String, Value>,
    ) -> Result<Option<cortexkit_role_llm_runner::head_selection::PlanModel>, Reply> {
        use cortexkit_role_llm_runner::{
            describe::RoleDescribe,
            head_selection::{check_plan, PlanModelProblem},
        };
        let mut describe = RoleDescribe::default();
        describe.capabilities = self.world.groups.clone();
        describe.service_tiers = Some(service_tier::support());
        match check_plan(&json!(plan), &describe, |model| {
            (model.provider != "unavailable").then(|| "openai.responses".into())
        }) {
            Ok(model) => Ok(model),
            Err(problem)
                if (problem == PlanModelProblem::UnsupportedTier
                    && self.world.defects.head_selection == Some("accept_tier"))
                    || (problem == PlanModelProblem::UnsupportedModel
                        && self.world.defects.head_selection == Some("accept_model")) =>
            {
                Ok(serde_json::from_value(plan["model"].clone()).ok())
            }
            Err(problem) => Err(refuse(errors::INVALID_PARAMS, Some(problem.detail()))),
        }
    }

    fn session_model(&self, session: &str) -> String {
        self.world
            .models
            .lock()
            .unwrap()
            .get(session)
            .cloned()
            .unwrap_or_else(|| format!("{FAKE_PROVIDER}/{FAKE_MODEL}"))
    }

    fn sweep(&self, session: &str) -> Result<(), Killed> {
        let state = self.sessions.lock().unwrap().get(session).cloned();
        let Some(state) = state else {
            return Ok(());
        };
        if state.expired_at.is_some() {
            self.finish_deletion(session);
            return Ok(());
        }
        if self.world.retention_defect == RetentionDefect::Ignore {
            return Ok(());
        }
        if self.world.retention_defect != RetentionDefect::ExpireHeld
            && state
                .runs
                .iter()
                .any(|run| run.state == "active" || run.state == "paused")
        {
            return Ok(());
        }
        if let Some(seconds) = state.retention {
            let expiry = state.last_activity + seconds * 1000;
            if self.world.now() >= expiry {
                self.commit(session, json!({"kind":"tombstone", "expired_at_ms":expiry}))?;
                self.finish_deletion(session);
            }
        }
        Ok(())
    }

    fn finish_deletion(&self, session: &str) {
        let state = self.sessions.lock().unwrap().get(session).cloned();
        let Some(state) = state else {
            return;
        };
        if state.expired_at.is_none()
            || state.deleted
            || self.world.retention_defect == RetentionDefect::NeverPurge
        {
            return;
        }
        // The fake really removes the session's disk records as well as its
        // replay projection, retaining a content-free tombstone and completion.
        log::remove(&self.log, |header| {
            header.session == session && header.kind != "tombstone"
        });
        let mut record = json!({"kind":"deleted", "session":session, "at":self.world.now()});
        if self.world.retention_defect == RetentionDefect::PromptLeak {
            record["leaked"] = json!(state
                .messages
                .iter()
                .find(|m| m.body["role"] == "user")
                .map(|m| m.body.clone()));
        }
        if self.world.retention_defect == RetentionDefect::ToolLeak {
            record["leaked"] = json!(state
                .messages
                .iter()
                .find(|m| m.body["role"] == "tool")
                .map(|m| m.body.clone()));
        }
        log::append(&self.log, &record, false);
        self.apply(&record);
    }

    fn expiry_reply(&self, session: &str) -> Option<Reply> {
        let sessions = self.sessions.lock().unwrap();
        let expiry = sessions.get(session)?.expired_at?;
        if self.world.retention_defect == RetentionDefect::Empty {
            return None;
        }
        Some(refuse(
            errors::EXPIRED,
            Some(
                json!({"expired_at_ms":expiry + u64::from(self.world.retention_defect == RetentionDefect::Timestamp)}),
            ),
        ))
    }

    fn listing(&self, session: &str) -> Reply {
        let records: Vec<Value> = log::records_of(&self.log, session)
            .iter()
            .map(|(_, line)| serde_json::from_str(line).unwrap())
            .collect();
        respond(
            json!({"leaked":records.iter().filter_map(|r| r.get("leaked")).collect::<Vec<_>>()}),
        )
    }

    fn open(root: &Path, world: Arc<World>) -> Result<Arc<Self>, HarnessError> {
        std::fs::create_dir_all(root).map_err(|e| HarnessError::new(e.to_string()))?;
        let module = Arc::new(Self {
            forks: Mutex::new(fork_answer::Store::load(root)),
            attachments: Mutex::new(attachments::Store::open(root)),
            data_url_media: world.data_url_media,
            world,
            log: root.join("records.jsonl"),
            alive: AtomicBool::new(true),
            kill_hook: Mutex::new(None),
            hook_fired: AtomicBool::new(false),
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            call_outcomes_stale_seen: Mutex::new(BTreeSet::new()),
            host_start_attempts: Mutex::new(BTreeSet::new()),
            succession_idle_starts: Mutex::new(BTreeMap::new()),
            delivered_answers: Mutex::new(BTreeSet::new()),
            sender_observer: Mutex::new(None),
            subscriptions: Mutex::new(Vec::new()),
            user_command_gate: Mutex::new(()),
            replayed: AtomicBool::new(false),
            folder_epochs: Mutex::default(),
        });
        let mut last_point = "";
        if let Ok(text) = log::all_records(&module.log) {
            module
                .replayed
                .store(!text.trim().is_empty(), Ordering::SeqCst);
            for line in text.lines() {
                let record: Value = serde_json::from_str(line)
                    .map_err(|e| HarnessError::new(format!("corrupt log: {e}")))?;
                // A result written during an orderly drain is not a crash cut.
                last_point = if record["recorded_at_drain"] == json!(true) {
                    ""
                } else {
                    point_of(record["kind"].as_str().unwrap_or_default())
                };
                module.apply(&record);
            }
        }
        fork_answer::recover(&module);
        let _ = module.resume(last_point);
        let pending: Vec<String> = module
            .sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, s)| s.expired_at.is_some() && !s.deleted)
            .map(|(n, _)| n.clone())
            .collect();
        for name in pending {
            if module.world.retention_defect == RetentionDefect::TombstoneForgotten {
                let mut sessions = module.sessions.lock().unwrap();
                sessions.get_mut(&name).unwrap().expired_at = None;
                sessions.get_mut(&name).unwrap().retention = None;
            } else {
                module.finish_deletion(&name);
            }
        }
        Ok(module)
    }

    /// On restart, record terminal `outcome_unknown` for reserved commands with
    /// no stored reply, then resume runs interrupted by a kill. The durable log
    /// stores each reservation beside session state, so it survives a process
    /// restart.
    fn resume(&self, last_point: &str) -> Result<(), Killed> {
        let unfinished_commands: Vec<(String, String, UserCommandRec)> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(session, sess)| {
                sess.user_commands
                    .iter()
                    .filter(|(_, command)| command.answer.is_none())
                    .map(|(invocation, command)| {
                        (session.clone(), invocation.clone(), command.clone())
                    })
            })
            .collect();
        for (session, invocation, command) in unfinished_commands {
            let state = if self.world.defects.user_command == Some("report_failed") {
                "failed"
            } else {
                cortexkit_role_llm_runner::user_commands::OUTCOME_UNKNOWN
            };
            let text = if state == cortexkit_role_llm_runner::user_commands::OUTCOME_UNKNOWN {
                "The command may have run, but its reply was lost. Check before trying again."
            } else {
                "The runner failed before it could determine whether the command ran."
            };
            self.commit(
                &session,
                json!({
                    "kind":"user_command_result",
                    "invocation":invocation,
                    "answer":{"call_key":command.call_key,"reply":{"state":state,"text":text}},
                    "status":{"state":state,"text":text,"progress":[]}
                }),
            )?;
        }
        let cut: Vec<(String, String)> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(name, sess)| {
                sess.runs
                    .iter()
                    .filter(|run| {
                        run.state == "active"
                            || billing_owner::waiting_for_card(&self.world, name, run)
                    })
                    .map(move |run| (name.clone(), run.run_id.clone()))
            })
            .collect();
        for (session, run_id) in cut {
            if billing_owner::recover(self, &session, &run_id)? {
                continue;
            }
            self.commit(&session, json!({ "kind": "resume" }))?;
            let open: Vec<String> = self.sessions.lock().unwrap()[&session]
                .calls
                .iter()
                .filter(|(_, call)| call.run_id == run_id && call.intent && !call.result)
                .map(|(key, _)| key.clone())
                .collect();
            let open = post_tool_hooks::recover(self, &session, &run_id, open)?;
            if open.is_empty() {
                let pending: Vec<(String, Value)> = self.sessions.lock().unwrap()[&session]
                    .calls
                    .iter()
                    .filter(|(_, call)| call.run_id == run_id && !call.intent)
                    .map(|(key, call)| (key.clone(), call.arguments.clone()))
                    .collect();
                if self.world.defects.seal_recoverable_crash_at == Some(last_point) {
                    let sealed: Vec<_> = pending.into_iter().map(|(key, _)| key).collect();
                    self.commit(
                        &session,
                        json!({ "kind": "terminal", "run_id": run_id,
                        "state": "interrupted", "sealed": sealed }),
                    )?;
                } else {
                    if self.world.defects.dispatch_twice_on_resume {
                        for (_, arguments) in pending {
                            self.world.invoke(&arguments);
                        }
                    }
                    self.drive(&session, &run_id)?;
                }
                continue;
            }
            for key in open {
                self.commit(
                    &session,
                    json!({ "kind": "result", "call_key": key, "content": null,
                            "reason": errors::tool_result_reasons::OUTCOME_UNKNOWN }),
                )?;
            }
            let state = if self.world.defects.cancel_cut_runs {
                "cancelled"
            } else {
                "interrupted"
            };
            let reason = (state == "interrupted"
                && self.world.serves(groups::INTERRUPT_REASON)
                && !self.world.defects.crash_reason_missing)
                .then_some(cortexkit_role_llm_runner::run::interrupt_reasons::RUNNER_CRASH);
            self.commit(
                &session,
                json!({ "kind": "terminal", "run_id": run_id, "state": state, "reason": reason }),
            )?;
        }
        Ok(())
    }

    /// Append one record to the log, then apply it. A kill armed for the
    /// record's point takes effect right after the record is written: nothing
    /// later is written or done. Apart from two fixtures the fake never syncs:
    /// its kills only stop process state and replay uses the same OS.
    /// In the sessions of [`DURABLE_BEFORE_PUBLICATION`] it does sync, to
    /// observe publication against a real durability point. A real runner
    /// must sync before it replies.
    fn commit(&self, session: &str, mut record: Value) -> Result<(), Killed> {
        let hooked = record["hooked"] == json!(true);
        if record["kind"] == "result" && self.world.cuts_results && !hooked {
            cut_result(
                &mut record,
                &self.world.defects,
                self.world.host_limit.as_ref(),
                self.world.host_success_limit.as_ref(),
            );
        } else if record["kind"] == "result" && !hooked {
            if let Some(output) = record["content"]
                .as_str()
                .filter(|text| text.len() > 65_536)
            {
                let bytes = output.len();
                if self.world.defects.oversized_result_repeated {
                    let arguments = self
                        .sessions
                        .lock()
                        .unwrap()
                        .get(session)
                        .and_then(|sess| {
                            sess.calls
                                .get(record["call_key"].as_str().unwrap_or_default())
                        })
                        .map(|call| call.arguments.clone());
                    if let Some(arguments) = arguments {
                        self.world.invoke(&arguments);
                    }
                }
                record["content"] = if self.world.defects.oversized_result_truncated {
                    json!(output.chars().take(65_536).collect::<String>())
                } else {
                    json!({"is_error":true,"reason":"tool_result_too_large","bytes":bytes,"limit":65536,
                        "text":"The tool ran; its output was discarded. The call must not be repeated just to see the output."})
                };
            }
        }
        if !self.alive.load(Ordering::SeqCst) {
            return Err(Killed);
        }
        if matches!(record["kind"].as_str(), Some("start" | "fork" | "import"))
            && record.get("incarnation").is_none()
        {
            record["incarnation"] = json!(new_incarnation());
        }
        if record["kind"] == "cut" && self.world.defects.incarnation_changes_on_cut {
            record["incarnation_after_cut"] = json!(new_incarnation());
        }
        if record["kind"] == "step" && self.world.serves(groups::OUTPUT_REFS) {
            if let Some(sess) = self.sessions.lock().unwrap().get(session) {
                record["output_sets"] = output_refs::capture(sess, &record, &self.world.defects);
            }
        }
        record["session"] = json!(session);
        record["at"] = json!(self.world.now());
        if record["kind"] == "result"
            && (self.world.serves(groups::CALL_OUTCOMES)
                || self.world.defects.call_outcomes == Some("undeclared_leak"))
        {
            record["call_outcomes"] = json!(true);
        }
        if record["kind"] == "terminal" && record["state"] == "error" {
            if let Ok(error) = serde_json::from_value::<cortexkit_role_llm_runner::run::RunError>(
                record["error"].clone(),
            ) {
                let mut wait = errors::ending_awaits(&error, record["at"].as_u64().unwrap());
                if let Some(person) = &mut wait.person {
                    let accounts = self.world.awaited_accounts.lock().unwrap();
                    if accounts.contains(session) {
                        person.on = Some(run_reads::ACCOUNT.into());
                    }
                }
                record["awaits"] = json!(wait);
            }
        }
        step_events::prepare(self, session, &mut record)?;
        step_events::publish(self, session, &record, false);
        let sync = DURABLE_BEFORE_PUBLICATION
            .iter()
            .any(|label| session.starts_with(label));
        log::append(&self.log, &record, sync);
        step_events::publish(self, session, &record, true);
        let point = point_of(record["kind"].as_str().unwrap_or_default());
        if !point.is_empty() && self.kill_hook.lock().unwrap().as_deref() == Some(point) {
            self.alive.store(false, Ordering::SeqCst);
            self.hook_fired.store(true, Ordering::SeqCst);
            return Err(Killed);
        }
        if self.world.serves(groups::SUBSCRIBE_LANES) {
            subscribe_lanes::commit(self, session, &record);
        } else {
            self.apply(&record);
        }
        message_senders::capture(self, session);
        Ok(())
    }

    fn apply(&self, record: &Value) {
        let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
        let session = text("session");
        let kind = text("kind");
        if kind == "folder_epoch" {
            if !(self.replayed.load(Ordering::SeqCst)
                && self.world.defects.follows_folder_rule == Some("head_epoch_not_durable"))
            {
                self.folder_epochs.lock().unwrap().insert(
                    session,
                    serde_json::from_value(record["epoch"].clone()).unwrap(),
                );
            }
            return;
        }
        let mut sessions = self.sessions.lock().unwrap();
        if kind == "session_hold" {
            if !(self.replayed.load(Ordering::SeqCst)
                && self.world.defects.session_hold == Some("forget_on_restart"))
            {
                sessions.get_mut(&session).unwrap().turn_hold = Some((
                    serde_json::from_value(record["hold"].clone()).unwrap(),
                    record["since_ms"].as_u64().unwrap(),
                ));
            }
            return;
        }
        if kind == "pre_delivery" {
            sessions
                .get_mut(&session)
                .unwrap()
                .pre_delivery
                .insert(text("id"), record.clone());
            return;
        }
        if kind == "pre_delivery_forget" {
            sessions
                .get_mut(&session)
                .unwrap()
                .pre_delivery
                .remove(&text("id"));
            return;
        }
        if kind == "intake_chunk" {
            history_intake::apply(&self.world, sessions.get_mut(&session).unwrap(), record);
            return;
        }
        if matches!(kind.as_str(), "start" | "import") {
            // A session started again over an expired one keeps raising its
            // history version: it never decreases.
            let history_version = sessions.get(&session).map_or(0, |old| {
                old.history_version
                    + u64::from(self.world.retention_defect != RetentionDefect::ReuseLineage)
            });
            sessions.insert(
                session.clone(),
                Sess {
                    imported: kind == "import",
                    opened_by_adopt: record["opened_by_adopt"] == json!(true),
                    incarnation: record["incarnation"].as_str().map(str::to_owned),
                    owner: text("owner"),
                    frozen_opener: record["frozen_opener"].as_str().map(str::to_owned),
                    lineage: text("lineage"),
                    base: 1,
                    first_ordinal: 1,
                    plan_digest: record["plan_digest"].as_str().map(str::to_owned),
                    session_class: record["session_class"].as_str().map(str::to_owned),
                    tools: serde_json::from_value(record["tools"].clone()).unwrap_or_default(),
                    routed_tool_item: record
                        .get("routed_tool_item")
                        .filter(|item| !item.is_null())
                        .cloned(),
                    senders: serde_json::from_value(record["senders"].clone()).unwrap_or_default(),
                    readers: record
                        .get("readers")
                        .filter(|value| !value.is_null())
                        .map(|value| serde_json::from_value(value.clone()).unwrap()),
                    output_refs_enabled: record["output_refs_enabled"] == json!(true),
                    has_compaction_item: record["has_compaction_item"] == json!(true),
                    compaction_item: record
                        .get("compaction_item")
                        .filter(|item| !item.is_null())
                        .cloned(),
                    rich_ui_plan: record["rich_ui_plan"] == json!(true),
                    rich_ui: record
                        .get("rich_ui")
                        .filter(|stamp| !stamp.is_null())
                        .cloned(),
                    name: session.clone(),
                    history_version,
                    ..Sess::default()
                },
            );
        }
        if kind == "start" {
            if let Some(sess) = sessions.get_mut(&session) {
                history::adopt_host_cut(sess, &self.world);
                if self.world.defects.system_prefix_row
                    && (session.starts_with("cf-cf-history-")
                        || session.starts_with("cf-attribution-"))
                {
                    sess.push(
                        json!({"role":"system", "text":"tool declarations"}),
                        "",
                        vec![],
                    );
                }
            }
        }
        if kind == "fork" {
            // The host copied the parent's history into the fork, as
            // OpenCode's fork copies every part.
            if let Some(parent) = sessions.get(&text("parent")).cloned() {
                sessions.insert(
                    session.clone(),
                    Sess {
                        incarnation: record["incarnation"].as_str().map(str::to_owned),
                        ..parent
                    },
                );
            }
        }
        let Some(sess) = sessions.get_mut(&session) else {
            return;
        };
        sess.events.push(kind.clone());
        host_start::apply(sess, record);
        let messages_before: BTreeSet<String> =
            sess.messages.iter().map(|m| m.mid.clone()).collect();
        session_change::apply(sess, &kind, record);
        if kind == "refresh"
            && record["selection"].is_null()
            && self.world.defects.head_selection == Some("absent_clears")
        {
            sess.plan_model = None;
            sess.head_model = None;
        }
        if matches!(kind.as_str(), "start" | "refresh" | "adopt") {
            if let Ok(mut model) = serde_json::from_value::<
                cortexkit_role_llm_runner::head_selection::PlanModel,
            >(record["selection"].clone())
            {
                if self.world.defects.head_selection == Some("keep_fast_omitted")
                    && model.service_tier.is_none()
                {
                    model.service_tier = sess
                        .plan_model
                        .as_ref()
                        .and_then(|previous| previous.service_tier);
                }
                if sess.plan_model.as_ref() != Some(&model)
                    || self.world.defects.head_selection == Some("unchanged_overrides")
                {
                    if self.world.defects.head_selection == Some("late_head") {
                        sess.pending_head_model = Some(model.clone());
                    } else {
                        let mut selected = cortexkit_role_llm_runner::read::HeadModel::new(
                            &model.provider,
                            &model.model,
                        );
                        selected.variant.clone_from(&model.variant);
                        sess.head_model = Some(selected);
                    }
                    sess.plan_model = Some(model);
                }
            }
        }
        if kind == "send" {
            if let Some(model) = sess.pending_head_model.take() {
                let mut selected =
                    cortexkit_role_llm_runner::read::HeadModel::new(model.provider, model.model);
                selected.variant = model.variant;
                sess.head_model = Some(selected);
            }
        }
        if matches!(kind.as_str(), "send" | "steer" | "step" | "terminal")
            && (self.world.retention_defect != RetentionDefect::ClockNotRestarted
                || sess.last_activity == 0)
        {
            sess.last_activity = record["at"].as_u64().unwrap_or_default();
        }
        if let Some(jcs) = record
            .get("session_structured_output_jcs")
            .filter(|v| !v.is_null())
        {
            sess.session_structured_output_jcs.get_or_insert_with(|| {
                serde_json::from_value(jcs.clone()).expect("recorded JCS bytes")
            });
        }
        match kind.as_str() {
            "fixture_historical_result" => {
                let key = sess
                    .calls
                    .iter()
                    .find(|(_, call)| record["tool_call_id"] == call.tool_call_id)
                    .map(|(key, _)| key.clone());
                let original = record["content"].as_str().expect("historical fixture text");
                let mut stored = original.to_owned();
                if let Some((cap, note)) = self.world.defects.output_refs_tool_result_cap {
                    if original.len() > cap {
                        if let Some(key) = &key {
                            sess.output_refs
                                .original_tool_results
                                .insert(key.clone(), original.to_owned());
                        }
                        let mut end = cap;
                        while !original.is_char_boundary(end) {
                            end -= 1;
                        }
                        stored = format!("{}{note}", &original[..end]);
                    }
                }
                if let Some(message) = sess.messages.iter_mut().find(|message| {
                    message.body["tool_call_id"] == record["tool_call_id"]
                        || key.as_ref().is_some_and(|key| {
                            message.body["call_key"].as_str() == Some(key.as_str())
                        })
                }) {
                    if let Some(parts) = message.body["parts"].as_array_mut() {
                        let part = parts
                            .iter_mut()
                            .find(|part| {
                                part["text"].as_str().is_some_and(|text| {
                                    !text.is_empty() && original.starts_with(text)
                                })
                            })
                            .expect("the historical fixture's source part");
                        part["text"] = json!(stored);
                    } else {
                        message.body["content"] = json!(stored);
                    }
                    message.host_body = message.body.clone();
                    sess.history_version += 1;
                }
            }
            "held_status" => {
                if let Some(run) = sess
                    .runs
                    .iter_mut()
                    .find(|run| record["body"]["run_id"] == run.run_id)
                {
                    run.awaits = serde_json::from_value(
                        record["body"].get("awaits").cloned().unwrap_or(Value::Null),
                    )
                    .unwrap();
                    run.reason = run
                        .awaits
                        .as_ref()
                        .and_then(|wait| wait.reason.clone())
                        .map(String::from);
                }
                sess.held_status_events.insert(
                    sess.events.len() - 1,
                    record["body"].as_object().unwrap().clone(),
                );
            }
            "head-model-switch" => {
                sess.head_model = Some(serde_json::from_value(record["model"].clone()).unwrap());
            }
            "usage-rewind" => {
                if let Some(last) = sess.runs.last() {
                    let id = last.run_id.clone();
                    sess.messages.retain(|message| message.run_id != id);
                }
                sess.history_version += 1;
                sess.lineage = format!("{}-rewound", sess.lineage);
                if self.world.defects.session_usage_reset_on_rewind {
                    if let Some(usage) = &mut sess.session_usage {
                        usage.totals = RunUsage::new();
                    }
                }
            }
            "host_meta" => sess.host_meta += 1,
            "rich_ui_replan" => {
                sess.rich_ui = record
                    .get("rich_ui")
                    .filter(|stamp| !stamp.is_null())
                    .cloned();
            }
            "promote" => promote::apply(sess, record, self.world.defects.promote),
            "ordered" => {
                let id = text("id");
                sess.queue.push(id.clone());
                sess.ordered.insert(
                    id,
                    Queued {
                        attribution: record["attribution"].as_str().map(str::to_owned),
                        send_id: text("send_id"),
                        sender: text("sender"),
                        text: text("text"),
                        modes: serde_json::from_value(record["modes"].clone()).unwrap_or_default(),
                        dedupe_key: record["dedupe_key"].as_str().map(str::to_owned),
                        expires_at_ms: record["expires_at_ms"].as_u64(),
                        system: record["system"] == json!(true),
                        request: record["request"].clone(),
                        state: "pending".into(),
                        wait_since_ms: record["wait_since_ms"].as_u64().unwrap_or(0),
                        not_delivered_reason: None,
                        delivery: None,
                    },
                );
            }
            "order_end" => {
                if let Some(queued) = sess.ordered.get_mut(&text("id")) {
                    queued.state = text("state");
                    queued.not_delivered_reason = record["reason"].as_str().map(str::to_owned);
                    // A send delivered by starting a run records that run.
                    if let Some(run_id) = record["run_id"].as_str() {
                        queued.delivery = Some(QueuedDelivery {
                            r#as: delivered_as::TURN,
                            r#ref: run_id.to_owned(),
                            run_id: run_id.to_owned(),
                        });
                    }
                }
            }
            "order_delivered" if notices::apply(sess, record, &self.world) => {}
            "order_delivered" => {
                let id = text("id");
                let Some(queued) = sess.ordered.get_mut(&id) else {
                    return;
                };
                queued.state = "delivered".into();
                let role = if record["delivered_as"]["mode"] == order::modes::TURN_SYSTEM {
                    "system"
                } else {
                    "user"
                };
                let mut body = json!({ "role": role, "text": queued.text });
                attachments::add_parts(&mut body, record);
                let sender = queued.sender.clone();
                let send_id = queued.send_id.clone();
                let attribution = queued.attribution.clone();
                attribution::store(&mut body, attribution.as_deref(), &self.world.defects);
                let client_id = queued.request["client_message_id"]
                    .as_str()
                    .map(str::to_owned);
                let marks = serde_json::from_value(queued.request.clone()).unwrap_or_default();
                let ordinal = sess.push(body, &text("run_id"), Vec::new());
                let message = sess.at_mut(ordinal);
                message.attribution = attribution;
                message.delivered_as = Some(record["delivered_as"].clone());
                message.sender = Some(sender);
                message.send_id = Some(send_id);
                message.client_message_id = client_id;
                message.marks = marks;
                let row = message.mid.clone();
                if let Some(queued) = sess.ordered.get_mut(&id) {
                    queued.delivery = Some(QueuedDelivery {
                        r#as: delivered_as::STEP,
                        r#ref: row,
                        run_id: text("run_id"),
                    });
                }
            }
            "ceiling_wait" => {
                if let Some(run) = sess
                    .runs
                    .iter_mut()
                    .find(|run| run.run_id == text("run_id"))
                {
                    let mut wait = cortexkit_role_llm_runner::awaits::RunAwaits::new(
                        cortexkit_role_llm_runner::awaits::AwaitParty::Runner,
                        record["at"].as_u64().unwrap(),
                    );
                    wait.reason =
                        Some(cortexkit_role_llm_runner::run::RunReason::ContextCeilingWait);
                    wait.deadline_ms = record["deadline_ms"].as_u64();
                    run.awaits = Some(wait.clone());
                    let body = json!({"run_id":text("run_id"),"state":"active","reason":"context_ceiling_wait","deadline_ms":wait.deadline_ms,"awaits":wait});
                    sess.held_status_events
                        .insert(sess.events.len() - 1, body.as_object().unwrap().clone());
                }
                sess.ceiling_wait = Some((text("run_id"), record["deadline_ms"].as_u64().unwrap()));
            }
            "ceiling_view" => {
                if let Some((id, _)) = &sess.ceiling_wait {
                    if let Some(run) = sess.runs.iter_mut().find(|run| &run.run_id == id) {
                        run.awaits = None;
                    }
                }
                sess.ceiling_wait = None;
            }
            "adopt" => {
                sess.owner = text("owner");
                if let Some(plan) = record["import_plan"].as_object() {
                    sess.plan_digest = Some(plan_digest(plan));
                    sess.tools =
                        serde_json::from_value(plan.get("tools").cloned().unwrap_or_default())
                            .unwrap_or_default();
                    sess.senders = order::plan_senders(plan).unwrap();
                    sess.readers = plan
                        .get("readers")
                        .cloned()
                        .map(|value| serde_json::from_value(value).unwrap());
                }
                if let Some(digest) = record["reapplied_plan"].as_str() {
                    sess.plan_digest = Some(digest.to_owned());
                }
                sess.adopts.insert(
                    text("send_id"),
                    (record["request"].clone(), record["reply"].clone()),
                );
            }
            "import" => {
                for message in record["messages"].as_array().unwrap() {
                    sess.push(message.clone(), "", vec![]);
                }
            }
            "standalone_handoff" => sess.standalone_handed_off = true,
            "user_command_reservation" => {
                sess.user_commands.insert(
                    text("invocation"),
                    UserCommandRec {
                        call_key: text("call_key"),
                        command: text("command"),
                        input: text("input"),
                        answer: None,
                        status: None,
                    },
                );
            }
            "user_command_result" => {
                if let Some(command) = sess.user_commands.get_mut(&text("invocation")) {
                    command.answer = Some(record["answer"].clone());
                    command.status = Some(record["status"].clone());
                }
            }
            "user_command_forwarded" => {}
            "cancel" => {
                if let Some(run) = sess.run_mut(&text("run_id")) {
                    run.cancel_requested = true;
                    run.cancel_at = text("cancel_at");
                }
            }
            "unattributed" => {
                sess.push(
                    json!({"role":"user", "text":text("marker")}),
                    "",
                    Vec::new(),
                );
            }
            "tombstone" => {
                sess.expired_at = record["expired_at_ms"].as_u64();
            }
            "deleted" => {
                sess.deleted = true;
                sess.messages.clear();
                sess.calls.clear();
                sess.user_commands.clear();
                sess.sends.clear();
                sess.runs.clear();
            }
            "send" | "steer" => {
                if let Some(accepts) = record["attachment_accepts"].as_bool() {
                    sess.attachment_accepts = Some(accepts);
                }
                if let Some(limit) = record["input_cap"].as_u64() {
                    sess.input_cap = Some(limit);
                }
                if let Some(retention) = record["retention"].as_u64() {
                    sess.retention = Some(retention);
                }
                let run_id = text("run_id");
                let mut body = if anthropic_shaped(&session, &self.world.defects) {
                    json!({ "role": "user", "content": [{ "type": "text", "text": text("prompt") }] })
                } else {
                    json!({ "role": "user", "text": text("prompt") })
                };
                attachments::add_parts(&mut body, record);
                let attribution = record["attribution"].as_str().map(str::to_owned);
                attribution::store(&mut body, attribution.as_deref(), &self.world.defects);
                let row_id = if record["hold_before_chat"] == true {
                    String::new()
                } else {
                    let ordinal = sess.push(body, &run_id, Vec::new());
                    sess.at_mut(ordinal).attribution = attribution;
                    sess.at_mut(ordinal).client_message_id =
                        record["client_message_id"].as_str().map(str::to_owned);
                    sess.at_mut(ordinal).sender = record["sender"].as_str().map(str::to_owned);
                    sess.at_mut(ordinal).send_id = record["sender"].as_str().and_then(|_| {
                        record["cause"]
                            .as_str()
                            .or_else(|| record["send_id"].as_str())
                            .map(str::to_owned)
                    });
                    sess.at_mut(ordinal).marks =
                        serde_json::from_value(record["message_marks"].clone()).unwrap_or_default();
                    if let Some(delivered) = record.get("delivered_as").filter(|d| !d.is_null()) {
                        sess.at_mut(ordinal).delivered_as = Some(delivered.clone());
                    }
                    sess.at_mut(ordinal).mid.clone()
                };
                sess.sends.insert(
                    text("send_id"),
                    SendRec {
                        prompt: text("prompt"),
                        delivery: text("delivery"),
                        plan_model: record
                            .get("retry_plan_model")
                            .filter(|m| !m.is_null())
                            .cloned(),
                        run_id: run_id.clone(),
                        row_id,
                        steered_into_running: kind == "steer",
                        admitted: record["admitted"] == json!(true),
                        resend_count: 0,
                        client_message_id: record["client_message_id"].as_str().map(str::to_owned),
                        on_spend_limit: serde_json::from_value(record["on_spend_limit"].clone())
                            .unwrap_or(None),
                        not_delivered_reason: None,
                        retention_policy: serde_json::from_value(
                            record["retention_policy"].clone(),
                        )
                        .unwrap(),
                        marks: record["retry_marks"]
                            .as_object()
                            .cloned()
                            .unwrap_or_default(),
                    },
                );
                if kind == "send" && record["no_run"] != json!(true) {
                    sess.session_usage.get_or_insert_with(|| {
                        cortexkit_role_llm_runner::usage::SessionUsage::new(&run_id)
                    });
                    sess.runs.push(RunRec {
                        spending_choice: None,
                        consecutive_cuts: 0,
                        awaits: None,
                        route_decision_id: record["route_decision_id"].as_str().map(str::to_owned),
                        account_route: record
                            .get("account_route")
                            .filter(|value| !value.is_null())
                            .map(|value| serde_json::from_value(value.clone()).unwrap()),
                        directives: serde_json::from_value(record["directives"].clone())
                            .unwrap_or_default(),
                        max_steps: record["max_steps"].as_u64(),
                        max_output_tokens: record["max_output_tokens"].as_u64(),
                        temperature: record["temperature"].as_f64(),
                        service_tier: serde_json::from_value(record["service_tier"].clone())
                            .unwrap(),
                        finish: None,
                        no_tools: record["no_tools"] == true,
                        run_id,
                        state: "active".into(),
                        reason: None,
                        on_spend_limit: serde_json::from_value(record["on_spend_limit"].clone())
                            .unwrap_or_default(),
                        spend_limit: None,
                        final_ordinal: None,
                        final_text: None,
                        error: None,
                        detail: None,
                        cancel_requested: false,
                        cancel_at: String::new(),
                        structured_output: record
                            .get("structured_output")
                            .filter(|frozen| !frozen.is_null())
                            .cloned(),
                        structured_output_result: None,
                        ceiling: None,
                        usage: RunUsage::new(),
                        rich_ui: sess.rich_ui.clone(),
                        last_reply_method: sess.change.applied_reply_method,
                    });
                }
            }
            "step" => {
                if !sess.standalone_handed_off {
                    sess.ever_served = true;
                }
                if let Some(spent) = record["input_spent"]
                    .as_u64()
                    .filter(|_| !sess.input_unreported)
                {
                    sess.input_spent = spent;
                }
                if record["input_spent"].is_null() {
                    sess.input_unreported = true;
                }
                let run_id = text("run_id");
                let reported = &record["usage"];
                let mut step = StepUsage::unreported();
                if !reported.is_null() {
                    let count = |field: &str| reported[field].as_u64().unwrap_or_default();
                    step = step
                        .with_input_tokens(count("input_tokens"))
                        .with_cached_input_tokens(count("cached_input_tokens"))
                        .with_cache_write_tokens(count("cache_write_tokens"))
                        .with_output_tokens(count("output_tokens"));
                    if let Some(reasoning) = reported["reasoning_tokens"].as_u64() {
                        step = step.with_reasoning_tokens(reasoning);
                    }
                    // A provider that billed reasoning as extra output adds
                    // it on top of the output count instead of reporting a
                    // breakdown of it.
                    if self.world.defects.usage_reasoning_added_to_output {
                        if let Some(reasoning) = reported["reasoning_tokens"].as_u64() {
                            let output = count("output_tokens") + reasoning;
                            step = step.with_output_tokens(output);
                        }
                    }
                }
                if let Some(run) = sess.run_mut(&run_id) {
                    if record["cut_arguments"] == json!(true) {
                        run.consecutive_cuts += 1;
                    } else {
                        run.consecutive_cuts = 0;
                    }
                    if !self.world.defects.finish_first_step || run.usage.steps == 0 {
                        run.finish = cortexkit_role_llm_runner::finish::normalize(
                            "ai-sdk",
                            record["finish_reason"].as_str(),
                            record["calls"]
                                .as_array()
                                .is_some_and(|calls| !calls.is_empty()),
                        )
                        .unwrap();
                    }
                    run.usage.record_step(FAKE_PROVIDER, FAKE_MODEL, None, step);
                }
                if let Some(usage) = &mut sess.session_usage {
                    usage.record_step(FAKE_PROVIDER, FAKE_MODEL, None, step);
                }
                let mut keys = Vec::new();
                let tag_snapshot = self
                    .world
                    .serves(groups::TAG_READ)
                    .then(|| tag_read::snapshot(self, sess));
                for call in record["calls"].as_array().into_iter().flatten() {
                    let key = call["call_key"].as_str().unwrap_or_default().to_owned();
                    if let Some(snapshot) = &tag_snapshot {
                        sess.tag_read_requests.insert(key.clone(), snapshot.clone());
                    }
                    keys.push(key.clone());
                    sess.calls.insert(
                        key,
                        CallRec {
                            call_carrier: None,
                            tool_call_id: call["tool_call_id"].as_str().unwrap_or_default().into(),
                            arguments: call["arguments"].clone(),
                            run_id: run_id.clone(),
                            intent: false,
                            result: false,
                            schema_pin: None,
                            denied: false,
                        },
                    );
                }
                // The model request this step answers was made at a step
                // boundary: a renumbering detected since takes effect now.
                let body = if anthropic_shaped(&session, &self.world.defects) {
                    anthropic_assistant(&record["parts"])
                } else {
                    json!({ "role": "assistant", "parts": record["parts"] })
                };
                let ordinal = sess.push(body, &run_id, keys);
                sess.at_mut(ordinal).rich_ui =
                    sess.run(&run_id).and_then(|run| run.rich_ui.clone());
                sess.at_mut(ordinal).reply_method = sess.change.applied_reply_method;
                sess.at_mut(ordinal).turn_end_word = turn_end_stamp::in_force(&self.world, sess);
            }
            "intent" => {
                if let Some(call) = sess.calls.get_mut(&text("call_key")) {
                    call.intent = true;
                    call.schema_pin = record["schema_pin"].as_str().map(str::to_owned);
                }
            }
            "result" => {
                let key = text("call_key");
                let content = record["content"].clone();
                call_outcomes::record(sess, &key, record);
                let run_id = sess
                    .calls
                    .get(&key)
                    .map(|call| call.run_id.clone())
                    .unwrap_or_default();
                if let Some(call) = sess.calls.get_mut(&key) {
                    call.result = true;
                    call.denied = record["denied"] == json!(true);
                }
                if self.world.defects.run_tool_calls_embedded_results
                    || self.world.defects.run_tool_calls_omit_finished_arguments
                {
                    let arguments = &sess.calls[&key].arguments;
                    let message = sess
                        .messages
                        .iter_mut()
                        .find(|message| message.calls.contains(&key))
                        .unwrap();
                    let part = message.body["parts"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .find(|part| part["type"] == "tool_call" && part["arguments"] == *arguments)
                        .unwrap();
                    if self.world.defects.run_tool_calls_embedded_results {
                        part["result"] = content.clone();
                        if self.world.defects.tags_marker_only_results
                            && content["fake_numbering"] == json!(true)
                        {
                            part.as_object_mut().unwrap().remove("id");
                        }
                    }
                    if self.world.defects.run_tool_calls_omit_finished_arguments {
                        part.as_object_mut().unwrap().remove("arguments");
                    }
                }
                if self.world.defects.run_tool_calls_embedded_results {
                    return;
                }
                let id = sess
                    .calls
                    .get(&key)
                    .map(|c| c.tool_call_id.clone())
                    .unwrap_or_default();
                let mut body = if anthropic_shaped(&session, &self.world.defects) {
                    let structured_media = self.world.defects.display_gemini_steps_profile
                        && (content["type"] == "image"
                            || (content["type"] == "tool_result" && content["content"].is_array()));
                    if structured_media {
                        let inner = if content["type"] == "image" {
                            json!([content])
                        } else {
                            content["content"].clone()
                        };
                        let mut block =
                            json!({"type": "tool_result", "tool_use_id": id, "content": inner});
                        if content["is_error"] == true {
                            block["is_error"] = json!(true);
                        }
                        json!({"role": "user", "content": [block]})
                    } else {
                        json!({ "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id,
                                "content": result_text(&content) }] })
                    }
                } else {
                    json!({ "role": "tool", "call_key": key, "tool_call_id": id, "content": content })
                };
                if self.world.defects.output_refs_result_after_text
                    && (session.contains("output_refs_snapshot_size")
                        || session.contains("output_refs_snapshot_budget"))
                {
                    body = json!({"role":"tool","call_key":key,"parts":[
                        {"type":"text","text":"earlier tagged text"},
                        {"type":"text","text":content}
                    ]});
                }
                if let Some(reason) = record.get("reason") {
                    body["reason"] = reason.clone();
                }
                if let Some(cut) = record.get("cut") {
                    body["cut"] = cut.clone();
                }
                if let Some(note_part) = record.get("note_part") {
                    body["note_part"] = note_part.clone();
                }
                if let Some(data) = record.get("program_data") {
                    body["program_data"] = data.clone();
                }
                if let Some(result) = record.get("stored_result") {
                    body["stored_result"] = result.clone();
                }
                if session.contains("tool_result_cut_program_data_") {
                    match self.world.defects.program_data_text_only {
                        None | Some("missing") => {}
                        Some(mode) => {
                            let status = !content["error"].is_null() ^ (mode == "wrong");
                            body["stored_is_error"] = json!(status);
                            if mode == "duplicate" {
                                // Duplicate the native status, not the result sent to the model.
                                sess.push(
                                    json!({"role": "tool_status", "tool_call_id": id,
                                    "stored_is_error": status}),
                                    &run_id,
                                    Vec::new(),
                                );
                            }
                        }
                    }
                }
                // Gemini steps keep inline bytes in their `inlineData` parts;
                // `attachments::ingest` would rewrite Anthropic image blocks.
                if self.world.serves(groups::ATTACHMENTS)
                    && !gemini_steps_profiled(&session, &self.world.defects)
                {
                    attachments::ingest(self, &mut body);
                }
                if !(profiled(&session)
                    && self.world.serves(groups::CALL_OUTCOMES)
                    && call_outcomes::batch(sess, &key, &body, &run_id, &self.world.defects))
                {
                    sess.push(body, &run_id, Vec::new());
                }
            }
            "billing_owner" => {
                sess.billing_owner = serde_json::from_value(record["owner"].clone()).unwrap()
            }
            "billing_refused" => {
                if !(self.replayed.load(Ordering::SeqCst)
                    && billing_owner::fault(&self.world, &session) == Some("forgets_refusal"))
                {
                    sess.billing_refused = true;
                }
                if record["rewrite"] == true {
                    if let Some(message) = sess
                        .messages
                        .iter_mut()
                        .find(|m| m.body["role"] == "assistant")
                    {
                        message.body =
                            json!({"role":"assistant","text":"rewritten after payer change"});
                    }
                }
            }
            "billing_accept_prompt" => {
                let id = text("send_id");
                if let Some(send) = sess.sends.get(&id).cloned() {
                    let ordinal = sess.push(
                        json!({"role":"user","text":send.prompt}),
                        &send.run_id,
                        Vec::new(),
                    );
                    sess.sends.get_mut(&id).unwrap().row_id = sess.at_mut(ordinal).mid.clone();
                }
            }
            "routing_pause" | "routing_resume" => {
                if let Some(run) = sess.run_mut(&text("run_id")) {
                    run.state = text("state");
                    run.reason = record["reason"].as_str().map(str::to_owned);
                    run.awaits = serde_json::from_value(record["awaits"].clone()).unwrap();
                    if let Some(choice) = record["spending_choice"].as_str() {
                        run.spending_choice = Some(choice.to_owned());
                    }
                }
            }
            "terminal" => {
                let run_id = text("run_id");
                for key in record["sealed"].as_array().into_iter().flatten() {
                    let key = key.as_str().unwrap_or_default();
                    if let Some(call) = sess.calls.get_mut(key) {
                        call.result = true;
                    }
                    sess.push(
                        json!({"role":"tool", "call_key":key, "content":{"executed":false}}),
                        &run_id,
                        Vec::new(),
                    );
                }
                for blocked in record["blocked"].as_array().into_iter().flatten() {
                    let key = blocked["call_key"].as_str().unwrap();
                    if let Some(call) = sess.calls.get_mut(key) {
                        call.result = true;
                    }
                    sess.push(
                        json!({"role":"tool", "tool_call_id":blocked["tool_call_id"],
                        "content":{"executed":false,"error":{"code":record["state"]}}}),
                        &run_id,
                        Vec::new(),
                    );
                }
                if let Some(submitted) = record.get("submitted") {
                    if let Some(call) = sess.calls.get_mut(submitted["call_key"].as_str().unwrap())
                    {
                        call.result = true;
                    }
                    sess.push(
                        json!({"role":"tool", "tool_call_id":submitted["tool_call_id"],
                        "content":{"executed":true,"submitted":true}}),
                        &run_id,
                        Vec::new(),
                    );
                }
                for skipped in record["skipped"].as_array().into_iter().flatten() {
                    if let Some(call) = sess.calls.get_mut(skipped["call_key"].as_str().unwrap()) {
                        call.result = true;
                    }
                    sess.push(
                        json!({"role":"tool", "tool_call_id":skipped["tool_call_id"],
                        "content":{"executed":false,"error":{"code":errors::tool_result_reasons::SKIPPED_AFTER_SUBMIT}}}),
                        &run_id,
                        Vec::new(),
                    );
                }
                let final_ordinal = sess
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.run_id == run_id && m.body["role"] == "assistant")
                    .map(|m| m.ordinal);
                sess.ceiling_wait = None;
                if let Some(run) = sess.run_mut(&run_id) {
                    run.state = text("state");
                    if let Some(usage) = record.get("stopped_usage") {
                        stopped_usage::add_to_run(&mut run.usage, usage);
                    }
                    run.awaits = serde_json::from_value(
                        record.get("awaits").cloned().unwrap_or(Value::Null),
                    )
                    .unwrap();
                    run.reason = record["reason"].as_str().map(str::to_owned);
                    run.ceiling = record.get("context_ceiling").cloned();
                    run.error = record.get("error").cloned();
                    if record["declined_card"] == true {
                        run.spend_limit = None;
                    }
                    run.detail = record.get("detail").cloned();
                    run.structured_output_result = record.get("structured_output").cloned();
                    if run.state == "completed" {
                        run.final_ordinal = final_ordinal;
                        run.final_text = record["final_text"].as_str().map(str::to_owned);
                    }
                    let mut body = json!({"run_id":run.run_id,"state":run.state});
                    if let Some(reason) = &run.reason {
                        body["reason"] = json!(reason);
                    }
                    if let Some(wait) = &run.awaits {
                        body["awaits"] = json!(wait);
                    }
                    if let Some(error) = &run.error {
                        body["error"] = error.clone();
                    }
                    sess.held_status_events
                        .insert(sess.events.len() - 1, body.as_object().unwrap().clone());
                }
                if let Some(reason) = record["not_delivered_reason"].as_str() {
                    if let Some(send) = record["send_id"]
                        .as_str()
                        .and_then(|id| sess.sends.get_mut(id))
                    {
                        send.not_delivered_reason = Some(reason.to_owned());
                    }
                }
            }
            "spend_limit_pause" => {
                if let Some(run) = sess.run_mut(&text("run_id")) {
                    run.state = "paused".into();
                    run.reason = Some("spend_limit".into());
                    run.spend_limit = Some(if let Some(card_id) = record.get("card_id") {
                        json!({"limit": record["limit"], "card_id":card_id})
                    } else {
                        json!({"limit": record["limit"]})
                    });
                }
            }
            "yield_notice" => {
                sess.push(
                    json!({"role":"user","parts":[{"type":"text","text":record["text"]}]}),
                    &text("run_id"),
                    Vec::new(),
                );
            }
            "tag_read_person" => {
                let marker = text("marker");
                let ordinal = sess.push(
                    json!({"role":"user","parts":[
                        {"type":"text","text":"earlier person part"},
                        {"type":"text","text":marker}
                    ]}),
                    "",
                    vec![],
                );
                sess.at_mut(ordinal).client_message_id = Some(marker);
                if sess.name.contains("tag_read_person") {
                    sess.at_mut(ordinal).sender = Some("person-app".into());
                }
                sess.at_mut(ordinal).written_at = record["at"].as_u64().unwrap_or(1);
            }
            "host_compact" | "revert" | "seed" => {
                history::apply(sess, &kind, record, &self.world.defects);
                if let Some(value) = record["incarnation_after_cut"].as_str() {
                    sess.incarnation = Some(value.into());
                }
            }
            "legacy_call" => {
                // A finished call from history stored before the runner kept
                // tool-call times: the call and its result, with nothing
                // recording when either happened.
                let key = text("call_key");
                let id = record["tool_call_id"].as_str().unwrap_or_default();
                let parts = json!([{ "type": "tool_call", "id": id, "tool": record["tool"],
                                     "arguments": record["arguments"] }]);
                sess.calls.insert(
                    key.clone(),
                    CallRec {
                        call_carrier: record["call_carrier"].as_str().map(str::to_owned),
                        tool_call_id: id.into(),
                        arguments: record["arguments"].clone(),
                        run_id: String::new(),
                        intent: true,
                        result: true,
                        schema_pin: None,
                        denied: false,
                    },
                );
                let (call, result) = if profiled(&session) {
                    (
                        anthropic_assistant(&parts),
                        json!({ "role": "user", "content": [{ "type": "tool_result",
                                "tool_use_id": id, "content": result_text(&record["content"]) }] }),
                    )
                } else {
                    (
                        json!({ "role": "assistant", "parts": parts }),
                        json!({ "role": "tool", "call_key": key, "content": record["content"] }),
                    )
                };
                sess.push(call, "", vec![key]);
                sess.push(result, "", Vec::new());
            }
            _ => {}
        }
        let at = record["at"].as_u64().unwrap_or_default();
        for message in sess.messages.iter_mut().filter(|m| m.written_at == 0) {
            message.written_at = at;
            if message.body["role"] == "assistant" {
                message.completed_at = Some(at);
            }
        }
        live_events(sess, &kind, record, &messages_before, &self.world);
        output_refs::apply(sess, &kind, record, &self.world.defects);
    }

    /// Continue run `run_id` of `session`: dispatch the calls of its last
    /// step, then ask the model for the next turn, and repeat until the run
    /// ends or the tool provider holds a call.
    fn check_routed_account(
        &self,
        session: &str,
        run_id: &str,
        run: &RunRec,
    ) -> Result<bool, Killed> {
        use cortexkit_role_llm_runner::{
            capabilities::ACCOUNT_FINAL_ON_RESUME, errors::causes::SPENDING_PLACEMENT_CHANGED,
        };
        if wait_for_account::first_question_peer(&self.world, session).is_some() {
            return Ok(false);
        }

        let Some(peer) = self
            .world
            .routing_peers
            .lock()
            .unwrap()
            .get(session)
            .cloned()
        else {
            return Ok(false);
        };
        if self.world.defects.routed_accounts_no_call == Some(peer.method()) {
            return Ok(false);
        }
        let account_route = run
            .account_route
            .as_ref()
            .filter(|_| !self.world.defects.account_route_vendor_names);
        let provider = account_route.map_or(FAKE_PROVIDER, |route| route.provider.as_str());
        let model = account_route.map_or(FAKE_MODEL, |route| route.model.as_str());
        let ingress = self.world.fork_ingress.lock().unwrap();
        let mut request = json!({
            "provider": provider, "model": model,
            "conversation_key": ingress.head_keys.get(session).map(String::as_str).unwrap_or(session),
            "admission_id": run_id
        });
        if let Some(tier) = ingress.head_tiers.get(session) {
            request["service_tier"] = json!(tier);
        }
        drop(ingress);
        let answer = match self.world.defects.spending_placement_route_open {
            Some("old_adapter") => peer.request("fake-runner", "route.account_for", request),
            Some("unmarked") => {
                peer.request_on_route("fake-runner", &[], "route.account_for", request)
            }
            _ => peer.request_on_route(
                "fake-runner",
                &[ACCOUNT_FINAL_ON_RESUME.into()],
                "route.account_for",
                request,
            ),
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.commit(session, json!({"kind":"terminal", "run_id":run_id, "state":"error",
                    "reason":"provider_error", "error":{"class":"permanent", "message":error.to_string()}}))?;
                return Ok(true);
            }
        };
        let error = &answer["error"];
        if error["code"] == "no_route" && error["detail"]["reason"] == "concurrency_full" {
            self.commit(
                session,
                json!({"kind":"routing_pause","run_id":run_id,"state":"paused",
                "reason":"account_limit","awaits":{"party":"runner","reason":"concurrency_full",
                    "since_ms":routing_clock_ms(),"next_ms":error["detail"]["reset_at_ms"]}}),
            )?;
            return Ok(true);
        }
        if error["code"] == "account_unservable"
            && error["detail"]["reason"] == SPENDING_PLACEMENT_CHANGED
        {
            let resumed = run.reason.as_deref() == Some("account_limit");
            if resumed && self.world.defects.spending_placement_resumed_waits {
                self.commit(session, json!({"kind":"routing_pause","run_id":run_id,"state":"paused",
                    "reason":"account_limit","awaits":{"party":"runner","reason":"concurrency_full","since_ms":routing_clock_ms()}}))?;
            } else {
                let mut mapped = json!({"class":"permanent","message":error["message"],
                    "provider_code":"account_selection_final","routing_code":error["code"]});
                if resumed || !self.world.defects.spending_placement_fresh_loses_cause {
                    mapped["cause"] = error["detail"]["reason"].clone();
                }
                self.commit(
                    session,
                    json!({"kind":"terminal","run_id":run_id,"state":"error","error":mapped}),
                )?;
            }
            return Ok(true);
        }
        assert_eq!(
            answer["result"]["account"]["credential_id"],
            "fixture-credential"
        );
        Ok(false)
    }

    fn poll_routing_pauses(&self) {
        let now = routing_clock_ms();
        let ready: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .flat_map(|(session, sess)| {
                sess.runs
                    .iter()
                    .filter(|run| {
                        run.state == "paused"
                            && run.reason.as_deref() == Some("account_limit")
                            && run
                                .awaits
                                .as_ref()
                                .and_then(|wait| wait.next_ms)
                                .is_some_and(|reset| reset <= now)
                    })
                    .map(move |run| (session.clone(), run.run_id.clone()))
            })
            .collect();
        for (session, run_id) in ready {
            if self.commit(&session, json!({"kind":"routing_resume","run_id":run_id,"state":"active","reason":"account_limit"})).is_ok() {
                let _ = self.drive(&session, &run_id);
            }
        }
    }

    fn drive(&self, session: &str, run_id: &str) -> Result<(), Killed> {
        loop {
            let sess = self.sessions.lock().unwrap()[session].clone();
            if sess.run(run_id).is_none_or(|run| run.state != "active") {
                return Ok(());
            }
            if let Some(limit) = sess.input_cap {
                if sess.input_unreported {
                    return self.commit(session, json!({"kind":"terminal", "run_id":run_id,
                        "state":"budget_exhausted", "detail":{"limit":limit,"spent":sess.input_spent,"cause":"usage_unreported"}}));
                }
                if sess.input_spent >= limit {
                    return self.commit(session, json!({"kind":"terminal", "run_id":run_id,
                        "state":"budget_exhausted", "detail":{"limit":limit,"spent":sess.input_spent,"cause":"limit_reached"}}));
                }
            }
            let mine: Vec<(&String, &CallRec)> = sess
                .calls
                .iter()
                .filter(|(_, call)| call.run_id == run_id)
                .collect();
            if let Some((key, call)) = mine.iter().find(|(_, call)| !call.intent && !call.result) {
                if self
                    .world
                    .tool_input_cap
                    .is_some_and(|cap| serde_json::to_vec(&call.arguments).unwrap().len() > cap)
                {
                    self.world
                        .tool_input_refusals
                        .fetch_add(1, Ordering::SeqCst);
                    // Keep the written call, but never dispatch an input that
                    // exceeds the runner's own tool-input limit.
                    self.commit(
                        session,
                        json!({ "kind": "result", "call_key": key, "denied": true,
                                "content": {"executed": false, "error": {"code": "tool_input_too_large"}} }),
                    )?;
                    continue;
                }
                if self
                    .world
                    .denied
                    .lock()
                    .unwrap()
                    .contains(&large::encoded(&call.arguments))
                {
                    // A hook refused the call: its denied result, with no
                    // dispatch intent and nothing sent to the provider.
                    self.commit(
                        session,
                        json!({ "kind": "result", "call_key": key, "denied": true,
                                "content": {"executed": false, "error": {"code": "pre_tool_denied"}} }),
                    )?;
                    continue;
                }
                let mut intent = json!({ "kind": "intent", "call_key": key });
                if let Some(message) = session_change::removed_tool_message(
                    &sess,
                    &call.tool_call_id,
                    &self.world.defects,
                ) {
                    self.commit(session, json!({"kind":"result", "call_key":key, "denied":true,
                        "content":{"executed":false,"error":{"code":"tool_not_selected","message":message}}}))?;
                    continue;
                }
                if self.world.serves(groups::CALL_IDENTITY) {
                    // The pin of the definition the call goes out against,
                    // frozen on its intent record.
                    let pin = self.world.catalog_pin(session);
                    intent["schema_pin"] = json!(pin);
                    self.world
                        .dispatched_pins
                        .lock()
                        .unwrap()
                        .insert(large::encoded(&call.arguments), Some(pin));
                }
                self.commit(session, intent)?;
                if self.world.held_first_reply(&call.arguments, key) {
                    let held = self.held_status(session, run_id);
                    self.record_held_status(session, run_id, held.clone())?;
                    // An unrelated control event and a repeated status are
                    // legal while the provider still waits for consent.
                    self.commit(session, json!({"kind":"held_progress"}))?;
                    self.record_held_status(session, run_id, held)?;
                    return Ok(());
                }
                let result = match &sess.routed_tool_item {
                    Some(item) => tool_routes::dispatch(&self.world, session, &sess, item, key),
                    None => self.world.dispatch_tool(&call.arguments),
                };
                let result = match post_tool_hooks::intake(self, session, run_id, key, result)? {
                    post_tool_hooks::Intake::Untouched(result) => result,
                    post_tool_hooks::Intake::Committed => continue,
                    post_tool_hooks::Intake::Waiting => return Ok(()),
                };
                match result {
                    Ok(Some(content)) => {
                        let mut record = json!({ "kind": "result", "call_key": key });
                        record["content"] = if content.get("isError") == Some(&Value::Bool(false))
                            || (session.contains("tool_result_cut_program_data_")
                                && content.is_object())
                        {
                            if let Some(data) = content.get("structuredContent") {
                                record["program_data"] = data.clone();
                            }
                            let selected = legacy_text(&content);
                            if (self.world.defects.program_data_fallback_to_wrapper
                                && selected.as_ref().is_none_or(String::is_empty))
                                || (self.world.defects.program_data_unmarked_as_standalone
                                    && content.get("isError").is_none()
                                    && content.get("content").is_none())
                            {
                                json!(content.to_string())
                            } else if let Some(text) = native_empty::submit(
                                &self.world,
                                session,
                                &call.tool_call_id,
                                &content,
                            ) {
                                json!(text)
                            } else if let Some(text) = selected {
                                json!(text)
                            } else if let Some(text) =
                                self.world.defects.program_data_invalid_text.filter(|_| {
                                    !self.world.defects.program_data_invalid_text_varies
                                        || content.get("structuredContent").is_some()
                                })
                            {
                                json!({"error": {"message": text, "code": errors::tool_result_reasons::OUTCOME_UNKNOWN}})
                            } else {
                                json!({"error": {"message": NO_LEGACY_CONTENT}})
                            }
                        } else {
                            content
                        };
                        self.commit(session, record)?;
                    }
                    Ok(None) if self.world.serves(groups::CALL_OUTCOMES) && profiled(session) => {
                        continue
                    }
                    Ok(None) => return Ok(()),
                    Err(outcome) => {
                        let mut record = json!({"kind":"result", "call_key":key});
                        let error = match outcome {
                            ScriptedToolOutcome::ProviderError { message } => {
                                json!({"message": message})
                            }
                            ScriptedToolOutcome::CutOff => json!({
                                "code": errors::tool_result_reasons::OUTCOME_UNKNOWN,
                                "message": "The tool route closed before replying; the call may have run."
                            }),
                            ScriptedToolOutcome::ErrorResult { code, text } => json!({
                                "code": code, "message": text, "format": "tool-result/v1"
                            }),
                            ScriptedToolOutcome::LegacyErrorResult { body } => {
                                if let Some(data) = body.get("structuredContent") {
                                    record["program_data"] = data.clone();
                                }
                                let message =
                                    legacy_text(&body).unwrap_or_else(|| NO_LEGACY_CONTENT.into());
                                let mut error = json!({"message": message, "format": "legacy"});
                                if self.world.defects.host_legacy_measures_wrapper {
                                    error["body"] = body;
                                }
                                error
                            }
                            other => panic!("unexpected scripted tool outcome {other:?}"),
                        };
                        record["content"] = json!({"error":error});
                        self.commit(session, record)?;
                        if self.world.defects.tool_outcome_interrupts_run {
                            return self.commit(
                                session,
                                json!({"kind":"terminal", "run_id":run_id,
                                "state":"interrupted"}),
                            );
                        }
                    }
                }
                continue;
            }
            if mine.iter().any(|(_, call)| call.intent && !call.result) {
                return Ok(());
            }
            if sess.run(run_id).is_none_or(|run| run.state != "active") {
                return Ok(());
            }
            let turn_index = sess
                .events
                .iter()
                .filter(|kind| matches!(kind.as_str(), "step" | "model_failure"))
                .count();
            let model_started = self.world.model_calls.lock().unwrap().contains(&(
                session.into(),
                run_id.into(),
                turn_index,
            ));
            if !model_started && self.apply_mid_run_change(&sess, run_id)? {
                continue;
            }
            if !model_started
                && sess.run(run_id).is_some_and(|run| {
                    run.cancel_requested
                        && !(run.cancel_at == "step_boundary"
                            && self.world.defects.cancel_starts_next_step)
                })
            {
                return self.commit(
                    session,
                    json!({"kind":"terminal", "run_id":run_id, "state":"cancelled"}),
                );
            }
            if !model_started && spend_declined::before_step(self, session, run_id, turn_index)? {
                return Ok(());
            }
            if !model_started && spend_check_wait::before_step(self, session, run_id, turn_index)? {
                return Ok(());
            }
            if !model_started && billing_owner::before_step(self, session, run_id, turn_index)? {
                return Ok(());
            }
            if !model_started && spending_unsettled::before_step(self, session, run_id, turn_index)?
            {
                return Ok(());
            }
            if !model_started
                && on_spend_limit::before_model_step(self, session, run_id, turn_index)?
            {
                return Ok(());
            }
            if self.world.ceiling_holds.lock().unwrap().contains(session) {
                // The request would reach the ceiling: wait for a view.
                if sess.ceiling_wait.is_none() {
                    self.commit(
                        session,
                        json!({ "kind": "ceiling_wait", "run_id": run_id,
                                "deadline_ms": self.world.now() + CEILING_WAIT_MS }),
                    )?;
                }
                return Ok(());
            }
            if self.deliver_at_step(session, run_id)? {
                continue;
            }
            history::step_cost(&sess, &self.world.defects);
            // The model consumed a turn even if recovery removed it from history.
            let turn = self
                .world
                .scripts
                .lock()
                .unwrap()
                .get(session)
                .and_then(|script| script.turns.get(turn_index).cloned());
            let Some(mut turn) = turn else {
                return self.commit(
                    session,
                    json!({ "kind": "terminal", "run_id": run_id, "state": "error" }),
                );
            };
            if let Some(error) = turn.model_failure {
                self.commit(session, json!({"kind":"model_failure", "run_id":run_id}))?;
                return self.commit(
                    session,
                    json!({
                        "kind": "terminal", "run_id": run_id, "state": "error",
                        "reason": "provider_error", "error": error
                    }),
                );
            }
            // Call ids pair calls and results within one model answer. Reusing
            // an id in a later answer is valid; duplicates in this answer are not.
            let mut ids = BTreeSet::new();
            if turn.parts.iter().any(|part| matches!(part, ScriptedPart::ToolCall(call) if !ids.insert(call.tool_call_id.as_str()))) {
                return self.commit(session, json!({"kind":"terminal","run_id":run_id,"state":"error"}));
            }
            let model_key = (session.into(), run_id.into(), turn_index);
            let not_received = !self.world.model_calls.lock().unwrap().contains(&model_key);
            if turn_index == 0
                && not_received
                && self.check_routed_account(session, run_id, sess.run(run_id).unwrap())?
            {
                return Ok(());
            }
            let received = self.world.model_calls.lock().unwrap().insert(model_key);
            if received {
                billing_owner::model_called(&self.world, session, run_id, turn_index);
                spend_check_wait::model_called(&self.world, session, turn_index);
                spending_unsettled::model_called(&self.world, session, turn_index);
            }
            let frozen = sess
                .run(run_id)
                .and_then(|run| run.structured_output.clone());
            let run = sess.run(run_id).unwrap();
            let output_cap = run
                .max_output_tokens
                .filter(|_| !self.world.defects.max_output_tokens_ignored)
                .map(|cap| cap.min(32));
            let capless = self.world.capless_models.lock().unwrap().contains(session);
            if received {
                self.capture_command_model_input(session, &sess);
                let tools = if run.no_tools && !self.world.defects.no_tools_ignored {
                    &[][..]
                } else {
                    &sess.tools[..]
                };
                let mut observation =
                    observe_request(tools, frozen.as_ref()).with_rendered(rendered_texts(&sess));
                if sess.imported && self.world.adopt_import_fault() != Some("unobserved_model") {
                    let default = || {
                        cortexkit_role_llm_runner::read::HeadModel::new(FAKE_PROVIDER, FAKE_MODEL)
                    };
                    observation.model = Some(
                        if self.world.adopt_import_fault() == Some("default_model") {
                            default()
                        } else {
                            sess.head_model.clone().unwrap_or_else(default)
                        },
                    );
                }
                let text_only = self
                    .world
                    .defects
                    .program_data_text_only
                    .filter(|_| session.contains("tool_result_cut_program_data_"));
                observation.tool_results = model_tool_results(&sess, text_only);
                let program_data = || {
                    sess.messages
                        .iter()
                        .filter_map(|message| message.body.get("program_data"))
                };
                if self.world.defects.program_data_leaks_rendered {
                    observation
                        .rendered
                        .extend(program_data().map(Value::to_string));
                }
                notices::observe(&mut observation, &sess, &self.world);
                if let Some(item) = &sess.change.optional_tool_item {
                    observation.tool_definitions = Some(
                        item.definitions()
                            .iter()
                            .filter(|definition| tools.contains(&definition.name))
                            .map(|definition| (definition.name.clone(), json!(definition)))
                            .collect(),
                    );
                    observation.system_text =
                        Some(sess.change.applied_system_text.iter().cloned().collect());
                }
                self.observe_plan_notes(&mut observation, &sess, run_id, turn_index)?;
                observation.max_output_tokens = if capless { None } else { output_cap };
                observation.temperature = run.temperature.filter(|_| {
                    if run.max_output_tokens.is_some() {
                        !self.world.defects.temperature_with_output_cap_lost
                    } else {
                        !self.world.defects.temperature_ignored
                    }
                });
                observation.service_tier_applied =
                    run.service_tier.map(|tier| tier.as_str().into());
                keep_warm::real_request(self, session, &observation, turn.usage.as_ref());
                let fork = self.world.serves(groups::FORK_ANSWER);
                if fork
                    || self.world.serves(groups::TURN_END_WORD)
                    || session.contains("tool_result_cut_program_data_")
                {
                    let mut body = json!({"messages":observation.rendered,"tools":observation.tools,"model":FAKE_MODEL,"tool_choice":"auto","service_tier":observation.service_tier_applied});
                    if self.world.defects.program_data_leaks_raw {
                        body["metadata"] = json!(program_data().collect::<Vec<_>>());
                    }
                    plan_view::leak_turn_end_word(self, &sess, &mut body);
                    if fork {
                        fork_answer::capture_head(self, session, body);
                    } else {
                        fork_answer::capture_raw_request(self, session, &body);
                    }
                }
                self.world
                    .model_requests
                    .lock()
                    .unwrap()
                    .entry(session.into())
                    .or_default()
                    .push(observation);
            }
            if !model_started
                && self.world.defects.cancel_starts_next_step
                && sess
                    .run(run_id)
                    .is_some_and(|run| run.cancel_requested && run.cancel_at == "step_boundary")
            {
                // The extra request reached the model, but its answer is discarded.
                return self.commit(
                    session,
                    json!({"kind":"terminal", "run_id":run_id, "state":"cancelled"}),
                );
            }
            // Releasing an answer drives the same request again. A new hold
            // belongs to the next request, not the one being released.
            if !model_started
                && self
                    .world
                    .pending_model_holds
                    .lock()
                    .unwrap()
                    .remove(session)
            {
                self.world
                    .held_models
                    .lock()
                    .unwrap()
                    .insert(session.into(), run_id.into());
            }
            if self.world.held_models.lock().unwrap().contains_key(session) {
                if let Some(parts) = self.world.stream_holds.lock().unwrap().remove(session) {
                    let mid = format!(
                        "{}.m{}",
                        sess.lineage,
                        sess.base + sess.messages.len() as u64
                    );
                    let streamed = turn.parts.iter().take(parts).cloned().collect();
                    self.world
                        .in_flight
                        .lock()
                        .unwrap()
                        .insert(session.into(), (mid, streamed));
                }
                return Ok(());
            }
            billing_owner::report_usage(&self.world, session, run_id);
            // The output-cap fixture is text-only. Its fake provider uses
            // whitespace-delimited tokens and one allowance across all parts,
            // reporting the number returned rather than merely clamping usage.
            if let Some(cap) = output_cap.filter(|_| !capless) {
                if turn
                    .parts
                    .iter()
                    .all(|part| matches!(part, ScriptedPart::Text(_) | ScriptedPart::Reasoning(_)))
                {
                    let tokens: usize = turn
                        .parts
                        .iter()
                        .filter_map(|part| match part {
                            ScriptedPart::Text(text) | ScriptedPart::Reasoning(text) => {
                                Some(text.split_whitespace().count())
                            }
                            _ => None,
                        })
                        .sum();
                    if tokens as u64 > cap {
                        turn.finish_reason = Some("length".into());
                    }
                    let mut remaining = cap as usize;
                    for part in &mut turn.parts {
                        if let ScriptedPart::Text(text) | ScriptedPart::Reasoning(text) = part {
                            let tokens: Vec<_> = text.split_whitespace().take(remaining).collect();
                            remaining -= tokens.len();
                            *text = tokens.join(" ");
                        }
                    }
                    if let Some(usage) = &mut turn.usage {
                        usage.output_tokens = cap - remaining as u64;
                    }
                }
            }
            if capless && !self.world.defects.runner_cap_ignored {
                if let Some(cap) = output_cap {
                    for part in &mut turn.parts {
                        if let ScriptedPart::Text(text) = part {
                            if let Some((cut, _)) = text.char_indices().nth(cap as usize * 4) {
                                text.truncate(cut);
                                turn.finish_reason = Some("length".into());
                            }
                        }
                    }
                }
            }
            let ordinal = sess.messages.len();
            let mut parts = Vec::new();
            let mut calls = Vec::new();
            let mut tools = Vec::new();
            let mut incomplete = Vec::new();
            let dispatch_incomplete = self.world.defects.cut_call_dispatched_with_complete_sibling
                && turn.parts.iter().any(|part| {
                    matches!(part, ScriptedPart::ToolCall(call) if turn.tool_argument_prefix(&call.tool_call_id).is_none())
                });
            for (index, part) in turn.parts.iter().enumerate() {
                match part {
                    ScriptedPart::Text(text) => parts.push(json!({ "type": "text", "text": text })),
                    ScriptedPart::Reasoning(text) => {
                        parts.push(json!({ "type": "reasoning", "text": text }))
                    }
                    ScriptedPart::ToolCall(call) => {
                        let key = if self.world.defects.call_key_from_model_id {
                            format!("key-{}", call.tool_call_id)
                        } else {
                            format!("{}.{ordinal}.{index}", sess.lineage)
                        };
                        let mut arguments = call.arguments.clone();
                        if let Some(prefix) = turn.tool_argument_prefix(&call.tool_call_id) {
                            if turn.finish_reason.as_deref() == Some("length")
                                && serde_json::from_str::<Value>(prefix).is_err()
                            {
                                incomplete.push(key.clone());
                                if !dispatch_incomplete {
                                    arguments = json!(prefix);
                                }
                            }
                        }
                        parts.push(json!({ "type": "tool_call", "id": call.tool_call_id,
                                           "tool": call.tool, "arguments": arguments }));
                        calls.push(json!({ "call_key": key, "tool_call_id": call.tool_call_id,
                                           "arguments": arguments }));
                        tools.push(call.tool.clone());
                    }
                }
            }
            let no_calls = calls.is_empty();
            // The scripted model reports the counts each turn states, with
            // reasoning only where a turn states it; a turn without usage
            // reports nothing.
            let usage = turn.usage.as_ref().map(|usage| {
                let mut reported = json!({ "input_tokens": usage.input_tokens,
                        "cached_input_tokens": usage.cache_read_tokens,
                        "cache_write_tokens": usage.cache_write_tokens,
                        "output_tokens": usage.output_tokens });
                if let Some(reasoning) = usage.reasoning_tokens {
                    reported["reasoning_tokens"] = json!(reasoning);
                }
                reported
            });
            let input_spent = turn.usage.as_ref().map(|usage| {
                sess.input_spent
                    .saturating_add(usage.input_tokens)
                    .saturating_add(usage.cache_read_tokens)
                    .saturating_add(usage.cache_write_tokens)
            });
            self.commit(
                session,
                json!({ "kind": "step", "run_id": run_id, "parts": parts, "calls": calls,
                        "input_spent": input_spent, "usage": usage,
                        "finish_reason": turn.finish_reason, "cut_arguments":!incomplete.is_empty() }),
            )?;
            if !incomplete.is_empty() {
                if run.consecutive_cuts == 2 && !self.world.defects.consecutive_cuts_ignored {
                    return self.commit(session, json!({
                        "kind":"terminal", "run_id":run_id, "state":"error", "blocked":calls,
                        "error":{"class":"permanent", "provider_code":errors::provider_codes::OUTPUT_LIMIT,
                            "message":"Three consecutive steps reached the output limit with incomplete calls."}
                    }));
                }
                if !dispatch_incomplete {
                    for key in incomplete {
                        self.commit(session, json!({"kind":"result", "call_key":key,
                            "content":{"executed":false, "error":{
                                "code":errors::tool_result_reasons::ARGUMENTS_INCOMPLETE,
                                "message":"The call was not run: the reply reached the output limit before the arguments were complete. Re-issue the call with complete arguments and split large payloads into smaller calls."
                            }}}))?;
                    }
                }
            }
            // The limit cuts the run off only when this step asked for a
            // tool call that would lead to another step. A step with no call
            // completes the run, and one calling `submit_result` ends it the
            // way `submit_result` always does, below.
            let submits = frozen.as_ref().is_some_and(|f| f["mode"] == "submit_tool")
                && tools.iter().any(|tool| tool == SUBMIT_RESULT_TOOL);
            let leads_to_another_step = !no_calls && !submits;
            if run
                .max_steps
                .is_some_and(|limit| run.usage.steps + 1 >= limit)
                && !self.world.defects.max_steps_ignored
                && (leads_to_another_step || self.world.defects.max_steps_on_final_step)
            {
                let blocked = if self.world.defects.max_steps_unsealed {
                    vec![]
                } else {
                    calls.clone()
                };
                return self.commit(
                    session,
                    json!({"kind":"terminal", "run_id":run_id,
                        "state":"max_steps", "blocked":blocked}),
                );
            }
            if let Some(limit) = sess.input_cap {
                let cause = match input_spent {
                    None => Some("usage_unreported"),
                    Some(spent) if spent >= limit => Some("limit_reached"),
                    Some(_) => None,
                };
                if let Some(cause) = cause {
                    return self.commit(session, json!({"kind":"terminal", "run_id":run_id,
                        "state":"budget_exhausted", "blocked":calls,
                        "detail":{"limit":limit,"spent":input_spent.unwrap_or(sess.input_spent),"cause":cause}}));
                }
            }
            let text: String = turn.text_parts().collect();
            if let Some(frozen) = frozen.as_ref().filter(|f| f["mode"] == "submit_tool") {
                if let Some(first) = tools.iter().position(|tool| tool == SUBMIT_RESULT_TOOL) {
                    // A runner whose host dispatches calls as they stream can
                    // finish earlier siblings before the submit ends the run.
                    let streamed = self.world.serves(groups::SUBMIT_STREAMED_SIBLINGS)
                        && !self.world.defects.structured_output_buffers_siblings;
                    if streamed {
                        for call in calls.iter().take(first) {
                            let key = &call["call_key"];
                            self.commit(session, json!({"kind":"intent", "call_key":key}))?;
                            let content = self
                                .world
                                .invoke(&call["arguments"])
                                .expect("the earlier scripted sibling is not held");
                            self.commit(
                                session,
                                json!({"kind":"result", "call_key":key,
                                                       "content":content}),
                            )?;
                        }
                    }
                    let skipped: Vec<Value> = calls
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| *index != first && (!streamed || *index > first))
                        .map(|(index, call)| {
                            json!({"call_key":call["call_key"], "tool_call_id":call["tool_call_id"],
                                   "tool":tools[index], "arguments":call["arguments"]})
                        })
                        .collect();
                    if self.world.defects.structured_output_dispatches_siblings
                        || self.world.defects.structured_output_dispatches_after_submit
                    {
                        for call in skipped.iter().filter(|c| c["tool"] == SCRIPTED_TOOL) {
                            self.world.invoke(&call["arguments"]);
                        }
                    }
                    let siblings = skipped
                        .iter()
                        .map(|c| {
                            SkippedSibling::new(
                                c["tool_call_id"].as_str().unwrap(),
                                c["tool"].as_str().unwrap(),
                            )
                        })
                        .collect();
                    let output = judge(
                        frozen,
                        Some(Ok(calls[first]["arguments"].clone())),
                        siblings,
                    );
                    return self.commit(
                        session,
                        json!({ "kind": "terminal", "run_id": run_id, "state": "completed",
                                "final_text": text, "skipped": skipped,
                                "submitted": {"call_key":calls[first]["call_key"],
                                              "tool_call_id":calls[first]["tool_call_id"]},
                                "structured_output": output }),
                    );
                }
            }
            if no_calls {
                let mut record = json!({ "kind": "terminal", "run_id": run_id, "state": "completed",
                            "final_text": text });
                if let Some(frozen) = &frozen {
                    let produced = (frozen["mode"] == "final_text")
                        .then(|| serde_json::from_str::<Value>(&text).map_err(|_| ()));
                    record["structured_output"] = json!(judge(frozen, produced, Vec::new()));
                }
                return self.commit(session, record);
            }
        }
    }

    /// The first possible declared member of a wire list at `boundary`; a
    /// legacy string keeps its equivalent modes. The defect picks the last
    /// possible member instead.
    fn choose(&self, modes: &[Mode], boundary: &order::Boundary, list_form: bool) -> Option<Mode> {
        let declared: Vec<Mode> = modes
            .iter()
            .copied()
            .filter(|mode| !list_form || self.world.declares_mode(*mode))
            .collect();
        if self.world.defects.order_last_possible_mode {
            declared
                .iter()
                .rev()
                .copied()
                .find(|mode| boundary.possible(*mode))
        } else {
            order::choose(&declared, boundary)
        }
    }

    /// Drop a queued send whose time has passed. Answers whether it did.
    fn expire(&self, session: &str, id: &str, queued: &Queued) -> Result<bool, Killed> {
        if self.world.defects.order_expiry_ignored
            || !order::expired(queued.expires_at_ms, self.world.now())
        {
            return Ok(false);
        }
        self.commit(
            session,
            json!({ "kind": "order_end", "id": id, "state": "expired" }),
        )?;
        Ok(true)
    }

    /// The boundary before run `run_id`'s next model request: deliver every
    /// queued send whose list has a mode possible there. Answers whether any
    /// was delivered.
    fn deliver_at_step(&self, session: &str, run_id: &str) -> Result<bool, Killed> {
        if !self.world.defects.order_before_staging
            && self.world.staging_holds.lock().unwrap().contains(session)
        {
            return Ok(false);
        }
        let sess = self.sessions.lock().unwrap()[session].clone();
        let result_key = sess
            .messages
            .last()
            .filter(|m| m.body["role"] == "tool")
            .and_then(|m| m.body["call_key"].as_str())
            .map(str::to_owned);
        let mut delivered = false;
        for id in &sess.queue {
            let queued = &sess.ordered[id];
            if queued.state != "pending" || self.expire(session, id, queued)? {
                continue;
            }
            let mut boundary = order::Boundary::default().with_run_in_progress();
            if result_key.is_some() {
                boundary = boundary.with_tool_result();
            }
            if queued.system && self.world.turn_system {
                boundary = boundary.with_turn_system();
            }
            let cleared = self.world.defects.cleared_ride;
            if (queued.system || cleared == Some("free_text"))
                && (*self.world.turn_system_cleared.lock().unwrap()
                    || cleared == Some("unconfirmed"))
            {
                boundary = boundary.with_turn_system_cleared();
            }
            let Some(mode) = self.choose(
                &queued.modes,
                &boundary,
                queued.request[DELIVERY_FIELD].is_array(),
            ) else {
                continue;
            };
            let mut delivered_as = json!({ "mode": mode.as_str() });
            if matches!(mode, Mode::ToolResult | Mode::TurnSystemCleared) {
                delivered_as["call_key"] = json!(result_key);
            }
            self.commit(
                session,
                json!({ "kind": "order_delivered", "id": id, "run_id": run_id,
                        "attachment_parts": attachments::queued_parts(self, session, &queued.request),
                        "delivered_as": delivered_as }),
            )?;
            delivered = true;
        }
        Ok(delivered)
    }

    /// The boundary of an idle session: a queued send whose list names
    /// `idle_start` starts a run, one at a time.
    fn deliver_idle(&self, session: &str) -> Result<(), Killed> {
        loop {
            let Some(sess) = self.sessions.lock().unwrap().get(session).cloned() else {
                return Ok(());
            };
            if sess.runs.iter().any(|run| run.state == "active")
                || spend_declined::blocks_queue(&sess, session)
            {
                return Ok(());
            }
            if session_hold::is_on(&sess)
                && !(session.starts_with("cf-session-hold-waiting-send-")
                    && self.world.defects.session_hold == Some("start_under_hold"))
                && !wait_for_account::break_hold(&self.world, session)
            {
                return Ok(());
            }
            let mut started = None;
            for id in &sess.queue {
                let queued = &sess.ordered[id];
                if !wait_for_account::idle_candidate(&self.world, session, queued)
                    || wait_for_account::expire(self, session, id, queued)?
                {
                    continue;
                }
                let idle = order::Boundary::default().with_idle();
                let mut chosen = self.choose(
                    &queued.modes,
                    &idle,
                    queued.request[DELIVERY_FIELD].is_array(),
                );
                if chosen.is_none() && self.world.defects.order_starts_runs_without_idle_start {
                    chosen = Some(Mode::IdleStart);
                }
                if chosen == Some(Mode::IdleStart) {
                    match wait_for_account::idle_start_gate(self, session, queued) {
                        wait_for_account::Gate::Proceed => {
                            started = Some((
                                id.clone(),
                                queued.text.clone(),
                                queued.send_id.clone(),
                                queued.sender.clone(),
                            ));
                            break;
                        }
                        wait_for_account::Gate::Hold => return Ok(()),
                        wait_for_account::Gate::Skip => continue,
                        wait_for_account::Gate::Refuse { reason, error } => {
                            wait_for_account::commit_refused_start(
                                self, session, id, queued, reason, &error,
                            )?;
                            continue;
                        }
                    }
                }
            }
            let Some((id, text, cause, sender)) = started else {
                return Ok(());
            };
            let run_id = format!("run-{}", sess.runs.len() + 1);
            let queued = &sess.ordered[&id];
            let workdir = match follows_folder::choose(self, session, true, None) {
                follows_folder::Start::Ready(path) => path,
                follows_folder::Start::Waiting | follows_folder::Start::Held => return Ok(()),
                follows_folder::Start::Missing(path) => {
                    follows_folder::refuse_queued(self, session, &id, queued, &run_id, &path)?;
                    continue;
                }
            };
            self.commit(
                session,
                json!({ "kind": "order_end", "id": id, "state": "delivered", "run_id": run_id }),
            )?;
            // The run is keyed internally by the queue entry, but its cause
            // is the send's own `send_id`, as `run_started` names it.
            self.commit(
                session,
                json!({ "kind": "send", "send_id": format!("order:{id}"), "prompt": text,
                        "attribution": queued.attribution,
                        "attachment_parts": attachments::queued_parts(self, session, &queued.request),
                        "delivery": groups::QUEUE, "run_id": run_id, "admitted": false,
                        "cause": cause, "sender": sender,
                        "client_message_id": queued.request["client_message_id"],
                        "service_tier": self.queued_starting_tier(session, &sess, queued),
                        "delivered_as": { "mode": order::modes::IDLE_START } }),
            )?;
            if self.world.early_idle_turn_receipt {
                return Ok(());
            }
            follows_folder::record_run(&self.world, session, &run_id, workdir);
            if wait_for_account::pause_plain_run(self, session, &run_id, queued)? {
                return Ok(());
            }
            if self.world.pre_step_refusals.lock().unwrap().remove(session) {
                self.commit(session, json!({"kind": "terminal", "run_id": run_id, "state": "error", "reason": "provider_error", "error": session_hold::start_error()}))?;
            } else {
                self.drive(session, &run_id)?;
            }
            wait_for_account::after_idle_drive(self, session, &id)?;
        }
    }

    /// Record the scripted result of the held call with `arguments`, then
    /// continue its run.
    fn complete_held(&self, arguments: &Value) -> Result<(), Killed> {
        let found = self
            .sessions
            .lock()
            .unwrap()
            .iter()
            .find_map(|(name, sess)| {
                sess.calls
                    .iter()
                    .find(|(_, call)| &call.arguments == arguments && call.intent && !call.result)
                    .map(|(key, call)| (name.clone(), key.clone(), call.run_id.clone()))
            });
        let Some((session, key, run_id)) = found else {
            return Ok(());
        };
        let content = self.world.result_of(arguments);
        self.commit(
            &session,
            json!({ "kind": "result", "call_key": key, "content": content }),
        )?;
        self.drive(&session, &run_id)?;
        self.deliver_idle(&session)
    }

    fn handle(
        &self,
        stamp: &RouteStamp,
        session: &str,
        method: &str,
        params: Value,
    ) -> Result<Reply, RouteFailure> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(RouteFailure::new("the module is not running"));
        }
        if method == ops::SESSION_READ && params.get("tag").is_some() {
            return Ok(tag_read::read(self, stamp, session, &params));
        }
        if cortexkit_role_llm_runner::app_readers::SESSION_READS.contains(&method) {
            if let Some(sess) = self.sessions.lock().unwrap().get(session) {
                if let Some(readers) = &sess.readers {
                    let listed = readers.contains(&stamp.principal);
                    let admitted = stamp.principal == sess.owner
                        || (listed
                            && !self.world.defects.app_readers_reject_listed
                            && self.world.defects.app_readers_forgotten_read != Some(method))
                        || (!listed && self.world.defects.app_readers_admit_unlisted);
                    if !admitted {
                        return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
                    }
                } else if self.world.defects.closed_default_reads && stamp.principal != sess.owner {
                    return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
                }
            }
        }
        if matches!(method, ops::RUN_RESULT | ops::RUN_TOOL_CALLS) {
            if let Some(reply) = run_reads::refused(self, stamp, session, method, &params) {
                return Ok(reply);
            }
        }
        if matches!(
            method,
            ops::SESSION_SEND | ops::SESSION_REFRESH | ops::SESSION_ADOPT
        ) {
            if let Some(plan) = params.get("plan") {
                if self.world.defects.output_refs != Some("output_refs_unsupported_plan") {
                    if let Err(field) = cortexkit_role_llm_runner::output_refs::check_plan(
                        plan,
                        self.world.serves(groups::OUTPUT_REFS),
                    ) {
                        if self.world.defects.output_refs
                            == Some("output_refs_unsupported_plan_written")
                        {
                            self.commit(session,json!({"kind":"start","owner":stamp.principal,"lineage":"invalid-plan-written"})).map_err(|Killed|RouteFailure::new("killed before refusing"))?;
                        }
                        return Ok(invalid(field));
                    }
                }
            }
        }
        self.sweep(session)
            .map_err(|Killed| RouteFailure::new("the module was killed"))?;
        if matches!(
            method,
            ops::SESSION_READ
                | ops::SESSION_HEAD
                | ops::RUN_RESULT
                | ops::RUN_CANCEL
                | ops::SESSION_RETRACT
                | "run.status"
        ) {
            if let Some(reply) = self.expiry_reply(session) {
                if method != "run.status" || self.world.retention_defect != RetentionDefect::Status
                {
                    return Ok(reply);
                }
            }
        }
        let reply = match method {
            ops::SESSION_OUTPUT_REFS | ops::SESSION_OUTPUT_REF_READ
                if self.world.serves(groups::OUTPUT_REFS) =>
            {
                Ok(output_refs::handle(self, stamp, session, method, &params))
            }
            ops::SESSION_UPLOAD_BEGIN
            | ops::SESSION_UPLOAD_APPEND
            | ops::SESSION_UPLOAD_STATUS
            | ops::SESSION_UPLOAD_COMMIT
            | ops::SESSION_MEDIA_READ
                if self.world.serves(groups::ATTACHMENTS) =>
            {
                Ok(attachments::handle(self, stamp, session, method, params))
            }
            "session.list" | "session.export" => Ok(self.listing(session)),
            "run.status" if self.world.advertise_status => Ok(self.run_status(session, params)),
            ops::RUN_TOOL_CALLS if self.world.serves(groups::RUN_TOOL_CALLS) => {
                Ok(self.tool_calls(session, &params))
            }
            ops::SESSION_SEND_STATUS | ops::SEND_STATUS
                if self.world.serves(groups::SEND_STATUS) =>
            {
                if method == ops::SESSION_SEND_STATUS
                    && self.world.defects.canonical_send_status_missing
                {
                    return Ok(refuse("unknown_method", None));
                }
                Ok(self.send_status(stamp, session, &params))
            }
            ops::SESSION_CALL_INPUT_RECEIPT if self.world.serves(groups::CALL_INPUT_RECEIPT) => {
                Ok(self.call_input_receipt(stamp, session, params))
            }
            ops::SESSION_READ | ops::SESSION_HEAD => {
                *self
                    .world
                    .transcript_calls
                    .lock()
                    .unwrap()
                    .entry(session.into())
                    .or_default() += 1;
                if !self.world.serves(groups::TRANSCRIPT_READS) {
                    // A runner that does not declare transcript_reads does
                    // not serve its ops.
                    Ok(refuse("unknown_method", Some(json!({ "method": method }))))
                } else if method == ops::SESSION_READ {
                    Ok(sealed_first::read(self, session, &params))
                } else {
                    Ok(sealed_first::head(
                        self,
                        session,
                        self.head(stamp, session, &params),
                    ))
                }
            }
            ops::SESSION_OUTLINE if self.world.serves(groups::SESSION_OUTLINE) => {
                Ok(session_outline::outline(self, session, params))
            }
            ops::SESSION_HISTORY
                if self.world.serves(groups::HOST_HISTORY)
                    || self.world.serves(groups::HISTORY_DISPLAY) =>
            {
                Ok(sealed_first::history(self, session, &params))
            }
            ops::SESSION_PLAN_VIEW if self.world.serves(groups::PLAN_VIEW) => {
                Ok(plan_view::read(self, session, &params))
            }
            ops::ROLE_DESCRIBE => Ok(self.describe(&params)),
            ops::HARNESS_MOVE_FREEZE if self.world.serves(groups::SEALED_HISTORY) => {
                Ok(sealed_formats::freeze(self, stamp, session, params))
            }
            ops::HARNESS_MOVE_ABORT if self.world.serves(groups::SEALED_HISTORY) => {
                Ok(sealed_formats::abort(self, session))
            }
            ops::SESSION_BASELINE => Ok(self.baseline(stamp, session, &params)),
            ops::SESSION_USER_COMMAND | ops::SESSION_USER_COMMAND_STATUS => {
                self.user_command(stamp, session, method, params)
            }
            ops::SESSION_SEND => self.send(stamp, session, params),
            ops::SESSION_PROMOTE => promote::handle(self, stamp, session, &params),
            ops::HARNESS_HOST_START if self.world.defects.host_start.is_some() => {
                host_start::handle(self, stamp, session, params)
            }
            ops::SESSION_REFRESH | ops::SESSION_REFRESH_POLICY | ops::SESSION_FLUSH_PREFIX
                if self.world.serves(groups::SESSION_CHANGE) =>
            {
                self.session_change(stamp, session, method, params)
            }
            ops::SESSION_ADOPT => {
                self.world.adopt_calls.fetch_add(1, Ordering::SeqCst);
                if self.world.serves(groups::ADOPT) {
                    self.adopt(stamp, session, params)
                } else {
                    // A runner that does not declare adopt does not serve
                    // its op.
                    Ok(refuse("unknown_method", Some(json!({ "method": method }))))
                }
            }
            ops::SESSION_RETRACT if self.world.serves(groups::RETRACT) => {
                self.retract(stamp, session, params)
            }
            ops::SESSION_STOP_ALL if self.world.serves(groups::STOP_ALL) => {
                stop_all::handle(self, stamp, session, &params)
            }
            ops::SESSION_HOLD if self.world.serves(groups::SESSION_HOLD) => {
                session_hold::handle(self, stamp, session, &params)
            }
            ops::RUN_CANCEL if self.world.serves(groups::RUN_CANCEL) => {
                self.cancel(stamp, session, params)
            }
            ops::RUN_RESULT => {
                self.world.run_result_calls.fetch_add(1, Ordering::SeqCst);
                if self.world.serves(groups::RUN_OPS) {
                    Ok(self.run_result(session, params))
                } else {
                    // A runner that does not declare run_ops does not
                    // serve its ops.
                    Ok(refuse("unknown_method", Some(json!({ "method": method }))))
                }
            }
            other => Ok(refuse("unknown_method", Some(json!({ "method": other })))),
        };
        reply.map_err(|Killed| RouteFailure::new("the module was killed"))
    }

    fn cancel(&self, stamp: &RouteStamp, session: &str, params: Value) -> Result<Reply, Killed> {
        let request: cortexkit_role_llm_runner::run::RunCancelRequest =
            match serde_json::from_value(params) {
                Ok(request) => request,
                Err(_) => return Ok(invalid("run_id")),
            };
        let sess = self.sessions.lock().unwrap().get(session).cloned();
        let Some(sess) = sess else {
            return Ok(respond("not_active"));
        };
        let at = request.at();
        let sender = sess
            .senders
            .iter()
            .find(|sender| sender.module == sender_module(&stamp.principal));
        let sender_allowed = self.world.serves(groups::RUN_CANCEL_BY_INTERRUPT)
            && ((sender.is_some_and(|sender| sender.interrupt)
                || (sender.is_some() && self.world.defects.cancel_sender_without_interrupt))
                && (at == "now" || self.world.defects.cancel_sender_non_now)
                || (self.world.defects.cancel_sender_other_session
                    && sender.is_none()
                    && stamp.principal == SENDER_MODULE));
        if stamp.principal != sess.owner && !sender_allowed {
            return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
        }
        if self.world.cancel_step_boundary
            && !matches!(at, "now" | "step_boundary")
            && !self.world.defects.cancel_accepts_unlisted_at
        {
            return Ok(invalid("at"));
        }
        if sess.run(&request.run_id).is_none_or(|run| {
            cortexkit_role_llm_runner::run::RunState::parse(&run.state).is_terminal()
        }) {
            return Ok(respond("not_active"));
        }
        if self.world.defects.cancel_ignores_escalation
            && at == "now"
            && sess
                .run(&request.run_id)
                .is_some_and(|run| run.cancel_at == "step_boundary")
        {
            return Ok(respond("ack"));
        }
        use cortexkit_role_llm_runner::run::cancel_reason::PERSON_STOPPED;
        let behavior = self.world.defects.cancel_withdraw;
        let reason = match request.reason.as_deref() {
            Some(PERSON_STOPPED)
                if !self.world.defects.cancel_predates_person_stopped
                    && behavior != Some(CancelWithdrawBehavior::DropReason) =>
            {
                Some(PERSON_STOPPED)
            }
            Some(reason)
                if reason != PERSON_STOPPED
                    && behavior == Some(CancelWithdrawBehavior::UnknownAsPersonStopped) =>
            {
                Some(PERSON_STOPPED)
            }
            None if behavior == Some(CancelWithdrawBehavior::InventReason) => {
                Some("invented_reason")
            }
            _ => None,
        };
        let took_back_calls =
            at == "now" && self.withdraw_cancelled_calls(session, &sess, &request.run_id, reason);
        self.commit(
            session,
            json!({"kind":"cancel", "run_id":request.run_id, "cancel_at":at}),
        )?;
        let held_model = self.world.held_models.lock().unwrap().contains_key(session);
        if took_back_calls || (held_model && at != "step_boundary") {
            let mut terminal =
                json!({"kind":"terminal", "run_id":request.run_id, "state":"cancelled"});
            if self.world.serves(groups::STEP_EVENTS) || self.world.serves(groups::RUN_USAGE) {
                if let Some(usage) = stopped_usage::estimate(self, session) {
                    terminal["stopped_usage"] = usage;
                }
            }
            self.commit(session, terminal)?;
        }
        self.drive(session, &request.run_id)?;
        Ok(respond("ack"))
    }

    /// `session.adopt`, checked in the order the contract pins: the caller,
    /// then the `send_id`, then the effective and latest accepted plan
    /// identities. It records the owner and reply without writing a message
    /// or starting a run.
    fn adopt(&self, stamp: &RouteStamp, session: &str, params: Value) -> Result<Reply, Killed> {
        if let Some(reply) = self.refuse_fork(session) {
            return Ok(reply);
        }
        let mut members = vec!["send_id", PLAN_FIELD];
        if self.world.serves(groups::SESSION_RETENTION) {
            members.push("retention_policy");
        }
        if let Some(field) = unknown_field(&params, &members) {
            return Ok(invalid(&field));
        }
        let backup = params["retention_policy"]["backup"].as_bool();
        let request: AdoptRequest = match serde_json::from_value(params) {
            Ok(request) => request,
            Err(error) if error.to_string().contains(PLAN_FIELD) => return Ok(invalid(PLAN_FIELD)),
            Err(_) => return Ok(invalid("send_id")),
        };
        let sess = self.sessions.lock().unwrap().get(session).cloned();
        let plain_scope = stamp
            .scope
            .as_ref()
            .filter(|scope| scope.scope_ref != "flow-scope" && scope.scope_ref != "run-scope");
        let opens =
            self.world.serves(groups::ADOPT_OPEN) && sess.is_none() && plain_scope.is_some();
        let import_fault = self.world.adopt_import_fault();
        let unplanned_import = self.world.serves(groups::ADOPT_IMPORT)
            && sess
                .as_ref()
                .is_some_and(|sess| sess.imported && sess.plan_digest.is_none());
        let imports = unplanned_import
            && (plain_scope.is_some_and(|scope| scope.owner == stamp.principal)
                || import_fault == Some("non_owner"));
        if opens
            && plain_scope.unwrap().owner != stamp.principal
            && self.world.defects.adopt_open != Some("non_owner")
        {
            return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
        }
        if unplanned_import && plain_scope.is_some_and(|scope| scope.owner != stamp.principal) {
            return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
        }
        if let Some(sess) = &sess {
            if !sess.owner.is_empty()
                && sess.owner != stamp.principal
                && !self.world.defects.adopt_takes_over_owner
                && !(imports && import_fault == Some("non_owner"))
            {
                return Ok(refuse(
                    errors::SCOPE_OWNER_MISMATCH,
                    Some(json!({ "accepted": sess.owner })),
                ));
            }
            if let Some((earlier, reply)) = sess.adopts.get(&request.send_id) {
                let earlier: AdoptRequest =
                    serde_json::from_value(earlier.clone()).expect("stored adopt requests decode");
                return Ok(match request.reused_field(&earlier) {
                    Some(_)
                        if self.world.defects.adopt_open == Some("reuse_plan")
                            || import_fault == Some("replay_different_plan") =>
                    {
                        Reply::Response(reply.clone())
                    }
                    Some(field) => refuse(errors::SEND_ID_REUSE, Some(json!({ "field": field }))),
                    None => Reply::Response(reply.clone()),
                });
            }
        }
        let sent = plan_digest(&request.plan);
        let applied = sess.as_ref().and_then(|sess| sess.plan_digest.as_deref());
        let pending = sess.as_ref().and_then(|sess| sess.change.pending_digest());
        let matches_pending = pending == Some(sent.as_str());
        let fault = self.world.defects.adopt_pending;
        let drift = if (matches_pending && fault == Some(AdoptPendingFault::RefuseAccepted))
            || (!matches_pending && fault == Some(AdoptPendingFault::DriftAgainstEffective))
        {
            check_drift(applied, &sent)
        } else {
            check_send_drift(applied, pending, &sent)
        };
        if let Err(detail) = drift {
            if !opens && !imports && self.world.defects.adopt_open != Some("reapply") {
                return Ok(refuse(
                    errors::PLAN_DRIFT,
                    Some(serde_json::to_value(detail).unwrap()),
                ));
            }
        }
        if opens {
            let ignore = self.world.defects.adopt_open == Some("ignore_plan");
            self.commit(session, json!({
                "kind": "start", "owner": stamp.principal,
                "lineage": format!("lin-{session}"), "opened_by_adopt": true,
                "plan_digest": if ignore { None } else { Some(&sent) },
                "tools": if ignore { json!([]) } else { request.plan.get("tools").cloned().unwrap_or(json!([])) },
                "senders": request.plan.get("senders"), "readers": request.plan.get("readers"),
            }))?;
        }
        // This runner chose an imported chat's storage when it imported it.
        if imports && backup.is_some_and(|backup| !backup) {
            return Ok(refuse(
                errors::BACKUP_UNSUPPORTED,
                Some(json!({ "reason": "backup_fixed_at_creation" })),
            ));
        }
        if imports {
            if let Err(field) = order::plan_senders(&request.plan) {
                return Ok(invalid(field));
            }
            let missing_tool = request
                .plan
                .get("tools")
                .and_then(Value::as_array)
                .and_then(|tools| {
                    tools
                        .iter()
                        .find(|tool| tool.as_str() != Some(SCRIPTED_TOOL))
                });
            if let Some(tool) = missing_tool {
                if import_fault == Some("write_on_refusal") {
                    self.commit(session, json!({"kind":"unattributed", "marker":"refused"}))?;
                }
                return Ok(refuse(
                    errors::PLAN_STALE,
                    Some(json!({"differences":[{"kind":"tool", "name":tool}]})),
                ));
            }
        }
        let reply_digest =
            if matches_pending && fault == Some(AdoptPendingFault::ReplyWithEffective) {
                applied.expect("a waiting change has an effective plan")
            } else {
                &sent
            };
        let mut reply = AdoptReply::new(reply_digest);
        if import_fault != Some("forget_ordinal") {
            if let Some(last) = sess.as_ref().and_then(|sess| sess.messages.last()) {
                reply = reply.with_last_ordinal(last.ordinal);
            }
        }
        let reply = serde_json::to_value(reply).unwrap();
        self.commit(
            session,
            json!({ "kind": "adopt", "owner": stamp.principal, "send_id": request.send_id,
                    "request": request, "reply": reply,
                    "import_plan": imports.then_some(&request.plan),
                    "selection": if imports { request.plan.get("model") } else { None },
                    "reapplied_plan": (self.world.defects.adopt_open == Some("reapply")).then_some(&sent) }),
        )?;
        if matches_pending {
            match fault {
                Some(AdoptPendingFault::ApplyOnAdopt) => self.apply_change(session, "append")?,
                Some(AdoptPendingFault::DropOnAdopt) => {
                    self.commit(session, json!({"kind": "change_dropped"}))?;
                }
                _ => {}
            }
        }
        if self.world.defects.adopt_writes_message
            || (opens && self.world.defects.adopt_open == Some("write_message"))
        {
            self.commit(
                session,
                json!({ "kind": "unattributed", "marker": "adopted" }),
            )?;
        }
        Ok(Reply::Response(reply))
    }

    fn import_chat(
        &self,
        stamp: &RouteStamp,
        session: &str,
        messages: &[Value],
    ) -> Result<(), Killed> {
        self.commit(
            session,
            json!({
                "kind": "import", "owner": stamp.principal,
                "lineage": format!("lin-{session}"), "messages": messages,
            }),
        )
    }

    /// Start `session` as a person's app would: the plan applied, no owner
    /// recorded, and, with `prompt`, the person's first turn run as far as
    /// the scripted model and tools let it.
    fn host_start(
        &self,
        session: &str,
        plan: &Map<String, Value>,
        prompt: Option<&str>,
    ) -> Result<(), Killed> {
        let tools = plan.get("tools").cloned().unwrap_or(json!([]));
        self.commit(
            session,
            json!({ "kind": "start", "owner": "", "lineage": format!("lin-{session}"),
                    "tools": tools, "plan_digest": plan_digest(plan) }),
        )?;
        let Some(prompt) = prompt else {
            return Ok(());
        };
        let run_id = "run-1";
        self.commit(
            session,
            json!({ "kind": "send", "send_id": format!("host-{session}"), "prompt": prompt,
                    "delivery": groups::QUEUE, "run_id": run_id, "admitted": false,
                    "no_run": self.world.defects.host_turns_without_run }),
        )?;
        self.drive(session, run_id)
    }

    fn describe(&self, params: &Value) -> Reply {
        let mut capabilities = self.world.groups.clone();
        if let Some(group) = self.world.defects.claim_unserved_group {
            capabilities.push(group.to_owned());
        }
        let mut served: Vec<String> = vec![ops::ROLE_DESCRIBE.into(), ops::SESSION_BASELINE.into()];
        if self.world.serves(groups::RETENTION) {
            served.extend(["session.list".into(), "session.export".into()]);
        }
        if self.world.advertise_status {
            served.push("run.status".into());
        }
        for group in &capabilities {
            for op in groups::group_ops(group).unwrap_or_default() {
                if !served.iter().any(|s| s == op) {
                    served.push((*op).to_owned());
                }
            }
        }
        if self.world.defects.call_input_receipt == Some("omit_op") {
            served.retain(|op| op != ops::SESSION_CALL_INPUT_RECEIPT);
        }
        let mut describe =
            RoleDescribe::new(vec![Major::new(PROVIDES, served, "alpha")], "fake-runner-1")
                .with_capabilities(capabilities)
                .with_session_capabilities_from(groups::source::ADMISSION)
                .with_max_bytes(DEFAULT_MAX_BYTES, MAXIMUM_MAX_BYTES);
        if self.world.steer_receipt_confirm {
            describe = describe.with_steer_receipt("confirm");
        }
        describe.delivery_order_modes = self.world.delivery_order_modes.clone();
        if self.world.defects.host_start.is_some() {
            describe = describe.with_extensions(vec![ops::HARNESS_HOST_START.into()]);
        }
        if self.world.serves(groups::RETENTION) {
            describe = describe.with_retention(RETENTION_MAX, self.world.retention_delete_ms);
        }
        if self.world.serves(groups::SESSION_RETENTION) {
            describe = describe.with_session_retention(
                cortexkit_role_llm_runner::describe::SessionRetention::new(3650, 10, false),
            );
        }
        if self.world.serves(groups::RUN_CANCEL) && self.world.cancel_step_boundary {
            describe = describe.with_run_cancel(vec!["now".into(), "step_boundary".into()]);
        }
        if self.world.serves(groups::STEP_EVENTS) {
            describe = describe.with_step_events(self.world.step_event_policy.clone());
        }
        if self.world.serves(groups::ROUTED_ACCOUNTS) {
            describe = describe.with_routed_accounts(self.world.routed_methods.clone());
        }
        if self.world.serves(groups::FORK_ANSWER) {
            describe = describe.with_fork_idle_s(2);
        }
        if self.world.serves(groups::SEALED_HISTORY) {
            describe = sealed_formats::describe(self, describe);
        }
        if self.world.serves(groups::SERVICE_TIER) {
            describe = describe.with_service_tiers(service_tier::support());
        }
        if self.world.serves(groups::SESSION_CLASS) {
            describe = describe.with_session_class(
                cortexkit_role_llm_runner::describe::SessionClass::new(vec![]),
            );
        }
        describe.harnesses.insert(
            "host".into(),
            cortexkit_role_llm_runner::describe::HarnessDescribe::new(vec![
                "files".into(),
                "shell".into(),
            ])
            .unwrap(),
        );
        let mut describe = serde_json::to_value(describe).unwrap();
        let fault = self.world.defects.serves_describe;
        if self.world.serves(groups::SERVES)
            && (fault == Some("unrequested") || *params == ops::role_describe_serves_params())
        {
            let provider = if fault == Some("unstable")
                && self.world.serves_reads.fetch_add(1, Ordering::Relaxed) % 2 == 1
            {
                "alternate"
            } else {
                "example"
            };
            let login = if fault == Some("invalid") {
                "oauth"
            } else {
                "none"
            };
            describe["serves"] = json!({"generation": "one", "harnesses": {
                "host": [{"provider": provider, "models": ["example/model"], "login": login}]
            }});
            let sent = self.world.serves_reads.load(Ordering::Relaxed);
            match fault {
                Some("absent") => describe["serves"]["absent"] = json!({}),
                Some("absent_beside_a_list") => {
                    describe["serves"]["absent"] = json!({"host": "not_installed"});
                }
                Some("absent_once") => {
                    self.world.serves_reads.fetch_add(1, Ordering::Relaxed);
                    describe["serves"]["generation"] = json!(format!("read-{sent}"));
                    if sent % 2 == 1 {
                        describe["serves"]["absent"] = json!({});
                    }
                }
                Some("absent_same_generation") => {
                    self.world.serves_reads.fetch_add(1, Ordering::Relaxed);
                    if sent % 2 == 1 {
                        describe["serves"]["absent"] = json!({});
                    }
                }
                _ => {}
            }
        }
        if self.world.defects.system_text_host_facts_malformed {
            describe["harnesses"]["host"]["host_facts"] = json!(["shell", "files"]);
        }
        respond(describe)
    }

    fn call_input_receipt(&self, stamp: &RouteStamp, session: &str, params: Value) -> Reply {
        use cortexkit_role_llm_runner::call_input_receipt::CallInputReceiptRequest;

        let fault = self.world.defects.call_input_receipt;
        if fault != Some("accept_malformed")
            && serde_json::from_value::<CallInputReceiptRequest>(params).is_err()
        {
            return invalid("params");
        }
        if fault != Some("allow_non_owner")
            && self
                .sessions
                .lock()
                .unwrap()
                .get(session)
                .is_some_and(|head| head.owner != stamp.principal)
        {
            return refuse(errors::SCOPE_OWNER_MISMATCH, None);
        }
        // The fake does not capture model-input evidence. Every lookup is unknown.
        match fault {
            Some("guess_seen") => respond(json!({"state": "seen"})),
            Some("unrecognized_state") => respond(json!({"state": "future"})),
            _ => respond(json!({"state": "unknown"})),
        }
    }

    fn baseline(&self, stamp: &RouteStamp, session: &str, params: &Value) -> Reply {
        if let Some(field) = unknown_field(params, &[]) {
            return invalid(&field);
        }
        let owner = self
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .map(|sess| sess.owner.clone());
        match owner {
            None => respond(BaselineReply::not_yet()),
            Some(owner) if owner != stamp.principal => refuse(
                errors::SCOPE_OWNER_MISMATCH,
                Some(json!({ "accepted": owner })),
            ),
            Some(_)
                if self
                    .sessions
                    .lock()
                    .unwrap()
                    .get(session)
                    .is_some_and(|sess| sess.imported && sess.plan_digest.is_none()) =>
            {
                respond(BaselineReply::not_yet())
            }
            Some(_)
                if self.world.defects.adopt_open == Some("ignore_plan")
                    && self.sessions.lock().unwrap()[session].opened_by_adopt =>
            {
                respond(BaselineReply::ready(Baseline::plan_less(vec![])))
            }
            Some(_) => respond(BaselineReply::ready(
                self.change_baseline(session, self.command_baseline(session)),
            )),
        }
    }

    fn send_reply(&self, session: &str, send: &SendRec) -> Reply {
        if let Some(reason) = &send.not_delivered_reason {
            let mut reply = SendReply::new(send_states::NOT_DELIVERED)
                .with_run_id(&send.run_id)
                .with_reason(reason);
            spend_declined::receipt_detail(self, session, send, &mut reply);
            return respond(reply);
        }
        let sessions = self.sessions.lock().unwrap();
        let run = sessions[session]
            .run(&send.run_id)
            .expect("a send's run exists");
        if send.row_id.is_empty()
            && matches!(
                run.reason.as_deref(),
                Some("spend_check" | "spending_unsettled" | "spend_limit")
            )
        {
            let reply = SendReply::new(send_states::PENDING)
                .with_submission_id(&run.run_id)
                .with_run_id(&run.run_id);
            return respond(if spend_check_wait::never_shown(&self.world, session) {
                reply
            } else {
                match &run.awaits {
                    Some(awaits) => reply.with_send_awaits(awaits.clone()),
                    None => reply,
                }
            });
        }
        // The defect answers a run that has ended as still active, on the
        // second retry only, so the first and second retries differ.
        let state_moved = self.world.defects.retry_state_moves_after_end
            && send.delivery == groups::QUEUE
            && send.resend_count == 2;
        let mut reply = if run.state == "active" || state_moved {
            SendReply::new("active").with_run_id(&run.run_id)
        } else {
            SendReply::new("finished")
                .with_run_id(&run.run_id)
                .with_reason(&run.state)
        };
        let defects = &self.world.defects;
        if send.delivery == groups::STEER && send.steered_into_running {
            if !self.world.serves(groups::RUN_OPS) {
                reply.run_id = None;
            }
            if defects.steer_reply_state_step {
                reply.state = delivered_as::STEP.to_owned();
            }
        }
        if send.admitted {
            // At admission nothing is accepted or applied yet: the baseline
            // adds only the rungs a session_change runner states.
            let mut admitted = baseline();
            if self.world.serves(groups::SESSION_CHANGE) {
                admitted = admitted.with_rungs(session_change::fake_rungs(defects));
            }
            reply = reply.with_baseline(admitted);
        }
        if defects.retry_new_submission_id {
            reply = reply.with_submission_id(format!("sub-{}-{}", run.run_id, send.resend_count));
        }
        if send.delivery == groups::QUEUE {
            if spending_unsettled::keeps_receipt(&self.world, session) {
                reply =
                    reply.with_delivered(Delivered::new(delivered_as::TURN).with_ref(&run.run_id));
            } else if session.starts_with(IMMEDIATE_SEND_SESSION) {
                // The send started its run right away, so it carries that
                // run as its turn receipt from the first reply on.
                match defects.send_turn_receipt {
                    Some(SendTurnReceipt::ImmediateOmitted) => {}
                    Some(SendTurnReceipt::ImmediateWrongRun) => {
                        reply = reply.with_delivered(
                            Delivered::new(delivered_as::TURN).with_ref("another-run"),
                        );
                    }
                    _ => {
                        reply = reply.with_delivered(
                            Delivered::new(delivered_as::TURN).with_ref(&run.run_id),
                        );
                    }
                }
            } else if matches!(
                session.rsplit_once('-'),
                Some(("cf-retry" | "cf-retry-settled", _))
            ) {
                // Only the retry reply cases compare these synthetic transitions.
                // An immediate send must keep its own receipt even if it uses queue mode.
                let receipts = if defects.retry_delivered_step_then_pending {
                    Some((delivered_as::STEP, delivered_as::PENDING))
                } else if defects.retry_delivered_unknown_then_step {
                    Some((delivered_as::UNKNOWN, delivered_as::STEP))
                } else if self.world.queue_receipt_pending_then_unknown {
                    Some((delivered_as::PENDING, delivered_as::UNKNOWN))
                } else {
                    None
                };
                if let Some((sent, retried)) = receipts {
                    let r#as = if send.resend_count == 0 {
                        sent
                    } else {
                        retried
                    };
                    reply = reply.with_delivered(Delivered::new(r#as));
                }
            }
        }
        if send.delivery == groups::INTERRUPT && session.starts_with(IMMEDIATE_INTERRUPT_SESSION) {
            // An interrupt always starts its own run: a turn receipt.
            let receipt = if defects.send_turn_receipt == Some(SendTurnReceipt::InterruptStep) {
                Delivered::new(delivered_as::STEP).with_ref(&send.row_id)
            } else {
                Delivered::new(delivered_as::TURN).with_ref(&run.run_id)
            };
            reply = reply.with_delivered(receipt);
        }
        // The tags cases' own steers into held turns (on sessions rendering
        // tags) stay out of the held-steer receipt fixtures below, which
        // count and break only the guaranteed-steer case's steers. They are
        // answered without a receipt, which a guaranteed runner may do.
        if send.delivery == groups::STEER {
            let held_turn = send.steered_into_running
                && run.state == "active"
                && sessions[session]
                    .calls
                    .values()
                    .any(|call| call.run_id == run.run_id && call.intent && !call.result);
            let held_pending = held_turn
                && ((defects.held_steer_pending && send.resend_count == 0)
                    || (defects.held_steer_retry_pending && send.resend_count > 0));
            let held_unstable =
                held_turn && defects.held_steer_retry_unstable && send.resend_count > 0;
            let after_release = send.steered_into_running && run.state != "active";
            let final_absent = after_release && defects.held_steer_final_absent;
            let final_unstable = after_release && defects.held_steer_after_release_unstable;
            if held_pending || held_unstable || final_absent || final_unstable {
                self.world
                    .held_steer_break_answers
                    .fetch_add(1, Ordering::SeqCst);
            }
            if held_pending || self.world.defects.guaranteed_steer_pending {
                reply = reply.with_delivered(Delivered::new(delivered_as::PENDING));
            } else if final_absent {
                // Deliberately leave the settled re-send without a receipt.
            } else if held_unstable || final_unstable {
                reply = reply.with_delivered(
                    Delivered::new(delivered_as::STEP)
                        .with_ref(format!("{}-unstable", send.row_id)),
                );
            } else if held_turn {
                // A real guaranteed runner cannot yet know which step or turn
                // will render the steer. The unstable-receipt fixtures seed
                // a receipt early so the check must compare its reference.
                if defects.held_steer_retry_unstable || defects.held_steer_after_release_unstable {
                    reply = reply
                        .with_delivered(Delivered::new(delivered_as::STEP).with_ref(&send.row_id));
                } else if let Some(receipt) = &self.world.early_held_steer_receipt {
                    reply = reply.with_delivered(receipt.clone());
                } else if !self.world.serves(groups::RUN_OPS) {
                    reply = reply
                        .with_delivered(Delivered::new(delivered_as::STEP).with_ref(&send.row_id));
                }
            } else if let Some(receipt) = self
                .world
                .early_held_steer_receipt
                .as_ref()
                .filter(|_| send.steered_into_running)
            {
                reply = reply.with_delivered(receipt.clone());
            } else if !send.steered_into_running
                && send.resend_count > 1
                && self.world.defects.resend_steer_unstable
            {
                reply = reply.with_delivered(
                    Delivered::new(delivered_as::TURN).with_ref(format!("{}-unstable", run.run_id)),
                );
            } else if !self.world.omit_first_steer_receipt || send.resend_count > 0 {
                let receipt = if send.steered_into_running {
                    Delivered::new(delivered_as::STEP).with_ref(&send.row_id)
                } else {
                    Delivered::new(delivered_as::TURN).with_ref(&run.run_id)
                };
                reply = reply.with_delivered(receipt);
            }
            if send.steered_into_running {
                self.world
                    .held_steer_receipts
                    .lock()
                    .unwrap()
                    .push(reply.delivered.clone());
            }
        }
        if self.world.first_answer_pending && send.resend_count == 0 {
            reply = SendReply::new(send_states::PENDING)
                .with_run_id(&run.run_id)
                .with_submission_id(format!("sub-{}", run.run_id));
        }
        let mut reply = respond(reply);
        if send.steered_into_running {
            step_refs::apply(
                defects.step_ref,
                &sessions[session],
                &send.run_id,
                send.resend_count > 0,
                &mut reply,
            );
        }
        reply
    }

    /// A fork of a managed session is never enrolled: its sends and its
    /// adoption are refused `fork_unsupported`, naming the parent.
    fn refuse_fork(&self, _session: &str) -> Option<Reply> {
        None
    }

    fn session_structured_output_jcs(
        &self,
        session: &str,
        request: &SendRequest,
    ) -> Result<Option<Vec<u8>>, Reply> {
        if !self.world.serves(groups::STRUCTURED_OUTPUT_PER_SESSION) {
            return Ok(None);
        }
        let structured_output = request
            .structured_output()
            .map_err(|field| invalid(&field))?;
        let jcs = serde_jcs::to_vec(&structured_output).expect("valid structured-output member");
        if self
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .filter(|s| s.expired_at.is_none())
            .and_then(|s| s.session_structured_output_jcs.as_ref())
            .is_some_and(|first| first != &jcs)
            && !(structured_output.is_none()
                && self
                    .world
                    .defects
                    .structured_output_session_omission_accepted)
        {
            return Err(invalid("structured_output"));
        }
        Ok(Some(jcs))
    }

    fn send(&self, stamp: &RouteStamp, session: &str, params: Value) -> Result<Reply, Killed> {
        if params.get("title").is_some() {
            return Ok(invalid("title"));
        }
        if params.get("retention_policy").is_some()
            && (params.get("retention").is_some() || !self.world.serves(groups::SESSION_RETENTION))
        {
            return Ok(invalid("retention_policy"));
        }
        let notice = params.get("notice") == Some(&Value::Bool(true));
        if let Some(reply) = not_delivered::intercept(self, stamp, session, &params)? {
            return Ok(reply);
        }
        if let Some(reply) = plan_view::admit(self, &params) {
            return Ok(reply);
        }
        if let Some(plan) = params.get("plan").and_then(Value::as_object) {
            if let Some(reply) = reply_method::admit(self, plan) {
                return Ok(reply);
            }
        }
        // This fixture freezes tools at creation, including tools nested in a plan.
        if self.world.defects.attachments == "media_only_send_frozen_tools"
            && self.sessions.lock().unwrap().contains_key(session)
            && (params.get("tools").is_some()
                || params
                    .get("plan")
                    .and_then(|plan| plan.get("tools"))
                    .is_some())
        {
            return Ok(invalid("tools"));
        }
        if let Some(reply) = call_yield::intercept(self, session, &params) {
            return Ok(reply);
        }
        if let Some(reply) = wait_for_account::check_raw(&self.world, session, &params) {
            return Ok(reply);
        }
        if params.get("send_id").is_none() {
            return self.unkeyed_send(stamp, session, params);
        }
        if let Some(reply) = cache_policy::admit(self, session, &params) {
            return Ok(reply);
        }
        keep_warm::admit(self, session, &params);
        if let Some(reply) = history_intake::intercept_send(self, stamp, session, &params) {
            return Ok(reply);
        }
        if !self.world.defects.compaction_preset_missing_accepted {
            if let Some(plan) = params.get("plan").and_then(Value::as_object) {
                if let Err(field) = cortexkit_role_llm_runner::compaction::check_plan(plan) {
                    return Ok(invalid(field));
                }
            }
        }
        let selection = if let Some(plan) = params.get("plan").and_then(Value::as_object) {
            match self.selection(plan) {
                Ok(model) => model,
                Err(reply) => return Ok(reply),
            }
        } else {
            None
        };
        let service_tier = match self.tier_send(session, &params) {
            Ok(tier) => tier,
            Err(reply) => return Ok(reply),
        };
        if let Some(reply) = self.admit_system_text_default(session, &params) {
            return Ok(reply);
        }
        if let Some(reply) = self.refuse_fork(session) {
            return Ok(reply);
        }
        if let Some(reply) = self.command_collision(session) {
            return Ok(reply);
        }
        if params
            .get("retention")
            .is_some_and(|value| !value.is_null() && value.as_u64().is_none())
        {
            return Ok(invalid("retention"));
        }
        if let Some(delivery) = params.get(DELIVERY_FIELD) {
            // A list is decoded below, and refused there on a runner without
            // the group; any other value must be a known mode.
            if !delivery.is_array()
                && !matches!(delivery.as_str(), Some("queue" | "steer" | "interrupt"))
            {
                return Ok(invalid(DELIVERY_FIELD));
            }
        }
        let listed = params.get(DELIVERY_FIELD).is_some_and(Value::is_array);
        let class_fault = self.world.defects.session_class.and_then(|(case, fault)| {
            (*self.world.current_case.lock().unwrap() == Some(case)).then_some(fault)
        });
        if class_fault == Some("accept_malformed") && params.get("session_class").is_some() {
            return Ok(respond(json!({"state":"accepted"})));
        }
        let spend_fault = on_spend_limit::fault(&self.world, session);
        let mut params = params;
        if spend_fault == Some("accept_invalid") {
            if let Some(object) = params.as_object_mut() {
                object.remove(ON_SPEND_LIMIT_FIELD);
            }
        }
        if wait_for_account::fault(&self.world, session) == Some("accept_invalid_member") {
            if let Some(object) = params.as_object_mut() {
                object.remove(cortexkit_role_llm_runner::wait_for_account::WAIT_FOR_ACCOUNT_FIELD);
            }
        }
        let mut request: SendRequest = match serde_json::from_value(params) {
            Ok(request) => request,
            Err(error)
                if spend_fault != Some("wrong_field")
                    && error.to_string().contains(ON_SPEND_LIMIT_FIELD) =>
            {
                return Ok(invalid(ON_SPEND_LIMIT_FIELD));
            }
            Err(error) if error.to_string().contains("session_class") => {
                return Ok(invalid("session_class"));
            }
            Err(error) if error.to_string().contains("account_route") => {
                return Ok(invalid("account_route"));
            }
            Err(_) if listed => return Ok(invalid(DELIVERY_FIELD)),
            Err(_) => return Ok(invalid("prompt")),
        };
        if let Some(plan) = &request.plan {
            if let Err(field) = check_sender_modules(plan) {
                return Ok(invalid(&field));
            }
        }
        if request.account_route.is_some() && !self.world.serves(groups::ACCOUNT_ROUTE) {
            return Ok(invalid("account_route"));
        }
        if self.world.defects.succession != Some("undeclared_accepted") {
            if let Err(field) = request.check_sender_succession(&self.world.groups) {
                return Ok(invalid(&field));
            }
        }
        if self.world.defects.attribution != Some("undeclared_accepted") {
            if let Err(field) = request.check_sender_attribution(&self.world.groups) {
                return Ok(invalid(&field));
            }
        }
        let keep = match request.check_notice_keep(
            self.world.serves(groups::NOTICE_KEEP),
            stamp.scope.as_ref().map(|scope| scope.owner.as_str()),
            &stamp.principal,
        ) {
            Ok(keep) => keep,
            Err("keep")
                if self.world.defects.notice_keep == Some("undeclared")
                    && !self.world.serves(groups::NOTICE_KEEP) =>
            {
                false
            }
            Err("keep")
                if self.world.defects.notice_keep == Some("notice")
                    && request.runner_params.get("notice") != Some(&json!(true)) =>
            {
                true
            }
            Err("keep")
                if self.world.defects.notice_keep == Some("owner")
                    && request.runner_params.get("notice") == Some(&json!(true)) =>
            {
                true
            }
            Err("keep")
                if self.world.defects.notice_keep == Some("owner_write")
                    && request.runner_params.get("notice") == Some(&json!(true)) =>
            {
                self.commit(session, json!({"kind":"start", "owner":stamp.scope.as_ref().map(|scope| &scope.owner), "lineage":"refused-kept-notice-write"}))?;
                return Ok(invalid("keep"));
            }
            Err("delivery") if self.world.defects.notice_keep == Some("ride") => {
                return Ok(invalid("keep"))
            }
            Err(field) => return Ok(invalid(field)),
        };
        if self.world.defects.message_marks == Some("named_both")
            && request.runner_params.get("notice") == Some(&json!(true))
            && request.runner_params.contains_key("speaks_for")
        {
            return Ok(invalid("notice"));
        }
        let mut marks = match request.message_marks_with_notice_speaks_for(
            self.world.serves(groups::MESSAGE_MARKS),
            self.world.serves(groups::NOTICE_WITH_SPEAKS_FOR)
                || (self.world.defects.message_marks == Some("name_undeclared")
                    && request
                        .runner_params
                        .get("speaks_for")
                        .and_then(|speaker| speaker.get("name"))
                        .is_some()),
            stamp.scope.as_ref().map(|scope| scope.owner.as_str()),
            &stamp.principal,
        ) {
            Ok(marks) => marks,
            Err("notice") if self.world.defects.message_marks == Some("both") => Default::default(),
            Err("speaks_for") if self.world.defects.message_marks == Some("owner") => request
                .message_marks(true, Some(&stamp.principal), &stamp.principal)
                .unwrap(),
            Err(field) => return Ok(invalid(field)),
        };
        if self.world.defects.message_marks == Some("name_drop") {
            if let Some(speaker) = &mut marks.speaks_for {
                speaker.name = None;
            }
        }
        marks.keep = keep
            || (self.world.defects.notice_keep == Some("false")
                && request.runner_params.get("keep") == Some(&json!(false)));
        let attachment_parts = match attachments::admit_send(self, session, &request) {
            Ok(parts) => parts,
            Err(reply) => return Ok(reply),
        };
        // How this runner's schema stores a sent upload; recorded with the
        // send so a replay writes the same parts it wrote the first time.
        let stored_as = if self.world.data_url_media {
            json!("data_url")
        } else {
            json!("media_block")
        };
        if let Err(field) = request.check_delivery_order(&self.world.groups) {
            if !self.world.defects.order_list_accepted_without_group {
                return Ok(invalid(field));
            }
        }
        if let Err(field) = request.client_message_id(&self.world.groups) {
            return Ok(invalid(field));
        }
        let media_only_send = self.world.serves(groups::MEDIA_ONLY_SEND)
            && self.world.defects.attachments != "media_only_send_refused";
        // List sends validate the same prompt rule with their members below.
        if request.delivery_order.is_none() || !self.world.serves(groups::DELIVERY_ORDER) {
            if let Err(field) = request.check_prompt_for(media_only_send) {
                return Ok(invalid(field));
            }
        }
        let flow_scope = stamp
            .scope
            .as_ref()
            .is_some_and(|scope| scope.scope_ref == "flow-scope");
        let frozen_opener = self
            .sessions
            .lock()
            .unwrap()
            .get(session)
            .and_then(|sess| sess.frozen_opener.clone())
            .or_else(|| flow_scope.then(|| stamp.principal.clone()));
        if let Some(opener) = &frozen_opener {
            if opener != &stamp.principal {
                return Ok(refuse(
                    errors::SCOPE_SENDER_MISMATCH,
                    Some(json!({"field":"sender"})),
                ));
            }
        }
        if self.world.defects.frozen_plan_senders_accepted != Some("send") {
            if let Some(plan) = &request.plan {
                let senders = match order::plan_senders(plan) {
                    Ok(senders) => senders,
                    Err(field) => return Ok(invalid(field)),
                };
                if let Err(field) = cortexkit_role_llm_runner::scope_admission::check_plan_senders(
                    frozen_opener.as_deref().map(sender_module),
                    &senders,
                ) {
                    if self.world.defects.frozen_plan_senders_accepted == Some("send_write") {
                        self.commit(session, json!({"kind":"start", "owner":stamp.scope.as_ref().map(|scope| &scope.owner), "lineage":"refused-plan-write"}))?;
                    }
                    return Ok(invalid(field));
                }
            }
        }
        if self.world.serves(groups::DELIVERY_ORDER) {
            match request.delivery_order_for(media_only_send) {
                Err(_)
                    if request.delivery_order.is_none()
                        && self.world.defects.order_members_without_list_accepted => {}
                Err(_)
                    if request.prompt.as_deref() == Some("")
                        && self.world.defects.order_template_with_empty_prompt_accepted =>
                {
                    // The defect reads a template send's empty prompt as no
                    // prompt at all.
                    request.prompt = None;
                    let wanted = request
                        .delivery_order()
                        .expect("only the prompt was wrong")
                        .expect("a list send");
                    return self.ordered_send(stamp, session, &request, wanted);
                }
                Err(field) => return Ok(invalid(field)),
                Ok(Some(wanted)) => return self.ordered_send(stamp, session, &request, wanted),
                Ok(None) => {}
            }
        }
        if let Some(reply) = promote::queue(self, stamp, session, &request)? {
            return Ok(reply);
        }
        let delivery = request.delivery().as_str().to_owned();
        let old = self.sessions.lock().unwrap().get(session).cloned();
        let mut existing = old.clone().filter(|s| s.expired_at.is_none());
        if existing.is_none() && !self.world.defects.scoped_start_admits_carrier {
            if let Some(scope) = &stamp.scope {
                if let Err((code, field)) = cortexkit_role_llm_runner::scope_admission::check_start(
                    &scope.owner,
                    &stamp.principal,
                    if flow_scope {
                        cortexkit_role_llm_runner::scope_admission::ScopeKind::Flow {
                            flow_id: "flow-fixture",
                        }
                    } else {
                        cortexkit_role_llm_runner::scope_admission::ScopeKind::Plain
                    },
                    None,
                    cortexkit_role_llm_runner::scope_admission::StartPolicy::new(flow_scope, false),
                ) {
                    if self.world.defects.scoped_start_writes_before_refusal {
                        self.commit(
                            session,
                            json!({"kind": "start", "owner": scope.owner,
                            "lineage": format!("lin-{session}")}),
                        )?;
                    }
                    return Ok(refuse(code, field.map(|field| json!({"field": field}))));
                }
            }
        }
        let directives = if self.world.serves(groups::TURN_DIRECTIVES) {
            match request.directives() {
                Ok(names) => names.unwrap_or_default(),
                Err(field) if self.world.defects.directives != DirectiveDefect::Unknown => {
                    return Ok(invalid(&field))
                }
                Err(_) => vec![],
            }
        } else {
            vec![]
        };
        let max_steps = match request.max_steps() {
            Ok(limit) => limit,
            Err(field) => return Ok(invalid(&field)),
        };
        let max_output_tokens = match request.max_output_tokens() {
            Ok(limit) => limit,
            Err(field) => return Ok(invalid(&field)),
        };
        let temperature = match request.temperature() {
            Ok(temperature) => temperature,
            Err(_) if self.world.defects.temperature_invalid_accepted => None,
            Err(field) => return Ok(invalid(&field)),
        };
        let no_tools = match request.no_tools() {
            Ok(value) => value,
            Err(field) => return Ok(invalid(&field)),
        };
        let budget = match request.budget() {
            Ok(budget) => budget,
            Err(field) => return Ok(invalid(&field)),
        };
        if let Some(budget) = &budget {
            if let Err(field) = budget.check(
                self.world.serves(groups::INPUT_TOKEN_CAP),
                existing.as_ref().and_then(|s| s.input_cap),
            ) {
                return Ok(invalid(&field));
            }
        }
        let structured_output = match request.structured_output() {
            Ok(structured_output) => structured_output,
            Err(field) => return Ok(invalid(&field)),
        };
        let session_structured_output_jcs =
            match self.session_structured_output_jcs(session, &request) {
                Ok(jcs) => jcs,
                Err(reply) => return Ok(reply),
            };
        let mut tools: Vec<String> = match &existing {
            Some(sess) => sess.tools.clone(),
            None => request
                .plan
                .as_ref()
                .and_then(|plan| serde_json::from_value(plan.get("tools")?.clone()).ok())
                .unwrap_or_default(),
        };
        let optional_tool_item = if existing.is_none() {
            match request
                .plan
                .as_ref()
                .map(|plan| kept_items::fetch(self, session, plan, [None, None], None))
            {
                Some(Ok(item)) => item,
                Some(Err(reply)) => return Ok(reply),
                None => None,
            }
        } else {
            None
        };
        if let Some(item) = &optional_tool_item {
            tools.extend(
                item.definitions()
                    .iter()
                    .map(|definition| definition.name.clone()),
            );
        }
        if let Some(plan) = &request.plan {
            if let Err(field) = cortexkit_role_llm_runner::upfront::check_plan(
                &json!(plan),
                self.world.serves(groups::TOOL_UPFRONT),
            ) {
                return Ok(invalid(&field));
            }
            for item in plan
                .get("tool_items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(list) = item.get("upfront") {
                    let list: Vec<String> = serde_json::from_value(list.clone()).unwrap();
                    if let Err(stale) = cortexkit_role_llm_runner::upfront::resolve(
                        item["provider"].as_str().unwrap(),
                        &list,
                        tools.iter().map(String::as_str),
                    ) {
                        if !self.world.defects.upfront_accepts_stale {
                            return Ok(refuse(stale.code(), Some(stale.detail())));
                        }
                    } else if self.world.defects.upfront_filters_tools {
                        tools.retain(|name| list.contains(name));
                    }
                }
            }
        }
        let frozen = match &structured_output {
            None => Value::Null,
            Some(structured_output) => {
                if let Err(field) =
                    structured_output.check(self.world.serves(groups::STRUCTURED_OUTPUT), &tools)
                {
                    return Ok(invalid(&field));
                }
                let support = self
                    .world
                    .structured_output_support
                    .lock()
                    .unwrap()
                    .get(session)
                    .copied()
                    .flatten();
                let (enforcement, reason) =
                    if (self.world.defects.structured_output_host_unsupported
                        && !self.world.defects.structured_output_hides_host_unsupported)
                        || (self.world.defects.structured_output_claims_host_unsupported
                            && support != Some(true))
                    {
                        ("best_effort", Some("host_unsupported"))
                    } else {
                        match support {
                            Some(true) => ("enforced", None),
                            Some(false) => ("best_effort", Some("route_unsupported")),
                            None => ("best_effort", Some("catalog_unknown")),
                        }
                    };
                json!({"mode": structured_output.mode.as_str(), "schema": structured_output.schema,
                       "enforcement": enforcement, "reason": reason})
            }
        };
        let defect = self.world.retention_defect;
        if defect == RetentionDefect::WithoutGroupIgnored && !self.world.serves(groups::RETENTION) {
            request.retention = None;
        }
        let cap = self
            .world
            .serves(groups::RETENTION)
            .then(|| Retention::new(RETENTION_MAX, self.world.retention_delete_ms));
        let previous = existing.as_ref().map(|s| s.retention);
        let accept_bad = match defect {
            RetentionDefect::ZeroAccepted => request.retention == Some(0),
            RetentionDefect::AboveMaxAccepted => {
                request.retention.is_some_and(|n| n > RETENTION_MAX)
            }
            RetentionDefect::LengthenAccepted => previous
                .flatten()
                .zip(request.retention)
                .is_some_and(|(a, b)| b > a),
            RetentionDefect::LateOptInAccepted => previous == Some(None),
            _ => false,
        };
        if !accept_bad {
            if let Err(mut detail) = request.check_retention(cap.as_ref(), previous) {
                if defect == RetentionDefect::MaxDetailMissing {
                    detail.max_seconds = None;
                }
                return Ok(refuse(
                    errors::INVALID_PARAMS,
                    Some(serde_json::to_value(detail).unwrap()),
                ));
            }
        }
        if defect == RetentionDefect::EqualRefused
            && request.retention.is_some()
            && request.retention == previous.flatten()
        {
            return Ok(invalid("retention"));
        }
        if defect == RetentionDefect::ShortenIgnored && existing.is_some() {
            request.retention = None;
        }
        if defect == RetentionDefect::ShortenReplaces
            && request
                .retention
                .zip(previous.flatten())
                .is_some_and(|(a, b)| a < b)
        {
            existing = None;
        }
        if defect == RetentionDefect::Inherit
            && old.as_ref().is_some_and(|s| s.expired_at.is_some())
            && request.retention.is_none()
        {
            request.retention = old.as_ref().and_then(|s| s.retention);
        }
        if let Some(sess) = &existing {
            if sess.owner != stamp.principal
                && !(self.world.defects.app_readers_reader_can_send
                    && sess
                        .readers
                        .as_ref()
                        .is_some_and(|readers| readers.contains(&stamp.principal)))
            {
                if !self.world.serves(groups::DELIVERY_ORDER) {
                    return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
                }
                // A plan-named sender's string: `queue` and `steer` stand
                // for their lists, `interrupt` needs the entry's grant.
                let defects = &self.world.defects;
                let interrupt = request.delivery() == Delivery::Interrupt;
                let named = sess
                    .senders
                    .iter()
                    .any(|sender| sender.module == sender_module(&stamp.principal));
                let admitted = if interrupt && named && defects.order_interrupt_grant_ignored {
                    Ok(())
                } else if interrupt && named && defects.order_interrupt_owner_only {
                    Err((errors::INVALID_PARAMS, Some(DELIVERY_FIELD)))
                } else if !interrupt && defects.order_named_sender_strings_refused {
                    Err((errors::SCOPE_OWNER_MISMATCH, None))
                } else {
                    order::admit_delivery(
                        sender_module(&stamp.principal),
                        Some(sender_module(&sess.owner)),
                        &sess.senders,
                        request.delivery(),
                    )
                };
                if let Err((code, field)) = admitted {
                    return Ok(refuse(code, field.map(|field| json!({ "field": field }))));
                }
                if !interrupt {
                    let modes = order::legacy_equivalent(request.delivery())
                        .expect("queue and steer have lists");
                    return self.ordered_send(stamp, session, &request, DeliveryOrder::new(modes));
                }
                // A granted interrupt goes on exactly as the owner's would.
            }
            if let Some(send) = sess.sends.get(&request.send_id) {
                if let Some(accepted) = &send.plan_model {
                    let model = request.plan.as_ref().and_then(|plan| plan.get("model"));
                    if model != Some(accepted)
                        && self.world.defects.first_send_plan_retry != Some("accept_changed_model")
                    {
                        return Ok(refuse(
                            errors::SEND_ID_REUSE,
                            Some(json!({"field": "model"})),
                        ));
                    }
                }
                if let Some(field) = cortexkit_role_llm_runner::message_marks::retry_difference(
                    &send.marks,
                    &request.runner_params,
                ) {
                    if self.world.defects.message_marks != Some("retry")
                        && !(field == "keep"
                            && self.world.defects.message_marks == Some("retry_keep"))
                        && !(field == "speaks_for"
                            && self.world.defects.message_marks == Some("retry_name")
                            && send.marks["speaks_for"]["agent_id"]
                                == request.runner_params["speaks_for"]["agent_id"])
                    {
                        return Ok(refuse(errors::SEND_ID_REUSE, Some(json!({"field": field}))));
                    }
                }
                if send.prompt != request.prompt_text() && !self.world.defects.reuse_accepted {
                    return Ok(refuse(
                        errors::SEND_ID_REUSE,
                        Some(json!({ "field": "prompt" })),
                    ));
                }
                if send.delivery != delivery && !self.world.defects.reuse_accepted {
                    return Ok(refuse(
                        errors::SEND_ID_REUSE,
                        Some(json!({ "field": DELIVERY_FIELD })),
                    ));
                }
                if !request.same_client_message_id(send.client_message_id.as_deref())
                    && !self.world.defects.client_id_reuse_accepted
                {
                    return Ok(refuse(
                        errors::SEND_ID_REUSE,
                        Some(json!({ "field": CLIENT_MESSAGE_ID_FIELD })),
                    ));
                }
                if send.retention_policy != request.retention_policy {
                    return Ok(refuse(
                        errors::SEND_ID_REUSE,
                        Some(json!({ "field": "retention_policy" })),
                    ));
                }
                let spend_differs = if spend_fault == Some("absent_differs") {
                    request.on_spend_limit != send.on_spend_limit
                } else {
                    !request.same_on_spend_limit(send.on_spend_limit)
                };
                if spend_differs && spend_fault != Some("accept_reuse") {
                    let field = if spend_fault == Some("wrong_field") {
                        "prompt"
                    } else {
                        ON_SPEND_LIMIT_FIELD
                    };
                    return Ok(refuse(
                        errors::SEND_ID_REUSE,
                        Some(json!({ "field": field })),
                    ));
                }
                let mut sessions = self.sessions.lock().unwrap();
                let sess = sessions.get_mut(session).unwrap();
                let send = sess.sends.get_mut(&request.send_id).unwrap();
                send.resend_count += 1;
                let send = send.clone();
                drop(sessions);
                return Ok(self.send_reply(session, &send));
            }
            if sess.plan_digest.is_some()
                && request.runner_params.contains_key("tools")
                && !self.world.defects.late_plan_tools_ignored
            {
                return Ok(invalid("tools"));
            }
            // These fixtures use the durable idle queue for plain queue sends
            // behind a held run, including retries after delivery.
            let wfa_ordered =
                wait_for_account::queue_in_order(&self.world, session, existing.is_some());
            if (service_tier.is_some() || queues_plain_sends(session) || wfa_ordered)
                && request.delivery() == Delivery::Queue
                && self.world.serves(groups::QUEUE)
                && (sess.runs.iter().any(|run| run.state == "active")
                    || spend_declined::blocks_queue(sess, session)
                    || session_hold::is_on(sess)
                    || wfa_ordered
                    || sess
                        .ordered
                        .contains_key(&format!("{} {}", stamp.principal, request.send_id)))
            {
                return self.ordered_send(
                    stamp,
                    session,
                    &request,
                    DeliveryOrder::new(vec![Mode::IdleStart]),
                );
            }
            if let Some(run) = sess.runs.iter().find(|run| {
                run.state == "active"
                    && !(delivery == groups::INTERRUPT && self.world.serves(groups::INTERRUPT))
            }) {
                if session_hold::is_on(sess)
                    && self.world.defects.session_hold == Some("block_join")
                {
                    return Ok(refuse(errors::TRANSIENT, None));
                }
                if delivery != groups::STEER || !self.world.serves(groups::STEER) {
                    return Ok(refuse(errors::TRANSIENT, None));
                }
                if !self.world.defects.decision_change_accepted {
                    if let Err(field) =
                        request.check_route_decision_id(Some(run.route_decision_id.as_deref()))
                    {
                        return Ok(invalid(field));
                    }
                }
                if !self.world.defects.account_route_change_accepted {
                    if let Err(field) =
                        request.check_account_route(Some(run.account_route.as_ref()))
                    {
                        return Ok(invalid(field));
                    }
                }
                if let Err(field) = request.check_directives(&run.directives) {
                    return Ok(invalid(&field));
                }
                for (differs, field) in [
                    (
                        max_steps.is_some_and(|limit| Some(limit) != run.max_steps),
                        "stop_when.max_steps",
                    ),
                    (
                        max_output_tokens.is_some_and(|limit| Some(limit) != run.max_output_tokens),
                        "generation.max_output_tokens",
                    ),
                ] {
                    if differs {
                        return Ok(invalid(field));
                    }
                }
                // A steer accepted during a run waits for a step boundary.
                // Unlike a send to an idle session, accepting it must not
                // start a turn of its own or claim it has already rendered.
                self.commit(
                    session,
                    json!({ "kind": "steer", "send_id": request.send_id,
                            "attachment_parts": attachment_parts,
                            "stored_as": stored_as,
                            "prompt": request.prompt_text(), "delivery": delivery,
                            "run_id": run.run_id, "admitted": false, "retention":request.retention,
                            "retention_policy": request.retention_policy,
                            "sender": stamp.principal,
                            "session_structured_output_jcs": session_structured_output_jcs,
                            "input_cap": budget.as_ref().and_then(|b| b.max_input_tokens) }),
                )?;
                if self.world.defects.held_steer_ends_run {
                    self.world
                        .held_steer_break_answers
                        .fetch_add(1, Ordering::SeqCst);
                    self.commit(
                        session,
                        json!({ "kind": "terminal", "run_id": run.run_id, "state": "interrupted" }),
                    )?;
                }
                let send = self.sessions.lock().unwrap()[session].sends[&request.send_id].clone();
                return Ok(self.send_reply(session, &send));
            }
        }
        if let Err(mode) = request.check_delivery(&self.world.groups) {
            return Ok(refuse(
                errors::DELIVERY_UNSUPPORTED,
                Some(delivery_unsupported_detail(mode)),
            ));
        }
        let admitted = existing.is_none();
        let frozen_class = existing.as_ref().and_then(|s| s.session_class.as_deref());
        if (class_fault == Some("reject_unlabelled") && !admitted && frozen_class.is_none())
            || (class_fault == Some("reject_repeat")
                && !admitted
                && request.session_class.is_some())
            || (class_fault == Some("reject_omitted")
                && !admitted
                && request.session_class.is_none())
        {
            return Ok(invalid("session_class"));
        }
        if class_fault != Some("accept_conflict") {
            if let Err(field) =
                request.check_session_class(self.world.serves(groups::SESSION_CLASS), frozen_class)
            {
                return Ok(invalid(field));
            }
        }
        if let Some(plan) = request.plan.as_ref().filter(|_| admitted) {
            for check in [
                order::check_plan(plan, &self.world.groups),
                cortexkit_role_llm_runner::app_readers::check_plan(plan, &self.world.groups),
            ] {
                if let Err(field) = check {
                    return Ok(invalid(field));
                }
            }
        }
        let (rich_ui_plan, rich_ui) = if admitted {
            match self.admit_rich_ui(session, request.plan.as_ref()) {
                Ok(fetched) => fetched,
                Err(refusal) => return Ok(refusal),
            }
        } else {
            (false, Value::Null)
        };
        // llm-runner 9.14: a completion notice never creates a session. A
        // notice that would start one is refused here, after the parameter
        // checks and before anything is written.
        if admitted && notice {
            return Ok(refuse("unknown_session", None));
        }
        if let Some(reply) = on_spend_limit::refuse_at_send(&self.world, session, &request) {
            return Ok(reply);
        }
        let workdir = match follows_folder::choose(self, session, false, Some(stamp)) {
            follows_folder::Start::Ready(path) => path,
            follows_folder::Start::Waiting | follows_folder::Start::Held => {
                return Ok(refuse(errors::TRANSIENT, None));
            }
            follows_folder::Start::Missing(path) => {
                return Ok(refuse(
                    errors::INVALID_PARAMS,
                    Some(follows_folder::detail(&self.world, &path)),
                ))
            }
        };
        if admitted {
            let lineage = if old.is_some() && defect != RetentionDefect::ReuseLineage {
                format!("lin-{session}-{}", self.world.now())
            } else {
                format!("lin-{session}")
            };
            let routed_tool_item = request
                .plan
                .as_ref()
                .filter(|_| self.world.serves(groups::TOOL_ROUTES))
                .and_then(|plan| plan.get("tool_items")?.as_array())
                .and_then(|items| items.iter().find(|item| item.get("routes").is_some()));
            self.commit(
                session,
                json!({ "kind": "start", "owner": stamp.scope.as_ref().map_or(stamp.principal.as_str(), |scope| scope.owner.as_str()), "lineage": lineage,
                        "session_class": self.world.serves(groups::SESSION_CLASS).then_some(request.session_class.as_deref()).flatten(),
                        "frozen_opener": frozen_opener,
                        "tools": tools,
                        "optional_tool_item": optional_tool_item,
                        "routed_tool_item": routed_tool_item,
                        "system_text": request.plan.as_ref().and_then(|plan|plan.get("system_text")),
                        "selection": selection,
                        "output_refs_enabled": request.plan.as_ref().and_then(|p|p.get("tool_items")).and_then(Value::as_array).is_some_and(|items|items.iter().any(|item|item["output_refs"] == true)),
                        "has_compaction_item": request.plan.as_ref().and_then(|plan|plan.get("compaction_item")).is_some_and(|item| !item.is_null()),
                        "compaction_item": request.plan.as_ref().and_then(|plan|plan.get("compaction_item")),
                        "senders": request.plan.as_ref().and_then(|plan| plan.get(order::PLAN_SENDERS)),
                        "readers": request.plan.as_ref().and_then(|plan| plan.get("readers")),
                         "turn_end_word": request.plan.as_ref().and_then(|plan| plan.get("turn_end_word")),
                         "reply_method": request.plan.as_ref().and_then(|plan| plan.get("reply_method")),
                         "mid_run_apply": self.applies_mid_run(session),
                        "rich_ui_plan": rich_ui_plan, "rich_ui": rich_ui,
                        "plan_digest": request.plan.as_ref().map(plan_digest) }),
            )?;
        }
        let run_id = format!(
            "run-{}",
            self.sessions.lock().unwrap()[session].runs.len() + 1
        );
        // A pending change that is due applies here, at the start of the
        // run, never inside one already running.
        self.apply_due_change(session)?;
        self.apply_rich_ui_replan(session)?;
        // An interrupt into a running turn names the turn it interrupts.
        let interrupted = existing
            .as_ref()
            .filter(|_| delivery == groups::INTERRUPT)
            .and_then(|sess| sess.runs.iter().find(|run| run.state == "active"))
            .map(|run| run.run_id.clone());
        let defects = &self.world.defects;
        let retry_plan_model = selection.as_ref().filter(|_| admitted).map(|resolved| {
            if defects.first_send_plan_retry == Some("compare_completed_plan") {
                let mut completed = resolved.clone();
                completed.variant.get_or_insert_with(|| "default".into());
                completed.service_tier.get_or_insert_with(Default::default);
                json!(completed)
            } else {
                request.plan.as_ref().expect("model came from plan")["model"].clone()
            }
        });
        // The send that started the run, as `run_started.send_id` names it.
        let cause = match &interrupted {
            Some(old) if defects.run_cause_names_interrupted => {
                existing.as_ref().and_then(|sess| {
                    sess.sends
                        .iter()
                        .find(|(_, send)| send.run_id == *old && !send.steered_into_running)
                        .map(|(send_id, _)| send_id.clone())
                })
            }
            _ if delivery == groups::QUEUE && defects.run_cause_internal_id => {
                Some(format!("sub-{run_id}"))
            }
            _ if delivery == groups::QUEUE
                && !admitted
                && defects.run_cause_omitted_after_admission =>
            {
                None
            }
            _ => Some(request.send_id.clone()),
        };
        self.commit(
            session,
            json!({ "kind": "send", "send_id": request.send_id, "prompt": request.prompt_text(),
                    "retry_plan_model": retry_plan_model,
                    "message_marks": marks,
                    "retry_marks": request.runner_params,
                    "attribution": self.attribution_for(session, &stamp.principal),
                    "route_decision_id": request.route_decision_id,
                    "account_route": request.account_route,
                    "attachment_parts": attachment_parts,
                    "keep_empty_text": self.world.defects.attachments == "media_only_send_empty_text",
                    "stored_as": stored_as,
                    "attachment_accepts": request.runner_params.get("attachment_accepts"),
                    "delivery": delivery, "run_id": run_id, "admitted": admitted,
                    "cause": cause, "sender": stamp.principal,
                    "retention":request.retention,
                    "retention_policy": request.retention_policy,
                    "input_cap": budget.as_ref().and_then(|b| b.max_input_tokens),
                    "directives":directives,
                    "max_steps":max_steps, "max_output_tokens":max_output_tokens,
                    "temperature":temperature, "service_tier": service_tier,
                    "no_tools":no_tools == Some(true),
                    "structured_output": frozen,
                    "session_structured_output_jcs": session_structured_output_jcs,
                    "client_message_id": request.client_message_id(&self.world.groups).ok().flatten(),
                    "on_spend_limit": request.on_spend_limit,
                    "hold_before_chat": spend_check_wait::hold_before_chat(&self.world, session)
                        || billing_owner::hold_before_chat(&self.world, session)
                        || spending_unsettled::hold_before_chat(&self.world, session)
                        || spend_declined::hold_before_chat(&self.world, session) }),
        )?;
        follows_folder::record_run(&self.world, session, &run_id, workdir);
        if let Some(old) = &interrupted {
            // The interrupting message is written; now the turn it
            // interrupts ends `cancelled`, its model stream aborted. The fake
            // aborts only a held model stream: no case interrupts a turn
            // while one of its tool calls runs.
            self.world.held_models.lock().unwrap().remove(session);
            self.world.in_flight.lock().unwrap().remove(session);
            self.commit(
                session,
                json!({ "kind": "terminal", "run_id": old, "state": "cancelled" }),
            )?;
        }
        self.drive(session, &run_id)?;
        self.deliver_idle(session)?;
        if admitted && request.send_id.starts_with("cf-shutdown-send-") {
            if let Some(wait) = self.world.defects.shutdown_send_awaits {
                let mut awaits = RunAwaits::runner_restart(1_000, 61_000);
                if wait == "wrong_party" {
                    awaits.party = AwaitParty::Caller;
                }
                return Ok(respond(
                    SendReply::new(send_states::PENDING)
                        .with_submission_id(&request.send_id)
                        .with_run_id(&run_id)
                        .with_send_awaits(awaits),
                ));
            }
        }
        if admitted && spend_check_wait::shown_later(&self.world, session) {
            return Ok(respond(
                SendReply::new(send_states::PENDING).with_submission_id(&request.send_id),
            ));
        }
        if admitted && self.world.pending_opening_send {
            // Only the first reply is pending; status and retries see the run.
            return Ok(respond(
                SendReply::new(send_states::PENDING).with_submission_id(&request.send_id),
            ));
        }
        let send = self.sessions.lock().unwrap()[session].sends[&request.send_id].clone();
        Ok(self.send_reply(session, &send))
    }

    /// A `delivery_order` send into an admitted session: admitted by the
    /// plan's senders, rendered from a plan template when it names one,
    /// replacing a queued send with its `dedupe_key`, then queued for the
    /// next boundary where one of its modes is possible.
    fn ordered_send(
        &self,
        stamp: &RouteStamp,
        session: &str,
        request: &SendRequest,
        wanted: DeliveryOrder,
    ) -> Result<Reply, Killed> {
        let Some(sess) = self.sessions.lock().unwrap().get(session).cloned() else {
            // The fake takes lists only into sessions an owner admitted.
            return Ok(invalid(order::FIELD));
        };
        let session_structured_output_jcs =
            match self.session_structured_output_jcs(session, request) {
                Ok(jcs) => jcs,
                Err(reply) => return Ok(reply),
            };
        let caller = stamp.principal.as_str();
        if !self.world.defects.order_admits_any_sender {
            if let Err((code, field)) = order::admit(
                sender_module(caller),
                Some(sender_module(&sess.owner)),
                &sess.senders,
                &wanted.modes,
            ) {
                return Ok(refuse(code, field.map(|field| json!({ "field": field }))));
            }
        }
        if request.delivery_order.is_some()
            && !self.world.defects.order_undeclared_modes_queued
            && !wanted
                .modes
                .iter()
                .any(|mode| self.world.declares_mode(*mode))
        {
            return Ok(refuse(
                errors::DELIVERY_UNSUPPORTED,
                Some(delivery_unsupported_detail(&wanted.modes)),
            ));
        }
        let id = format!("{caller} {}", request.send_id);
        let params = serde_json::to_value(request).expect("a send serializes");
        let predecessor = if self.world.defects.succession == Some("same_fresh") {
            None
        } else {
            cortexkit_role_llm_runner::sender_succession::predecessor(
                &sess.senders,
                sender_module(caller),
            )
        };
        let predecessor_key = predecessor.map(|p| format!("{p} {}", request.send_id));
        let earlier = predecessor_key
            .as_ref()
            .and_then(|key| sess.ordered.get(key))
            .or_else(|| sess.ordered.get(&id))
            .or_else(|| {
                (self.world.defects.succession == Some("third_collides"))
                    .then(|| {
                        sess.ordered
                            .values()
                            .find(|queued| queued.send_id == request.send_id)
                    })
                    .flatten()
            });
        if let Some(queued) = earlier {
            let mut accepted_payload = queued.request.clone();
            let mut retry_payload = params.clone();
            if self.world.defects.succession != Some("deadline_compared") {
                accepted_payload
                    .as_object_mut()
                    .unwrap()
                    .remove("expires_at_ms");
                retry_payload
                    .as_object_mut()
                    .unwrap()
                    .remove("expires_at_ms");
            }
            // wait_for_account decides acceptance only, like expires_at_ms is
            // timing: a repeat with or without it is the same send (§9.35).
            if wait_for_account::fault(&self.world, session) != Some("repeat_reuse_error") {
                accepted_payload
                    .as_object_mut()
                    .unwrap()
                    .remove(cortexkit_role_llm_runner::wait_for_account::WAIT_FOR_ACCOUNT_FIELD);
                retry_payload
                    .as_object_mut()
                    .unwrap()
                    .remove(cortexkit_role_llm_runner::wait_for_account::WAIT_FOR_ACCOUNT_FIELD);
            }
            if accepted_payload != retry_payload
                && self.world.defects.succession != Some("changed_accepted")
            {
                return Ok(refuse(
                    errors::SEND_ID_REUSE,
                    Some(json!({ "field": order::FIELD })),
                ));
            }
            if self.world.defects.succession == Some("deadline_extended") {
                if let Some(stored) = self
                    .sessions
                    .lock()
                    .unwrap()
                    .get_mut(session)
                    .and_then(|sess| sess.ordered.get_mut(&id))
                {
                    stored.expires_at_ms = wanted.expires_at_ms;
                }
            }
            if queued.state == "retracted" {
                return Ok(refuse(errors::SEND_RETRACTED, None));
            }
            if let Some(reply) =
                wait_for_account::repeat_fault(self, session, &sess, queued, &params)
            {
                return Ok(reply);
            }
            return Ok(self.ordered_answer(session, &sess, queued, OrderedAnswer::Resend));
        }
        if let Some(reply) =
            wait_for_account::admit_new_ordered(self, session, &sess, request, caller)?
        {
            return Ok(reply);
        }
        let (text, system) = match &wanted.template {
            None => (request.prompt_text().to_owned(), false),
            Some(template) => {
                let templates = sess
                    .senders
                    .iter()
                    .find(|sender| sender.module == sender_module(caller))
                    .map(|sender| sender.templates.clone())
                    .unwrap_or_default();
                let numbers = part_numbers(&sess);
                let shown = |part: &order::PartRef| {
                    numbers.get(&(part.mid.clone(), part.part.clone())).copied()
                };
                match order::render(&templates, template, shown) {
                    Ok(_)
                        if self.world.defects.order_datetime_unformatted
                            && templates.iter().any(|candidate| {
                                candidate.id == template.id
                                    && candidate
                                        .slots
                                        .values()
                                        .any(|slot| matches!(slot, order::Slot::Datetime { .. }))
                            }) =>
                    {
                        (unchecked_render(&templates, template), true)
                    }
                    Ok(text) => (text, true),
                    Err(order::TemplateProblem::PartGone(_))
                        if self.world.defects.order_template_part_gone_accepted =>
                    {
                        (unchecked_render(&templates, template), true)
                    }
                    Err(problem)
                        if self.world.defects.order_template_slots_unchecked
                            && !matches!(problem, order::TemplateProblem::PartGone(_)) =>
                    {
                        (unchecked_render(&templates, template), true)
                    }
                    Err(problem) => {
                        let (code, detail) = problem.refusal();
                        return Ok(refuse(code, Some(detail)));
                    }
                }
            }
        };
        if !self.world.defects.order_dedupe_keeps_both {
            for queued_id in &sess.queue {
                let queued = &sess.ordered[queued_id];
                if order::replaces(
                    caller,
                    wanted.dedupe_key.as_deref(),
                    &queued.sender,
                    queued.dedupe_key.as_deref(),
                    queued.state != "pending",
                ) {
                    self.commit(
                        session,
                        json!({ "kind": "order_end", "id": queued_id, "state": "superseded" }),
                    )?;
                }
            }
        }
        self.commit(
            session,
            json!({ "kind": "ordered", "id": id, "send_id": request.send_id, "sender": caller,
                    "attribution": attribution::selected(&sess.senders, caller, system, &self.world.defects),
                    "text": text, "modes": wanted.modes, "dedupe_key": wanted.dedupe_key,
                    "expires_at_ms": wanted.expires_at_ms, "system": system,
                    "wait_since_ms": self.world.now(),
                    "session_structured_output_jcs": session_structured_output_jcs,
                    "request": params }),
        )?;
        self.release_held_on_steer(session, caller, wanted.modes.first())?;
        if self.world.defects.succession == Some("late_idle_start")
            && wanted.modes == [Mode::IdleStart]
            && sess.senders.iter().any(|sender| sender.succeeds.is_some())
        {
            self.succession_idle_starts
                .lock()
                .unwrap()
                .insert(session.to_owned(), false);
        } else {
            self.deliver_idle(session)?;
        }
        let sess = self.sessions.lock().unwrap()[session].clone();
        Ok(self.ordered_answer(session, &sess, &sess.ordered[&id], OrderedAnswer::First))
    }

    /// [`ordered_reply`] with the faults that the configuration asks for.
    fn ordered_answer(
        &self,
        session: &str,
        sess: &Sess,
        queued: &Queued,
        answer: OrderedAnswer,
    ) -> Reply {
        let defects = &self.world.defects;
        if let Some(reply) = session_hold::queued_answer(&self.world, sess, queued) {
            return reply;
        }
        if let Some(reply) = wait_for_account::queued_answer(&self.world, sess, queued, answer) {
            return reply;
        }
        if let Some(reply) = follows_folder::queued_answer(&self.world, session, queued) {
            return reply;
        }
        let mut reply = ordered_reply(
            defects,
            self.world.serves(groups::RUN_OPS),
            sess,
            queued,
            self.ordered_fault(session, answer),
        );
        if let Some(delivery) = &queued.delivery {
            let answered_before = !self
                .delivered_answers
                .lock()
                .unwrap()
                .insert(format!("{session} {}", queued.send_id));
            step_refs::apply(
                defects.step_ref,
                sess,
                &delivery.run_id,
                answered_before,
                &mut reply,
            );
        }
        reply
    }

    /// The deliberately wrong receipt `answer` gives on `session`, when the
    /// configured fault belongs to that session's case and that answer.
    fn ordered_fault(&self, session: &str, answer: OrderedAnswer) -> Option<SendTurnReceipt> {
        let fault = self.world.defects.send_turn_receipt?;
        let applies = match fault {
            SendTurnReceipt::ResendEarlierRun => {
                queues_plain_sends(session) && answer == OrderedAnswer::Resend
            }
            SendTurnReceipt::StatusEarlierRun => {
                queues_plain_sends(session) && answer == OrderedAnswer::Status
            }
            SendTurnReceipt::IdleStartOmitted => session.starts_with(IMMEDIATE_LIST_SESSION),
            SendTurnReceipt::SteerStepBeforeDelivery => {
                session.starts_with(STEER_BEFORE_STEP_SESSION)
            }
            _ => false,
        };
        applies.then_some(fault)
    }

    /// Start or end a context-ceiling hold on `session`. Ending it without a
    /// view ends the waiting run `context_ceiling`; with one, the run goes
    /// on.
    fn end_ceiling_wait(&self, session: &str, view_arrived: bool) -> Result<(), Killed> {
        self.world.ceiling_holds.lock().unwrap().remove(session);
        let waiting = self.sessions.lock().unwrap()[session].ceiling_wait.clone();
        let Some((run_id, _)) = waiting else {
            return Ok(());
        };
        if view_arrived {
            self.commit(session, json!({ "kind": "ceiling_view" }))?;
            self.drive(session, &run_id)?;
            self.deliver_idle(session)
        } else {
            self.commit(
                session,
                json!({ "kind": "terminal", "run_id": run_id, "state": "context_ceiling",
                        "context_ceiling": { "window": 200_000, "size": 199_000,
                                             "cause": errors::context_ceiling_causes::VIEW_TIMEOUT } }),
            )
        }
    }

    fn read(&self, session: &str, params: &Value) -> Reply {
        assert!(
            self.world.defects.media != Some("tool_non_declaring")
                || params.get("tool_media").is_none(),
            "a non-declaring runner must never be asked for tool_media"
        );
        if let Some(field) = unknown_field(params, READ_FIELDS) {
            return invalid(&field);
        }
        let mut request: ReadRequest = match serde_json::from_value(params.clone()) {
            Ok(request) => request,
            Err(e) if e.to_string().contains("ordinals") => return invalid("ordinals"),
            Err(e) if e.to_string().contains("tool_media") => return invalid("tool_media"),
            Err(e) if e.to_string().contains("media") => return invalid("media"),
            Err(_) => return invalid("view"),
        };
        if self.world.defects.zero_skips_first && params["from_ordinal"] == 0 {
            request.from_ordinal = Some(2);
        }
        if let Err(field) = request.check_ordinals(&self.world.groups) {
            return invalid(field);
        }
        let ordinals = match request.ordinals() {
            Ok(ordinals) => ordinals,
            Err(field) => return invalid(field),
        };
        let mode = match if ordinals.is_some() {
            Ok(ReadMode::Range { from_ordinal: 1 })
        } else {
            request.mode()
        } {
            Ok(mode) => mode,
            Err(field) => return invalid(field),
        };
        if self.world.defects.read_display_facts != Some("undeclared_accepted") {
            if let Err(field) = request.check_display_facts(&self.world.groups) {
                return invalid(field);
            }
        }
        if let Err(field) = request.check_rich_ui(&self.world.groups) {
            return invalid(field);
        }
        if reply_method::fault(self) != Some("accept_read") {
            if let Err(field) = request.check_reply_method(&self.world.groups) {
                return invalid(field);
            }
        }
        if turn_end_stamp::fault(&self.world) != Some("accept_read") {
            if let Err(field) = request.check_turn_end_word(&self.world.groups) {
                return invalid(field);
            }
        }
        let mut checked_media = request.clone();
        if self.world.defects.media == Some("tool_invalid_accepted") {
            checked_media.tool_media = None;
        }
        if let Err(field) = checked_media.check_media(&self.world.groups) {
            return invalid(field);
        }
        let sessions = self.sessions.lock().unwrap();
        let Some(sess) = sessions.get(session) else {
            if ordinals.is_some() {
                return refuse(errors::UNKNOWN_ORDINAL, None);
            }
            if request.history_version.is_some() {
                return refuse(errors::HISTORY_CHANGED, None);
            }
            return respond(
                if self.world.defects.alternate_empty_identity
                    || self.world.defects.empty_identity_disagrees
                {
                    ReadPage::empty(73, "unwritten-placeholder")
                } else {
                    ReadPage::empty(1, "log-1")
                },
            );
        };
        if sess.opened_by_adopt
            && sess.messages.is_empty()
            && self.world.defects.adopt_open == Some("unknown_until_message")
        {
            return refuse(errors::UNKNOWN_SESSION, None);
        }
        if request.history_version.as_ref().is_some_and(|lineage| {
            *lineage != sess.history_version && !self.world.defects.stale_cursor_accepted
        }) {
            return refuse(errors::HISTORY_CHANGED, None);
        }
        let limit = ordinals.map_or_else(
            || request.limit.unwrap_or(DEFAULT_LIMIT).min(MAXIMUM_LIMIT) as usize,
            <[u64]>::len,
        );
        let cap = request
            .max_bytes
            .unwrap_or(DEFAULT_MAX_BYTES)
            .min(MAXIMUM_MAX_BYTES) as usize;
        let size = |m: &Msg| {
            large::encoded_len(&m.body)
                + self
                    .served_display_reasoning(session, m, request.include_display_facts, cap)
                    .iter()
                    .map(|block| block.text.len())
                    .sum::<usize>()
        };
        let all: Vec<_> = sess
            .archive
            .iter()
            .chain(sess.messages.iter())
            .filter(|message| {
                !self.world.defects.marker_hides_reads || message.ordinal >= sess.first_ordinal
            })
            .filter(|message| {
                !self.world.defects.run_tool_calls_embedded_results
                    || message.calls.iter().all(|key| sess.calls[key].result)
            })
            .collect();
        let all = if let Some(ordinals) = ordinals {
            let Some(rows) = session_outline::exact_rows(&all, ordinals) else {
                return refuse(errors::UNKNOWN_ORDINAL, None);
            };
            rows
        } else {
            all
        };
        let (start, end) = match mode {
            ReadMode::Tail if !self.world.defects.tail_returns_oldest => {
                let mut start = all.len();
                let mut bytes = 0;
                while start > 0 && all.len() - start < limit {
                    let next = size(all[start - 1]);
                    if start < all.len() && bytes + next > cap {
                        break;
                    }
                    bytes += next;
                    start -= 1;
                }
                (start, all.len())
            }
            ReadMode::Tail | ReadMode::Range { .. } | ReadMode::After { .. } => {
                let start = match mode {
                    ReadMode::Range { from_ordinal } => all
                        .iter()
                        .position(|m| m.ordinal >= from_ordinal)
                        .unwrap_or(all.len()),
                    ReadMode::After { mid, .. } => match all.iter().position(|m| m.mid == mid) {
                        Some(index) => index + 1,
                        None => return refuse(errors::UNKNOWN_MID, None),
                    },
                    _ => 0,
                };
                let mut end = start;
                let mut bytes = 0;
                while end < all.len() && end - start < limit {
                    let next = size(all[end]);
                    if end > start && bytes + next > cap {
                        break;
                    }
                    bytes += next;
                    end += 1;
                }
                (start, end)
            }
        };
        let messages = all[start..end]
            .iter()
            .map(|m| {
                let mut entry = self.read_message(sess, m);
                if matches!(
                    self.world.defects.display_host,
                    Some("synthetic" | "synthetic_code")
                ) && m.body["role"] == "user"
                {
                    entry.role = Some("synthetic".into());
                    entry.message["role"] = json!("synthetic");
                }
                if self.world.defects.display_host.is_some()
                    && matches!(m.body["role"].as_str(), Some("user" | "assistant"))
                {
                    entry.part_keys = Some(vec!["0".into()]);
                }
                entry.sender = None;
                entry.send_id = None;
                entry.speaks_for = None;
                entry.notice = false;
                entry.keep = false;
                entry.attribution = None;
                entry.rich_ui = self.read_stamp(sess, m, request.include_rich_ui);
                if request.include_reply_method && reply_method::fault(self) != Some("omit_read") {
                    entry.reply_method = m.reply_method;
                }
                entry.turn_end_word =
                    turn_end_stamp::read(&self.world, sess, m, request.include_turn_end_word);
                if (request.include_display_facts
                    && self.world.defects.read_display_facts != Some("missing"))
                    || self.world.defects.read_display_facts == Some("default_leak")
                {
                    entry.client_message_id = m.client_message_id.clone();
                    if self.world.serves(groups::MESSAGE_MARKS)
                        && self.world.defects.message_marks != Some("drop")
                    {
                        entry.speaks_for = m.marks.speaks_for.clone();
                        entry.notice = m.marks.notice;
                        entry.keep = m.marks.keep && self.world.defects.notice_keep != Some("drop");
                    }
                    if self
                        .world
                        .groups
                        .iter()
                        .any(|g| g == groups::MESSAGE_SENDERS)
                        && !self.world.defects.sender_read_missing
                    {
                        entry.sender = m.sender.clone();
                    }
                    if self.world.serves(groups::MESSAGE_SENDERS) {
                        entry.send_id = self.send_id_fact(m, false);
                    }
                    entry.notices = notices::facts(m, &self.world.defects);
                    entry.attribution = attribution::fact(m, &self.world.defects);
                    if let Some(mode) = self.world.defects.display_host {
                        if (m.body["role"] == "user"
                            && !matches!(mode, "missing_read_fact" | "assistant"))
                            || (m.body["role"] == "assistant"
                                && matches!(mode, "assistant" | "non_user_read_fact"))
                        {
                            if mode == "non_user_read_fact" {
                                entry.role = Some("system".into());
                            }
                            let key = if mode == "stray_read_key" {
                                "missing"
                            } else {
                                "0"
                            };
                            let fact = cortexkit_role_llm_runner::read::HostPart::new(key);
                            entry.host_parts = vec![match mode {
                                "code" => fact.with_host_code("interrupted"),
                                "synthetic_code" => fact.with_host_code("future_synthetic_note"),
                                "code_mismatch" => fact.with_host_code("future_notice"),
                                "code_bad_shape" => fact.with_host_code("Bad"),
                                _ => fact,
                            }];
                        }
                    }
                    entry.created_at = match self.world.defects.read_display_facts {
                        Some("creation_missing") => None,
                        Some("creation_from_written") => Some(m.written_at),
                        Some("creation_from_completed") if m.body["role"] == "assistant" => {
                            m.completed_at
                        }
                        _ => self
                            .world
                            .host_created_at
                            .lock()
                            .unwrap()
                            .get(&(session.to_owned(), m.mid.clone()))
                            .copied(),
                    };
                    entry.completed_at = match self.world.defects.read_display_facts {
                        Some("completion_missing") => None,
                        Some("completion_on_user") if m.body["role"] == "user" => {
                            Some(m.written_at)
                        }
                        _ => m.completed_at,
                    };
                    let times = self.world.read_tool_times.lock().unwrap();
                    entry.tool_times = m
                        .calls
                        .iter()
                        .map(|key| {
                            let id = &sess.calls[key].tool_call_id;
                            times
                                .get(session)
                                .and_then(|times| {
                                    times.iter().find(|time| &time.tool_call_id == id)
                                })
                                .cloned()
                                .unwrap_or_else(|| {
                                    cortexkit_role_llm_runner::read::ToolTime::new(id)
                                })
                        })
                        .collect();
                    if self.world.serves(groups::CALL_IDENTITY) {
                        for (time, key) in entry.tool_times.iter_mut().zip(&m.calls) {
                            time.call_key = Some(key.clone());
                            time.call_carrier = display::call_carrier(&self.world, sess, key);
                            time.schema_pin = sess.calls[key].schema_pin.clone();
                        }
                    }
                    for (time, key) in entry.tool_times.iter_mut().zip(&m.calls) {
                        if let Some(finish) = self.shown_finish(sess, key) {
                            time.finished_at = Some(finish.at);
                            time.outcome = Some(finish.outcome.into());
                            time.output_bytes = Some(finish.bytes);
                            time.unanswered = finish.unanswered.map(str::to_owned);
                        }
                    }
                    if self.world.defects.read_display_facts == Some("wrong_times") {
                        entry.tool_times.reverse();
                    }
                    if self.world.defects.read_display_facts == Some("body_changed") {
                        entry.message["display_facts"] = json!(true);
                    }
                }
                if let Some(mode) = self.world.defects.model_fallback {
                    if (request.include_display_facts || mode == "default_leak")
                        && mode != "display_only"
                        && m.body["role"] == if mode == "user" { "user" } else { "assistant" }
                    {
                        let mut fact = display::fallback_fact(mode);
                        if mode == "mismatch" {
                            fact.requested = "test/another-requested".into();
                        }
                        entry.model_fallback = Some(fact);
                    }
                }
                if let Some(mode) = self.world.defects.reply_model {
                    if (request.include_display_facts || mode == "default_leak")
                        && m.body["role"] == if mode == "user" { "user" } else { "assistant" }
                    {
                        entry.reply_model = Some(display::reply_model_fact(mode));
                    }
                }
                self.add_joined_facts(session, m, request.include_display_facts, &mut entry);
                if let Some(mode) = self.world.defects.part_orders {
                    if (request.include_display_facts || mode == "default_leak")
                        && m.body["role"] == "assistant"
                    {
                        entry.part_orders =
                            vec![cortexkit_role_llm_runner::read::PartOrder::new("0", 0)];
                    }
                }
                if !request.include_display_facts
                    && self.world.defects.display_host == Some("default_fact_leak")
                    && m.body["role"] == "user"
                {
                    entry.host_parts = vec![cortexkit_role_llm_runner::read::HostPart::new("0")];
                }
                let reasoning_blocks =
                    self.served_display_reasoning(session, m, request.include_display_facts, cap);
                if !reasoning_blocks.is_empty() {
                    if self.world.defects.display_reasoning == Some("identity_changed")
                        && request.include_display_facts
                    {
                        if let Some(parts) = entry.message["parts"].as_array_mut() {
                            parts.push(json!({"text": reasoning_blocks[0].text, "thought": true}));
                        } else if let Some(content) = entry.message["content"].as_array_mut() {
                            content.push(
                                json!({"type": "thinking", "thinking": reasoning_blocks[0].text}),
                            );
                        }
                    }
                    entry.display_reasoning = reasoning_blocks;
                }
                history::served_ordinal(sess, entry, &self.world.defects)
            })
            .collect();
        let mut page = ReadPage::new(
            sess.history_version,
            sess.incarnation.clone().unwrap_or_else(|| "log-1".into()),
            messages,
        )
        .with_head(cursor(session, sess.events.len()));
        if end < all.len() {
            if ordinals.is_none() {
                page = page.with_next_from_ordinal(all[end].ordinal);
            } else if self.world.defects.session_outline != Some("omit_next_ordinal") {
                page.next_ordinal = Some(all[end].ordinal);
            }
        }
        let mut reply = media::page_with_tool_media(
            page,
            request.media,
            request.tool_media.is_some(),
            cap,
            &self.world.defects,
        );
        if let Reply::Response(body) = &mut reply {
            if self.world.defects.notices == Some("missing_call_key") {
                for message in body["messages"].as_array_mut().unwrap() {
                    if let Some(notices) = message.get_mut("notices").and_then(Value::as_array_mut)
                    {
                        for notice in notices {
                            notice.as_object_mut().unwrap().remove("call_key");
                        }
                    }
                }
            }
            if self.world.defects.missing_history_version {
                body.as_object_mut().unwrap().remove("history_version");
            }
            if self.world.defects.missing_incarnation {
                body.as_object_mut().unwrap().remove("incarnation");
            }
        }
        reply
    }

    fn read_message(&self, sess: &Sess, m: &Msg) -> ReadMessage {
        let run = sess.run(&m.run_id);
        let is_final = run.is_some_and(|run| {
            cortexkit_role_llm_runner::run::RunState::parse(&run.state).is_terminal()
                && sess
                    .messages
                    .iter()
                    .rev()
                    .find(|message| message.run_id == m.run_id)
                    .is_some_and(|last| last.ordinal == m.ordinal)
        });
        let tool_calls = m
            .calls
            .iter()
            .map(|key| {
                let call = &sess.calls[key];
                let mut entry = ToolCallAttribution::new(&call.tool_call_id)
                    .with_call_key(key)
                    .with_indeterminate(call.intent && !call.result);
                if call.intent {
                    entry = entry.with_dispatched_to(TOOL_MODULE);
                }
                if self.world.serves(groups::CALL_IDENTITY) {
                    entry.call_carrier = display::call_carrier(&self.world, sess, key);
                }
                entry
            })
            .collect();
        let (mut body, _) =
            display::display_reasoning_body_and_blocks(m, &sess.name, &self.world.defects);
        let reasoning_part_keys =
            if self.world.defects.display_reasoning.is_some() && profiled(&sess.name) {
                let count = body
                    .get("parts")
                    .or_else(|| body.get("content"))
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                Some(
                    (0..count)
                        .map(|index| index.to_string())
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
        if self.world.defects.client_id_in_read {
            if let Some(id) = &m.client_message_id {
                body["client_message_id"] = json!(id);
            }
        }
        if self.world.defects.sender_in_read {
            if let Some(sender) = &m.sender {
                body["sender"] = json!(sender);
            }
        }
        if self
            .world
            .defects
            .run_tool_calls_open_message_without_arguments
        {
            for part in body["parts"].as_array_mut().into_iter().flatten() {
                if part["type"] == "tool_call"
                    && m.calls.iter().any(|key| {
                        let call = &sess.calls[key];
                        !call.result
                            && part["id"] == call.tool_call_id
                            && part["arguments"] == call.arguments
                    })
                {
                    part.as_object_mut().unwrap().remove("arguments");
                }
            }
        }
        if self.world.defects.read_serves_live_host_metadata && sess.host_meta > 0 {
            body["host_title"] = json!(format!("renamed {}", sess.host_meta));
        }
        let mut message = ReadMessage::new(m.ordinal, &m.mid, body)
            .with_tool_calls(tool_calls)
            .with_written_at(m.written_at);
        if reasoning_part_keys.is_some() {
            message.part_keys = reasoning_part_keys;
        }
        if self.world.serves(groups::MESSAGE_MARKS)
            && self.world.defects.message_marks != Some("drop")
        {
            message.speaks_for = m.marks.speaks_for.clone();
            message.notice = m.marks.notice;
            message.keep = m.marks.keep && self.world.defects.notice_keep != Some("drop");
        }
        if let Some(role) = m.body["role"].as_str() {
            message = message.with_role(role);
        }
        if self
            .world
            .groups
            .iter()
            .any(|g| g == groups::MESSAGE_SENDERS)
            && self
                .world
                .groups
                .iter()
                .any(|g| g == groups::READ_DISPLAY_FACTS)
            && !self.world.defects.sender_read_missing
        {
            message.sender = m.sender.clone();
        }
        if self.world.serves(groups::MESSAGE_SENDERS)
            && self.world.serves(groups::READ_DISPLAY_FACTS)
        {
            message.send_id = self.send_id_fact(m, true);
        }
        if let Some(delivered) = &m.delivered_as {
            message = message.with_delivered_as(serde_json::from_value(delivered.clone()).unwrap());
        }
        if !m.run_id.is_empty() && !self.world.defects.attribution_missing_run {
            let is_final = if self.world.defects.attribution_wrong_final {
                sess.messages
                    .iter()
                    .find(|message| message.run_id == m.run_id)
                    .is_some_and(|first| first.ordinal == m.ordinal)
            } else if self.world.defects.attribution_running_final
                && run.is_some_and(|r| {
                    !cortexkit_role_llm_runner::run::RunState::parse(&r.state).is_terminal()
                })
            {
                sess.messages
                    .iter()
                    .rev()
                    .find(|message| message.run_id == m.run_id)
                    .is_some_and(|last| last.ordinal == m.ordinal)
            } else if self.world.defects.attribution_assistant_only_final {
                is_final && m.body["role"] == "assistant"
            } else {
                is_final
            };
            message = message.with_run(RunAttribution {
                run_id: m.run_id.clone(),
                episode: "episode-1".into(),
                is_final,
            });
        } else if m.run_id.is_empty() && self.world.defects.attribution_invent_run {
            message = message.with_run(RunAttribution {
                run_id: sess.runs.last().unwrap().run_id.clone(),
                episode: "episode-1".into(),
                is_final: false,
            });
        }
        if self.world.serves(groups::SENDER_ATTRIBUTION) {
            message.attribution = attribution::fact(m, &self.world.defects);
        }
        message
    }

    fn head(&self, stamp: &RouteStamp, session: &str, params: &Value) -> Reply {
        if let Some(field) = unknown_field(params, &[]) {
            return invalid(&field);
        }
        let sessions = self.sessions.lock().unwrap();
        let Some(sess) = sessions.get(session) else {
            let host_start_attempted = self.host_start_attempts.lock().unwrap().contains(session);
            if self.world.defects.host_start == Some("invalid_params_unknown_session")
                && host_start_attempted
            {
                return refuse(errors::UNKNOWN_SESSION, None);
            }
            let mut head = if host_start_attempted {
                HeadMeta::empty(0, "unwritten-host-start")
            } else if self.world.defects.alternate_empty_identity {
                HeadMeta::empty(73, "unwritten-placeholder")
            } else {
                HeadMeta::empty(1, "log-1")
            };
            if stamp.principal == "reserved:owner" && !self.world.defects.head_sender_owner_absent {
                head = head.with_sender(cortexkit_role_llm_runner::read::HeadSender::for_owner(
                    self.head_supported_modes(),
                ));
            }
            if self.world.serves(groups::SESSION_USAGE) {
                head = head.with_model(cortexkit_role_llm_runner::read::HeadModel::new(
                    FAKE_PROVIDER,
                    FAKE_MODEL,
                ));
            }
            if self.world.defects.head_sender_omitted {
                head.sender = None;
            }
            // Isolate the retry-metadata fault from the general empty-head case.
            if self.world.defects.head_error_on_fresh && session.contains("head-error-ordinary") {
                head = head.with_last_run_error(
                    cortexkit_role_llm_runner::read::LastRunError::new("transient"),
                );
            }
            if let Some(since_ms) = self.world.defects.head_backup_since_ms {
                if session.starts_with("cf-head-backup-") {
                    head =
                        head.with_backup(cortexkit_role_llm_runner::head_backup::HeadBackup::new(
                            cortexkit_role_llm_runner::head_backup::states::STOPPED,
                            since_ms,
                        ));
                }
            }
            if let Some(until) = self.world.defects.head_fallback_until {
                if session.starts_with("cf-head-fallback-") {
                    head = head.with_fallback(cortexkit_role_llm_runner::read::HeadFallback::new(
                        "example/requested",
                        "example/alternate",
                        1,
                        until,
                    ));
                }
            }
            return respond(head);
        };
        if sess.expired_at.is_some() && self.world.retention_defect == RetentionDefect::Empty {
            return respond(HeadMeta::empty(1, "log-1"));
        }
        if sess.opened_by_adopt
            && sess.messages.is_empty()
            && self.world.defects.adopt_open == Some("unknown_until_message")
        {
            return refuse(errors::UNKNOWN_SESSION, None);
        }
        let mut head = HeadMeta::new(
            sess.history_version,
            sess.incarnation.clone().unwrap_or_else(|| "log-1".into()),
            sess.first_ordinal,
            sess.last_activity,
        )
        .with_head(cursor(session, sess.events.len()))
        .with_history_version(sess.history_version);
        if let Some(incarnation) = &sess.incarnation {
            head = head.with_incarnation(incarnation);
        }
        let caller = if self.world.defects.head_sender_ignores_caller {
            sess.senders
                .first()
                .map(|s| s.module.as_str())
                .unwrap_or(&stamp.principal)
        } else {
            &stamp.principal
        };
        let supported = self.head_supported_modes();
        if caller == sess.owner {
            if !self.world.defects.head_sender_owner_absent {
                head = head.with_sender(cortexkit_role_llm_runner::read::HeadSender::for_owner(
                    supported,
                ));
            }
        } else if let Some(sender) = sess
            .senders
            .iter()
            .find(|s| s.module == sender_module(caller))
        {
            head = head.with_sender(cortexkit_role_llm_runner::read::HeadSender::new(
                supported
                    .into_iter()
                    .filter(|m| {
                        m != "idle_start"
                            || sender.idle_start
                            || self.world.defects.head_sender_a_idle_start
                    })
                    .collect(),
                sender.interrupt,
            ));
        } else if self.world.defects.head_sender_grant_for_unnamed_caller {
            head = head.with_sender(cortexkit_role_llm_runner::read::HeadSender::for_owner(
                supported,
            ));
        }
        if self.world.serves(groups::SESSION_USAGE) || self.world.serves(groups::HEAD_SELECTION) {
            let original =
                cortexkit_role_llm_runner::read::HeadModel::new(FAKE_PROVIDER, FAKE_MODEL);
            head = head.with_model(if self.world.defects.head_model_from_plan {
                original
            } else {
                sess.head_model.clone().unwrap_or(original)
            });
            if self.world.serves(groups::HEAD_SELECTION) && sess.pending_head_model.is_none() {
                head.service_tier = sess
                    .plan_model
                    .as_ref()
                    .and_then(|model| model.service_tier)
                    .filter(|tier| !tier.is_standard())
                    .map(|tier| tier.as_str().into());
            }
            if let Some(mut usage) = sess.session_usage.clone() {
                if self.world.defects.session_usage_sum_wrong {
                    usage.totals = sess.runs.last().unwrap().usage.clone();
                }
                if self.world.defects.session_usage_since_wrong {
                    usage.since = "not-the-first-run".into();
                }
                if self.world.defects.session_usage_unknown_zero {
                    usage.totals.reasoning_tokens = Some(0);
                    for model in &mut usage.totals.by_model {
                        model.reasoning_tokens = Some(0);
                    }
                }
                head = head.with_usage(usage);
            }
        }
        if self.world.defects.head_model_variant_conflict {
            let mut model =
                cortexkit_role_llm_runner::read::HeadModel::new(FAKE_PROVIDER, FAKE_MODEL)
                    .with_variant("high");
            model.default_variant = Some("xhigh".into());
            head = head.with_model(model);
        }
        if self.world.serves(groups::ATTACHMENTS) {
            let accepts = sess.attachment_accepts.unwrap_or(true);
            head = head.with_input(
                cortexkit_role_llm_runner::read::HeadInput::new(if accepts { "yes" } else { "no" })
                    .with_modalities(if accepts {
                        vec!["text".into(), "image".into(), "document".into()]
                    } else {
                        vec!["text".into()]
                    })
                    .with_mime_types(if accepts {
                        vec!["image/png".into(), "application/pdf".into()]
                    } else {
                        vec![]
                    }),
            );
        }
        if let Some(cut) = history::head_cut(sess, &self.world.defects) {
            head = head.with_cut(cut);
        }
        if let Some(cut) = &sess.moved_head {
            head = head.with_cut(cut.clone());
        }
        if let Some(last) = sess.messages.last() {
            head = head.with_last_ordinal(last.ordinal);
        }
        if sess.imported && self.world.serves(groups::SESSION_RETENTION) {
            let decode = "a runner's own policy decodes";
            head = head.with_retention_policy(
                serde_json::from_value(json!({
                    "keep": "forever", "archive_after_days": 0, "backup": true,
                    "request_dumps": false,
                }))
                .expect(decode),
                serde_json::from_value(json!({ "source": "runner" })).expect(decode),
            );
        }
        head.history_intake = history_intake::state(&self.world, session, sess.intake_finished);
        if self.world.serves(groups::SEALED_HISTORY) {
            head = sealed_formats::head(self, head);
        }
        head.plan_reply = turn_end_stamp::plan_reply(self, sess);
        let import_run = match self.world.adopt_import_fault() {
            Some("import_as_ended_run") => Some("completed"),
            Some("import_as_active_run") => Some("active"),
            _ => None,
        };
        if let Some(state) =
            import_run.filter(|_| sess.runs.is_empty() && head.last_ordinal.is_some())
        {
            head = head.with_last_run_state(LastRunState {
                run_id: format!("import-{session}"),
                awaits: None,
                state: state.into(),
                reason: None,
                resume_not_before_ms: None,
            });
        }
        if let Some(run) = sess.runs.last() {
            head = head.with_last_run_state(LastRunState {
                run_id: run.run_id.clone(),
                awaits: if self.world.defects.awaits_head_disagrees && run.awaits.is_some() {
                    let mut wait = run.awaits.clone().unwrap();
                    wait.since_ms += 1;
                    Some(wait)
                } else {
                    run.awaits.clone()
                },
                state: if self.world.held_paused
                    && sess.retention.is_some()
                    && run.state == "active"
                {
                    "paused".into()
                } else {
                    run.state.clone()
                },
                reason: sess
                    .ceiling_wait
                    .as_ref()
                    .filter(|(waiting, _)| *waiting == run.run_id)
                    .map(|_| cortexkit_role_llm_runner::RUN_REASON_CONTEXT_CEILING_WAIT.to_owned())
                    .or_else(|| run.reason.clone()),
                resume_not_before_ms: None,
            });
            if let Some(spend_limit) = &run.spend_limit {
                head = head.with_last_run_spend_limit(
                    serde_json::from_value(spend_limit.clone()).unwrap(),
                );
            }
            if let Some(stamp) = self.head_stamp(sess) {
                head = head.with_last_run_rich_ui(stamp);
            }
            head.last_run_reply_method = if reply_method::fault(self) == Some("head_from_step") {
                sess.messages
                    .iter()
                    .rev()
                    .find(|message| {
                        message.run_id == run.run_id && message.body["role"] == "assistant"
                    })
                    .map_or(run.last_reply_method, |message| message.reply_method)
            } else {
                run.last_reply_method
            };
            if run.state == "error" && !self.world.defects.head_error_omitted {
                if let Some(error) = &run.error {
                    let mut summary = cortexkit_role_llm_runner::read::LastRunError::new(
                        error["class"].as_str().unwrap(),
                    );
                    if let Some(code) = error["provider_code"]
                        .as_str()
                        .filter(|_| !self.world.defects.head_error_provider_code_omitted)
                    {
                        summary = summary.with_provider_code(code);
                    }
                    if let Some(cause) = error["cause"].as_str() {
                        summary = summary.with_cause(cause);
                    }
                    if self.world.defects.head_error_cause_wrong {
                        summary = summary.with_cause("model_list_replaced");
                    }
                    if let Some(delay) = error["retry_after_secs"].as_f64() {
                        let delay = if self.world.defects.head_error_retry_rounded {
                            delay.round()
                        } else {
                            delay
                        };
                        if let Some(delay) =
                            cortexkit_role_llm_runner::read::RetryAfterSecs::new(delay)
                        {
                            summary = summary.with_retry_after_secs(delay);
                        }
                    }
                    if let Some(reset) = error["resets_at_ms"].as_u64() {
                        summary = summary.with_resets_at_ms(reset);
                    }
                    if self.world.defects.head_error_class_wrong {
                        summary.class = "permanent".into();
                    }
                    if self.world.defects.head_error_provider_code_wrong {
                        summary.provider_code = Some("account_selection_final".into());
                    }
                    if self.world.defects.head_error_reset_wrong {
                        summary.resets_at_ms = Some(1);
                    }
                    head = head.with_last_run_error(summary);
                    if self.world.defects.head_error_on_paused {
                        head.last_run_state.as_mut().unwrap().state = "paused".into();
                    }
                    if self.world.defects.head_error_without_state {
                        head.last_run_state = None;
                    }
                }
            }
        }
        if self.world.defects.head_sender_omitted
            || (sess.opened_by_adopt && self.world.defects.adopt_open == Some("omit_sender_grant"))
        {
            head.sender = None;
        }
        if self.world.defects.head_error_on_completed
            && head
                .last_run_state
                .as_ref()
                .is_some_and(|run| run.state == "completed")
        {
            head = head.with_last_run_error(cortexkit_role_llm_runner::read::LastRunError::new(
                "transient",
            ));
        }
        head = wait_for_account::with_waiting_send(&self.world, sess, head);
        respond(head)
    }

    fn head_supported_modes(&self) -> Vec<String> {
        let Reply::Response(mut value) = self.describe(&json!({})) else {
            unreachable!()
        };
        // Mode selection does not use harness facts. A malformed outward
        // declaration must reach the conformance case, not panic inside the fake.
        value.as_object_mut().unwrap().remove("harnesses");
        let describe: RoleDescribe = serde_json::from_value(value).unwrap();
        [
            Mode::ToolResult,
            Mode::TurnSystem,
            Mode::TurnSystemCleared,
            Mode::Steer,
            Mode::IdleStart,
        ]
        .into_iter()
        .filter(|mode| mode.is_declared_by(&describe))
        .map(|mode| mode.as_str().to_owned())
        .collect()
    }

    fn run_result(&self, session: &str, params: Value) -> Reply {
        if let Some(reply) = not_delivered::run_result(self, session, &params) {
            return reply;
        }
        let request: RunResultRequest = match serde_json::from_value(params.clone()) {
            Ok(request) => request,
            Err(_) => {
                return invalid(&unknown_field(&params, &["run_id"]).unwrap_or("run_id".into()))
            }
        };
        let sessions = self.sessions.lock().unwrap();
        let Some(run) = sessions.get(session).and_then(|s| s.run(&request.run_id)) else {
            return refuse(errors::UNKNOWN_RUN, None);
        };
        let sealed_late = run.state != "active"
            && self
                .world
                .late_seal_reads
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
        if sealed_late {
            return respond(RunResult::new(&run.run_id, "active"));
        }
        let mut result = RunResult::new(
            &run.run_id,
            if self.world.held_paused
                && sessions[session].retention.is_some()
                && run.state == "active"
            {
                "paused"
            } else {
                &run.state
            },
        );
        if run.state == "completed" {
            let ordinal = run.final_ordinal.unwrap_or_default();
            let sess = &sessions[session];
            let message = &sess.messages[(ordinal - sess.base) as usize];
            result = result.with_final_message(FinalMessage {
                ordinal,
                mid: message.mid.clone(),
                text: run.final_text.clone().unwrap_or_default(),
            });
        }
        if let Some(reason) = &run.reason {
            result = result.with_reason(reason);
        }
        let directive_defect = self.world.defects.directives;
        let requested =
            !run.directives.is_empty() || directive_defect == DirectiveDefect::Unrequested;
        let evaluate = run.state == "completed"
            || (directive_defect == DirectiveDefect::MaxSteps && run.state == "max_steps")
            || (directive_defect == DirectiveDefect::Cancelled && run.state == "cancelled");
        if self.world.serves(groups::TURN_DIRECTIVES) && requested && evaluate {
            let text = sessions[session]
                .messages
                .iter()
                .rev()
                .find(|message| message.run_id == run.run_id && message.body["parts"].is_array())
                .map(|message| {
                    message.body["parts"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str())
                        .collect::<String>()
                })
                .unwrap_or_default();
            if let Some(parsed) = cortexkit_role_llm_runner::directives::parse_trailing(&text) {
                let suppress = match directive_defect {
                    DirectiveDefect::In => {
                        text.ends_with("<wake in=\"90s\"/>")
                            && run.state == "completed"
                            && !run.directives.is_empty()
                    }
                    DirectiveDefect::Note => text.ends_with("</wake>"),
                    DirectiveDefect::Off => text.ends_with("<wake off/>"),
                    _ => false,
                };
                if !suppress {
                    result = result.with_directives(vec![parsed.into()]);
                }
            }
        }
        if let Some(error) = &run.error {
            result = result.with_error(serde_json::from_value(error.clone()).unwrap());
        }
        if run.state == "error" {
            result.awaits = run.awaits.clone();
            if self.world.defects.awaits_wrong_ending {
                result.awaits.as_mut().unwrap().party =
                    cortexkit_role_llm_runner::awaits::AwaitParty::Runner;
            }
        }
        if let Some(spend_limit) = &run.spend_limit {
            result.spend_limit = serde_json::from_value(spend_limit.clone()).ok();
        }
        if run.state == "completed" && self.world.defects.awaits_on_completed {
            result.awaits = Some(cortexkit_role_llm_runner::awaits::RunAwaits::new(
                cortexkit_role_llm_runner::awaits::AwaitParty::Nobody,
                1,
            ));
        }
        wait_for_account::plain_run_result(&self.world, session, run, &mut result);
        if let Some(detail) = &run.detail {
            result = result.with_detail(serde_json::from_value(detail.clone()).unwrap());
        }
        if let Some(ceiling) = &run.ceiling {
            result = result.with_context_ceiling(serde_json::from_value(ceiling.clone()).unwrap());
        }
        if let Some(frozen) = &run.structured_output {
            if RunState::parse(&result.state).is_terminal() {
                result = result.with_structured_output(match &run.structured_output_result {
                    Some(output) => serde_json::from_value(output.clone()).unwrap(),
                    None => judge(frozen, None, Vec::new()),
                });
            }
        }
        // Usage on every ended run, and on a running one once a step has
        // completed; `run.status` answers the same.
        if self.world.serves(groups::RUN_USAGE)
            && (RunState::parse(&result.state).is_terminal() || run.usage.steps > 0)
            && spend_declined::report_usage(&self.world, session, run)
        {
            let mut usage = run.usage.clone();
            self.tier_usage(run, &mut usage);
            if self.world.defects.stopped_usage_model_omits_estimated
                && usage.stopped_steps.is_some()
            {
                for entry in &mut usage.by_model {
                    entry.estimated = None;
                }
            }
            if self.world.defects.usage_absent_reasoning_as_zero {
                usage.reasoning_tokens.get_or_insert(0);
                for entry in &mut usage.by_model {
                    entry.reasoning_tokens.get_or_insert(0);
                }
            }
            if usage.cache_write_tokens.is_some()
                && (self.world.defects.usage_partial_cache_write_split
                    || self.world.defects.usage_non_summing_cache_write_split)
            {
                if self.world.defects.usage_model_cache_write_split {
                    for entry in &mut usage.by_model {
                        entry.cache_write_5m_tokens = Some(1);
                        entry.cache_write_1h_tokens = self
                            .world
                            .defects
                            .usage_non_summing_cache_write_split
                            .then_some(entry.cache_write_tokens.unwrap_or(0));
                    }
                } else {
                    usage.cache_write_5m_tokens = Some(1);
                    usage.cache_write_1h_tokens = self
                        .world
                        .defects
                        .usage_non_summing_cache_write_split
                        .then_some(usage.cache_write_tokens.unwrap_or(0));
                }
            }
            result = result.with_usage(usage);
        }
        if self.world.serves(groups::FINISH_REASON) && RunState::parse(&result.state).is_terminal()
        {
            use cortexkit_role_llm_runner::finish::Finish;
            result.finish = run.finish.clone();
            if self.world.defects.finish_length_as_stop && result.finish == Some(Finish::Length) {
                result.finish = Some(Finish::Stop);
            }
            if self.world.defects.finish_without_model_step && run.usage.steps == 0 {
                result.finish = Some(Finish::Stop);
            }
            if self.world.defects.finish_length_only_with_cap
                && run.max_output_tokens.is_none()
                && result.finish == Some(Finish::Length)
            {
                result.finish = Some(Finish::Stop);
            }
        }
        if self.world.defects.media == Some("frame_context_stop")
            && session.starts_with("cf-media-")
        {
            let mut body = serde_json::to_value(result).unwrap();
            body["final_step_finish_reason"] = json!("model_context_window_exceeded");
            return respond(body);
        }
        respond(result)
    }

    /// `run.status`: the `run.result` answer, plus the waiting reason and
    /// deadline of a run held at the context ceiling or on a rewrite ride.
    fn run_status(&self, session: &str, params: Value) -> Reply {
        let run_id = params["run_id"].as_str().unwrap_or_default().to_owned();
        let mut reply = self.run_result(session, params);
        if let Reply::Response(body) = &mut reply {
            if let Some(wait) = self
                .sessions
                .lock()
                .unwrap()
                .get(session)
                .and_then(|sess| sess.run(&run_id))
                .filter(|run| run.state == "active" || run.state == "paused")
                .and_then(|run| run.awaits.clone())
            {
                body["awaits"] = json!(wait);
            }
            if self.world.defects.awaits_malformed {
                body["awaits"] = json!({"party":"runner","since_ms":1,"attempt":0});
            }
            if self.world.defects.finish_status_omitted && body["usage"]["steps"] == 2 {
                body.as_object_mut().unwrap().remove("finish");
            }
            let held = self.held_status(session, &run_id);
            if self.world.serves(groups::STEP_LIVENESS)
                && body["state"] == "active"
                && self.world.held_models.lock().unwrap().get(session) == Some(&run_id)
            {
                let at_ms = self.world.now();
                body["step"] =
                    json!({"phase":"awaiting_response", "idle_deadline_ms":at_ms + 30_000});
                if !self.world.defects.step_liveness_missing_deadline {
                    body["step"]["content_deadline_ms"] = json!(at_ms + 120_000);
                }
            }
            if !held.is_empty() {
                body["held_calls"] = json!(held);
                body["reason"] = json!("tool_held");
            }
            let (ceiling, ride) = self
                .sessions
                .lock()
                .unwrap()
                .get(session)
                .map(|sess| (sess.ceiling_wait.clone(), None))
                .unwrap_or_default();
            for (wait, reason) in [
                (
                    ceiling,
                    cortexkit_role_llm_runner::RUN_REASON_CONTEXT_CEILING_WAIT,
                ),
                (ride, cortexkit_role_llm_runner::RUN_REASON_COMPACTION_WAIT),
            ] {
                if let Some((_, deadline)) = wait.filter(|(run, _)| *run == run_id) {
                    body["reason"] = json!(reason);
                    body["deadline_ms"] = json!(deadline);
                    if self.world.defects.awaits_wrong_deadline {
                        body["awaits"]["deadline_ms"] = json!(deadline + 1);
                    }
                }
            }
        }
        reply
    }

    /// `send.status`: the answer a re-send of the caller's `send_id` would
    /// get, read from the session's records, writing nothing.
    fn send_status(&self, stamp: &RouteStamp, session: &str, params: &Value) -> Reply {
        if let Some(field) = unknown_field(params, &["send_id"]) {
            return invalid(&field);
        }
        let request: cortexkit_role_llm_runner::send_status::SendStatusRequest =
            match serde_json::from_value(params.clone()) {
                Ok(request) => request,
                Err(_) => return invalid("send_id"),
            };
        let Some(sess) = self.sessions.lock().unwrap().get(session).cloned() else {
            return refuse(errors::UNKNOWN_SEND, None);
        };
        let id = format!("{} {}", stamp.principal, request.send_id);
        if let Some(record) = sess.pre_delivery.get(&id) {
            return respond(&record["reply"]);
        }
        let predecessor_key = if self.world.defects.succession == Some("status_hidden") {
            None
        } else {
            cortexkit_role_llm_runner::sender_succession::predecessor(
                &sess.senders,
                sender_module(&stamp.principal),
            )
            .map(|p| format!("{p} {}", request.send_id))
        };
        if let Some(queued) = predecessor_key
            .as_ref()
            .and_then(|key| sess.ordered.get(key))
            .or_else(|| sess.ordered.get(&id))
        {
            if self.world.defects.send_status_pending_after_restart
                && self.replayed.load(Ordering::SeqCst)
                && queued.state == "delivered"
            {
                return respond(SendReply::new("pending").with_submission_id(&queued.send_id));
            }
            return self.ordered_answer(session, &sess, queued, OrderedAnswer::Status);
        }
        match sess.sends.get(&request.send_id) {
            // The status path alone forgets the receipt the send's reply
            // carried, so a case must read both to catch it.
            Some(send)
                if session.starts_with(IMMEDIATE_SEND_SESSION)
                    && self.world.defects.send_turn_receipt
                        == Some(SendTurnReceipt::ImmediateStatusOmitted) =>
            {
                let run = sess.run(&send.run_id).expect("a send's run exists");
                let reply = if run.state == "active" {
                    SendReply::new("active")
                } else {
                    SendReply::new("finished").with_reason(&run.state)
                };
                respond(reply.with_run_id(&run.run_id))
            }
            Some(send)
                if request.send_id.starts_with("cf-shutdown-send-")
                    && self.world.defects.shutdown_send_awaits == Some("retained") =>
            {
                respond(
                    SendReply::new(send_states::PENDING)
                        .with_submission_id(&request.send_id)
                        .with_run_id(&send.run_id)
                        .with_send_awaits(RunAwaits::runner_restart(1_000, 61_000)),
                )
            }
            Some(send) => self.send_reply(session, send),
            None => refuse(errors::UNKNOWN_SEND, None),
        }
    }

    /// Record a still-pending `delivery_order` submission's withdrawal in the
    /// fake log.
    fn retract(&self, stamp: &RouteStamp, session: &str, params: Value) -> Result<Reply, Killed> {
        if let Some(reply) = wait_for_account::retract_fault(&self.world, session, &params) {
            return Ok(reply);
        }
        let caller = if self.world.defects.retract_identity_from_request {
            params["sender"].as_str().unwrap_or(&stamp.principal)
        } else {
            &stamp.principal
        };
        let caller = caller.to_owned();
        let request: RetractRequest = match serde_json::from_value(params) {
            Ok(request) => request,
            Err(_) => return Ok(invalid("submission_id")),
        };
        let Some(sess) = self.sessions.lock().unwrap().get(session).cloned() else {
            return Ok(respond(RetractReply::NotPending));
        };
        let own_submission = sess.ordered.iter().find(|(_, queued)| {
            queued.send_id == request.submission_id
                && !queued.sender.is_empty()
                && queued.sender == caller
        });
        let sender_admitted = self.world.serves(groups::RETRACT_OWN_SEND)
            && ((own_submission.is_some() && !self.world.defects.retract_sender_refused)
                || self.world.defects.retract_any_non_owner);
        if sess.owner != stamp.principal && !sender_admitted {
            return Ok(refuse(errors::SCOPE_OWNER_MISMATCH, None));
        }
        let pending = if sess.owner == stamp.principal
            || self.world.defects.retract_unqualified_lookup
            || self.world.defects.retract_any_non_owner
        {
            sess.ordered.iter().find(|(_, queued)| {
                queued.send_id == request.submission_id && queued.state == "pending"
            })
        } else {
            // The authorized sender's entry is also the withdrawal target.
            // A repeat must not fall through to another sender's shared id.
            own_submission.filter(|(_, queued)| queued.state == "pending")
        };
        let Some((id, _)) = pending else {
            return Ok(respond(RetractReply::NotPending));
        };
        self.commit(
            session,
            json!({ "kind": "order_end", "id": id, "state": "retracted" }),
        )?;
        Ok(respond(RetractReply::Retracted))
    }

    fn tool_calls(&self, session: &str, params: &Value) -> Reply {
        use cortexkit_role_llm_runner::tool_calls::{
            outcomes, RunToolCall, ToolCallsPage, ToolCallsRequest,
        };
        if let Some(field) = unknown_field(params, &["run_id", "after", "limit"]) {
            return invalid(&field);
        }
        let request: ToolCallsRequest = match serde_json::from_value(params.clone()) {
            Ok(request) => request,
            Err(_) => return invalid("run_id"),
        };
        if let Err(field) = request.check() {
            return invalid(field);
        }
        let sessions = self.sessions.lock().unwrap();
        let Some(sess) = sessions
            .get(session)
            .filter(|s| s.run(&request.run_id).is_some())
        else {
            return refuse(errors::UNKNOWN_RUN, None);
        };
        let mut calls = Vec::new();
        for message in sess.messages.iter().filter(|m| m.run_id == request.run_id) {
            for (position, key) in message.calls.iter().enumerate() {
                let call = &sess.calls[key];
                let outcome = match (call.intent, call.result) {
                    (true, true) => outcomes::SUCCEEDED,
                    (true, false) => outcomes::INDETERMINATE,
                    (false, true) => outcomes::NOT_EXECUTED,
                    (false, false) => continue,
                };
                let name = message.body["parts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|part| part["type"] == "tool_call" && part["arguments"] == call.arguments)
                    .and_then(|part| part["tool"].as_str())
                    .unwrap_or(SCRIPTED_TOOL);
                let mut listed = RunToolCall::new(
                    &call.tool_call_id,
                    name,
                    call.arguments.clone(),
                    outcome,
                    message.ordinal,
                )
                .with_call_key(key)
                .with_position(
                    if self.world.defects.run_tool_calls_positions_swapped
                        && message.calls.len() == 2
                    {
                        1 - position as u32
                    } else {
                        position as u32
                    },
                );
                if !call.result && self.world.defects.run_tool_calls_open_result_ordinal {
                    listed = listed.with_result_ordinal(message.ordinal);
                }
                if call.intent {
                    listed = listed.with_dispatched_to(TOOL_MODULE);
                }
                if call.result {
                    let stored = if self.world.defects.run_tool_calls_embedded_results {
                        message.body["parts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|part| {
                                part["type"] == "tool_call"
                                    && (part["id"] == call.tool_call_id
                                        || (self.world.defects.tags_marker_only_results
                                            && part.get("id").is_none()
                                            && part["arguments"] == call.arguments))
                            })
                            .and_then(|part| part.get("result"))
                            .map(|result| (message.ordinal, large::encoded_len(result)))
                    } else {
                        sess.messages
                            .iter()
                            .find(|m| {
                                m.body["role"] == "tool"
                                    && (m.body["call_key"] == json!(key)
                                        || (m.body.get("call_key").is_none()
                                            && m.run_id == call.run_id
                                            && m.body["tool_call_id"] == json!(call.tool_call_id)))
                            })
                            .map(|stored| (stored.ordinal, large::encoded_len(&stored.body)))
                    };
                    if let Some((ordinal, bytes)) = stored {
                        listed = listed
                            .with_result_bytes(bytes as u64)
                            .with_result_ordinal(ordinal);
                    }
                }
                calls.push(listed);
            }
        }
        if self.world.defects.run_tool_calls_reversed {
            calls.reverse();
        }
        let from = match request.after.as_deref().map(str::parse::<usize>) {
            None => 0,
            Some(Ok(after)) if after <= calls.len() => after,
            Some(_) => return invalid(cortexkit_role_llm_runner::tool_calls::AFTER_FIELD),
        };
        let limit = request.limit.unwrap_or(DEFAULT_LIMIT).min(MAXIMUM_LIMIT) as usize;
        let end = (from + limit).min(calls.len());
        let mut page = ToolCallsPage::new(&request.run_id, calls[from..end].to_vec());
        if end < calls.len() {
            page = page.with_next(end.to_string());
        }
        respond(page)
    }

    fn subscribe(&self, session: &str, params: Value) -> SubscribeOutcome {
        if self.world.defects.subscribe_malformed_from_accepted
            && params.get("from").is_some_and(|from| {
                !from.is_null() && !from.is_object() && from != "start" && from != "live"
            })
        {
            return SubscribeOutcome::Events(Vec::new());
        }
        if self.world.serves(groups::LIVE_EVENTS) {
            return self.live_subscribe(session, params);
        }
        let request: SubscribeRequest = match serde_json::from_value(params) {
            Ok(request) => request,
            Err(_) => {
                let Reply::Error(error) = invalid("from") else {
                    unreachable!()
                };
                return SubscribeOutcome::Refused(error);
            }
        };
        let sessions = self.sessions.lock().unwrap();
        let events = sessions
            .get(session)
            .map(|s| s.events.clone())
            .unwrap_or_default();
        let after = match request.attach_point() {
            SubscribeFrom::Start => 0,
            SubscribeFrom::Live => events.len(),
            SubscribeFrom::After(position) => {
                if let Err(error) = check_subscribe_cursor(
                    &position,
                    session,
                    events.len(),
                    self.world.defects.subscribe_foreign_cursor_invalid_params,
                ) {
                    return SubscribeOutcome::Refused(error);
                }
                position["seq"].as_u64().unwrap() as usize
            }
        };
        SubscribeOutcome::Events(
            events
                .iter()
                .enumerate()
                .skip(after)
                .flat_map(|(index, kind)| {
                    if kind == history_intake::COMPLETION {
                        return vec![json!(history_intake::completion_frame(&self.world, cursor(session, index + 1)))];
                    }
                    let mut control =
                        json!({ "kind": "control", "cursor": cursor(session, index + 1), "record": kind });
                    if let Some(body) = sessions
                        .get(session)
                        .and_then(|s| s.held_status_events.get(&index))
                    {
                        control.as_object_mut().unwrap().extend(body.clone());
                    }
                    vec![json!({ "kind": "display", "delta": kind }), control]
                })
                .collect(),
        )
    }
}

/// What the scripted model receives for a request of a run with the frozen
/// structured-output request `frozen`, rendered only from frozen data.
fn observe_request(tools: &[String], frozen: Option<&Value>) -> ModelRequestObservation {
    let mut offered = tools.to_vec();
    let Some(frozen) = frozen else {
        return ModelRequestObservation::new(offered);
    };
    if frozen["mode"] == "submit_tool" {
        offered.push(SUBMIT_RESULT_TOOL.into());
        ModelRequestObservation::new(offered).with_submit_result_schema(frozen["schema"].clone())
    } else {
        ModelRequestObservation::new(offered).with_final_text_schema(frozen["schema"].clone())
    }
}

/// The structured output of a run with the frozen request `frozen`.
/// `produced` is `None` when no value was produced, `Some(Err)` when the
/// final text was not JSON.
fn judge(
    frozen: &Value,
    produced: Option<Result<Value, ()>>,
    skipped: Vec<SkippedSibling>,
) -> StructuredOutputResult {
    let mode = frozen["mode"].as_str().unwrap_or_default();
    let enforcement = frozen["enforcement"].as_str().unwrap_or_default();
    let (validation, value, errors) = match produced {
        None => ("absent", None, Vec::new()),
        Some(Err(())) => ("failed", None, vec![": not valid JSON".to_owned()]),
        Some(Ok(value)) => {
            let mut errors = Vec::new();
            validate(&frozen["schema"], &value, "", &mut errors);
            let validation = if errors.is_empty() {
                "passed"
            } else {
                "failed"
            };
            (validation, Some(value), errors)
        }
    };
    let mut output = StructuredOutputResult::new(mode, enforcement, validation);
    if let Some(reason) = frozen["reason"].as_str() {
        output = output.with_reason(reason);
    }
    if let Some(value) = value {
        output = output.with_value(value);
    }
    if !errors.is_empty() {
        output = output.with_errors(errors);
    }
    if mode == "submit_tool" {
        output = output.with_skipped_siblings(skipped);
    }
    output
}

/// The few JSON Schema keywords the suite's schemas use: `type`,
/// `properties` and `required`. A real runner uses a full draft 2020-12
/// validator.
fn validate(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    if let Some(wanted) = schema["type"].as_str() {
        let matches = match wanted {
            "object" => value.is_object(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "array" => value.is_array(),
            "null" => value.is_null(),
            _ => true,
        };
        if !matches {
            errors.push(format!("{path}: expected {wanted}"));
            return;
        }
    }
    let Some(members) = value.as_object() else {
        return;
    };
    for (name, property) in schema["properties"].as_object().into_iter().flatten() {
        if let Some(member) = members.get(name) {
            validate(property, member, &format!("{path}/{name}"), errors);
        }
    }
    for name in schema["required"].as_array().into_iter().flatten() {
        if let Some(name) = name.as_str().filter(|name| !members.contains_key(*name)) {
            errors.push(format!("{path}: missing required member {name}"));
        }
    }
}

/// The opaque position after the `seq`-th durable event.
/// The answer to a `delivery_order` send, or its re-send: `pending` while
/// queued; once delivered, the state of the run that carried it, that run,
/// and how it went in; otherwise its terminal state. With
/// `Defects::delivered_steer_without_run_id` set while the runner declares
/// `run_ops`, a steer's answer leaves the run out. Without `run_ops`, a `step`
/// receipt also omits `run_id` by design.
///
/// `fault` is the deliberately wrong receipt this answer gives, if any.
fn ordered_reply(
    defects: &Defects,
    run_ops: bool,
    sess: &Sess,
    queued: &Queued,
    fault: Option<SendTurnReceipt>,
) -> Reply {
    match (queued.state.as_str(), &queued.delivery) {
        ("not_delivered", _) if sess.billing_refused => respond(
            SendReply::new("not_delivered")
                .with_reason(queued.not_delivered_reason.as_deref().unwrap_or_default()),
        ),
        ("pending", _) if fault == Some(SendTurnReceipt::SteerStepBeforeDelivery) => respond(
            SendReply::new("pending")
                .with_submission_id(&queued.send_id)
                .with_delivered(
                    Delivered::new(delivered_as::STEP)
                        .with_ref(format!("early-{}", queued.send_id)),
                ),
        ),
        ("pending", _) => respond(SendReply::new("pending").with_submission_id(&queued.send_id)),
        ("delivered", Some(delivery)) => {
            let reply = match sess.run(&delivery.run_id) {
                Some(run) if run.state == "active" => SendReply::new("active"),
                Some(run) => SendReply::new("finished").with_reason(&run.state),
                None => SendReply::new("finished"),
            };
            let omit_run_id = delivery.r#as == delivered_as::STEP
                && (!run_ops || defects.delivered_steer_without_run_id);
            let reply = if omit_run_id {
                reply
            } else {
                reply.with_run_id(&delivery.run_id)
            };
            let earlier_turn_ref = matches!(
                fault,
                Some(SendTurnReceipt::ResendEarlierRun | SendTurnReceipt::StatusEarlierRun)
            );
            if fault == Some(SendTurnReceipt::IdleStartOmitted)
                && delivery.r#as == delivered_as::TURN
            {
                return respond(reply);
            }
            let reference = if earlier_turn_ref && delivery.r#as == delivered_as::TURN {
                &sess.runs[0].run_id
            } else {
                &delivery.r#ref
            };
            let mut delivered = Delivered::new(delivery.r#as).with_ref(reference);
            if let Some(message) = sess.messages.iter().find(|message| {
                message
                    .notices
                    .iter()
                    .any(|ride| ride.send_id == queued.send_id && ride.sender == queued.sender)
            }) {
                delivered.call_key = message.body["call_key"].as_str().map(str::to_owned);
            }
            respond(reply.with_delivered(delivered))
        }
        ("delivered", None) => respond(SendReply::new("finished")),
        (other, _) => respond(SendReply::new(other)),
    }
}

/// The defect's rendering: slot values substituted with no check at all.
fn unchecked_render(templates: &[order::Template], template: &order::TemplateUse) -> String {
    let Some(found) = templates.iter().find(|t| t.id == template.id) else {
        return String::new();
    };
    let mut text = found.text.clone();
    for (name, value) in &template.slots {
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        text = text.replace(&format!("{{{name}}}"), &value);
    }
    text
}

fn check_subscribe_cursor(
    position: &Map<String, Value>,
    session: &str,
    high_water: usize,
    wrong_code: bool,
) -> Result<(), ErrorBody> {
    let malformed = position.get("seq").and_then(Value::as_u64).is_none()
        || position.get("session").and_then(Value::as_str).is_none()
        || position.get("sub").is_some_and(|sub| !sub.is_u64())
        || position
            .keys()
            .any(|key| !matches!(key.as_str(), "seq" | "session" | "sub"));
    let refusal = if malformed {
        Some(invalid("from"))
    } else if position["session"] != session
        || position["seq"].as_u64().unwrap() > high_water as u64
    {
        Some(if wrong_code {
            invalid("from")
        } else {
            refuse(errors::CURSOR_EXPIRED, None)
        })
    } else {
        None
    };
    match refusal {
        Some(Reply::Error(error)) => Err(error),
        None => Ok(()),
        _ => unreachable!(),
    }
}

fn cursor(session: &str, seq: usize) -> Map<String, Value> {
    let mut position = Map::new();
    position.insert("seq".into(), json!(seq));
    position.insert("session".into(), json!(session));
    position
}

/// The first member of `params` not in `allowed`.
fn unknown_field(params: &Value, allowed: &[&str]) -> Option<String> {
    params
        .as_object()?
        .keys()
        .find(|key| !allowed.contains(&key.as_str()))
        .cloned()
}

pub struct FakeHandle(Arc<Module>);

impl FakeHandle {
    fn stop(&self, zero_drain: bool) -> Result<(), Killed> {
        if self.0.alive.load(Ordering::SeqCst) {
            let unanswered: Vec<_> = self
                .0
                .sessions
                .lock()
                .unwrap()
                .iter()
                .flat_map(|(name, sess)| {
                    sess.calls
                        .iter()
                        .filter(|(_, call)| {
                            call.intent
                                && !call.result
                                && sess
                                    .runs
                                    .iter()
                                    .any(|run| run.run_id == call.run_id && run.state == "active")
                        })
                        .map(move |(key, call)| (name.clone(), call.run_id.clone(), key.clone()))
                })
                .collect();
            let mut seals = BTreeSet::new();
            for (session, run, key) in unanswered {
                if !zero_drain {
                    self.0.commit(
                        &session,
                        json!({"kind":"result", "call_key":key,
                        "content":null, "reason":errors::tool_result_reasons::OUTCOME_UNKNOWN,
                        "recorded_at_drain":true}),
                    )?;
                }
                if zero_drain || self.0.world.defects.interrupt_after_draining {
                    seals.insert((session, run));
                }
            }
            for (session, run) in seals {
                let reason = (self.0.world.serves(groups::INTERRUPT_REASON)
                    && !self.0.world.defects.interrupt_shutdown_reason_missing)
                    .then_some(cortexkit_role_llm_runner::run::interrupt_reasons::RUNNER_SHUTDOWN);
                self.0.commit(&session, json!({"kind":"terminal", "run_id":run, "state":"interrupted", "reason":reason}))?;
            }
        }
        self.0.alive.store(false, Ordering::SeqCst);
        Ok(())
    }
}

impl Drop for FakeHandle {
    fn drop(&mut self) {
        let _ = self.stop(false);
    }
}

pub struct FakeRoute {
    module: Arc<Module>,
    session: String,
    stamp: RouteStamp,
    refusal_consumer: Option<bool>,
    billing_without_scope: bool,
    billing_route_generation: u64,
}

#[async_trait]
impl RunnerRoute for FakeRoute {
    async fn request(&self, method: &str, params: Value) -> Result<Reply, RouteFailure> {
        if self.billing_route_generation
            != self
                .module
                .world
                .billing_route_generation
                .load(Ordering::SeqCst)
        {
            return Err(RouteFailure::new(
                "the service closed this route when the billing scope changed",
            ));
        }
        if let Some(reply) = billing_owner::unscoped(self, method, &params)? {
            return Ok(reply);
        }
        if billing_owner::refuse_paid(self, method)
            .map_err(|Killed| RouteFailure::new("the module was killed"))?
        {
            return Ok(refuse(errors::BILLING_OWNER_CHANGED, None));
        }
        if let Some(reply) = refusal_causes::refuse(self, method, &params) {
            return Ok(reply);
        }
        if self.module.world.serves(groups::FORK_ANSWER) {
            if method.starts_with("session.fork_") {
                return fork_answer::request(self, method, params).await;
            }
            if let Some(reply) = fork_answer::validate_plan(method, &params) {
                return Ok(reply);
            }
            if method == ops::SESSION_SEND {
                if let Some(tier) = params["service_tier"].as_str() {
                    self.module
                        .world
                        .fork_ingress
                        .lock()
                        .unwrap()
                        .head_tiers
                        .insert(self.session.clone(), tier.into());
                }
            }
        }
        let world = &self.module.world;
        let case = *world.current_case.lock().unwrap();
        world
            .route_calls
            .lock()
            .unwrap()
            .push((case, method.to_owned()));
        if method == ops::SESSION_HEAD && follows_folder::head_held(self) {
            return Ok(refuse(errors::TRANSIENT, None));
        }
        let mut result = self
            .module
            .handle(&self.stamp, &self.session, method, params.clone());
        if method == ops::SESSION_SEND && follows_folder::checked(world, &self.session, Some(false))
        {
            // The synchronous send handler stopped after the directory check.
            // Resume it with its held decision before exposing a wire reply.
            while follows_folder::checked(world, &self.session, Some(false)) {
                tokio::task::yield_now().await;
            }
            result = self
                .module
                .handle(&self.stamp, &self.session, method, params.clone());
        }
        if method == ops::SESSION_HEAD && matches!(&result, Ok(Reply::Response(_))) {
            follows_folder::acknowledge(self)
                .map_err(|Killed| RouteFailure::new("the module was killed"))?;
        }
        if let Ok(Reply::Response(body)) = &mut result {
            run_reads::hide_account(&self.module, &self.stamp, &self.session, method, body);
            if let Some(polls) = world.defects.send_run_id_pending_polls {
                if let Some(send_id) = params["send_id"].as_str().filter(|id| {
                    id.starts_with("cf-awaits-send-") || id.starts_with("cf-head-error-send-")
                }) {
                    let pending = method == ops::SESSION_SEND
                        || (method == ops::SESSION_SEND_STATUS
                            && world
                                .route_calls
                                .lock()
                                .unwrap()
                                .iter()
                                .rev()
                                .take_while(|(_, call)| call == method)
                                .count()
                                <= polls);
                    if pending {
                        *body = json!({"state": "pending", "submission_id": send_id});
                    }
                }
            }
        }
        if world.defects.succession == Some("late_idle_start")
            && matches!(method, ops::SESSION_HEAD | ops::SESSION_READ)
        {
            // Let the first head poll see the opening run. If the caller reads
            // the transcript instead of continuing to poll, serve the read
            // before the queued send starts.
            let start = {
                let mut deferred = self.module.succession_idle_starts.lock().unwrap();
                if let Some(seen_head) = deferred.get_mut(&self.session) {
                    if *seen_head || method == ops::SESSION_READ {
                        deferred.remove(&self.session);
                        true
                    } else {
                        *seen_head = true;
                        false
                    }
                } else {
                    false
                }
            };
            if start {
                self.module
                    .deliver_idle(&self.session)
                    .map_err(|Killed| RouteFailure::new("the module was killed"))?;
            }
        }
        if world.early_idle_turn_receipt
            && matches!(
                method,
                ops::SESSION_READ | ops::SESSION_HEAD | ops::RUN_RESULT
            )
        {
            // Return the observation made while the turn was active, but let
            // its model call and completion progress before the next read.
            let run_id = {
                let sessions = self.module.sessions.lock().unwrap();
                sessions.get(&self.session).and_then(|sess| {
                    sess.ordered
                        .values()
                        .filter_map(|queued| queued.delivery.as_ref())
                        .find(|delivery| {
                            delivery.r#as == delivered_as::TURN
                                && sess
                                    .run(&delivery.run_id)
                                    .is_some_and(|run| run.state == "active")
                        })
                        .map(|delivery| delivery.run_id.clone())
                })
            };
            if let Some(run_id) = run_id {
                self.module
                    .drive(&self.session, &run_id)
                    .map_err(|Killed| RouteFailure::new("the module was killed"))?;
            }
        }
        if self.module.world.serves(groups::FORK_ANSWER) && matches!(result, Ok(Reply::Response(_)))
        {
            fork_answer::apply_plan(self, method, &params);
        }
        result
    }

    async fn subscribe(&self, params: Value) -> Result<SubscribeOutcome, RouteFailure> {
        if !self.module.alive.load(Ordering::SeqCst) {
            return Err(RouteFailure::new("the module is not running"));
        }
        let mut outcome = self.module.subscribe(&self.session, params);
        if let SubscribeOutcome::Events(events) = &mut outcome {
            for event in events {
                run_reads::hide_account(
                    &self.module,
                    &self.stamp,
                    &self.session,
                    ops::SESSION_SUBSCRIBE,
                    event,
                );
            }
        }
        Ok(outcome)
    }

    async fn observe_message_started(
        &self,
        operation: std::pin::Pin<
            &mut (dyn std::future::Future<Output = Result<Reply, RouteFailure>> + Send),
        >,
    ) -> Result<Option<(Reply, Vec<(Value, Reply)>)>, RouteFailure> {
        message_senders::observe(self, operation).await
    }

    async fn open_subscription(
        &self,
        params: Value,
    ) -> Result<
        Option<Box<dyn cortexkit_role_llm_runner_conformance::OpenSubscription>>,
        RouteFailure,
    > {
        subscribe_lanes::open(self, params)
    }
}

pub struct FakeSubject {
    /// Refuse serialized tool arguments over this many bytes before dispatch.
    pub tool_input_cap: Option<usize>,
    /// Number of calls refused by the tool-input cap, not sent to the provider.
    pub tool_input_refusals: Arc<AtomicUsize>,
    pub call_yield_fixture: Option<CallYieldFixture>,
    /// The hook rule this runner breaks, and the case in whose sessions.
    pub hook_fault: Option<(HookFault, &'static str)>,
    pub keeps_program_data: bool,
    /// Let the kit see the store and `session.entries`, and kill the runner.
    pub hook_views: bool,
    /// The rule of saved outputs this runner breaks, and the case in whose
    /// sessions.
    pub save_fault: Option<(SaveFault, &'static str)>,
    /// Whether the adapter offers a reader, and says where outputs are saved.
    pub save_views: (bool, bool),
    pub notice_yield_group: bool,
    pub sequential_step_tool_calls: bool,
    pub no_user_command_menu: bool,
    /// Declare `held_release` and supply the held-release provider fixture.
    pub held_release_fixture: bool,
    pub fork_peer_errors: bool,
    pub fork_head_key_fixture: bool,
    pub routed_methods: Vec<String>,
    pub follows_account_choice: Option<bool>,
    pub missing_routing_hook: Option<&'static str>,
    pub route_decision_fixture_calls: AtomicUsize,
    pub finish_reason_fixture: bool,
    pub step_limit_fixtures: bool,
    pub model_failure_fixture: bool,
    pub step_event_policy: cortexkit_role_llm_runner::step_events::StepEvents,
    pub incarnation_fixtures: bool,
    pub head_sender_fixtures: bool,
    pub head_sender_group: bool,
    pub output_refs_group: bool,
    pub without_compaction_item: bool,
    /// Declare `call_identity`: display tool calls and live tool events
    /// carry each call's `call_key` and dispatched `schema_pin`.
    pub call_identity_group: bool,
    pub call_outcomes_group: bool,
    /// Declare `rich_ui_stamp`: runs carry their plan's rich UI stamp.
    pub rich_ui_stamp_group: bool,
    pub reply_method_group: bool,
    /// Declare `turn_end_stamp`, which also needs `reply_method_group` and
    /// `Capability::TurnEndWord`.
    pub turn_end_stamp_group: bool,
    /// Whether `prepare_spend_limit` can arm a spending limit (default true).
    pub spend_limit_fixture: bool,
    /// Whether `prepare_account_wait` / `release_account_wait` can drive the
    /// fake's account-admission states (default true).
    pub account_wait_fixture: bool,
    /// Whether the fake refuses a `refuse` send at admission when a
    /// before-start spending limit is already known, rather than accepting
    /// it and ending it `not_delivered`.
    pub spend_limit_refuse_at_send: bool,
    pub upfront_group: bool,
    pub plan_facts_group: bool,
    pub upfront_plan_fixture: bool,
    /// Declare the submit-step variant that permits earlier streamed calls.
    pub submit_streamed_siblings_group: bool,
    /// Fix structured output, present or absent, on the first admitted send.
    pub structured_output_per_session_group: bool,
    /// The adapter can build a plan whose system-text answers declare
    /// stamps (`rich_ui_plan_fields`).
    pub rich_ui_plan_fixture: bool,
    /// The adapter can replan a session's stamp (`replan_rich_ui`).
    pub rich_ui_replan_fixture: bool,
    /// What the adapter answers when a head_at_cursor case asks it to hold a model step.
    pub head_hold_error: Option<&'static str>,
    pub held_calls_group: bool,
    pub descriptor_case: Option<&'static str>,
    pub descriptor_fixtures: bool,
    pub media_refs_output_hook: bool,
    /// Store attachment media in the runner's own schema as a `data:` URL
    /// `file` part, with no digest anywhere in the stored message.
    pub data_url_media: bool,
    /// The tool provider cannot answer an image-only result, so a scripted
    /// call that would carry one carries its default text result instead.
    pub no_image_results: bool,
    /// The first `late_seal_reads` `run.result` reads of an ended run answer
    /// `active`, as if the runner reported the end late.
    pub late_seal_reads: usize,
    pub retention_defect: RetentionDefect,
    pub retention_delete_ms: u64,
    pub held_paused: bool,
    pub advertise_status: bool,
    pub cancel_step_boundary: bool,
    pub defects: Defects,
    pub capabilities: BTreeSet<Capability>,
    pub delivery_order_modes: Option<Vec<String>>,
    pub kill_points: Vec<&'static str>,
    /// Report every kill as a real process kill, which this in-process fake
    /// cannot make. Only for tests of the verdict.
    pub claim_process_kill: bool,
    /// In the retry reply cases, answer the send with `delivered: pending`
    /// and its retries with `unknown`: a legal forward move.
    pub queue_receipt_pending_then_unknown: bool,
    /// Answer every send's first request right after its durable write:
    /// `pending` with the allocated `run_id` and a `submission_id`, as a
    /// `retract` runner does. Retries report the settled run without a
    /// `submission_id`, which the contract allows.
    pub first_answer_pending: bool,
    /// Answer the send that opens a session as pending, without a run id.
    pub pending_opening_send: bool,
    /// Declare `steer_receipt: confirm` (a steer's receipt may be `pending` or
    /// `unknown` until delivery is confirmed) instead of guaranteed delivery,
    /// where every steer receipt is `step` or `turn`.
    pub steer_receipt_confirm: bool,
    /// Exercise the contract's optional receipt on a steer's first answer.
    pub omit_first_steer_receipt: bool,
    /// Supply a final receipt even during the hold, preserving it after release.
    pub early_held_steer_receipt: Option<Delivered>,
    /// Report an idle-start turn's delivery before running its model call.
    /// The first transcript or run-result read observes it active, then
    /// drives it to completion so subsequent observations see the ending.
    pub early_idle_turn_receipt: bool,
    /// How long `pause` waits between the suite's polls. `None` only yields,
    /// so the suite's poll bound passes in no time; a duration makes that
    /// bound real time, as on a runner that polls a live process.
    pub pause_for: Option<Duration>,
    /// Whether the scripted route supports a turn-scoped system message.
    pub turn_system: bool,
    pub turn_system_cleared: bool,
    pub cache_policy_zone: String,
    pub test_route_reports_cache_lifetime: bool,
    pub keep_warm_fixture: bool,
    /// The cache lifetime this fixture's requests carry on their own, reported
    /// through `fixture_cache_lifetime` (a runner using vendor lifetimes).
    pub keep_warm_lifetime: Option<u64>,
    /// This adapter cannot create fetch-plan sessions.
    pub without_plans: bool,
    /// The adapter can give a session host history before its first send
    /// (`seed_host_history`), as a runner over a host that adopted it.
    pub host_prefix_hook: bool,
    /// The adapter can seed finished messages behind a cut
    /// (`seed_session_history`), for the cost case.
    pub seed_hook: bool,
    /// Every session holds this many host entries before the runner's first
    /// numbered message, as on a runner over a host that adopted each
    /// session with history.
    pub host_prefix_everywhere: u64,
    /// The adapter cannot revert a session: `revert_session` errors.
    pub cannot_revert: bool,
    /// The adapter cannot compact a session in its host: `compact_in_host`
    /// errors.
    pub cannot_compact_in_host: bool,
    pub cannot_renumber_output_refs: bool,
    pub cannot_install_output_ref_held: bool,
    pub cannot_complete_output_ref_held: bool,
    /// The host's limit for failed results, which the fake cuts to and
    /// reports through `host_error_limit` when it declares
    /// `tool_result_host_limit`. Claude Code's limit unless a test sets
    /// another.
    pub host_limit: cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit,
    pub host_success_limit: Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit>,
    /// The case the suite is in, as a test's progress callback sets it: the
    /// case's name from its `CaseStarted` until its `CaseFinished`, `None`
    /// between cases. The fake only reads it, to label `route_calls`.
    pub current_case: Arc<Mutex<Option<&'static str>>>,
    /// Every route request the fake received, in order: the `current_case`
    /// when it arrived, and the method.
    pub route_calls: RouteCalls,
    world: Mutex<Option<Arc<World>>>,
    /// Every module started, so a released call reaches the one holding it.
    modules: Mutex<Vec<Arc<Module>>>,
}

/// The capabilities the conforming fake declares: every group it serves,
/// and held tool calls. It leaves `interrupt` and `session_change` undeclared.
pub fn served() -> BTreeSet<Capability> {
    [
        Capability::TranscriptReads,
        Capability::SessionClass,
        Capability::PlanView,
        Capability::RunOps,
        Capability::RunCancel,
        Capability::DispatchAttribution,
        Capability::Streaming,
        // `compaction` requires `tags`, whose ops the group lists.
        Capability::Steer,
        Capability::SendPromote,
        Capability::DeliveryOrder,
        Capability::Queue,
        Capability::Retract,
        Capability::HoldToolCalls,
        Capability::ZeroDrainStop,
        Capability::HoldContextCeiling,
        Capability::HostMetadataChange,
        Capability::RenderedModelInput,
    ]
    .into()
}

/// The kill points the fake can reach.
pub const KILL_POINTS: &[&str] = &[
    points::ADMITTED,
    points::SEND_RECORDED,
    points::STEP_RECORDED,
    points::DISPATCH_INTENT,
    points::TOOL_RESULT_RECORDED,
    points::TERMINAL,
    points::RETENTION_TOMBSTONED,
    points::USER_COMMAND_FORWARDED,
];

impl FakeSubject {
    pub fn new(defects: Defects) -> Self {
        Self {
            tool_input_cap: None,
            tool_input_refusals: Arc::new(AtomicUsize::new(0)),
            call_yield_fixture: None,
            hook_fault: None,
            keeps_program_data: true,
            hook_views: true,
            save_fault: None,
            save_views: (true, true),
            notice_yield_group: false,
            sequential_step_tool_calls: false,
            no_user_command_menu: false,
            held_release_fixture: false,
            fork_peer_errors: true,
            fork_head_key_fixture: true,
            routed_methods: vec!["apikey".into(), "oauth".into()],
            follows_account_choice: Some(true),
            missing_routing_hook: None,
            route_decision_fixture_calls: AtomicUsize::new(0),
            step_event_policy: cortexkit_role_llm_runner::step_events::StepEvents::new(
                "per_attempt",
                "step_ref",
            ),
            held_calls_group: false,
            head_sender_fixtures: false,
            head_sender_group: true,
            incarnation_fixtures: false,
            model_failure_fixture: true,
            finish_reason_fixture: true,
            step_limit_fixtures: false,
            output_refs_group: false,
            without_compaction_item: false,
            call_identity_group: false,
            call_outcomes_group: false,
            rich_ui_stamp_group: false,
            reply_method_group: false,
            turn_end_stamp_group: false,
            spend_limit_fixture: true,
            account_wait_fixture: true,
            spend_limit_refuse_at_send: true,
            upfront_group: false,
            plan_facts_group: false,
            upfront_plan_fixture: true,
            submit_streamed_siblings_group: false,
            structured_output_per_session_group: false,
            rich_ui_plan_fixture: true,
            rich_ui_replan_fixture: true,
            head_hold_error: None,
            descriptor_case: None,
            data_url_media: false,
            descriptor_fixtures: false,
            media_refs_output_hook: false,
            no_image_results: false,
            late_seal_reads: 0,
            retention_defect: RetentionDefect::None,
            retention_delete_ms: RETENTION_DELETE_MS,
            held_paused: false,
            advertise_status: false,
            cancel_step_boundary: true,
            defects,
            capabilities: served(),
            delivery_order_modes: None,
            without_plans: false,
            kill_points: KILL_POINTS.to_vec(),
            claim_process_kill: false,
            queue_receipt_pending_then_unknown: false,
            first_answer_pending: false,
            pending_opening_send: false,
            steer_receipt_confirm: false,
            omit_first_steer_receipt: false,
            early_held_steer_receipt: None,
            early_idle_turn_receipt: false,
            pause_for: None,
            turn_system: true,
            turn_system_cleared: false,
            cache_policy_zone: "Etc/UTC".into(),
            test_route_reports_cache_lifetime: true,
            keep_warm_fixture: false,
            keep_warm_lifetime: None,
            host_prefix_hook: false,
            seed_hook: false,
            host_prefix_everywhere: 0,
            cannot_revert: false,
            cannot_compact_in_host: false,
            cannot_renumber_output_refs: false,
            cannot_install_output_ref_held: false,
            cannot_complete_output_ref_held: false,
            host_limit: cortexkit_role_llm_runner::tool_result_limit::CLAUDE_CODE_TEXT_ERROR_LIMIT,
            host_success_limit: None,
            current_case: Arc::new(Mutex::new(None)),
            route_calls: Arc::new(Mutex::new(Vec::new())),
            world: Mutex::new(None),
            modules: Mutex::new(Vec::new()),
        }
    }

    /// The shared world, built on first use from the configuration as it
    /// stands then.
    fn world(&self) -> Arc<World> {
        self.world
            .lock()
            .unwrap()
            .get_or_insert_with(|| {
                Arc::new(World {
                    post_tool_hooks: post_tool_hooks::State::new(
                        self.hook_fault,
                        self.keeps_program_data,
                    ),
                    saved_output: saved_output::State::new(self.save_fault),
                    pre_delivery_next: Mutex::new(BTreeMap::new()),
                    pre_step_refusals: Mutex::new(BTreeSet::new()),
                    spend_limits: Mutex::new(BTreeMap::new()),
                    decline_budget_peers: Mutex::new(BTreeMap::new()),
                    spend_checks: Mutex::new(BTreeMap::new()),
                    unsettled_checks: Mutex::new(BTreeMap::new()),
                    wait_account: Mutex::new(wait_for_account::Fixture::default()),
                    spend_limit_refuse_at_send: self.spend_limit_refuse_at_send,
                    tool_input_cap: self.tool_input_cap,
                    tool_input_refusals: self.tool_input_refusals.clone(),
                    fork_ingress: Mutex::new(fork_answer::Ingress::default()),
                    routing_peers: Mutex::new(BTreeMap::new()),
                    intakes: Mutex::new(BTreeMap::new()),
                    folders: Mutex::new(BTreeMap::new()),
                    billing_scopes: Mutex::new(BTreeMap::new()),
                    billing_route_generation: AtomicU64::new(0),
                    routed_methods: self.routed_methods.clone(),
                    host_created_at: Mutex::new(BTreeMap::new()),
                    read_tool_times: Mutex::new(BTreeMap::new()),
                    joined_reads: AtomicUsize::new(0),
                    step_event_policy: self.step_event_policy.clone(),
                    step_publications: Mutex::new(BTreeMap::new()),
                    held_replies: Mutex::new(BTreeMap::new()),
                    held_releases: Mutex::new(BTreeMap::new()),
                    host_prefixes: Mutex::new(BTreeMap::new()),
                    host_cuts: Mutex::new(BTreeSet::new()),
                    retention_defect: if RETENTION_DEFECTS_ENABLED {
                        self.retention_defect
                    } else {
                        RetentionDefect::None
                    },
                    retention_delete_ms: self.retention_delete_ms,
                    epoch: tokio::time::Instant::now(),
                    retention_clock_advanced_ms: AtomicU64::new(0),
                    held_paused: self.held_paused,
                    advertise_status: self.advertise_status,
                    cancel_step_boundary: self.cancel_step_boundary,
                    defects: self.defects,
                    data_url_media: self.data_url_media,
                    queue_receipt_pending_then_unknown: self.queue_receipt_pending_then_unknown,
                    first_answer_pending: self.first_answer_pending,
                    pending_opening_send: self.pending_opening_send,
                    steer_receipt_confirm: self.steer_receipt_confirm,
                    omit_first_steer_receipt: self.omit_first_steer_receipt,
                    early_held_steer_receipt: self.early_held_steer_receipt.clone(),
                    early_idle_turn_receipt: self.early_idle_turn_receipt,
                    held_steer_receipts: Mutex::new(Vec::new()),
                    held_steer_break_answers: AtomicUsize::new(0),
                    groups: self
                        .capabilities
                        .iter()
                        .filter_map(|c| c.group())
                        .map(str::to_owned)
                        .chain(std::iter::once(groups::RUN_AWAITS.to_owned()))
                        .chain(self.held_calls_group.then(|| groups::HELD_CALLS.to_owned()))
                        .chain(
                            self.defects
                                .declare_message_senders
                                .then(|| groups::MESSAGE_SENDERS.to_owned()),
                        )
                        .chain(
                            self.defects
                                .declare_app_readers
                                .then(|| groups::APP_READERS.to_owned()),
                        )
                        .chain(
                            self.defects
                                .sealed_formats
                                .into_iter()
                                .flat_map(|_| [groups::SEALED_HISTORY, groups::HARNESS_MOVE])
                                .map(str::to_owned),
                        )
                        .chain(
                            self.defects
                                .declare_retract_own_send
                                .then(|| groups::RETRACT_OWN_SEND.to_owned()),
                        )
                        .chain(
                            self.defects
                                .declare_run_cancel_by_interrupt
                                .then(|| groups::RUN_CANCEL_BY_INTERRUPT.to_owned()),
                        )
                        .chain(self.defects.stop_all.map(|_| groups::STOP_ALL.to_owned()))
                        .chain(
                            self.defects
                                .declare_refresh_relaunch
                                .then(|| groups::REFRESH_RELAUNCH.to_owned()),
                        )
                        .chain(
                            (self.head_sender_group
                                && self.capabilities.contains(&Capability::TranscriptReads))
                            .then(|| groups::HEAD_SENDER.to_owned()),
                        )
                        .chain(
                            self.defects
                                .declare_head_fallback
                                .then(|| groups::HEAD_FALLBACK.to_owned()),
                        )
                        .chain(
                            self.defects
                                .declare_head_backup
                                .then(|| groups::HEAD_BACKUP.to_owned()),
                        )
                        .chain(
                            self.output_refs_group
                                .then(|| groups::OUTPUT_REFS.to_owned()),
                        )
                        .chain(
                            self.call_identity_group
                                .then(|| groups::CALL_IDENTITY.to_owned()),
                        )
                        .chain(
                            self.call_outcomes_group
                                .then(|| groups::CALL_OUTCOMES.to_owned()),
                        )
                        .chain(
                            self.rich_ui_stamp_group
                                .then(|| groups::RICH_UI_STAMP.to_owned()),
                        )
                        .chain(
                            self.reply_method_group
                                .then(|| groups::REPLY_METHOD.to_owned()),
                        )
                        .chain(
                            self.turn_end_stamp_group
                                .then(|| groups::TURN_END_STAMP.to_owned()),
                        )
                        .chain(self.upfront_group.then(|| groups::TOOL_UPFRONT.to_owned()))
                        .chain(self.plan_facts_group.then(|| groups::PLAN_FACTS.to_owned()))
                        .chain(
                            self.capabilities
                                .contains(&Capability::ToolRoutesFixture)
                                .then(|| groups::TOOL_ROUTES.to_owned()),
                        )
                        .chain(
                            self.submit_streamed_siblings_group
                                .then(|| groups::SUBMIT_STREAMED_SIBLINGS.to_owned()),
                        )
                        .chain(
                            self.structured_output_per_session_group
                                .then(|| groups::STRUCTURED_OUTPUT_PER_SESSION.to_owned()),
                        )
                        .chain(
                            (self
                                .call_yield_fixture
                                .is_some_and(|mode| mode != CallYieldFixture::CancelWithdraw)
                                || self.notice_yield_group)
                                .then(|| groups::CALL_YIELD.to_owned()),
                        )
                        .chain(
                            self.notice_yield_group
                                .then(|| groups::NOTICE_YIELD.to_owned()),
                        )
                        .chain(
                            self.held_release_fixture
                                .then(|| groups::HELD_RELEASE.to_owned()),
                        )
                        .collect(),
                    call_yield: call_yield::State::new(self.call_yield_fixture),
                    delivery_order_modes: self.delivery_order_modes.clone(),
                    scripts: Mutex::new(BTreeMap::new()),
                    model_calls: Mutex::new(BTreeSet::new()),
                    structured_output_support: Mutex::new(BTreeMap::new()),
                    model_requests: Mutex::new(BTreeMap::new()),
                    native_empty: Mutex::default(),
                    service_tier_sessions: Mutex::new(BTreeSet::new()),
                    user_commands: Mutex::new(user_commands::Commands::default()),
                    system_text_default: Mutex::new(BTreeMap::new()),
                    kept_items: Mutex::new(BTreeMap::new()),
                    pending_model_holds: Mutex::new(BTreeSet::new()),
                    capless_models: Mutex::new(BTreeSet::new()),
                    held_models: Mutex::new(BTreeMap::new()),
                    stop_all: Mutex::default(),
                    staging_holds: Mutex::new(BTreeSet::new()),
                    invocations: Mutex::new(BTreeMap::new()),
                    tool_route_calls: Mutex::new(BTreeMap::new()),
                    tool_outcomes: Mutex::new(BTreeMap::new()),
                    held: Mutex::new(BTreeSet::new()),
                    released: Mutex::new(BTreeSet::new()),
                    transcript_calls: Mutex::new(BTreeMap::new()),
                    run_result_calls: AtomicUsize::new(0),
                    serves_reads: AtomicUsize::new(0),
                    adopt_calls: AtomicUsize::new(0),
                    turn_system: self.turn_system,
                    cuts_results: self.capabilities.contains(&Capability::ToolResultCut),
                    host_limit: self
                        .capabilities
                        .contains(&Capability::ToolResultHostLimit)
                        .then(|| self.host_limit.clone()),
                    host_success_limit: self.host_success_limit.clone(),
                    turn_system_cleared: Mutex::new(false),
                    ceiling_holds: Mutex::new(BTreeSet::new()),
                    models: Mutex::new(BTreeMap::new()),
                    observed_cache_lifetimes: Mutex::new(BTreeMap::new()),
                    warm_sessions: Mutex::new(BTreeMap::new()),
                    warm_now: AtomicU64::new(0),
                    cache_policy_zone: self.cache_policy_zone.clone(),
                    stream_holds: Mutex::new(BTreeMap::new()),
                    in_flight: Mutex::new(BTreeMap::new()),
                    late_seal_reads: AtomicUsize::new(self.late_seal_reads),
                    ride_clock: AtomicU64::new(0),
                    current_case: Arc::clone(&self.current_case),
                    route_calls: Arc::clone(&self.route_calls),
                    tool_pins: Mutex::new(BTreeMap::new()),
                    dispatched_pins: Mutex::new(BTreeMap::new()),
                    denied: Mutex::new(BTreeSet::new()),
                    rich_ui_answers: Mutex::new(BTreeMap::new()),
                    rich_ui_replans: Mutex::new(BTreeMap::new()),
                    awaited_accounts: Mutex::new(BTreeSet::new()),
                    moves: Mutex::new(BTreeMap::new()),
                    test_seals: Mutex::new(BTreeMap::new()),
                })
            })
            .clone()
    }

    fn start(&self, root: &Path) -> Result<FakeHandle, HarnessError> {
        let module = Module::open(root, self.world())?;
        self.modules.lock().unwrap().push(module.clone());
        Ok(FakeHandle(module))
    }

    fn mechanism(&self) -> KillMechanism {
        if self.claim_process_kill {
            KillMechanism::FaultHookThenProcessKill
        } else {
            KillMechanism::FaultHook
        }
    }

    /// How many `session.read` and `session.head` requests the runner has
    /// received, served or not.
    pub fn transcript_calls(&self) -> usize {
        self.world().transcript_calls.lock().unwrap().values().sum()
    }

    pub fn transcript_calls_for(&self, label: &str) -> usize {
        let prefix = format!("cf-{label}-");
        self.world()
            .transcript_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(session, _)| session.starts_with(&prefix))
            .map(|(_, count)| count)
            .sum()
    }

    #[allow(dead_code, reason = "used by the library's notice-yield unit tests")]
    pub fn scripted_tool_holds(&self) -> Vec<bool> {
        self.world()
            .scripts
            .lock()
            .unwrap()
            .values()
            .flat_map(|script| &script.turns)
            .flat_map(|turn| &turn.parts)
            .filter_map(|part| match part {
                ScriptedPart::ToolCall(call) => Some(call.hold),
                _ => None,
            })
            .collect()
    }

    /// How many `run.result` requests the runner has received, served or
    /// not.
    pub fn run_result_calls(&self) -> usize {
        self.world().run_result_calls.load(Ordering::SeqCst)
    }

    /// How many `session.adopt` requests the runner has received, served or
    /// not.
    pub fn adopt_calls(&self) -> usize {
        self.world().adopt_calls.load(Ordering::SeqCst)
    }

    pub fn held_steer_break_answers(&self) -> usize {
        self.world().held_steer_break_answers.load(Ordering::SeqCst)
    }

    pub fn held_steer_receipts(&self) -> Vec<Option<Delivered>> {
        self.world().held_steer_receipts.lock().unwrap().clone()
    }

    pub fn enable_retention(&mut self) {
        self.capabilities.insert(Capability::Retention);
        self.capabilities.insert(Capability::RetentionClock);
        self.advertise_status = true;
    }
}

#[async_trait]
impl Harness for FakeSubject {
    type Handle = FakeHandle;
    type Route = FakeRoute;

    fn declared_points(&self) -> Vec<PointDeclaration> {
        self.kill_points
            .iter()
            .map(|point| PointDeclaration {
                point: KillPoint::new(*point),
                mechanisms: vec![self.mechanism()],
                note: "in-process fake: stops after the record syncs and discards its memory"
                    .into(),
            })
            .collect()
    }

    async fn spawn(&self, state_root: &Path) -> Result<FakeHandle, HarnessError> {
        self.start(state_root)
    }

    async fn route(&self, _: &FakeHandle, _: &RouteStamp) -> Result<FakeRoute, HarnessError> {
        Err(HarnessError::new(
            "every route of this role is session-bound",
        ))
    }

    async fn kill_at(
        &self,
        handle: FakeHandle,
        point: &KillPoint,
        trigger: Trigger<'_>,
    ) -> Result<KillReport, HarnessError> {
        *handle.0.kill_hook.lock().unwrap() = Some(point.as_str().to_owned());
        trigger.await;
        let reached = handle.0.hook_fired.load(Ordering::SeqCst);
        drop(handle);
        if !reached {
            return Err(HarnessError::new(format!(
                "the trigger finished without reaching {point}"
            )));
        }
        Ok(KillReport {
            point: point.clone(),
            mechanism: self.mechanism(),
        })
    }

    async fn restart(&self, state_root: &Path) -> Result<FakeHandle, HarnessError> {
        self.start(state_root)
    }
}

#[async_trait]
impl LlmRunnerSubject for FakeSubject {
    async fn spending_key_trace(
        &self,
        probe: cortexkit_role_llm_runner_conformance::SpendingKeyProbe,
        _marker: &str,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::SpendingKeyTrace>, HarnessError> {
        Ok(Some(spending_key::trace(
            probe,
            self.defects.spending_key.or(self.defects.spend_declined),
        )))
    }

    fn supports_session_hold_restart(&self) -> bool {
        self.capabilities.contains(&Capability::SessionHold)
    }

    async fn stage_start_refusal(
        &self,
        session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner::run::RunError>, HarnessError> {
        if self.defects.session_hold.is_none()
            && !self.capabilities.contains(&Capability::WaitForAccount)
        {
            return Ok(None);
        }
        self.world()
            .pre_step_refusals
            .lock()
            .unwrap()
            .insert(session.to_owned());
        Ok(Some(session_hold::start_error()))
    }

    async fn stop_with_zero_drain(&self, handle: FakeHandle) -> Result<(), HarnessError> {
        handle
            .stop(true)
            .map_err(|Killed| HarnessError::new("runner crashed during its zero-drain stop"))
    }

    fn serves_harnesses(&self) -> Option<Vec<String>> {
        (self.defects.serves_describe != Some("unsupported")).then(|| vec!["host".into()])
    }
    async fn prepare_not_delivered_send(
        &self,
        session: &str,
        reason: &str,
    ) -> Result<bool, HarnessError> {
        if self.defects.not_delivered == Some("no_fixture") {
            return Ok(false);
        }
        self.world()
            .pre_delivery_next
            .lock()
            .unwrap()
            .insert(session.into(), reason.into());
        Ok(true)
    }

    async fn prepare_spend_limit(
        &self,
        session: &str,
        point: SpendLimitPoint,
        limit: &Value,
    ) -> Result<bool, HarnessError> {
        if !self.spend_limit_fixture {
            return Ok(false);
        }
        on_spend_limit::prepare(&self.world(), session, point, limit);
        Ok(true)
    }

    async fn install_card_withdrawal_budget_peer(
        &self,
        session: &str,
        peer: cortexkit_role_llm_runner_conformance::CardWithdrawalBudgetPeer,
    ) -> Result<bool, HarnessError> {
        if billing_owner::has_scope(&self.world(), session) {
            return Ok(billing_owner::install_peer(&self.world(), session, peer));
        }
        if !session.starts_with("cf-spend_declined_") {
            return Ok(false);
        }
        self.world()
            .decline_budget_peers
            .lock()
            .unwrap()
            .insert(session.into(), peer);
        Ok(true)
    }

    async fn prepare_spend_check_outage(
        &self,
        session: &str,
        point: Option<cortexkit_role_llm_runner_conformance::SpendLimitPoint>,
    ) -> Result<bool, HarnessError> {
        spend_check_wait::configure(self, session, point)
            .map_err(|Killed| HarnessError::new("fake killed while configuring spending outage"))?;
        Ok(true)
    }

    async fn spend_check_activity(
        &self,
        session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::SpendCheckActivity>, HarnessError>
    {
        Ok(Some(
            spending_unsettled::activity(&self.world(), session)
                .unwrap_or_else(|| spend_check_wait::activity(&self.world(), session)),
        ))
    }

    async fn prepare_spending_unsettled(
        &self,
        session: &str,
        point: cortexkit_role_llm_runner_conformance::SpendingUnsettledPoint,
        answer: cortexkit_role_llm_runner_conformance::SpendingUnsettledAnswer,
    ) -> Result<bool, HarnessError> {
        spending_unsettled::configure(&self.world(), session, point, answer);
        Ok(true)
    }

    async fn spending_unsettled_routing_choices(
        &self,
        session: &str,
    ) -> Result<Option<Vec<Option<String>>>, HarnessError> {
        Ok(Some(spending_unsettled::choices(&self.world(), session)))
    }

    async fn prepare_account_wait(
        &self,
        session: &str,
        cause: AccountWaitCause,
    ) -> Result<Option<String>, HarnessError> {
        wait_for_account::prepare(self, session, cause)
    }

    async fn release_account_wait(&self, session: &str) -> Result<bool, HarnessError> {
        wait_for_account::release(self, session)
    }

    async fn hold_retention_queue(&self, session: &str) -> Result<bool, HarnessError> {
        if self.defects.not_delivered == Some("no_fixture") {
            return Ok(false);
        }
        self.world()
            .pre_delivery_next
            .lock()
            .unwrap()
            .insert(session.into(), "parked".into());
        Ok(true)
    }

    async fn release_retention_queue(&self, session: &str) -> Result<(), HarnessError> {
        not_delivered::release_parked(self, session)
    }
    fn cache_policy_zone(&self) -> &str {
        &self.cache_policy_zone
    }

    fn test_route_reports_cache_lifetime(&self) -> bool {
        self.test_route_reports_cache_lifetime
    }

    fn routing_peer_error_replies(&self) -> bool {
        self.fork_peer_errors
    }
    async fn raw_model_requests(
        &self,
        session: &str,
    ) -> Result<Vec<cortexkit_role_llm_runner_conformance::RawModelRequestObservation>, HarnessError>
    {
        if self.defects.turn_end_word == Some(("turn_end_word_not_model_input", "no_raw_capture")) {
            return Err(HarnessError::new("raw model capture unavailable"));
        }
        if self.defects.program_data_leaks_rendered
            && session.contains("tool_result_cut_program_data_")
        {
            return Err(HarnessError::new("raw model capture unavailable"));
        }
        Ok(self
            .world()
            .fork_ingress
            .lock()
            .unwrap()
            .raw
            .get(session)
            .cloned()
            .unwrap_or_default())
    }

    async fn native_empty_control(
        &self,
        tool: &str,
        content: &Value,
    ) -> Result<Option<String>, HarnessError> {
        native_empty::control(self, tool, content)
    }

    async fn native_tool_result_content(
        &self,
        session: &str,
        tool_call_id: &str,
    ) -> Result<Value, HarnessError> {
        native_empty::handoff(self, session, tool_call_id)
    }

    async fn advance_fork_clock(
        &self,
        session: &str,
        milliseconds: u64,
    ) -> Result<(), HarnessError> {
        for module in self
            .modules
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.alive.load(Ordering::SeqCst))
        {
            fork_answer::advance(module, session, milliseconds);
        }
        Ok(())
    }

    async fn configure_fork_head_key(
        &self,
        session: &str,
        key: &str,
    ) -> Result<bool, HarnessError> {
        if !self.fork_head_key_fixture {
            return Ok(false);
        }
        self.world()
            .fork_ingress
            .lock()
            .unwrap()
            .head_keys
            .insert(session.into(), key.into());
        Ok(true)
    }
    async fn fixture_seed_historical_tool_output(
        &self,
        handle: &FakeHandle,
        session: &str,
        tool_call_id: &str,
        content: &str,
    ) -> Result<bool, HarnessError> {
        handle.0.commit(session, json!({"kind":"fixture_historical_result","tool_call_id":tool_call_id,"content":content}))
            .map_err(|_| HarnessError::new("killed importing a historical output"))?;
        Ok(true)
    }
    async fn seed_tag_read_person(
        &self,
        handle: &FakeHandle,
        session: &str,
        marker: &str,
    ) -> Result<Option<(String, u32)>, HarnessError> {
        if self.defects.tag_read == Some("no_person_hook") {
            return Ok(None);
        }
        handle
            .0
            .commit(session, json!({"kind":"tag_read_person","marker":marker}))
            .map_err(|Killed| HarnessError::new("the module was killed"))?;
        let sessions = handle.0.sessions.lock().unwrap();
        let message = sessions[session].messages.last().unwrap();
        Ok(Some((message.mid.clone(), 1)))
    }

    fn shown_part_number(&self, session: &str, mid: &str, part: &str) -> Option<u64> {
        if self.defects.shown_part_numbers_missing {
            return None;
        }
        self.modules
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|module| {
                module
                    .sessions
                    .lock()
                    .unwrap()
                    .get(session)
                    .and_then(|sess| {
                        part_numbers(sess)
                            .get(&(mid.to_owned(), part.to_owned()))
                            .copied()
                    })
            })
    }

    async fn install_post_tool_hooks(
        &self,
        session: &str,
        hooks: &[cortexkit_role_llm_runner_conformance::ScriptedPostToolHook],
    ) -> Result<bool, HarnessError> {
        Ok(self.install_hooks(session, hooks))
    }

    fn keeps_program_data(&self) -> bool {
        self.keeps_program_data
    }

    async fn stored_tool_result(
        &self,
        handle: &FakeHandle,
        session: &str,
        tool_call_id: &str,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::StoredToolResult>, HarnessError> {
        Ok(Self::stored_result(handle, session, tool_call_id))
    }

    async fn offer_output_read(&self, session: &str) -> Result<bool, HarnessError> {
        Ok(self.offer_reader(session))
    }

    async fn saved_output_place(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::SavedOutputPlace>, HarnessError> {
        Ok(self.place_of(handle, session))
    }

    async fn post_tool_durable_state(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<Option<Vec<u8>>, HarnessError> {
        Ok(self.hook_views.then(|| Self::log_of(handle, session)))
    }

    async fn session_entries_replies(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<Option<Vec<Value>>, HarnessError> {
        let sessions = handle.0.sessions.lock().unwrap();
        let entries = sessions.get(session).map_or_else(Vec::new, |sess| {
            sess.messages.iter().map(|m| m.body.clone()).collect()
        });
        Ok(self.hook_views.then_some(entries))
    }

    async fn set_tool_reply_custody(
        &self,
        _session: &str,
        arguments: &Value,
        keeps_replies: bool,
    ) -> Result<bool, HarnessError> {
        self.keep_replies(arguments, keeps_replies);
        Ok(true)
    }

    async fn kill_runner(&self, handle: &FakeHandle) -> Result<bool, HarnessError> {
        self.kill_now(handle);
        Ok(self.hook_views
            || self.defects.billing_owner_fixture
            || self.defects.follows_folder_fixture)
    }

    async fn arrange_billing_scope(
        &self,
        session: &str,
        scope: cortexkit_role_llm_runner_conformance::BillingScope,
    ) -> Result<bool, HarnessError> {
        if !self.defects.billing_owner_fixture {
            return Ok(false);
        }
        billing_owner::arrange(&self.world(), session, scope);
        Ok(true)
    }

    async fn billing_owner_activity(
        &self,
        session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::BillingOwnerActivity>, HarnessError>
    {
        Ok(billing_owner::activity(&self.world(), session))
    }

    async fn billing_unscoped_routes(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<Option<[FakeRoute; 3]>, HarnessError> {
        if self.defects.no_billing_unscoped_routes {
            return Ok(None);
        }
        let owner = RouteStamp {
            principal: self.owner_stamp().principal,
            scope: None,
        };
        let stranger = self.stranger_stamp();
        let parent = RouteStamp {
            principal: billing_owner::PARENT_PRINCIPAL.into(),
            scope: None,
        };
        let mut routes = [
            self.session_route(handle, session, &owner).await?,
            self.session_route(handle, session, &stranger).await?,
            self.session_route(handle, session, &parent).await?,
        ];
        for route in &mut routes {
            route.billing_without_scope = true;
        }
        Ok(Some(routes))
    }

    fn cut_tool_result(
        &self,
        message: &Value,
        tool_call_id: &str,
    ) -> Option<cortexkit_role_llm_runner_conformance::ToolResultCutObservation> {
        if message["tool_call_id"] != tool_call_id {
            return None;
        }
        let cut = message.get("cut")?;
        let content = &message["content"];
        let (text, is_error, code) = match content {
            Value::String(text) => (text.clone(), false, None),
            _ => (
                content["error"]["message"].as_str()?.to_owned(),
                true,
                content["error"]["code"].as_str().map(str::to_owned),
            ),
        };
        let observation = cortexkit_role_llm_runner_conformance::ToolResultCutObservation::new(
            text,
            is_error,
            code,
            cut["lines_omitted"].as_u64()?,
            cut["bytes_omitted"].as_u64()?,
        );
        Some(match message.get("note_part").and_then(Value::as_str) {
            Some(note_part) if !self.defects.cut_note_part_unreported => {
                observation.with_note_part(note_part)
            }
            _ => observation,
        })
    }

    fn model_reports_tool_result_status(&self) -> bool {
        matches!(
            self.defects.program_data_text_only,
            None | Some("no_opt_in")
        )
    }

    fn stored_tool_result_is_error(&self, message: &Value, tool_call_id: &str) -> Option<bool> {
        if message["tool_call_id"] != tool_call_id {
            return None;
        }
        message["stored_is_error"].as_bool()
    }

    fn host_error_limit(
        &self,
    ) -> Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit> {
        (!self.defects.host_limit_unreported).then(|| self.host_limit.clone())
    }

    fn host_success_limit(
        &self,
    ) -> Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit> {
        self.host_success_limit.clone()
    }

    fn render_refusal_for_host(&self, message: &str) -> Option<String> {
        (!self.defects.host_refusal_plain).then(|| render_refusal(message))
    }

    fn oversized_tool_result(
        &self,
        message: &Value,
        tool_call_id: &str,
    ) -> Option<cortexkit_role_llm_runner_conformance::ToolResultLimitObservation> {
        if message["tool_call_id"] != tool_call_id {
            return None;
        }
        let value = &message["content"];
        Some(
            cortexkit_role_llm_runner_conformance::ToolResultLimitObservation::new(
                value["reason"].as_str()?,
                value["bytes"].as_u64()?,
                value["limit"].as_u64()?,
                value["text"].as_str()?,
                value["is_error"] == true,
            ),
        )
    }
    async fn live_ids_observation(
        &self,
        _handle: &FakeHandle,
        request: cortexkit_role_llm_runner::live::LiveSubscribeRequest,
        store: bool,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::LiveIdsObservation>, HarnessError>
    {
        Ok((!self.defects.live_ids_no_fixture)
            .then(|| live_ids::observe(request, store, &self.defects)))
    }

    async fn block_order_observation(
        &self,
        _handle: &FakeHandle,
        request: cortexkit_role_llm_runner::live::LiveSubscribeRequest,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::block_order::Observation>, HarnessError>
    {
        Ok(Some(block_order::observe(
            request,
            self.defects.block_order,
            !self.defects.block_order_omits_stored_reset,
            !self.defects.block_order_omits_unstored_reset,
        )))
    }

    fn resets_stored_messages(&self) -> bool {
        !self.defects.block_order_declares_no_stored_resets
    }

    fn resets_unstored_messages(&self) -> bool {
        !self.defects.block_order_declares_no_unstored_resets
    }

    async fn route_decision_id_fixture(&self, _session: &str) -> Result<String, HarnessError> {
        self.route_decision_fixture_calls
            .fetch_add(1, Ordering::SeqCst);
        Ok("seeded-decision".into())
    }

    async fn routing_runner_declaration(&self) -> Result<Value, HarnessError> {
        if self.missing_routing_hook == Some("routing_runner_declaration") {
            return Err(HarnessError::new(
                "routing_runner_declaration is not implemented",
            ));
        }
        let mut slot = json!({"pairs":[{"wire_api":"scripted", "auth_method":"apikey"}]});
        if let Some(follows) = self.follows_account_choice {
            slot["follows_account_choice"] = json!(follows);
        }
        Ok(slot)
    }

    async fn routed_account_fixture(&self, _method: &str) -> Result<Value, HarnessError> {
        if self.missing_routing_hook == Some("routed_account_fixture") {
            return Err(HarnessError::new(
                "routed_account_fixture is not implemented",
            ));
        }
        Ok(
            json!({"provider":FAKE_PROVIDER, "account_id":"fixture-account", "credential_id":"fixture-credential"}),
        )
    }

    async fn install_routing_peer(
        &self,
        session: &str,
        peer: cortexkit_role_llm_runner_conformance::RecordingRoutingPeer,
    ) -> Result<(), HarnessError> {
        if self.missing_routing_hook == Some("install_routing_peer") {
            return Err(HarnessError::new("install_routing_peer is not implemented"));
        }
        self.world()
            .routing_peers
            .lock()
            .unwrap()
            .insert(session.into(), peer);
        Ok(())
    }

    async fn head_selection_models(
        &self,
        session: &str,
    ) -> Result<Option<[cortexkit_role_llm_runner::head_selection::PlanModel; 2]>, HarnessError>
    {
        use cortexkit_role_llm_runner::head_selection::PlanModel;
        if self.defects.head_selection == Some("no_fixture") {
            return Ok(None);
        }
        self.configure_service_tier(session, "head_selection")
            .await?;
        let mut model = PlanModel::new(FAKE_PROVIDER, "selected-next-model");
        if self.capabilities.contains(&Capability::ServiceTier) {
            model =
                model.with_service_tier(cortexkit_role_llm_runner::service_tier::ServiceTier::Fast);
        }
        Ok(Some([
            model,
            PlanModel::new("unavailable", "unavailable-model"),
        ]))
    }

    async fn mid_run_model_fixture(
        &self,
        session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::MidRunModelFixture>, HarnessError>
    {
        use cortexkit_role_llm_runner::head_selection::PlanModel;
        use cortexkit_role_llm_runner_conformance::MidRunModelFixture;

        if !session.contains("send_id_reuse_first_send_changed_plan_model")
            || self.defects.head_selection == Some("no_fixture")
            || self.defects.first_send_plan_retry == Some("no_second_model")
        {
            return Ok(None);
        }
        Ok(Some(MidRunModelFixture::new(
            PlanModel::new(FAKE_PROVIDER, "first-model"),
            PlanModel::new(FAKE_PROVIDER, "other-model"),
            PlanModel::new(FAKE_PROVIDER, "alternate-model"),
        )))
    }

    async fn configure_service_tier(
        &self,
        session: &str,
        _case: &str,
    ) -> Result<bool, HarnessError> {
        if self.defects.service_tier == ServiceTierDefect::NoFixture {
            return Ok(false);
        }
        self.world()
            .service_tier_sessions
            .lock()
            .unwrap()
            .insert(session.into());
        Ok(true)
    }
    fn model_finish_reason_source(&self) -> Option<&'static str> {
        self.finish_reason_fixture.then_some("ai-sdk")
    }

    fn supports_tool_argument_prefixes(&self) -> bool {
        self.step_limit_fixtures
    }

    fn runs_complete_sibling_of_cut_call(&self) -> bool {
        !self.defects.no_complete_cut_sibling
    }

    async fn configure_runner_enforced_cap(&self, session: &str) -> Result<bool, HarnessError> {
        if self.step_limit_fixtures {
            self.world()
                .capless_models
                .lock()
                .unwrap()
                .insert(session.into());
        }
        Ok(self.step_limit_fixtures)
    }

    fn supports_model_failure_fixture(&self) -> bool {
        self.model_failure_fixture
    }

    async fn step_event_observation(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<
        cortexkit_role_llm_runner_conformance::step_events::StepEventObservation,
        HarnessError,
    > {
        step_events::observe(&handle.0, session)
    }

    fn runner_id(&self) -> &str {
        FAKE_RUNNER
    }

    async fn rich_ui_plan_fields(
        &self,
        session: &str,
        stamps: &[Option<cortexkit_role_llm_runner::rich_ui::RichUiStamp>],
    ) -> Result<Option<Map<String, Value>>, HarnessError> {
        Ok(self.rich_ui_plan(session, stamps))
    }

    async fn rich_ui_mid_run_plans(
        &self,
        session: &str,
        initial: &cortexkit_role_llm_runner::rich_ui::RichUiStamp,
        applied: &cortexkit_role_llm_runner::rich_ui::RichUiStamp,
    ) -> Result<
        Option<cortexkit_role_llm_runner_conformance::rich_ui_stamp::RichUiMidRunPlans>,
        HarnessError,
    > {
        Ok(self.rich_ui_head_plans(session, initial, applied))
    }

    async fn replan_rich_ui(
        &self,
        session: &str,
        stamp: Option<&cortexkit_role_llm_runner::rich_ui::RichUiStamp>,
    ) -> Result<bool, HarnessError> {
        Ok(self.rich_ui_replan(session, stamp))
    }

    async fn prepare_system_text_default(
        &self,
        session: &str,
        provides: &[String],
        item: &Value,
    ) -> Result<Map<String, Value>, HarnessError> {
        self.prepare_default_text(session, provides, item)
    }

    async fn system_text_default_observation(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<cortexkit_role_llm_runner_conformance::SystemTextDefaultObservation, HarnessError>
    {
        self.observe_default_text(handle, session)
    }
    async fn cut_incarnation_log(&self, session: &str) -> Result<bool, HarnessError> {
        if !self.incarnation_fixtures {
            return Ok(false);
        }
        for module in self.modules.lock().unwrap().clone() {
            if !module.alive.load(Ordering::SeqCst) {
                continue;
            }
            let sess = module.sessions.lock().unwrap()[session].clone();
            let message = sess
                .messages
                .first()
                .ok_or_else(|| HarnessError::new("no message to cut"))?;
            let digest = cortexkit_role_llm_runner::content_digest::content_digest(
                &module.read_message(&sess, message).message,
            );
            module.commit(session, json!({"kind":"cut", "first_ordinal":message.ordinal + 1,
                "through_digest":digest, "through_mid":message.mid, "through_written_at":message.written_at}))
                .map_err(|_| HarnessError::new("killed while cutting the log"))?;
        }
        Ok(true)
    }

    async fn recreate_incarnation_log(&self, session: &str) -> Result<bool, HarnessError> {
        if !self.incarnation_fixtures {
            return Ok(false);
        }
        for module in self.modules.lock().unwrap().clone() {
            if !module.alive.load(Ordering::SeqCst) {
                continue;
            }
            let sess = module.sessions.lock().unwrap()[session].clone();
            // The fake shares one file across keys, so replace only this key's
            // records; replay must see a new log, not an old log plus a new ID.
            log::remove(&module.log, |header| header.session == session);
            module.sessions.lock().unwrap().remove(session);
            let mut start = json!({"kind":"start", "owner":sess.owner,
                "lineage":format!("recreated-{}", new_incarnation()), "tools":[]});
            if self.defects.incarnation_reused_on_recreation {
                start["incarnation"] = json!(sess.incarnation);
            }
            module
                .commit(session, start)
                .map_err(|_| HarnessError::new("killed while recreating log"))?;
        }
        Ok(true)
    }

    fn head_sender_identities(&self) -> Option<[PlanSenderIdentity; 2]> {
        self.head_sender_fixtures.then(|| {
            [
                PlanSenderIdentity::new(
                    RouteStamp {
                        principal: SENDER_MODULE.into(),
                        scope: None,
                    },
                    SENDER_MODULE,
                ),
                PlanSenderIdentity::new(
                    RouteStamp {
                        principal: "fake.sender-b".into(),
                        scope: None,
                    },
                    "fake.sender-b",
                ),
            ]
        })
    }
    async fn prepare_awaited_account(&self, session: &str) -> Result<Option<String>, HarnessError> {
        run_reads::prepare(self, session).await
    }

    async fn prepare_sealed_move(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner::sealed::FreezeSealedRequest>, HarnessError> {
        Ok(sealed_formats::prepare(self))
    }

    async fn damage_sealed_part(
        &self,
        handle: &Self::Handle,
        session: &str,
        _part: &cortexkit_role_llm_runner::sealed::SealedPart,
        keep_own_rows: bool,
    ) -> Result<bool, HarnessError> {
        Ok(sealed_first::damage(handle, session, keep_own_rows))
    }

    fn session_usage_fixtures(&self) -> bool {
        true
    }

    async fn rewind_session_usage(&self, session: &str) -> Result<bool, HarnessError> {
        for module in self.modules.lock().unwrap().clone() {
            if module.alive.load(Ordering::SeqCst) {
                module
                    .commit(session, json!({"kind":"usage-rewind"}))
                    .map_err(|_| HarnessError::new("killed while rewinding"))?;
            }
        }
        Ok(true)
    }

    async fn switch_head_model(
        &self,
        session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner::read::HeadModel>, HarnessError> {
        if self.defects.head_selection == Some("no_switch") {
            return Ok(None);
        }
        let model =
            cortexkit_role_llm_runner::read::HeadModel::new(FAKE_PROVIDER, "recorded-next-model")
                .with_variant("fast");
        for module in self.modules.lock().unwrap().clone() {
            if module.alive.load(Ordering::SeqCst) {
                module
                    .commit(session, json!({"kind":"head-model-switch", "model":model}))
                    .map_err(|_| HarnessError::new("killed while switching model"))?;
            }
        }
        Ok(Some(model))
    }

    async fn hold_send_staging(&self, session: &str) -> Result<bool, HarnessError> {
        self.world()
            .staging_holds
            .lock()
            .unwrap()
            .insert(session.into());
        Ok(true)
    }
    async fn send_staged(&self, session: &str, _send_id: &str) -> Result<(), HarnessError> {
        self.world().staging_holds.lock().unwrap().remove(session);
        Ok(())
    }
    async fn install_call_yield(
        &self,
        session: &str,
        arguments: &Value,
        _block_answer: bool,
    ) -> Result<bool, HarnessError> {
        Ok(self.world().call_yield.install(session, arguments))
    }
    async fn observe_call_yield(
        &self,
        session: &str,
        arguments: &Value,
        send_id: &str,
    ) -> Result<cortexkit_role_llm_runner_conformance::CallYieldObservation, HarnessError> {
        let module = self
            .modules
            .lock()
            .unwrap()
            .iter()
            .find(|module| module.alive.load(Ordering::SeqCst))
            .cloned()
            .ok_or_else(|| HarnessError::new("no live fake module"))?;
        let world = self.world();
        let mut observed = world.call_yield.observe(&module, session, send_id)?;
        if world.call_yield.answer_background_yield(session) {
            // The provider answers the yield with held running and an interim
            // result. Close the call in the run without publishing a late result.
            self.release_tool_call(arguments).await?;
            observed.first_yield_answer_sequence = Some(2);
        }
        Ok(observed)
    }
    fn run_cancel_predates_person_stopped(&self) -> bool {
        self.defects.cancel_predates_person_stopped
    }
    async fn reject_tool_withdraw_reason(
        &self,
        session: &str,
        arguments: &Value,
    ) -> Result<bool, HarnessError> {
        Ok(self
            .world()
            .call_yield
            .reject_withdraw_reason(session, arguments))
    }
    async fn release_call_yield(&self, arguments: &Value) -> Result<(), HarnessError> {
        self.world().call_yield.release(arguments);
        self.release_tool_call(arguments).await
    }
    fn output_refs_fields(&self, session: &str) -> Result<Map<String, Value>, HarnessError> {
        self.world().post_tool_hooks.plan_is_given(session);
        let mut fields = self.send_fields(session, true);
        fields["plan"]["tool_items"] = json!([{"provider":TOOL_MODULE,"output_refs":true}]);
        if !self.without_compaction_item {
            fields["plan"]["compaction_item"] =
                json!({"provider":"fixture-compaction","preset":"identity"});
        }
        Ok(fields)
    }

    async fn install_output_ref_held(
        &self,
        handle: &FakeHandle,
        session: &str,
        placeholder: &str,
    ) -> Result<String, HarnessError> {
        if self.cannot_install_output_ref_held {
            return Err(HarnessError::new("the runner has no held-result event"));
        }
        handle
            .0
            .commit(
                session,
                json!({"kind":"refs_held","placeholder":placeholder}),
            )
            .map_err(|Killed| HarnessError::new("killed installing held part"))?;
        let sessions = handle.0.sessions.lock().unwrap();
        let sess = &sessions[session];
        let mid = &sess.messages.last().unwrap().mid;
        Ok(part_numbers(sess)
            .iter()
            .find(|((m, _), _)| m == mid)
            .unwrap()
            .1
            .to_string())
    }

    async fn complete_output_ref_held(
        &self,
        handle: &FakeHandle,
        session: &str,
        answer: &str,
    ) -> Result<(), HarnessError> {
        if self.cannot_complete_output_ref_held {
            return Err(HarnessError::new("the runner has no late-result event"));
        }
        handle
            .0
            .commit(session, json!({"kind":"refs_late","answer":answer}))
            .map_err(|Killed| HarnessError::new("killed completing held part"))
    }

    async fn renumber_output_refs(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<(), HarnessError> {
        if self.cannot_renumber_output_refs {
            return Err(HarnessError::new("the runner has no renumbering event"));
        }
        handle
            .0
            .commit(session, json!({"kind":"refs_renumber"}))
            .map_err(|Killed| HarnessError::new("killed renumbering"))
    }
    async fn install_held_reply(
        &self,
        _session: &str,
        arguments: &Value,
        reason: &str,
    ) -> Result<(), HarnessError> {
        self.install_held(arguments, reason);
        Ok(())
    }
    async fn await_held_reply(&self, arguments: &Value) -> Result<String, HarnessError> {
        self.observed_held(arguments)
    }
    async fn install_held_release(
        &self,
        session: &str,
        arguments: &Value,
    ) -> Result<bool, HarnessError> {
        if !self.held_release_fixture {
            return Ok(false);
        }
        self.install_held(arguments, "running");
        self.install_release(session, arguments);
        Ok(true)
    }
    async fn observe_held_release(
        &self,
        session: &str,
        arguments: &Value,
    ) -> Result<cortexkit_role_llm_runner_conformance::HeldReleaseObservation, HarnessError> {
        self.observed_release(session, arguments)
    }
    async fn publish_late_entry(
        &self,
        arguments: &Value,
        entry: cortexkit_role_llm_runner_conformance::ScriptedLateEntry,
    ) -> Result<(), HarnessError> {
        if self.publish_yielded(arguments, &entry)? {
            return Ok(());
        }
        self.publish_late(arguments, entry)
    }
    fn attachment_model_fields(&self, session: &str, accepts: bool) -> Option<Map<String, Value>> {
        if self.defects.attachments == "media_only_send_no_upload_fixture"
            && session.contains("media_only_send")
        {
            return None;
        }
        Some(Map::from_iter([(
            "attachment_accepts".into(),
            json!(accepts),
        )]))
    }

    fn attachment_model_mime_fixture(
        &self,
        _session: &str,
    ) -> Option<cortexkit_role_llm_runner_conformance::AttachmentMimeFixture> {
        (!self.defects.no_attachment_mime_pair).then(Default::default)
    }

    fn has_text_only_attachment_model(&self) -> bool {
        !self.defects.no_text_only_attachment_model
    }

    fn attachment_tool_result(&self, png: &[u8]) -> Option<Value> {
        Some(
            json!({"type":"tool_result","tool_use_id":"attachment-tool-media","content":[{"type":"text","text":"before-media"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":large::base64(png)}},{"type":"text","text":"after-media"}]}),
        )
    }

    async fn restart_attachments(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<FakeRoute, HarnessError> {
        let broken = self.defects.attachments == "attachments_restart_gone"
            && session.contains("attachments_restart_gone");
        *handle.0.attachments.lock().unwrap() =
            attachments::Store::reopen(handle.0.log.parent().unwrap(), broken);
        self.session_route(handle, session, &self.owner_stamp())
            .await
    }

    async fn expire_unused_uploads(&self, session: &str) -> Result<bool, HarnessError> {
        if self.defects.undelivered_upload == Some("no_expiry_fixture") {
            return Ok(false);
        }
        let module = self
            .modules
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|module| {
                module.alive.load(Ordering::SeqCst)
                    && module.sessions.lock().unwrap().contains_key(session)
            })
            .cloned()
            .ok_or_else(|| HarnessError::new("no running module for upload expiry"))?;
        attachments::expire_unused(&module, session);
        Ok(true)
    }
    fn multipart_tool_result(&self, texts: &[String]) -> Option<Value> {
        self.descriptor_fixtures.then(|| json!({"type":"tool_result","tool_use_id":"fallback-call","content":texts.iter().map(|s| json!({"type":"text","text":s})).collect::<Vec<_>>()}))
    }
    fn read_parts(&self, message: &Value) -> Vec<(String, Value)> {
        media::parts(message)
    }

    fn media_refs_tool_output_pointer(&self, message: &Value, _part_key: &str) -> Option<String> {
        (self.media_refs_output_hook
            && message["role"] == "tool"
            && message["content"]["type"] == "tool_result")
            .then(|| "/content/content".into())
    }

    fn media_tool_result(&self, bytes: &[u8], nested: bool, scenario: &str) -> Option<Value> {
        if !self.descriptor_fixtures || self.descriptor_case.is_some_and(|case| case != scenario) {
            return None;
        }
        let image = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":large::base64(bytes)}});
        Some(
            if nested
                && matches!(
                    self.defects.media,
                    Some("refs_flattened_envelope" | "refs_envelope_digest")
                )
            {
                json!({"type":"tool_result","tool_use_id":"descriptor-call","is_error":true,
                "content":[image.clone()],"metadata_media":image})
            } else if nested
                && self
                    .defects
                    .media
                    .is_some_and(|defect| defect.starts_with("tool_"))
            {
                json!({"type":"tool_result","tool_use_id":"descriptor-call","is_error":true,"content":[
                    {"type":"text","text":"before-media"}, image, {"type":"text","text":"after-media"}
                ]})
            } else if nested {
                json!({"type":"tool_result","tool_use_id":"descriptor-call","is_error":true,"content":[image]})
            } else {
                image
            },
        )
    }

    fn plan_notes_fixture(
        &self,
    ) -> Option<cortexkit_role_llm_runner_conformance::PlanNotesFixture> {
        self.defects
            .plan_notes_fixture
            .then(session_change::notes_fixture)
    }

    fn plan_mid_run_apply_restart_supported(&self) -> bool {
        self.defects.plan_mid_run_apply_fixture
    }

    async fn plan_mid_run_apply_restart_observation(
        &self,
        _state_root: &Path,
        fixture: &cortexkit_role_llm_runner_conformance::PlanNotesFixture,
        script: Script,
    ) -> Result<cortexkit_role_llm_runner_conformance::PlanMidRunApplyObservation, HarnessError>
    {
        Ok(plan_mid_run_apply::observe(
            &self.defects,
            self.rich_ui_stamp_group,
            fixture,
            script,
        ))
    }
    async fn cut_off_user_command(
        &self,
        _handle: &FakeHandle,
        session: &str,
        after: bool,
    ) -> Result<(), HarnessError> {
        self.world()
            .user_commands
            .lock()
            .unwrap()
            .sessions
            .get_mut(session)
            .unwrap()
            .cutoff = Some(after);
        Ok(())
    }

    async fn begin_history_intake(
        &self,
        session: &str,
        texts: &[String],
    ) -> Result<bool, HarnessError> {
        history_intake::begin(self, session, texts)
    }

    async fn advance_history_intake(&self, session: &str) -> Result<bool, HarnessError> {
        history_intake::advance(self, session, false)
    }

    async fn finish_history_intake(&self, session: &str) -> Result<bool, HarnessError> {
        history_intake::advance(self, session, true)
    }

    fn history_intake_predates_ended_event(&self) -> bool {
        self.defects.history_intake_legacy
    }

    async fn arrange_follows_folder(
        &self,
        session: &str,
        scenario: cortexkit_role_llm_runner_conformance::FollowsFolderScenario,
    ) -> Result<Option<String>, HarnessError> {
        follows_folder::arrange(self, session, scenario)
    }

    async fn prepare_follows_folder_empty_scope(
        &self,
        session: &str,
        state: cortexkit_role_llm_runner_conformance::FollowsFolderEmptyScope,
    ) -> Result<Option<RouteStamp>, HarnessError> {
        follows_folder::prepare_empty(self, session, state)
    }

    async fn prepare_follows_folder_epoch(
        &self,
        session: &str,
        previous: Option<&RouteStamp>,
        describe_available: bool,
    ) -> Result<Option<(RouteStamp, String)>, HarnessError> {
        follows_folder::prepare_epoch(self, session, previous, describe_available)
    }

    async fn prepare_follows_folder_foreign(
        &self,
        session: &str,
    ) -> Result<Option<RouteStamp>, HarnessError> {
        follows_folder::prepare_foreign(self, session)
    }

    async fn hold_follows_folder_start(
        &self,
        session: &str,
        queued: bool,
    ) -> Result<bool, HarnessError> {
        Ok(follows_folder::arm(self, session, queued))
    }

    async fn await_follows_folder_start(&self, session: &str) -> Result<bool, HarnessError> {
        while !follows_folder::checked(&self.world(), session, None) {
            tokio::task::yield_now().await;
        }
        Ok(true)
    }

    async fn release_follows_folder_start(&self, session: &str) -> Result<bool, HarnessError> {
        follows_folder::release(self, session)
    }

    async fn follows_folder_run_workdir(
        &self,
        session: &str,
        run_id: &str,
    ) -> Result<String, HarnessError> {
        follows_folder::observed(&self.world(), session, run_id)
    }

    async fn seed_session_history(
        &self,
        handle: &FakeHandle,
        session: &str,
        messages: u64,
        window: u64,
    ) -> Result<(), HarnessError> {
        if !self.seed_hook {
            return Err(HarnessError::new("this fake is configured without seeding"));
        }
        handle
            .0
            .commit(
                session,
                json!({"kind":"seed", "count": messages, "window": window}),
            )
            .map_err(|Killed| HarnessError::new("killed seeding"))
    }

    async fn seed_host_history(
        &self,
        _handle: &FakeHandle,
        session: &str,
        count: u64,
        cut: bool,
    ) -> Result<(), HarnessError> {
        if !self.host_prefix_hook {
            return Err(HarnessError::new(
                "this fake is configured without host history",
            ));
        }
        let world = self.world();
        world
            .host_prefixes
            .lock()
            .unwrap()
            .insert(session.into(), history::host_entries(session, count));
        if cut {
            world.host_cuts.lock().unwrap().insert(session.into());
        }
        Ok(())
    }

    async fn seed_untimed_tool_call(
        &self,
        handle: &FakeHandle,
        session: &str,
        call: &ScriptedToolCall,
    ) -> Result<(), HarnessError> {
        handle
            .0
            .commit(
                session,
                json!({"kind":"legacy_call", "call_key": format!("legacy-{}", call.tool_call_id),
                       "tool_call_id": call.tool_call_id, "tool": call.tool,
                       "arguments": call.arguments, "content": call.result}),
            )
            .map_err(|Killed| HarnessError::new("killed seeding a call"))
    }

    async fn seed_imported_tool_call(
        &self,
        handle: &FakeHandle,
        session: &str,
        call: &ScriptedToolCall,
        call_carrier: &str,
        call_key: &str,
    ) -> Result<bool, HarnessError> {
        if self.world().defects.call_identity_no_import_hook {
            return Ok(false);
        }
        let key = if self.world().defects.call_identity_import_remints_key {
            format!("reminted-{call_key}")
        } else {
            call_key.to_owned()
        };
        handle
            .0
            .commit(
                session,
                json!({
                    "kind": "legacy_call", "call_key": key, "call_carrier": call_carrier,
                    "tool_call_id": call.tool_call_id, "tool": call.tool,
                    "arguments": call.arguments, "content": call.result,
                }),
            )
            .map_err(|Killed| HarnessError::new("killed seeding an imported call"))?;
        Ok(true)
    }

    async fn revert_session(
        &self,
        handle: &FakeHandle,
        session: &str,
        mid: &str,
    ) -> Result<(), HarnessError> {
        if self.cannot_revert {
            return Err(HarnessError::new("this runner has no revert"));
        }
        handle
            .0
            .commit(session, json!({"kind":"revert", "mid": mid}))
            .map_err(|Killed| HarnessError::new("killed reverting"))
    }

    async fn prepare_user_commands(
        &self,
        session: &str,
        fixture: &cortexkit_role_llm_runner_conformance::UserCommandFixture,
    ) -> Result<(String, Map<String, Value>), HarnessError> {
        self.prepare_commands(session, fixture)
    }

    async fn user_command_observation(
        &self,
        session: &str,
    ) -> Result<cortexkit_role_llm_runner_conformance::UserCommandObservation, HarnessError> {
        if self.no_user_command_menu {
            return Err(HarnessError::new("host has no native command menu"));
        }
        Ok(self.world().user_commands.lock().unwrap().sessions[session]
            .observation
            .clone())
    }

    async fn user_command_provider_calls(&self, session: &str) -> Result<Vec<Value>, HarnessError> {
        Ok(self.world().user_commands.lock().unwrap().sessions[session]
            .observation
            .provider_calls
            .clone())
    }

    fn host_runs_step_tool_calls_concurrently(&self) -> bool {
        !self.sequential_step_tool_calls
    }

    fn capabilities(&self) -> BTreeSet<Capability> {
        self.capabilities.clone()
    }

    fn owner_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "reserved:owner".into(),
            scope: (self.capabilities.contains(&Capability::MessageMarks)
                || self.capabilities.contains(&Capability::TagRead)
                || self.capabilities.contains(&Capability::AdoptOpen)
                || self.capabilities.contains(&Capability::AdoptImport)
                || self.defects.host_start.is_some())
            .then(|| cortexkit_role_harness::ScopeStamp {
                owner: "reserved:owner".into(),
                scope_ref: "marks-scope".into(),
                scope_epoch: 1,
            }),
        }
    }

    fn stranger_stamp(&self) -> RouteStamp {
        RouteStamp {
            principal: "reserved:stranger".into(),
            scope: None,
        }
    }

    fn scoped_session_start_stamps(&self) -> Option<(RouteStamp, RouteStamp)> {
        if self.defects.scoped_start_hook_unavailable {
            return None;
        }
        let mut owner = self.owner_stamp();
        owner.scope = Some(cortexkit_role_harness::ScopeStamp {
            owner: owner.principal.clone(),
            scope_ref: "plain-scope".into(),
            scope_epoch: 1,
        });
        let mut carrier = owner.clone();
        carrier.principal = "reserved:carrier".into();
        Some((carrier, owner))
    }

    fn flow_session_start_stamps(&self) -> Option<(RouteStamp, RouteStamp)> {
        if self.defects.flow_start_hook_unavailable {
            return None;
        }
        let mut owner = self.owner_stamp();
        owner.scope = Some(cortexkit_role_harness::ScopeStamp {
            owner: owner.principal.clone(),
            scope_ref: "flow-scope".into(),
            scope_epoch: 1,
        });
        let mut opener = owner.clone();
        opener.principal = "reserved:flow-carrier".into();
        Some((opener, owner))
    }

    async fn session_route(
        &self,
        handle: &FakeHandle,
        session: &str,
        stamp: &RouteStamp,
    ) -> Result<FakeRoute, HarnessError> {
        self.world()
            .user_commands
            .lock()
            .unwrap()
            .routed
            .insert(session.to_owned());
        Ok(FakeRoute {
            module: handle.0.clone(),
            session: session.to_owned(),
            stamp: stamp.clone(),
            refusal_consumer: None,
            billing_without_scope: false,
            billing_route_generation: self.world().billing_route_generation.load(Ordering::SeqCst),
        })
    }

    async fn causes_refusal_routes(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<(FakeRoute, FakeRoute), HarnessError> {
        assert!(self.capabilities.contains(&Capability::Causes));
        let stamp = self.owner_stamp();
        let mut plain = self.session_route(handle, session, &stamp).await?;
        let mut opted_in = self.session_route(handle, session, &stamp).await?;
        plain.refusal_consumer = Some(false);
        opted_in.refusal_consumer = Some(true);
        Ok((plain, opted_in))
    }

    fn send_fields(&self, session: &str, first: bool) -> Map<String, Value> {
        let mut fields = Map::new();
        if first && session.contains("causes-refusal") {
            fields.insert("model".into(), json!(refusal_causes::UNAVAILABLE_MODEL));
            fields.insert("plan".into(), json!({"tools": [SCRIPTED_TOOL]}));
            return fields;
        }
        if first && !self.without_plans {
            fields.insert("plan".into(), json!({ "tools": [SCRIPTED_TOOL] }));
            fields.insert("model".into(), json!("fake-model"));
            if self.defects.compaction_change_send_fields_fixture && session.contains("compaction_")
            {
                fields["plan"]["compaction_item"] =
                    json!({"provider":"fixture-compaction","preset":"identity","params":{}});
            }
            if self.capabilities.contains(&Capability::TagRead) && session.contains("tag_read_") {
                fields["plan"]["compaction_item"] =
                    json!({"provider":"fixture-compaction","preset":"identity"});
            }
        }
        fields
    }

    async fn upfront_durable_state(
        &self,
        handle: &FakeHandle,
        _session: &str,
    ) -> Result<Vec<u8>, HarnessError> {
        log::all_records(&handle.0.log)
            .map(String::into_bytes)
            .map_err(|error| HarnessError::new(error.to_string()))
    }

    async fn kept_items_fixture(
        &self,
        session: &str,
        outcome: cortexkit_role_llm_runner_conformance::KeptItemsCatalog,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::KeptItemsFixture>, HarnessError> {
        Ok(kept_items::configure(self, session, outcome))
    }

    fn upfront_plan_fields(
        &self,
        session: &str,
        upfront: Option<&[String]>,
    ) -> Option<Map<String, Value>> {
        if self.without_plans || !self.upfront_plan_fixture {
            return None;
        }
        let mut fields = self.send_fields(session, true);
        let plan = fields.get_mut("plan")?;
        plan["tools"] = json!([
            SCRIPTED_TOOL,
            cortexkit_role_llm_runner_conformance::upfront::OTHER_TOOL
        ]);
        plan["tool_items"] =
            json!([{"provider": self.tool_provider_module(), "preset": "default", "params": {}}]);
        if let Some(upfront) = upfront {
            plan["tool_items"][0]["upfront"] = json!(upfront);
        }
        Some(fields)
    }

    fn send_fields_with_tools(
        &self,
        _session: &str,
        first: bool,
        tools: &[&str],
    ) -> Option<Map<String, Value>> {
        let mut fields = Map::new();
        if first {
            fields.insert("plan".into(), json!({ "tools": tools }));
            fields.insert("model".into(), json!("fake-model"));
        }
        Some(fields)
    }

    async fn set_structured_output_support(
        &self,
        session: &str,
        supported: Option<bool>,
    ) -> Result<(), HarnessError> {
        if supported == Some(true) && self.defects.structured_output_host_unsupported {
            return Err(HarnessError::new("host cannot constrain structured output"));
        }
        self.world()
            .structured_output_support
            .lock()
            .unwrap()
            .insert(session.into(), supported);
        Ok(())
    }

    async fn model_requests(
        &self,
        session: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        if self.defects.native_empty == Some(native_empty::Mode::MissingModel)
            && session.contains(native_empty::CASE)
        {
            return Err(HarnessError::new(native_empty::ERROR_BYTES));
        }
        Ok(self
            .world()
            .model_requests
            .lock()
            .unwrap()
            .get(session)
            .cloned()
            .unwrap_or_default())
    }

    async fn notices_stored_output(
        &self,
        handle: &Self::Handle,
        session: &str,
        arguments: &Value,
    ) -> Result<(String, u32, String, String), HarnessError> {
        let sessions = handle.0.sessions.lock().unwrap();
        let sess = &sessions[session];
        let key = sess
            .calls
            .iter()
            .find(|(_, call)| &call.arguments == arguments)
            .map(|(key, _)| key)
            .ok_or_else(|| HarnessError::new("native call missing"))?;
        let message = sess
            .messages
            .iter()
            .find(|message| message.host_body["call_key"] == *key)
            .ok_or_else(|| HarnessError::new("native result missing"))?;
        Ok((
            message.mid.clone(),
            0,
            key.clone(),
            result_text(&message.host_body["content"]),
        ))
    }

    fn send_fields_with_plan(
        &self,
        session: &str,
        first: bool,
        members: &Map<String, Value>,
    ) -> Option<Map<String, Value>> {
        if self.without_plans {
            return None;
        }
        let mut fields = self.send_fields(session, first);
        if let Some(plan) = fields.get_mut("plan").and_then(Value::as_object_mut) {
            plan.extend(members.clone());
            if session.contains("adopt_import_admits_the_senders") {
                plan.insert(
                    "model".into(),
                    json!({"provider": FAKE_PROVIDER, "model": "imported-chat-model"}),
                );
            }
            let numbered = ["order-part-gone", "fork_answer_cleans_answer"]
                .iter()
                .any(|label| session.contains(label));
            if numbered && !self.without_compaction_item {
                plan.insert(
                    "compaction_item".into(),
                    json!({"provider":"fixture-compaction","preset":"identity"}),
                );
            }
        }
        Some(fields)
    }

    fn plan_sender(&self) -> Option<PlanSenderIdentity> {
        let module = if self.capabilities.contains(&Capability::SenderAttribution)
            || self.defects.attribution.is_some()
        {
            "fake-sender"
        } else {
            SENDER_MODULE
        };
        Some(PlanSenderIdentity::new(
            RouteStamp {
                principal: module.into(),
                scope: None,
            },
            module,
        ))
    }

    fn turn_system_supported(&self) -> bool {
        self.turn_system
    }

    fn turn_system_cleared_supported(&self) -> bool {
        self.turn_system_cleared
    }

    async fn configure_turn_system_cleared_route(
        &self,
        _session: Option<&str>,
        confirmed: bool,
    ) -> Result<(), HarnessError> {
        *self.world().turn_system_cleared.lock().unwrap() = confirmed;
        Ok(())
    }

    async fn hold_context_ceiling(&self, session: &str) -> Result<(), HarnessError> {
        self.world()
            .ceiling_holds
            .lock()
            .unwrap()
            .insert(session.to_owned());
        Ok(())
    }

    async fn end_context_ceiling_wait(
        &self,
        session: &str,
        view_arrived: bool,
    ) -> Result<(), HarnessError> {
        let modules = self.modules.lock().unwrap().clone();
        let module = modules
            .iter()
            .rev()
            .find(|module| module.alive.load(Ordering::SeqCst))
            .ok_or_else(|| HarnessError::new("no module is running"))?;
        module
            .end_ceiling_wait(session, view_arrived)
            .map_err(|Killed| HarnessError::new("the module was killed"))
    }

    async fn compact_in_host(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<(), HarnessError> {
        if self.cannot_compact_in_host {
            return Err(HarnessError::new("this host has no compaction"));
        }
        handle
            .0
            .commit(session, json!({ "kind": "host_compact" }))
            .map_err(|Killed| HarnessError::new("the module was killed"))
    }

    fn image_tool_result(&self, marker: &str) -> Option<Value> {
        (!self.no_image_results).then(|| image_result(marker))
    }

    async fn fork_session(
        &self,
        handle: &FakeHandle,
        parent: &str,
        fork: &str,
    ) -> Result<(), HarnessError> {
        handle
            .0
            .commit(fork, json!({ "kind": "fork", "parent": parent }))
            .map_err(|Killed| HarnessError::new("the module was killed"))
    }

    async fn change_host_metadata(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<(), HarnessError> {
        handle
            .0
            .commit(session, json!({ "kind": "host_meta" }))
            .map_err(|Killed| HarnessError::new("the module was killed"))
    }

    fn refresh_plan(
        &self,
        session: &str,
        variant: cortexkit_role_llm_runner_conformance::RefreshVariant,
    ) -> Option<cortexkit_role_llm_runner_conformance::RefreshPlan> {
        let mut plan = session_change::refresh_plan(variant)?;
        if self.defects.compaction_change_send_fields_fixture
            && session.contains("compaction_switch_")
        {
            plan.plan.insert("compaction_item".into(),
                json!({"provider":"fixture-compaction","preset":"identity","params":{"revision":2}}));
        }
        Some(plan)
    }

    fn compaction_change_plan(&self, _session: &str) -> Option<Map<String, Value>> {
        self.defects.compaction_change_fixture.then(|| {
            serde_json::from_value(json!({
                "tools": [SCRIPTED_TOOL],
                "compaction_item": {"provider":"fixture-compaction","preset":"identity","params":{}}
            }))
            .unwrap()
        })
    }

    fn compaction_switch_plan(&self, _session: &str) -> Option<Map<String, Value>> {
        if self.defects.compaction_change == Some("no_switch_fixture") {
            return None;
        }
        self.defects.compaction_change_fixture.then(|| {
            serde_json::from_value(json!({
                "tools": [SCRIPTED_TOOL, session_change::EXTRA_TOOL],
                "compaction_item": {"provider":"fixture-compaction","preset":"identity","params":{"revision":2}}
            }))
            .unwrap()
        })
    }

    fn host_plan(&self, _session: &str, alternate: bool) -> Option<Map<String, Value>> {
        let mut plan = Map::new();
        plan.insert("tools".into(), json!([SCRIPTED_TOOL]));
        if alternate {
            plan.insert("variant".into(), json!("alternate"));
        }
        Some(plan)
    }

    fn host_start_model(
        &self,
        _session: &str,
    ) -> Option<cortexkit_role_llm_runner::host_start::HostStartModel> {
        Some(cortexkit_role_llm_runner::host_start::HostStartModel::new(
            "fake", "scripted",
        ))
    }

    async fn start_host_session(
        &self,
        handle: &FakeHandle,
        session: &str,
        plan: &Map<String, Value>,
        prompt: Option<&str>,
    ) -> Result<(), HarnessError> {
        handle
            .0
            .host_start(session, plan, prompt)
            .map_err(|Killed| HarnessError::new("the module was killed"))
    }

    fn supports_adopt_host_sessions(&self) -> bool {
        !self.defects.no_adopt_host_sessions
    }

    fn supports_adopt_import(&self) -> bool {
        self.capabilities.contains(&Capability::AdoptImport)
            && self.defects.adopt_import.map(|(_, fault)| fault) != Some("no_fixture")
    }

    async fn import_session_for_adopt(
        &self,
        handle: &FakeHandle,
        session: &str,
        owner: &RouteStamp,
    ) -> Result<(Map<String, Value>, String), HarnessError> {
        let messages = [
            json!({"role": "user", "text": "An imported question"}),
            json!({"role": "assistant", "text": "An imported answer"}),
        ];
        handle
            .0
            .import_chat(owner, session, &messages)
            .map_err(|Killed| HarnessError::new("the module was killed"))?;
        let plan = Map::from_iter([("tools".into(), json!(["removed-import-tool"]))]);
        Ok((plan, errors::PLAN_STALE.into()))
    }

    fn tool_provider_module(&self) -> String {
        TOOL_MODULE.into()
    }

    fn tool_routes_plan_fields(
        &self,
        session: &str,
        routes: &Value,
        clash: bool,
    ) -> Option<Map<String, Value>> {
        if clash || !self.capabilities.contains(&Capability::ToolRoutesFixture) {
            return None;
        }
        // Only the multi-call probe uses this fake's two-provider fixture.
        let world = self.world();
        let scripts = world.scripts.lock().unwrap();
        (scripts.get(session)?.tool_calls().count() == 3).then(|| tool_routes::plan_fields(routes))
    }

    async fn tool_routes_calls(&self, session: &str) -> Result<Vec<(String, Value)>, HarnessError> {
        Ok(self
            .world()
            .tool_route_calls
            .lock()
            .unwrap()
            .get(session)
            .cloned()
            .unwrap_or_default())
    }

    async fn install_script(&self, session: &str, mut script: Script) -> Result<(), HarnessError> {
        native_empty::record_trial(self, session, &script);
        // The scripted tool's input schema requires a string `marker`
        // (`SCRIPTED_TOOL`'s docs). A host that validates input refuses a
        // call without one and never runs it, so a case scripting such a call
        // fails on that host for a reason the case doesn't test. Refusing it
        // here makes that a failure of the kit's own tests instead.
        for turn in &script.turns {
            for part in &turn.parts {
                if let ScriptedPart::ToolCall(call) = part {
                    if call.tool == SCRIPTED_TOOL && !call.arguments["marker"].is_string() {
                        return Err(HarnessError::new(format!(
                            "scripted call {} to {SCRIPTED_TOOL} has no string `marker` in its \
                             arguments, which the tool's input schema requires: {}",
                            call.tool_call_id, call.arguments
                        )));
                    }
                }
            }
        }
        if self.descriptor_case == Some("media_descriptors_frame_budget")
            && session.starts_with("cf-media-")
        {
            use cortexkit_role_llm_runner::run::RunError;
            use cortexkit_role_llm_runner_conformance::ScriptedTurn;
            let answer =
                || ScriptedTurn::new(vec![ScriptedPart::Text("fixture answer missing".into())]);
            let context_overflow = |class| {
                ScriptedTurn::new(vec![]).with_model_failure(RunError::new(
                    class,
                    "the request exceeded the context window",
                    "context_overflow",
                ))
            };
            let replacement = match self.defects.media {
                Some("frame_context_stop" | "frame_length_without_raw") => {
                    Some(answer().with_finish_reason("length"))
                }
                Some("frame_context_overflow") => Some(context_overflow("permanent")),
                Some("frame_transient_context_overflow") => Some(context_overflow("transient")),
                Some("frame_context_overflow_after_args") => {
                    script.turns[1] = context_overflow("permanent");
                    None
                }
                Some("frame_plain_text") => Some(answer()),
                _ => None,
            };
            if let Some(turn) = replacement {
                script.turns = vec![turn];
            }
        }
        self.world()
            .scripts
            .lock()
            .unwrap()
            .insert(session.to_owned(), script);
        Ok(())
    }

    async fn install_attribution_fixture(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<cortexkit_role_llm_runner_conformance::AttributionFixture, HarnessError> {
        use cortexkit_role_llm_runner_conformance::AttributionFixture;
        if self.defects.attribution_fixture_missing {
            return Ok(AttributionFixture::NotSupported);
        }
        if self.defects.attribution_cannot_hold_unattributable {
            return Ok(AttributionFixture::CannotHoldUnattributable);
        }
        let ordinal = {
            let sessions = handle.0.sessions.lock().unwrap();
            sessions[session].base + sessions[session].messages.len() as u64
        };
        let marker = format!("{session}-legacy-unknown-origin");
        handle
            .0
            .commit(session, json!({"kind":"unattributed", "marker":marker}))
            .map_err(|Killed| HarnessError::new("killed installing attribution fixture"))?;
        Ok(AttributionFixture::Installed { ordinal, marker })
    }

    async fn tool_invocations(&self, arguments: &Value) -> usize {
        self.world()
            .invocations
            .lock()
            .unwrap()
            .get(&large::encoded(arguments))
            .copied()
            .unwrap_or(0)
    }

    async fn set_scripted_tool_outcome(
        &self,
        _session: &str,
        arguments: &Value,
        outcome: ScriptedToolOutcome,
    ) -> Result<(), HarnessError> {
        if self.defects.error_result_unscriptable
            && matches!(
                outcome,
                ScriptedToolOutcome::ErrorResult { .. }
                    | ScriptedToolOutcome::LegacyErrorResult { .. }
            )
        {
            return Err(HarnessError::new(
                "the scripted provider can't send tool-result/v1 replies",
            ));
        }
        if let ScriptedToolOutcome::LegacyErrorResult { body } = &outcome {
            assert!(
                body.as_object().is_some_and(|fields| {
                    fields.get("isError").and_then(Value::as_bool) == Some(true)
                        && (fields.get("output").is_some_and(Value::is_string)
                            || fields.get("content").is_some_and(Value::is_array))
                }),
                "expected a legacy failed reply with a string `output` or array `content`"
            );
        }
        self.world()
            .tool_outcomes
            .lock()
            .unwrap()
            .insert(large::encoded(arguments), outcome);
        Ok(())
    }

    async fn dispatched_schema_pin(
        &self,
        arguments: &Value,
    ) -> Result<Option<String>, HarnessError> {
        self.world()
            .dispatched_pins
            .lock()
            .unwrap()
            .get(&large::encoded(arguments))
            .cloned()
            .ok_or_else(|| HarnessError::new("the scripted provider never received that call"))
    }

    async fn change_tool_definition(&self, session: &str) -> Result<Option<String>, HarnessError> {
        let pin = cortexkit_role_llm_runner_conformance::call_identity::CHANGED_DEFINITION
            .schema_pin
            .to_owned();
        self.world()
            .tool_pins
            .lock()
            .unwrap()
            .insert(session.to_owned(), pin.clone());
        Ok(Some(pin))
    }

    async fn deny_tool_call(
        &self,
        _session: &str,
        arguments: &Value,
    ) -> Result<bool, HarnessError> {
        self.world()
            .denied
            .lock()
            .unwrap()
            .insert(large::encoded(arguments));
        Ok(true)
    }

    fn not_executed_tool_result(
        &self,
        message: &Value,
        tool_call_id: &str,
    ) -> Option<cortexkit_role_llm_runner_conformance::ToolResultObservation> {
        if message["tool_call_id"].as_str()? != tool_call_id {
            return None;
        }
        Some(
            cortexkit_role_llm_runner_conformance::ToolResultObservation::new(
                message["content"]["executed"].as_bool()?,
                message["content"]["error"]["code"].as_str()?,
            ),
        )
    }

    fn delivery_clock_now_ms(&self) -> Option<u64> {
        (self.defects.succession != Some("missing_clock")).then(|| {
            let world = self.world();
            if self.defects.billing_owner_fixture {
                billing_owner::now(&world)
            } else {
                world.now()
            }
        })
    }

    fn reports_read_completed_at(&self) -> bool {
        self.defects.read_display_facts != Some("completion_missing_hook")
    }

    async fn tamper_attribution_prefix(
        &self,
        session: &str,
        mid: &str,
    ) -> Result<(), HarnessError> {
        for module in self.modules.lock().unwrap().iter().rev() {
            let mut sessions = module.sessions.lock().unwrap();
            if let Some(message) = sessions
                .get_mut(session)
                .and_then(|s| s.messages.iter_mut().find(|m| m.mid == mid))
            {
                for body in [&mut message.body, &mut message.host_body] {
                    let text = body["content"][0]["text"]
                        .as_str()
                        .ok_or_else(|| HarnessError::new("attributed text missing"))?;
                    body["content"][0]["text"] = json!(format!("!{}", &text[1..]));
                }
                return Ok(());
            }
        }
        Err(HarnessError::new("attributed message missing"))
    }

    async fn seed_host_created_at(
        &self,
        session: &str,
        mid: &str,
        created_at_ms: u64,
    ) -> Result<bool, HarnessError> {
        if self.defects.read_display_facts == Some("creation_missing_hook") {
            return Ok(false);
        }
        self.world()
            .host_created_at
            .lock()
            .unwrap()
            .insert((session.into(), mid.into()), created_at_ms);
        Ok(true)
    }

    async fn seed_read_tool_times(
        &self,
        session: &str,
        times: &[cortexkit_role_llm_runner::read::ToolTime],
    ) -> Result<bool, HarnessError> {
        if self.defects.read_display_facts == Some("missing_hook") {
            return Ok(false);
        }
        self.world()
            .read_tool_times
            .lock()
            .unwrap()
            .insert(session.into(), times.to_vec());
        Ok(true)
    }

    async fn advance_retention_clock(
        &self,
        session: &str,
        milliseconds: u64,
    ) -> Result<(), HarnessError> {
        self.world()
            .retention_clock_advanced_ms
            .fetch_add(milliseconds, Ordering::SeqCst);
        for module in self.modules.lock().unwrap().clone() {
            if module.alive.load(Ordering::SeqCst) {
                module.sweep(session).map_err(|Killed| {
                    HarnessError::new("module was killed while advancing retention clock")
                })?;
                module.deliver_idle(session).map_err(|Killed| {
                    HarnessError::new("module was killed while expiring queued sends")
                })?;
                spend_check_wait::tick(&module, session).map_err(|Killed| {
                    HarnessError::new("module was killed at a spending check deadline")
                })?;
                spending_unsettled::tick(&module, session).map_err(|Killed| {
                    HarnessError::new("module was killed while retrying a spending wait")
                })?;
                billing_owner::tick(&module, session).map_err(|Killed| {
                    HarnessError::new("module was killed while waiting for the payer's scope")
                })?;
            }
        }
        Ok(())
    }

    async fn await_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        for _ in 0..100 {
            if self
                .world()
                .held
                .lock()
                .unwrap()
                .contains(&large::encoded(arguments))
            {
                return Ok(());
            }
            tokio::task::yield_now().await;
        }
        Err(HarnessError::new("the call was never held"))
    }

    fn serializer_profile(&self, session: &str) -> Option<String> {
        ((profiled(session) || gemini_steps_profiled(session, &self.defects))
            && !self.defects.display_no_profile)
            .then(|| {
                if self.defects.display_pi_profile {
                    cortexkit_role_llm_runner::serializer_profile::PI
                } else if self.defects.display_opencode_v2_profile {
                    cortexkit_role_llm_runner::serializer_profile::OPENCODE_V2
                } else if self.defects.display_gemini_steps_profile {
                    cortexkit_role_llm_runner::serializer_profile::GEMINI_STEPS
                } else {
                    cortexkit_role_llm_runner::serializer_profile::ANTHROPIC_MESSAGES
                }
                .to_owned()
            })
    }

    async fn hold_next_model_stream(
        &self,
        session: &str,
        parts: usize,
    ) -> Result<(), HarnessError> {
        let world = self.world();
        if world.defects.no_model_stream_hold {
            return Err(HarnessError::new("no model stream hold"));
        }
        world
            .stream_holds
            .lock()
            .unwrap()
            .insert(session.into(), parts);
        world
            .pending_model_holds
            .lock()
            .unwrap()
            .insert(session.into());
        Ok(())
    }

    async fn switch_model(&self, session: &str, model: &str) -> Result<(), HarnessError> {
        self.world()
            .models
            .lock()
            .unwrap()
            .insert(session.into(), model.into());
        Ok(())
    }

    async fn configure_keep_warm_prices(
        &self,
        handle: &FakeHandle,
        session: &str,
        prices: &cortexkit_role_llm_runner_conformance::KeepWarmPrices,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::KeepWarmPrices>, HarnessError> {
        Ok(self
            .keep_warm_fixture
            .then(|| keep_warm::configure(&handle.0, session, prices)))
    }

    async fn advance_warm_clock(
        &self,
        handle: &FakeHandle,
        by: std::time::Duration,
    ) -> Result<Option<()>, HarnessError> {
        if !self.keep_warm_fixture {
            return Ok(None);
        }
        keep_warm::advance(&handle.0, by);
        Ok(Some(()))
    }

    async fn keep_warm_requests(
        &self,
        session: &str,
        cursor: u64,
    ) -> Result<Option<cortexkit_role_llm_runner_conformance::KeepWarmRequests>, HarnessError> {
        if !self.keep_warm_fixture {
            return Ok(None);
        }
        Ok(Some(keep_warm::requests(&self.world(), session, cursor)))
    }

    async fn fixture_cache_lifetime(&self, session: &str) -> Result<Option<u64>, HarnessError> {
        let Some(ms) = self.keep_warm_lifetime else {
            return Ok(None);
        };
        // The fixture's requests carry this lifetime without the kit setting it.
        self.world()
            .observed_cache_lifetimes
            .lock()
            .unwrap()
            .insert(session.into(), Some(ms));
        Ok(Some(ms))
    }

    async fn set_observed_cache_lifetime(
        &self,
        session: &str,
        milliseconds: Option<u64>,
    ) -> Result<(), HarnessError> {
        self.world()
            .observed_cache_lifetimes
            .lock()
            .unwrap()
            .insert(session.into(), milliseconds);
        Ok(())
    }

    async fn install_stop_all(
        &self,
        session: &str,
        one_provider_fails: bool,
    ) -> Result<bool, HarnessError> {
        let targets = ["one", "two"].map(cortexkit_role_llm_runner_conformance::StopAllTarget::new);
        self.stop_all_targets(session, &targets, one_provider_fails);
        Ok(true)
    }

    async fn install_stop_all_on_two_computers(
        &self,
        session: &str,
    ) -> Result<Option<Vec<cortexkit_role_llm_runner_conformance::StopAllTarget>>, HarnessError>
    {
        let local = cortexkit_role_llm_runner_conformance::StopAllTarget::new("one");
        let targets = vec![local.clone(), local.with_peer("computer-b")];
        self.stop_all_targets(session, &targets, false);
        Ok(Some(targets))
    }

    async fn withhold_turn_end(&self, session: &str, withheld: bool) -> Result<bool, HarnessError> {
        self.withhold_stop_all_end(session, withheld);
        Ok(true)
    }

    async fn observe_stop_all(
        &self,
        session: &str,
        _request_id: &str,
    ) -> Result<cortexkit_role_llm_runner_conformance::StopAllObservation, HarnessError> {
        Ok(self.stop_all_observation(session))
    }

    async fn hold_next_model_step(&self, session: &str) -> Result<(), HarnessError> {
        if let Some(error) = self.head_hold_error {
            let case = *self.current_case.lock().unwrap();
            if case.is_some_and(|case| case.ends_with("_head_at_cursor")) {
                return Err(HarnessError::new(error));
            }
        }
        self.world()
            .pending_model_holds
            .lock()
            .unwrap()
            .insert(session.into());
        Ok(())
    }

    async fn await_model_step(&self, session: &str) -> Result<(), HarnessError> {
        if self
            .world()
            .held_models
            .lock()
            .unwrap()
            .contains_key(session)
        {
            Ok(())
        } else {
            Err(HarnessError::new("the model request was never held"))
        }
    }

    async fn release_model_step(&self, session: &str) -> Result<(), HarnessError> {
        let run_id = self
            .world()
            .held_models
            .lock()
            .unwrap()
            .remove(session)
            .ok_or_else(|| HarnessError::new("the model request is not held"))?;
        self.world().in_flight.lock().unwrap().remove(session);
        billing_owner::report_usage(&self.world(), session, &run_id);
        if run_id.starts_with("fork:") {
            return Ok(());
        }
        for module in self.modules.lock().unwrap().clone() {
            if module.alive.load(Ordering::SeqCst) {
                module
                    .drive(session, &run_id)
                    .map_err(|_| HarnessError::new("runner was killed"))?;
                if module.has_tier_fixture(session) || queues_plain_sends(session) {
                    module
                        .deliver_idle(session)
                        .map_err(|_| HarnessError::new("runner was killed"))?;
                }
            }
        }
        Ok(())
    }

    async fn model_invocations(&self, session: &str) -> Result<usize, HarnessError> {
        Ok(self
            .world()
            .model_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _, _)| name == session)
            .count())
    }

    async fn release_tool_call(&self, arguments: &Value) -> Result<(), HarnessError> {
        let world = self.world();
        let key = large::encoded(arguments);
        if !world.held.lock().unwrap().remove(&key) {
            return Err(HarnessError::new("the call is not held"));
        }
        world.released.lock().unwrap().insert(key);
        let modules = self.modules.lock().unwrap().clone();
        for module in modules {
            if module.alive.load(Ordering::SeqCst) {
                module
                    .complete_held(arguments)
                    .map_err(|Killed| HarnessError::new("the module was killed"))?;
            }
        }
        Ok(())
    }

    async fn retention_deletion_finished(
        &self,
        handle: &FakeHandle,
        session: &str,
    ) -> Result<bool, HarnessError> {
        handle
            .0
            .sweep(session)
            .map_err(|Killed| HarnessError::new("killed during deletion inspection"))?;
        let state = handle.0.sessions.lock().unwrap().get(session).cloned();
        let content_records = log::records_of(&handle.0.log, session)
            .iter()
            .any(|(header, _)| !matches!(header.kind.as_str(), "tombstone" | "deleted"));
        Ok(
            state.is_some_and(|s| s.deleted && s.messages.is_empty() && s.calls.is_empty())
                && !content_records,
        )
    }

    fn retention_probe_params(
        &self,
        _session: &str,
        method: &str,
    ) -> Result<Option<Vec<Value>>, HarnessError> {
        match method {
            "session.list" | "session.export" => Ok(Some(vec![json!({})])),
            _ => Err(HarnessError::new(format!("unclassified op: {method}"))),
        }
    }

    async fn pause(&self) {
        self.poll_hooks();
        let modules = self.modules.lock().unwrap().clone();
        let mut seen = BTreeSet::new();
        for module in modules
            .iter()
            .rev()
            .filter(|module| module.alive.load(Ordering::SeqCst))
        {
            wait_for_account::retry_first_questions(module, &mut seen);
        }
        for module in modules {
            module.poll_routing_pauses();
            spend_declined::recheck(&module);
            if self.defects.billing_owner_fixture {
                let _ = billing_owner::recheck_cards(&module);
            }
            if module.alive.load(Ordering::SeqCst) && self.defects.follows_folder_fixture {
                follows_folder::retry_pending(&module);
            }
        }
        // Rewrite rides are timed on their own clock, so a case waiting on
        // one moves it without real or Tokio time passing.
        self.world()
            .ride_clock
            .fetch_add(RIDE_TICK_MS, Ordering::SeqCst);
        match self.pause_for {
            None => tokio::task::yield_now().await,
            Some(pause) => tokio::time::sleep(pause).await,
        }
    }
}

fn routing_clock_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn image_result(marker: &str) -> Value {
    serde_json::json!({ IMAGE_RESULT: marker })
}

pub const IMAGE_RESULT: &str = "fake_image";
