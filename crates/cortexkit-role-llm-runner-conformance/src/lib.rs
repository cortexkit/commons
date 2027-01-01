//! Live conformance for `llm-runner/v1`, pinned to the runner 0.8 contract.
//!
//! Implement [`LlmRunnerSubject`] against a real management route and scripted
//! model/tool endpoints, then call [`run_suite`] with an empty work directory.
//! [`CASES`] gives every named check and its capability gates. The in-process
//! fake is used only by this kit's own tests, including deliberately incorrect
//! runners that must be rejected by name.
//!
//! Compaction-provider and compaction-runner protocol checks belong outside
//! this kit. Native marker hooks test only the runner's full-path read and
//! rewrite-identity rules. See the README for adapter and independent-observation
//! requirements, and [`NARROWINGS`] for limits of executable coverage.

#![forbid(unsafe_code)]

#[cfg(test)]
extern crate self as cortexkit_role_llm_runner_conformance;
#[cfg(test)]
#[allow(dead_code, unreachable_patterns)]
#[path = "../tests/fake/mod.rs"]
mod fork_fake;

mod account_route;
mod admission;
mod adopt;
mod answer_check;
mod archive_pruning;
mod attachments;
mod attribution;
pub mod block_order;
mod cache_policy;
pub mod call_identity;
mod call_input_receipt;
mod call_outcomes;
mod call_yield;
mod cancel;
mod cancel_withdraw;
pub use answer_check::{
    ANSWER_CHECK_AFTER_END, ANSWER_CHECK_AFTER_FAILURE, ANSWER_CHECK_AFTER_REMINDER,
};
mod card_withdrawal;
pub use card_withdrawal::{CardWithdrawalBudgetPeer, CARD_WITHDRAWAL_CUT};
mod kept_items;
pub use kept_items::{KeptItemsCatalog, KeptItemsFixture};
mod cases;
mod compaction_change;
mod cost;
mod crash;
mod delivery_order;
mod directives;
mod display;
mod drive;
mod finish_reason;
mod follow;
mod fork_answer;
mod head_at_cursor;
mod head_selection;
mod head_sender;
mod held_calls;
mod held_release;
mod pool_reset;
pub use held_release::HeldReleaseObservation;
mod notice_yield;
mod step_limits;
pub use call_yield::CallYieldObservation;
mod call_control_dependencies;
mod stop_all;
pub use stop_all::{StopAllObservation, StopAllTarget};
mod billing_owner;
mod follows_folder;
pub use billing_owner::{
    BillingBudgetQuestion, BillingHoldRelease, BillingOwnerActivity, BillingProviderRequest,
    BillingScope,
};
mod history_intake;
mod host_history;
mod host_start;
mod input_token_cap;
mod interrupt_reason;
mod joined_sends;
mod keep_warm;
pub use keep_warm::{KeepWarmPrices, KeepWarmRequest, KeepWarmRequests};
mod last_run_error;
mod live;
mod live_ids;
mod media;
mod message_marks;
mod message_senders;
mod mid_run_model;
mod not_delivered;
mod notice_keep;
mod notices;
mod on_spend_limit;
mod spending_key;
mod subscribe_lanes;
pub use spending_key::{SpendingKeyProbe, SpendingKeyTrace};
mod output_refs;
mod plan_mid_run_apply;
mod plan_notes;
mod plan_view;
mod post_tool_hooks;
mod refusal_causes;
mod selected_turn;
mod spend_check_wait;
mod spend_declined;
mod spending_unsettled;
pub use post_tool_hooks::{saved_output::SavedOutputPlace, PostToolReply, ScriptedPostToolHook};
pub use subject::{SpendingUnsettledAnswer, SpendingUnsettledPoint};
mod step_hooks;
mod stopped_reply;
pub use step_hooks::{HookRefreshPlan, ScriptedHookProvider};
pub mod progress;
mod promote;
mod read_contract;
mod read_display_facts;
mod report;
mod restart_survival;
mod retention;
mod sealed_first;
mod send_identity;
mod send_receipt;
mod session_outline;
mod tag_read;
pub use mid_run_model::{MidRunModelFixture, MidRunModelIngress, MidRunModelStage};
pub use plan_mid_run_apply::{PlanMidRunApplyObservation, PlanMidRunModelRequest};
pub use restart_survival::{RestartMode, RestartPoint, RestartSurvivalObservation};
pub use selected_turn::{SelectedTurnFixture, SelectedTurnOldSend, SelectedTurnStage};
pub mod rich_ui_stamp;
mod route;
pub mod routed_accounts;
mod run_awaits;
mod run_parameters;
mod run_reads;
mod run_usage;
mod runner;
mod scope_admission;
mod sealed_formats;
mod send_helpers;
mod sender_succession;
mod service_tier;
mod session_change;
mod session_class;
mod session_hold;
mod session_retention;
mod session_usage;
mod signed_tool_change;
pub use signed_tool_change::{SignedToolChange, SignedToolChangeObservation};
mod reply_method;
pub mod step_events;
mod step_ref;
mod structured_output;
mod subject;
mod system_text_default;
mod system_text_facts;
mod tool_calls;
mod tool_result_limit;
mod tool_routes;
mod turn_end_stamp;
mod turn_end_word;
pub mod upfront;
pub use fork_answer::tools::ForkToolCallObservation;
mod user_commands;
mod wait_for_account;

pub use cortexkit_role_harness as harness;
pub use cortexkit_role_llm_runner as wire;
pub use cortexkit_role_step_transform_provider as step_transform;
pub use progress::{SuiteOptions, SuiteProgress};
pub use report::{CaseOutcome, CaseReport, CaseSpec, SuiteReport, SuiteVerdict, CASES, NARROWINGS};
pub use route::{envelope, OpenSubscription, Reply, RouteFailure, RunnerRoute, SubscribeOutcome};
pub use routed_accounts::RecordingRoutingPeer;
pub use runner::{run_suite, run_suite_with, SetupError};
pub use subject::{
    AccountWaitCause, ArchivePruningPart, AttachmentMimeFixture, AttributionFixture, Capability,
    FollowsFolderEmptyScope, FollowsFolderScenario, LiveIdsObservation, LlmRunnerSubject,
    ModelRequestObservation, ModelToolResultObservation, PlanNotesFixture, PlanSenderIdentity,
    RawModelRequestObservation, RefreshPlan, RefreshVariant, Script, ScriptedLateEntry,
    ScriptedPart, ScriptedToolCall, ScriptedToolOutcome, ScriptedTurn, ScriptedUsage,
    SpendCheckActivity, SpendLimitPoint, StoredToolResult, SystemTextDefaultObservation,
    ToolResultCutObservation, ToolResultLimitObservation, ToolResultObservation,
    UserCommandFixture, UserCommandObservation, NO_MODEL_HOLD,
};

/// The one tool every scripted call names. The runner adapter's scripted tool
/// provider serves it, and the session plan it builds makes it available.
///
/// Its input schema is [`call_identity::DISPATCHED_DEFINITION`]'s: an object
/// whose `marker` is a required string, with other members allowed. Every
/// scripted call to it carries a string `marker`, so its input passes that
/// schema's validation on a host that checks input before running a call.
pub const SCRIPTED_TOOL: &str = "conformance_echo";
