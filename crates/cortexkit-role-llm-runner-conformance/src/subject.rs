//! What the runner adapter supplies beyond its harness: the capabilities
//! it declares, how to reach a session's management route, and a scripted
//! model and tool endpoints.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine};
use cortexkit_role_harness::{Harness, HarnessError, RouteStamp};
use cortexkit_role_llm_runner::capabilities as groups;
use serde_json::{Map, Value};

/// The message of the error from [`LlmRunnerSubject::hold_next_model_step`] that says the
/// adapter can't hold a model step at all, and not that holding one went wrong. The default
/// method answers it. An adapter that implements the method only for some of its runners
/// answers it for the others.
pub const NO_MODEL_HOLD: &str = "held model step is not implemented";

/// A native delayed-storage fixture's captured wire frames. Construct with
/// [`Self::new`]; the phases are separated by actual storage (or an abort).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LiveIdsObservation {
    pub before_storage: Vec<Value>,
    pub after_storage: Vec<Value>,
    pub stored_mid: Option<String>,
}

/// Input facts for the attachment MIME case and a sample of the refused type.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AttachmentMimeFixture {
    pub accepted: String,
    pub refused: String,
    pub refused_bytes: Vec<u8>,
}

impl AttachmentMimeFixture {
    pub fn new(accepted: impl Into<String>, refused: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            accepted: accepted.into(),
            refused: refused.into(),
            refused_bytes: bytes,
        }
    }
}

impl Default for AttachmentMimeFixture {
    fn default() -> Self {
        let gif = STANDARD
            .decode("R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==")
            .expect("the built-in GIF sample is base64");
        Self::new("image/png", "image/gif", gif)
    }
}

impl LiveIdsObservation {
    pub fn new(
        before_storage: Vec<Value>,
        after_storage: Vec<Value>,
        stored_mid: Option<String>,
    ) -> Self {
        Self {
            before_storage,
            after_storage,
            stored_mid,
        }
    }
}

/// A capability a conformance case requires of the runner or its harness.
/// A case whose requirement the runner adapter does not declare is reported as
/// skipped with the missing names, never as passed.
///
/// Non-exhaustive: the role adds groups over time, so a `match` outside this
/// crate keeps a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Capability {
    /// Session cache lifetime and warming requests.
    CachePolicy,
    /// `keep_warm: tool_waits`: warming only during a run's tool waits.
    CacheToolWaits,
    /// Opaque session labels with frozen labelled-session admission.
    SessionClass,
    /// The owner can hold a session against new or automatically resumed turns.
    SessionHold,
    /// Applied plan system text and offered tools, admitted like session reads.
    PlanView,
    /// Display-only end-of-turn word on the plan and applied plan view.
    TurnEndWord,
    /// Provider service levels; the kit checks omitted served metadata on unknown wires.
    ServiceTier,
    /// Explicit persistent reasoning on supported models and planes.
    PersistentReasoning,
    /// Durable plan-selected model and next-run tier.
    HeadSelection,
    /// In-place pruning of archived reasoning, with the native fixture hooks.
    ArchivePrunesReasoning,
    /// Preset-less system-text admission checked against the daemon catalog.
    SystemTextDefault,
    /// Chunked uploads, send references and session-scoped media reads.
    Attachments,
    /// Non-template sends with media content need no prompt text.
    MediaOnlySend,
    /// The `transcript_reads` group: `session.read` and `session.head`.
    TranscriptReads,
    /// The `host_history` group: `session.history`, the session's whole
    /// surviving history paged by opaque cursors.
    HostHistory,
    /// The `run_ops` group: `run.result` and run attribution.
    RunOps,
    /// Poll run.status, without transcript reads.
    RunStatus,
    /// Cancel active or paused runs under the session owner's scope.
    RunCancel,
    /// Withdraws open spending cards after their runs end (runner contract §6.2).
    CardWithdrawal,
    /// One reminder when the person's message went unanswered.
    AnswerCheck,
    /// Withdraw a submission before it starts.
    Retract,
    /// The `dispatch_attribution` group: per-call fields on a page.
    DispatchAttribution,
    /// The `streaming` group: `session.subscribe` from a page's `head`.
    Streaming,
    /// The `steer` delivery mode of `session.send`.
    Steer,
    /// Atomically move the caller's queued send into the running turn; requires steer.
    SendPromote,
    /// Send a proved undelivered message again on the session's chosen model.
    SelectedTurn,
    /// The `queue` delivery mode of `session.send`. Cases start every
    /// session it writes with a `queue` send (the mode an absent `delivery`
    /// means), so every case that needs a written session requires it.
    Queue,
    /// Admission of a session's frozen plan, including explicit compaction preset validation.
    Plans,
    /// The `interrupt` delivery mode of `session.send`.
    Interrupt,
    /// The `session_change` group: `session.refresh`,
    /// `session.refresh_policy` and `session.flush_prefix`. Its cases need
    /// [`LlmRunnerSubject::refresh_plan`] and
    /// [`LlmRunnerSubject::model_requests`].
    SessionChange,
    /// Opt-in plan notes; needs the defaulted `plan_notes_fixture` hook.
    PlanNotes,
    /// Inline reads that reference media without describing large text.
    MediaRefs,
    /// Structured tool media references only on explicitly opted-in reads.
    ToolMediaRefs,
    /// Initial host-history intake state on the head; optional seeded-intake hooks.
    HistoryIntake,
    /// Whole-session retention with limits from `role.describe.retention`.
    Retention,
    /// Per-session storage policies and owner release.
    SessionRetention,
    /// The durable session input-token cap on `session.send.budget`.
    InputTokenCap,
    /// Positive model-response limit in `stop_when.max_steps`.
    MaxSteps,
    /// Positive per-response output cap in `generation.max_output_tokens`.
    MaxOutputTokens,
    /// Per-response `generation.temperature`. The scripted model must accept
    /// the full 0 to 2 range so the kit can observe unchanged forwarding.
    Temperature,
    /// An empty `tools` list suppresses plan tools and host built-ins.
    NoTools,
    /// Stable trailing directives on completed runs, requested at admission.
    TurnDirectives,
    /// Durable reasons recorded when sealing interrupted runs.
    InterruptReason,
    /// Schema-shaped run output on `session.send.structured_output`.
    StructuredOutput,
    /// `session.adopt`: the owner takes over a session the host started
    /// with a plan applied, without sending a prompt.
    Adopt,
    /// Open an unknown plain-scope session through `session.adopt`, applying
    /// its plan without a prompt. Requires `adopt` and `plans` on the runner.
    AdoptOpen,
    /// Give an imported chat its first plan through `session.adopt`, without a
    /// message or run. Requires `adopt` and `plans` on the runner.
    AdoptImport,
    /// `run.tool_calls`: a run's tool calls as a paged list.
    RunToolCalls,
    /// Per-run token usage (`usage`) on `run.result` and `run.status`.
    RunUsage,
    /// Normalized last-model-step finish on results and ended status.
    FinishReason,
    /// Phase and deadlines for the active model step in `run.status`.
    StepLiveness,
    /// The whole text of a cut tool result in a file that the note names
    /// (llm-runner §11.3.1). It goes with [`Self::ToolResultCut`]. The adapter
    /// implements [`LlmRunnerSubject::offer_output_read`],
    /// [`LlmRunnerSubject::saved_output_place`] and
    /// [`LlmRunnerSubject::stored_tool_result`].
    SavedOutput,
    /// Durable session spend on `session.head`.
    SessionUsage,
    /// `session.send` with `delivery_order`, plan-named senders and plan
    /// templates.
    DeliveryOrder,
    /// Plan template datetime slots with pinned UTC minute rendering.
    TemplateDatetime,
    /// One-hop retry/status lookup through a plan sender's predecessor.
    SenderSuccession,
    /// Trusted relay headers, verified facts and header-free display rows.
    SenderAttribution,
    /// Runner-owned notices, reader facts and delivery events.
    Notices,
    /// Positive agent/automatic-notice marks on sends and display facts.
    MessageMarks,
    /// Agent display names and notice marks on carried agent words.
    NoticeWithSpeaksFor,
    /// Owner-only protection for notices carrying a person's words.
    NoticeKeep,
    /// Resolve model-visible part numbers in the request that produced a call.
    TagRead,
    /// Resolve a tag with `window: "history"` even when its entry was hidden by compaction.
    TagReadHistory,
    /// Opt-in client ids, tool times, assistant completion times and reasoning
    /// summaries on raw read entries.
    ReadDisplayFacts,
    /// Guaranteed caller-visible module-send identities on read envelopes.
    SendIds,
    /// `send.status`: what a re-send of a `send_id` would answer, without
    /// its body.
    SendStatus,
    /// Owner-only lookup of exact call input evidence.
    CallInputReceipt,
    /// Owner user-command relay, with replies isolated from model history.
    UserCommands,
    /// The `history_display` group: `session.history` with `form:
    /// "display"`, each entry as a canonical display row.
    HistoryDisplay,
    /// The `live_events` group: typed control and display events, `seq`
    /// on every frame and the attach replay of the step in flight on
    /// `session.subscribe`.
    LiveEvents,
    /// Opt-in provisional display ids until the host stores a message.
    LiveIds,
    /// Ordered live block announcements and stored part-order facts.
    BlockOrder,
    /// The `client_message_id` group: `client_message_id` on
    /// `session.send`, shown on the user message's display row.
    ClientMessageId,
    /// The `on_spend_limit` group: `session.send` with `on_spend_limit`
    /// (llm-runner §9.33).
    OnSpendLimit,
    OtherKeyAtLimit,
    DecisionAccountsOnly,
    /// The `causes` group: structured explanations beside the existing codes.
    Causes,
    /// The `wait_for_account` group: `session.send` with `wait_for_account`
    /// and `session.head` with `waiting_send` (llm-runner §9.35).
    WaitForAccount,
    /// Runner-owned spending check waits (llm-runner §9.36).
    SpendCheckWait,
    SpendingUnsettled,
    /// Runs work in the live scope epoch's directory (llm-runner §9.37).
    FollowsFolder,
    /// Keeps the payer fixed for a parent-billed session.
    BillingOwner,
    /// The `run_cause` group: `send_id` on the live `run_started` event,
    /// naming the send that started the run, absent only for a turn the
    /// host started with no send.
    RunCause,
    /// Non-stored step-finished hints joined to native durable history.
    StepEvents,
    /// Sign-in methods whose accounts the runner admits through routing.
    RoutedAccounts,
    /// On-request lists of the providers and models the runner can drive.
    Serves,
    /// Routing's provider and model names for runner-owned account admission.
    AccountRoute,
    /// Runner-held admissions and runner-sent blocking account observations.
    AdmissionReports,
    /// Private read-only model conversations rooted in a head snapshot.
    ForkAnswer,
    /// Cache-preserving, lowering-only effort hints on fork asks.
    ForkEffort,
    /// The runner adapter can hold a session's next request at the context
    /// ceiling, as a missing compaction view would, and end the wait either
    /// way. See [`LlmRunnerSubject::hold_context_ceiling`].
    HoldContextCeiling,
    /// The runner adapter can change a session's metadata in the host (a
    /// title, a timestamp the host keeps), a change that does not reach the
    /// model. See [`LlmRunnerSubject::change_host_metadata`].
    HostMetadataChange,
    /// The runner under test can move its retention clock forward on request, so expiry and deletion happen without waiting in real time. For tests only; release builds must not offer it.
    RetentionClock,
    /// The runner adapter's scripted tool provider can hold a received call
    /// until the case releases it. See
    /// [`LlmRunnerSubject::await_tool_call`] and
    /// [`LlmRunnerSubject::release_tool_call`].
    HoldToolCalls,
    /// The adapter can stop the runner orderly with no time to drain a held
    /// call. See [`LlmRunnerSubject::stop_with_zero_drain`].
    ZeroDrainStop,
    /// The runner adapter records the texts each model request carried, as
    /// the model received them, in
    /// [`ModelRequestObservation::rendered`]. See
    /// [`LlmRunnerSubject::model_requests`].
    RenderedModelInput,
    /// Two scripted tool providers with routed calls and raw request capture.
    /// The adapter implements [`LlmRunnerSubject::tool_routes_plan_fields`]
    /// and [`LlmRunnerSubject::tool_routes_calls`] for a runner declaring
    /// `tool_routes`.
    ToolRoutesFixture,
    /// The runner applies llm-runner §11.3.1's cut instead of the discard:
    /// a provider result over 51,200 bytes or 2,000 lines keeps its start and
    /// gains one note, and the runner never emits `tool_result_too_large` for
    /// it. A harness declaration, not a role group: the contract lets a runner
    /// keep the discard until its providers fit. The adapter implements
    /// [`LlmRunnerSubject::cut_tool_result`]. Leave it undeclared for a runner
    /// that still discards; `tool_result_too_large_is_error` then applies.
    ToolResultCut,
    /// The runner cuts failed results to its host's own limit (llm-runner
    /// §11.3.1, "A host's own limit for failed results"): a legacy failed
    /// body and a refusal reach the host within that limit, a refusal
    /// measured as the runner renders it for the host. A harness declaration,
    /// not a role group. The adapter implements
    /// [`LlmRunnerSubject::host_error_limit`], and
    /// [`LlmRunnerSubject::render_refusal_for_host`] when the runner hands
    /// the host a refusal rendered rather than as its plain message.
    ToolResultHostLimit,
    /// The runner calls a result's `post_tool` hooks before it cuts the
    /// result (llm-runner §11.3.1, "Hooks first, then the cut"). A harness
    /// declaration, not a role group; it goes with [`Self::ToolResultCut`].
    /// The adapter implements [`LlmRunnerSubject::install_post_tool_hooks`]
    /// and [`LlmRunnerSubject::stored_tool_result`]. Leave it undeclared for a
    /// runner that still cuts first or has no `post_tool` hook: the
    /// `tool_result_hooks_first_` cases are then inapplicable, and the verdict
    /// stays what it was.
    ToolResultHooksFirst,
    /// Harness opt-in for ending work when a person declines a spending card.
    /// Not a role group. Uses [`Self::RunOps`] and the scripted budget peer
    /// installed by [`LlmRunnerSubject::install_card_withdrawal_budget_peer`].
    SpendDeclined,
    /// The role group `pre_user_replace`: a provider with the user's grant may
    /// change the user's own message (llm-runner §11.2). The adapter implements
    /// [`LlmRunnerSubject::install_step_hooks`].
    PreUserReplace,
    /// The role group `hooks_at_acceptance`: a refreshed plan's hooks count
    /// from its acceptance on (llm-runner §10.2). The adapter implements
    /// [`LlmRunnerSubject::install_step_hooks`] and
    /// [`LlmRunnerSubject::step_hooks_refresh_plan`].
    HooksAtAcceptance,
    /// The role group `hook_structured`: a `post_tool` hook that reads
    /// structured data gets it and may replace it (llm-runner §11.3.1). The
    /// adapter implements [`LlmRunnerSubject::install_step_hooks`],
    /// [`LlmRunnerSubject::set_scripted_tool_outcome`] for
    /// [`ScriptedToolOutcome::ToolResultV1`] and
    /// [`LlmRunnerSubject::stored_tool_result`].
    HookStructured,
    /// The role group `stopped_reply` (llm-runner §6.2). The cases also need
    /// [`Self::RenderedModelInput`].
    StoppedReply,
    /// The harness can kill the runner at this point of
    /// `cortexkit_role_llm_runner::points`. Never listed by
    /// [`LlmRunnerSubject::capabilities`]: the conformance driver derives it from
    /// [`Harness::declared_points`].
    KillAt(&'static str),
    /// The fixture that the case of this name needs and the adapter didn't give.
    /// Never listed by [`LlmRunnerSubject::capabilities`]: the verdict names a
    /// case with it that was skipped for no missing capability.
    CaseFixture(&'static str),
}

impl Capability {
    #[allow(non_upper_case_globals)]
    #[deprecated(since = "0.8.11", note = "renamed to Notices")]
    pub const ResultRides: Self = Self::Notices;

    /// The role groups represented by this enum, in the order of
    /// `cortexkit_role_llm_runner::capabilities::GROUPS`.
    pub const GROUPS: &'static [Capability] = &[
        Self::CachePolicy,
        Self::CacheToolWaits,
        Self::SessionClass,
        Self::SessionHold,
        Self::PlanView,
        Self::TurnEndWord,
        Self::ServiceTier,
        Self::PersistentReasoning,
        Self::HeadSelection,
        Self::ArchivePrunesReasoning,
        Self::SystemTextDefault,
        Self::Attachments,
        Self::MediaOnlySend,
        Self::TranscriptReads,
        Self::HostHistory,
        Self::RunOps,
        Self::RunStatus,
        Self::RunCancel,
        Self::CardWithdrawal,
        Self::AnswerCheck,
        Self::Retract,
        Self::DispatchAttribution,
        Self::Streaming,
        Self::Steer,
        Self::SendPromote,
        Self::Queue,
        Self::Plans,
        Self::Interrupt,
        Self::SessionChange,
        Self::PlanNotes,
        Self::MediaRefs,
        Self::ToolMediaRefs,
        Self::HistoryIntake,
        Self::Retention,
        Self::SessionRetention,
        Self::InputTokenCap,
        Self::MaxSteps,
        Self::MaxOutputTokens,
        Self::Temperature,
        Self::NoTools,
        Self::TurnDirectives,
        Self::InterruptReason,
        Self::StructuredOutput,
        Self::Adopt,
        Self::AdoptOpen,
        Self::AdoptImport,
        Self::RunToolCalls,
        Self::RunUsage,
        Self::FinishReason,
        Self::StepLiveness,
        Self::SavedOutput,
        Self::SessionUsage,
        Self::DeliveryOrder,
        Self::TemplateDatetime,
        Self::SenderSuccession,
        Self::SenderAttribution,
        Self::Notices,
        Self::MessageMarks,
        Self::NoticeWithSpeaksFor,
        Self::NoticeKeep,
        Self::TagRead,
        Self::TagReadHistory,
        Self::ReadDisplayFacts,
        Self::SendIds,
        Self::SendStatus,
        Self::CallInputReceipt,
        Self::UserCommands,
        Self::HistoryDisplay,
        Self::LiveEvents,
        Self::LiveIds,
        Self::BlockOrder,
        Self::ClientMessageId,
        Self::OnSpendLimit,
        Self::OtherKeyAtLimit,
        Self::DecisionAccountsOnly,
        Self::Causes,
        Self::WaitForAccount,
        Self::SpendCheckWait,
        Self::SpendingUnsettled,
        Self::FollowsFolder,
        Self::BillingOwner,
        Self::RunCause,
        Self::StepEvents,
        Self::RoutedAccounts,
        Self::Serves,
        Self::AccountRoute,
        Self::AdmissionReports,
        Self::ForkAnswer,
        Self::ForkEffort,
        Self::PreUserReplace,
        Self::HooksAtAcceptance,
        Self::HookStructured,
        Self::StoppedReply,
    ];

    /// The name the report prints. A group prints as the role spells it.
    pub fn name(self) -> String {
        match self.group() {
            Some(group) => group.to_owned(),
            None => match self {
                Self::HoldToolCalls => "hold_tool_calls".to_owned(),
                Self::ZeroDrainStop => "zero_drain_stop".to_owned(),
                Self::HoldContextCeiling => "hold_context_ceiling".to_owned(),
                Self::HostMetadataChange => "host_metadata_change".to_owned(),
                Self::RetentionClock => "advance_retention_clock".to_owned(),
                Self::RenderedModelInput => "rendered_model_input".to_owned(),
                Self::ToolRoutesFixture => "tool_routes_fixture".to_owned(),
                Self::ToolResultCut => "tool_result_cut".to_owned(),
                Self::ToolResultHostLimit => "tool_result_host_limit".to_owned(),
                Self::ToolResultHooksFirst => "tool_result_hooks_first".to_owned(),
                Self::SpendDeclined => "spend_declined".to_owned(),
                Self::KillAt(point) => format!("kill_at:{point}"),
                Self::CaseFixture(case) => format!("fixture_for:{case}"),
                _ => unreachable!("every other capability is a group"),
            },
        }
    }

    /// The role's name for a capability group, or `None` for a harness
    /// capability.
    pub fn group(self) -> Option<&'static str> {
        Some(match self {
            Self::CachePolicy => groups::CACHE_POLICY,
            Self::CacheToolWaits => groups::CACHE_TOOL_WAITS,
            Self::SessionClass => groups::SESSION_CLASS,
            Self::SessionHold => groups::SESSION_HOLD,
            Self::PlanView => groups::PLAN_VIEW,
            Self::TurnEndWord => groups::TURN_END_WORD,
            Self::ServiceTier => groups::SERVICE_TIER,
            Self::PersistentReasoning => groups::PERSISTENT_REASONING,
            Self::HeadSelection => groups::HEAD_SELECTION,
            Self::ArchivePrunesReasoning => groups::ARCHIVE_PRUNES_REASONING,
            Self::SystemTextDefault => groups::SYSTEM_TEXT_DEFAULT,
            Self::Attachments => groups::ATTACHMENTS,
            Self::MediaOnlySend => groups::MEDIA_ONLY_SEND,
            Self::UserCommands => groups::USER_COMMANDS,
            Self::TranscriptReads => groups::TRANSCRIPT_READS,
            Self::HostHistory => groups::HOST_HISTORY,
            Self::RunOps => groups::RUN_OPS,
            Self::RunStatus => groups::RUN_STATUS,
            Self::RunCancel => groups::RUN_CANCEL,
            Self::CardWithdrawal => groups::CARD_WITHDRAWAL,
            Self::AnswerCheck => groups::ANSWER_CHECK,
            Self::Retract => groups::RETRACT,
            Self::DispatchAttribution => groups::DISPATCH_ATTRIBUTION,
            Self::Streaming => groups::STREAMING,
            Self::Steer => groups::STEER,
            Self::SendPromote => groups::SEND_PROMOTE,
            Self::SelectedTurn => groups::SELECTED_TURN,
            Self::Queue => groups::QUEUE,
            Self::Plans => groups::PLANS,
            Self::Interrupt => groups::INTERRUPT,
            Self::SessionChange => groups::SESSION_CHANGE,
            Self::PlanNotes => groups::PLAN_NOTES,
            Self::MediaRefs => groups::MEDIA_REFS,
            Self::ToolMediaRefs => groups::TOOL_MEDIA_REFS,
            Self::HistoryIntake => groups::HISTORY_INTAKE,
            Self::Retention => groups::RETENTION,
            Self::SessionRetention => groups::SESSION_RETENTION,
            Self::InputTokenCap => groups::INPUT_TOKEN_CAP,
            Self::MaxSteps => groups::MAX_STEPS,
            Self::MaxOutputTokens => groups::MAX_OUTPUT_TOKENS,
            Self::Temperature => groups::TEMPERATURE,
            Self::NoTools => groups::NO_TOOLS,
            Self::TurnDirectives => groups::TURN_DIRECTIVES,
            Self::InterruptReason => groups::INTERRUPT_REASON,
            Self::StructuredOutput => groups::STRUCTURED_OUTPUT,
            Self::Adopt => groups::ADOPT,
            Self::AdoptOpen => groups::ADOPT_OPEN,
            Self::AdoptImport => groups::ADOPT_IMPORT,
            Self::RunToolCalls => groups::RUN_TOOL_CALLS,
            Self::RunUsage => groups::RUN_USAGE,
            Self::FinishReason => groups::FINISH_REASON,
            Self::StepLiveness => groups::STEP_LIVENESS,
            Self::SavedOutput => groups::SAVED_OUTPUT,
            Self::SessionUsage => groups::SESSION_USAGE,
            Self::DeliveryOrder => groups::DELIVERY_ORDER,
            Self::TemplateDatetime => groups::TEMPLATE_DATETIME,
            Self::SenderSuccession => groups::SENDER_SUCCESSION,
            Self::SenderAttribution => groups::SENDER_ATTRIBUTION,
            Self::Notices => groups::NOTICES,
            Self::MessageMarks => groups::MESSAGE_MARKS,
            Self::NoticeWithSpeaksFor => groups::NOTICE_WITH_SPEAKS_FOR,
            Self::NoticeKeep => groups::NOTICE_KEEP,
            Self::TagRead => groups::TAG_READ,
            Self::TagReadHistory => groups::TAG_READ_HISTORY,
            Self::ReadDisplayFacts => groups::READ_DISPLAY_FACTS,
            Self::SendIds => groups::SEND_IDS,
            Self::SendStatus => groups::SEND_STATUS,
            Self::CallInputReceipt => groups::CALL_INPUT_RECEIPT,
            Self::HistoryDisplay => groups::HISTORY_DISPLAY,
            Self::LiveEvents => groups::LIVE_EVENTS,
            Self::LiveIds => groups::LIVE_IDS,
            Self::BlockOrder => groups::BLOCK_ORDER,
            Self::ClientMessageId => groups::CLIENT_MESSAGE_ID,
            Self::OnSpendLimit => groups::ON_SPEND_LIMIT,
            Self::OtherKeyAtLimit => groups::OTHER_KEY_AT_LIMIT,
            Self::DecisionAccountsOnly => groups::DECISION_ACCOUNTS_ONLY,
            Self::Causes => groups::CAUSES,
            Self::WaitForAccount => groups::WAIT_FOR_ACCOUNT,
            Self::SpendCheckWait => groups::SPEND_CHECK_WAIT,
            Self::SpendingUnsettled => groups::SPENDING_UNSETTLED,
            Self::FollowsFolder => groups::FOLLOWS_FOLDER,
            Self::BillingOwner => groups::BILLING_OWNER,
            Self::RunCause => groups::RUN_CAUSE,
            Self::StepEvents => groups::STEP_EVENTS,
            Self::RoutedAccounts => groups::ROUTED_ACCOUNTS,
            Self::Serves => groups::SERVES,
            Self::AccountRoute => groups::ACCOUNT_ROUTE,
            Self::AdmissionReports => groups::ADMISSION_REPORTS,
            Self::ForkAnswer => groups::FORK_ANSWER,
            Self::ForkEffort => groups::FORK_EFFORT,
            Self::PreUserReplace => groups::PRE_USER_REPLACE,
            Self::HooksAtAcceptance => groups::HOOKS_AT_ACCEPTANCE,
            Self::HookStructured => groups::HOOK_STRUCTURED,
            Self::StoppedReply => groups::STOPPED_REPLY,
            Self::HoldToolCalls
            | Self::ZeroDrainStop
            | Self::HoldContextCeiling
            | Self::HostMetadataChange
            | Self::RetentionClock
            | Self::RenderedModelInput
            | Self::ToolRoutesFixture
            | Self::ToolResultCut
            | Self::ToolResultHostLimit
            | Self::ToolResultHooksFirst
            | Self::SpendDeclined
            | Self::KillAt(_)
            | Self::CaseFixture(_) => return None,
        })
    }

    /// The group capability the role spells `name`, if any.
    pub fn from_group(name: &str) -> Option<Self> {
        Self::GROUPS
            .iter()
            .copied()
            .find(|capability| capability.group() == Some(name))
    }
}

/// Where in a run a scripted person's spending limit starts refusing
/// spending checks, for [`LlmRunnerSubject::prepare_spend_limit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpendLimitPoint {
    /// Already reached when the send's run checks spending before its first
    /// model step.
    BeforeFirstStep,
    /// Not reached for the run's first model step or its tool calls, so that
    /// step's tool results are recorded; reached before its next model step.
    AfterToolResults,
}

/// Observations at the budget, routing and model boundaries, not inferred from
/// the runner's management replies.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct SpendCheckActivity {
    pub spending_checks: usize,
    pub cards_requested: usize,
    /// The account and model of each actual model invocation, in call order.
    pub model_targets: Vec<(String, String)>,
}

/// Boundaries at which the adapter can answer a spending check with a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpendingUnsettledPoint {
    BeforeReceipt,
    AfterReceipt,
    BetweenSteps,
    CacheWarmup,
}

/// Answer from the scripted spending dependency, not from the runner under test.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpendingUnsettledAnswer {
    Wait,
    Allow,
    Silent,
    RoutingWait { choice: Option<String> },
    RoutingRejectsChoice,
}

/// Scope and filesystem arrangements for [`LlmRunnerSubject::arrange_follows_folder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FollowsFolderScenario {
    /// Set the initial live scope to an existing directory.
    Initial,
    /// Raise the epoch to a different existing directory; leave the old one in place.
    Moved,
    /// Raise the epoch to name a path that does not exist.
    Missing,
    /// Raise the epoch to name an existing regular file, not a directory.
    File,
    /// Stage a new epoch with a missing directory for the next queued start.
    MissingBeforeQueuedStart,
    /// Stop answering scope lookups without ending the stored live epoch.
    OwnerSilent,
}

/// What the runner can know about a session whose live epoch has no workdir.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FollowsFolderEmptyScope {
    /// An existing `head` session with no record on this machine of an earlier workdir.
    Head,
    /// An existing non-`head` session that came from elsewhere, with no evidence of whether it had a workdir.
    Unknown,
    /// A non-`head` session that the case has already run here with a workdir.
    PreviouslyLocal,
    /// A non-`head` scope that has never named a workdir, in which the case will start the session here.
    KnownFolderless,
}

/// An account or model-admission state the adapter can put on a session for
/// the `wait_for_account` cases through
/// [`LlmRunnerSubject::prepare_account_wait`]. The first five are causes a
/// `wait_for_account` send waits for; the last three are causes waiting
/// cannot change (llm-runner §9.35).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccountWaitCause {
    /// Accounts the session may use are at their usage limit, with reset
    /// time `next_ms` when routing knows one. The send's `send_awaits` carries
    /// reason `account_limit` (`RunReason::AccountLimit`) and `next_ms` when
    /// `next_ms` is given.
    AccountLimit { next_ms: Option<u64> },
    /// Every account the session may use is at its limit, waiting for any to
    /// come free. The send's `send_awaits` carries reason `account_free`
    /// (`RunReason::AccountFree`) and no `next_ms`.
    AccountFree,
    /// Routing's in-flight capacity is occupied. `send_awaits` carries
    /// `party: "runner"` and reason `concurrency_full`
    /// (`RunReason::ConcurrencyFull`), and `next_ms` from routing's reset
    /// time when `next_ms` is given.
    ConcurrencyFull { next_ms: Option<u64> },
    /// Routing told the caller to hold. `send_awaits` carries reason
    /// `routing_hold` (`RunReason::RoutingHold`) and `next_ms` when given.
    RoutingHold { next_ms: Option<u64> },
    /// The sign-in the model needs has ended and the person can renew it.
    /// `send_awaits` carries reason `auth_required`
    /// (`RunReason::AuthRequired`), `party: "person"` and `person.action:
    /// "sign_in"`.
    SignInEnded,
    /// The model isn't in the model list (`model_unknown`). Waiting cannot
    /// change it: even a `wait_for_account` send is refused `model_unknown`.
    ModelUnknown,
    /// No active key or sign-in is left for the model's provider and the
    /// runner can't start one (`provider_not_signed_in`). Waiting cannot
    /// change it: even a `wait_for_account` send is refused
    /// `provider_not_signed_in`.
    ProviderNotSignedIn,
    /// Routing refused permanently (`account_selection_final`). Waiting
    /// cannot change it: even a `wait_for_account` send is refused
    /// `account_selection_final`.
    RoutingFinal,
}

impl AccountWaitCause {
    /// Whether waiting can change this cause (`false` for the three final
    /// causes that must refuse even a `wait_for_account` send).
    pub fn can_wait(self) -> bool {
        !matches!(
            self,
            Self::ModelUnknown | Self::ProviderNotSignedIn | Self::RoutingFinal
        )
    }
}

/// A scripted model, written without any provider's wire protocol: a list
/// of assistant turns, each the whole answer to one model request, in the
/// order the model gives them. The runner adapter must translate the script
/// to its runner's model protocol without changing the scripted content.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script {
    pub turns: Vec<ScriptedTurn>,
}

/// One assistant turn: its parts, in the order the model emits them.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ScriptedTurn {
    pub parts: Vec<ScriptedPart>,
    /// Raw reason the scripted model or host reports, in the source named by
    /// `model_finish_reason_source`. `None` means no reason, not a natural stop.
    /// For output-cap fixtures, a response actually truncated by the received
    /// cap reports that source's length reason instead of this value.
    pub finish_reason: Option<String>,
    /// Report exactly these counts, or omit input usage entirely for `None`.
    /// Adapters must not fill in missing usage with an estimate or zero.
    /// For output-cap cases, the scripted provider honours the maximum it
    /// actually receives, truncating the response and reporting its actual
    /// output usage rather than the full, untruncated scripted count.
    pub usage: Option<ScriptedUsage>,
    /// Fail the model request instead of returning parts. The adapter drives
    /// its real provider-failure path, preserving classification and timing;
    /// it must not synthesize management replies. Used only when
    /// [`LlmRunnerSubject::supports_model_failure_fixture`] returns true.
    pub model_failure: Option<cortexkit_role_llm_runner::run::RunError>,
    argument_prefixes: BTreeMap<String, String>,
}

/// Usage reported by one completed model request, at face value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScriptedUsage {
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    /// Output the provider reports as reasoning, already part of
    /// `output_tokens`; a step that reports none leaves it `None`.
    pub reasoning_tokens: Option<u64>,
}

/// Decoded facts from a native tool-result body, not a shared wire shape.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolResultObservation {
    pub executed: bool,
    pub code: String,
}

/// A cut result decoded from the runner's stored result (llm-runner
/// §11.3.1), never inferred from the script that supplied the original
/// output.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolResultCutObservation {
    /// The model-visible text the runner stored for the call: the kept text
    /// and the note, joined as the runner joins a result's text parts (a
    /// cut refusal's message already holds both).
    pub text: String,
    pub is_error: bool,
    /// The stored result's error code: a `tool-result/v1` `errorCode`, or a
    /// refusal's code.
    pub error_code: Option<String>,
    /// The `lines_omitted` the runner recorded with the stored result.
    pub lines_omitted: u64,
    /// The `bytes_omitted` the runner recorded with the stored result.
    pub bytes_omitted: u64,
    /// The note part exactly as the runner stored it, its leading `\n`
    /// included, when the runner stores a result's text parts separately;
    /// `None` when the adapter can't tell the note part apart (a cut
    /// refusal's message is one text). Set with
    /// [`ToolResultCutObservation::with_note_part`].
    pub note_part: Option<String>,
}

impl ToolResultCutObservation {
    pub fn new(
        text: impl Into<String>,
        is_error: bool,
        error_code: Option<String>,
        lines_omitted: u64,
        bytes_omitted: u64,
    ) -> Self {
        Self {
            text: text.into(),
            is_error,
            error_code,
            lines_omitted,
            bytes_omitted,
            note_part: None,
        }
    }

    /// Report the note part as the runner stored it (llm-runner §11.3.1).
    /// The `tool_result_cut_note_starts_its_line` case checks it, and is
    /// inapplicable without it.
    pub fn with_note_part(mut self, note_part: impl Into<String>) -> Self {
        self.note_part = Some(note_part.into());
        self
    }
}

/// A tool result as the runner stored it after its `post_tool` hooks and the
/// cut (llm-runner §11.3.1), decoded from the runner's store or its native
/// transcript, never inferred from the script or from a hook's answer.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct StoredToolResult {
    /// Its text parts, note included, joined as the runner joins them.
    pub text: String,
    pub is_error: bool,
    /// Its error code: a `tool-result/v1` `errorCode`, or the runner's own
    /// reason, such as `post_tool_unavailable`.
    pub error_code: Option<String>,
    /// How many images it has.
    pub images: usize,
    /// The program data the runner keeps for it, wherever it keeps that.
    pub structured_content: Option<Value>,
    /// The cut facts recorded with it.
    pub cut: Option<cortexkit_role_llm_runner::tool_result_limit::ResultCut>,
}

impl StoredToolResult {
    /// A successful result of `text` alone.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn with_error(mut self, code: Option<String>) -> Self {
        self.is_error = true;
        self.error_code = code;
        self
    }

    pub fn with_images(mut self, images: usize) -> Self {
        self.images = images;
        self
    }

    pub fn with_structured_content(mut self, data: Value) -> Self {
        self.structured_content = Some(data);
        self
    }

    pub fn with_cut(
        mut self,
        cut: cortexkit_role_llm_runner::tool_result_limit::ResultCut,
    ) -> Self {
        self.cut = Some(cut);
        self
    }
}

/// An oversized result decoded from the runner's stored native error result,
/// never inferred from the script that supplied the original output.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolResultLimitObservation {
    pub reason: String,
    pub bytes: u64,
    pub limit: u64,
    pub text: String,
    pub is_error: bool,
}

impl ToolResultLimitObservation {
    pub fn new(
        reason: impl Into<String>,
        bytes: u64,
        limit: u64,
        text: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self {
            reason: reason.into(),
            bytes,
            limit,
            text: text.into(),
            is_error,
        }
    }
}

impl ToolResultObservation {
    pub fn new(executed: bool, code: impl Into<String>) -> Self {
        Self {
            executed,
            code: code.into(),
        }
    }
}

/// One tool result as received by the scripted model, in its native input.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelToolResultObservation {
    pub tool_call_id: String,
    pub is_error: bool,
    /// The reason carried by the result, if present.
    pub code: Option<String>,
    /// The model-visible text of the result.
    pub text: String,
}

impl ModelToolResultObservation {
    pub fn new(
        tool_call_id: impl Into<String>,
        is_error: bool,
        code: Option<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            is_error,
            code,
            text: text.into(),
        }
    }
}

/// What one model request carried, as the scripted model received it.
/// Recorded by the runner adapter outside the runner, never reconstructed
/// from configuration or replies.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ModelRequestObservation {
    /// Provider, model and variant observed at model dispatch, not taken from
    /// the plan or a runner reply. Used by the imported-session sender case.
    pub model: Option<cortexkit_role_llm_runner::read::HeadModel>,
    /// Applied abstract level decoded from the request actually received by
    /// the model, not inferred from the send or runner's usage.
    pub service_tier_applied: Option<String>,
    /// The output-token maximum actually sent to the model, if any.
    pub max_output_tokens: Option<u64>,
    /// The sampling temperature actually sent to the model, if any.
    pub temperature: Option<f64>,
    /// The names of the tools the request offered, in request order.
    pub tools: Vec<String>,
    /// The schema the request asked the provider to shape the final text
    /// with, if any.
    pub final_text_schema: Option<Value>,
    /// The input schema of the `submit_result` tool, if the request offered
    /// it.
    pub submit_result_schema: Option<Value>,
    /// Every text the request carried (each text part, each tool result's
    /// text, each label), in request order, exactly as the model received
    /// it, a rendered tag prefix included. Recorded when the adapter
    /// declares [`Capability::RenderedModelInput`]; empty otherwise.
    pub rendered: Vec<String>,
    /// System/developer-authority texts actually received by the scripted
    /// provider. Required for `Notices`, not inferred from delivery modes.
    /// `None` means not observed, distinct from an observed empty list.
    pub system_text: Option<Vec<String>>,
    /// System texts bearing the provider's next-user-message clearing marker,
    /// observed at model ingress, not inferred from send modes. Required when
    /// `turn_system_cleared_supported` opts into the cleared-ride cases.
    pub cleared_system_text: Option<Vec<String>>,
    /// Results in request order with their native model call IDs. Decode them
    /// at model ingress, not from the script or session transcript.
    pub tool_results: Vec<ModelToolResultObservation>,
}

/// A raw request captured by the scripted model, outside the runner's state.
/// `fork_id: None` identifies the head; a fork request names its issued id.
/// Preserve the JSON bytes as received, including member order and whitespace;
/// parsing and reserializing would hide frozen-prefix changes.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct RawModelRequestObservation {
    pub fork_id: Option<String>,
    pub body: Vec<u8>,
}

impl RawModelRequestObservation {
    pub fn new(fork_id: Option<String>, body: Vec<u8>) -> Self {
        Self { fork_id, body }
    }
}

impl ModelRequestObservation {
    pub fn with_temperature(mut self, temperature: f64) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_max_output_tokens(mut self, limit: u64) -> Self {
        self.max_output_tokens = Some(limit);
        self
    }

    pub fn new(tools: Vec<String>) -> Self {
        Self {
            tools,
            ..Self::default()
        }
    }

    pub fn with_final_text_schema(mut self, schema: Value) -> Self {
        self.final_text_schema = Some(schema);
        self
    }

    pub fn with_submit_result_schema(mut self, schema: Value) -> Self {
        self.submit_result_schema = Some(schema);
        self
    }

    pub fn with_rendered(mut self, rendered: Vec<String>) -> Self {
        self.rendered = rendered;
        self
    }
}

impl ScriptedUsage {
    pub fn new(
        input_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        output_tokens: u64,
    ) -> Self {
        Self {
            input_tokens,
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
            reasoning_tokens: None,
        }
    }

    /// Report some of this step's output as reasoning. It is a breakdown of
    /// `output_tokens`, not a count added to it, so it must not exceed them.
    pub fn with_reasoning_tokens(mut self, tokens: u64) -> Self {
        self.reasoning_tokens = Some(tokens);
        self
    }
}

/// One part of an assistant turn.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptedPart {
    /// A text part, emitted exactly as written.
    Text(String),
    /// A reasoning part. Never part of a run's final text.
    Reasoning(String),
    /// A tool call, with the result the scripted tool provider answers it
    /// with.
    ToolCall(ScriptedToolCall),
}

/// A scripted tool call and its scripted result.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptedToolCall {
    /// The model's id for the call. Display only: cases reuse one id
    /// across turns on purpose.
    pub tool_call_id: String,
    /// [`crate::SCRIPTED_TOOL`], served by the scripted tool provider, or
    /// `submit_result` (`cortexkit_role_llm_runner::structured_output::SUBMIT_RESULT_TOOL`)
    /// in a structured-output case, which the runner handles itself: its
    /// `arguments` are the submitted value and its `result` is unused.
    pub tool: String,
    /// The call's arguments. Unique within a conformance run, so the scripted
    /// tool provider can find the call's result by them.
    pub arguments: Value,
    /// What the scripted tool provider answers the call with.
    pub result: Value,
    /// Hold the call in the tool provider until the case releases it.
    /// Only set when the runner adapter declares [`Capability::HoldToolCalls`].
    pub hold: bool,
}

/// What the scripted provider does instead of returning a successful result.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScriptedToolOutcome {
    /// Respond to the dispatched call with a provider error carrying `message`.
    ProviderError { message: String },
    /// Close the route after receiving the call without replying to it.
    CutOff,
    /// Answer the call with a `tool-result/v1` error reply: one text part
    /// `text`, `isError: true` and `errorCode` `code`. Opt the tool into
    /// `tool-result/v1` for this answer. An adapter whose provider can't send
    /// it returns an error from
    /// [`LlmRunnerSubject::set_scripted_tool_outcome`], and a case that needs
    /// it is then inapplicable.
    ErrorResult { code: String, text: String },
    /// Answer the call with a failed reply that is not in `tool-result/v1`.
    /// `body` is the complete legacy JSON object, including `isError: true`.
    /// The adapter passes the object unchanged, without another wrapper,
    /// so the runner can select the output it sends to the model. An adapter whose
    /// provider can't send it returns an error from
    /// [`LlmRunnerSubject::set_scripted_tool_outcome`], and a case that needs
    /// it is then inapplicable.
    LegacyErrorResult { body: Value },
    /// Answer the call with exactly this `tool-result/v1` body, which may hold
    /// several parts, an image, a part of an unknown type, `structuredContent`
    /// and `isError`. Opt the tool into `tool-result/v1` for this answer. An
    /// adapter whose provider can't send it returns an error from
    /// [`LlmRunnerSubject::set_scripted_tool_outcome`], and a case that needs
    /// it is then inapplicable.
    ToolResultV1 { body: Value },
}

/// An entry the scripted provider publishes after its held first reply.
/// Kinds and reasons remain open strings, like the tool-provider wire contract.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ScriptedLateEntry {
    pub kind: String,
    pub result: Option<Value>,
    pub reason: Option<String>,
}

impl ScriptedLateEntry {
    pub fn result(result: Value) -> Self {
        Self {
            kind: "result".into(),
            result: Some(result),
            reason: None,
        }
    }
    pub fn not_started(reason: impl Into<String>) -> Self {
        Self {
            kind: "not_started".into(),
            result: None,
            reason: Some(reason.into()),
        }
    }
    pub fn expired() -> Self {
        Self {
            kind: "expired".into(),
            result: None,
            reason: None,
        }
    }
    pub fn kind(&self) -> &str {
        &self.kind
    }
    pub fn result_body(&self) -> Option<&Value> {
        self.result.as_ref()
    }
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

impl Script {
    /// Every tool call in the script, in order.
    pub fn tool_calls(&self) -> impl Iterator<Item = &ScriptedToolCall> {
        self.turns
            .iter()
            .flat_map(|turn| turn.parts.iter())
            .filter_map(|part| match part {
                ScriptedPart::ToolCall(call) => Some(call),
                _ => None,
            })
    }
}

impl ScriptedTurn {
    pub fn new(parts: Vec<ScriptedPart>) -> Self {
        Self {
            parts,
            finish_reason: None,
            usage: None,
            model_failure: None,
            argument_prefixes: BTreeMap::new(),
        }
    }

    pub fn with_finish_reason(mut self, reason: impl Into<String>) -> Self {
        self.finish_reason = Some(reason.into());
        self
    }

    /// Stream `prefix` for the named tool call instead of encoding its full
    /// arguments. The turn's raw finish reason must signal an output limit.
    pub fn with_tool_argument_prefix(
        mut self,
        tool_call_id: impl Into<String>,
        prefix: impl Into<String>,
    ) -> Self {
        self.argument_prefixes
            .insert(tool_call_id.into(), prefix.into());
        self
    }

    /// Raw argument bytes to send for this call, if it is cut off mid-JSON.
    pub fn tool_argument_prefix(&self, tool_call_id: &str) -> Option<&str> {
        self.argument_prefixes.get(tool_call_id).map(String::as_str)
    }

    pub fn with_model_failure(mut self, error: cortexkit_role_llm_runner::run::RunError) -> Self {
        self.model_failure = Some(error);
        self
    }

    pub fn with_usage(mut self, usage: ScriptedUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    /// The turn's text parts, in order.
    pub fn text_parts(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().filter_map(|part| match part {
            ScriptedPart::Text(text) => Some(text.as_str()),
            _ => None,
        })
    }
}

/// A module the suite names in a session plan's `senders`, and the route
/// identity it reaches the session with.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PlanSenderIdentity {
    /// The stamp a route opened by that module carries.
    pub stamp: RouteStamp,
    /// The module id the plan names, which the runner matches against the
    /// stamp's attested principal.
    pub module: String,
}

impl PlanSenderIdentity {
    pub fn new(stamp: RouteStamp, module: impl Into<String>) -> Self {
        Self {
            stamp,
            module: module.into(),
        }
    }
}

/// Which plan [`LlmRunnerSubject::refresh_plan`] builds for a
/// `session.refresh`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefreshVariant {
    /// A plan the runner accepts for the session whose model-facing tool
    /// set differs from the session's first plan's, every tool of it inside
    /// any tool set the host fixed at start.
    ChangedTools,
    /// A plan naming a tool outside the tool set the host fixed at start.
    OutsideHostSet,
    /// A plan keeping a tool's name but changing its description or input
    /// schema from the definition the host fixed at start.
    ChangedDefinition,
}

/// A plan for `session.refresh` and what the cases expect of it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct RefreshPlan {
    /// The full fetch plan, as the request's `plan` carries it.
    pub plan: Map<String, Value>,
    /// For [`RefreshVariant::ChangedTools`], the model-facing tool names a
    /// model request offers once the plan applies. For the other variants,
    /// the names a `tool_outside_host_set` refusal must list.
    pub tools: Vec<String>,
}

/// A pending-plan scenario. The adapter configures its real plan provider
/// with this plan and keeps the model/route/cache/view stable until a flush.
/// The initial plan offers `removed_tool`; this plan removes it and changes
/// system text. Observations still come from the model and tool endpoints.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PlanNotesFixture {
    pub plan: Map<String, Value>,
    pub system_note: String,
    pub new_system_text: String,
    pub removed_tool: String,
    pub(crate) restoration: Option<(Map<String, Value>, String)>,
}

impl PlanNotesFixture {
    pub fn new(
        plan: Map<String, Value>,
        system_note: impl Into<String>,
        new_system_text: impl Into<String>,
        removed_tool: impl Into<String>,
    ) -> Self {
        Self {
            plan,
            system_note: system_note.into(),
            new_system_text: new_system_text.into(),
            removed_tool: removed_tool.into(),
            restoration: None,
        }
    }

    /// Enable the restoration cases. The plan must fetch exactly the initial
    /// system text and tool surface. The correction must be a short, distinct
    /// note undoing `system_note`, not part of either plan's system text.
    pub fn with_restoration(
        mut self,
        plan: Map<String, Value>,
        correction: impl Into<String>,
    ) -> Self {
        self.restoration = Some((plan, correction.into()));
        self
    }
}

impl RefreshPlan {
    pub fn new(plan: Map<String, Value>, tools: Vec<String>) -> Self {
        Self { plan, tools }
    }
}

/// The native-record fixture for the unknown-origin attribution rule.
/// Its ordinal and marker come from fixture construction, never from a read reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttributionFixture {
    /// A durably installed message whose run cannot be determined.
    Installed { ordinal: u64, marker: String },
    /// No fixture hook: the named conformance case must fail.
    NotSupported,
    /// The adapter declares that every native write path records a run.
    /// Only the unknown-origin rule is inapplicable, not the route-driven rules.
    CannotHoldUnattributable,
}

/// The adapter for a live runner under test: its harness and runner-specific
/// configuration. Every case request must go over the runner's real management
/// route; the adapter must not synthesize management replies for the runner.
///
/// Cases open routes with [`LlmRunnerSubject::session_route`], because every
/// role op rides a session-bound route; they do not call [`Harness::route`].
/// Compaction terms are defined by the separate `cortexkit-role-compaction`
/// contract; this kit does not check that protocol.
#[async_trait]
pub trait LlmRunnerSubject: Harness {
    /// Whether dropping the handle and reopening its state root can exercise
    /// a real orderly restart with pending sends on a held session.
    fn supports_session_hold_restart(&self) -> bool {
        false
    }

    /// Make the next queued turn fail admission before its first model request.
    /// Return the class and provider code the real admission path will report,
    /// or `None` if the adapter cannot arrange that refusal. Do not refuse the
    /// send itself or synthesize the send status or run result.
    async fn stage_start_refusal(
        &self,
        _session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner::run::RunError>, HarnessError> {
        Ok(None)
    }

    /// Arm the next run to end at an account limit after a model request.
    /// Supply `routing_detail` through the real routing refusal path and
    /// `failed_account_reset_ms` through the provider's limit signal. Do not
    /// synthesize run or head answers. Return false when the runner cannot
    /// exercise a terminal (rather than paused) limit this way.
    async fn prepare_terminal_pool_reset(
        &self,
        _session: &str,
        _routing_detail: &Value,
        _failed_account_reset_ms: u64,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Stop the runner through its planned-stop path, with a zero tool drain
    /// budget, and return once the runner has stopped. Leave any held provider
    /// call unanswered through the seal; do not kill the process or simulate
    /// a result or terminal state in the adapter.
    async fn stop_with_zero_drain(&self, _handle: Self::Handle) -> Result<(), HarnessError> {
        Err(HarnessError::new("zero-drain stop is not implemented"))
    }

    /// An IANA zone the runner knows, used for cache-policy hours requests.
    /// Zone knowledge is not discoverable through the flag-only capability.
    fn cache_policy_zone(&self) -> &str {
        "Etc/UTC"
    }

    /// Whether the scripted test route reports the model's cache lifetime.
    /// Return `false` if the route leaves the lifetime unknown and the contract
    /// requires its steps to omit `cache`. Only `cache_policy_step_report`
    /// becomes inapplicable; other cache-policy cases still run.
    fn test_route_reports_cache_lifetime(&self) -> bool {
        true
    }

    /// Whether this adapter drives hosts that outlive a runner process restart.
    /// False leaves the restart-survival experiments inapplicable. True
    /// requires `restart_survival` and skips cases that cut a held tool call.
    fn host_survives_restart(&self) -> bool {
        false
    }

    /// Drive a fresh experiment on `state_root`, restarting only the runner
    /// (crash or orderly) at `point`. Hold the actual model answer, provider
    /// reply, or send confirmation until after restarting. The send point is
    /// after host handoff but before confirmation; record all later handoffs,
    /// including after a replay of its send_id. For a held keyed call, use a
    /// provider keeping its reply under `reply_custody`, and count executions
    /// independently across both processes. Finish the turn naturally with
    /// `marker` as its final assistant text; capture the active run before and
    /// during recovery, then its terminal result and native stored reply.
    ///
    /// Save a durable cursor before restart; let the host store events and
    /// lose some live text while the runner is down. Resume using that cursor,
    /// recording complete prior/resumed frames and independent host events in
    /// order. Include the run's start and end and a later run's start/end.
    /// Set [`crate::RestartSurvivalObservation::downtime_event_count`] to the
    /// count of recorded host events after the cursor at the moment of reattach,
    /// so only the downtime events are compared in exact host order.
    /// Never reconstruct frames, replies, host records or counts from scripts.
    /// Reads and Stop must use the real management route. Capture native pid
    /// and start-time identities independently for both runner processes and
    /// the surviving host; a no-op restart or replacement host earns no credit.
    ///
    /// `UnknownHost` withholds liveness evidence, checks the head, issues owner
    /// Stop while the host is still unknown, then resolves it alive. Observe
    /// that only that session's turn is interrupted and another active session
    /// on the same host is unchanged. `Recovering` holds reattach, reads every
    /// served read op, tries a host-dependent mutation, and observes store writes.
    /// The adapter owns process/host cleanup. Missing hooks fail opted-in cases;
    /// they never count as a pass or as not applicable.
    async fn restart_survival_observation(
        &self,
        _state_root: &std::path::Path,
        _point: crate::RestartPoint,
        _mode: crate::RestartMode,
        _marker: &str,
    ) -> Result<crate::RestartSurvivalObservation, HarnessError> {
        Err(HarnessError::new(
            "restart-survival experiment hook is not implemented",
        ))
    }

    /// Run a spending-limit experiment against the real runner and its peers.
    /// Keep a trace at the routing, budget, approvals, model, and tool boundaries,
    /// not in the runner's state. An adapter with no such fixture returns `None`.
    async fn spending_key_trace(
        &self,
        _probe: crate::SpendingKeyProbe,
        _marker: &str,
    ) -> Result<Option<crate::SpendingKeyTrace>, HarnessError> {
        Ok(None)
    }

    /// Opt in when the adapter can cut and resume the experiment at the model
    /// boundary. An opted-in adapter must implement the observation hook.
    fn plan_mid_run_apply_restart_supported(&self) -> bool {
        false
    }

    /// Drive one fresh session on `state_root` using `fixture` and the supplied
    /// two-step `script`. Read its actual session capabilities from the source
    /// named by `role.describe`; if `mid_run_apply` is not `true`, return just
    /// the advertised capabilities. Otherwise, start on the old tools and
    /// system text. Only when the runner declares `rich_ui_stamp`, use stamped
    /// plans with distinct stamps on the initial and replacement system text.
    /// Step one writes assistant text and calls the tool the refresh removes.
    /// While that step is in flight, submit a `notes_until_rebuild` refresh
    /// with the fixture's plan and note. Capture the pending baseline before
    /// letting step two proceed. Make that request a riding point: no cached
    /// history would survive even without applying the pending plan. For
    /// example, change the compaction view's first history message while
    /// retaining the open tool loop and its result.
    ///
    /// Hold step two's answer at provider ingress. Read the applied baseline
    /// and display rows, then restart the runner on the same state root before
    /// completing the request. A cut before provider ingress does not qualify:
    /// the received bytes are the reference for any retries. Read the baseline
    /// again after restart before releasing the answer, then let the same run
    /// finish. Capture display rows and the replayed `run_started` after finish.
    ///
    /// Read baselines, rows, events and the run result over the real runner
    /// routes. Outside the runner, record the stamps (when declared) at the
    /// plan provider and every request attempt at the model provider. Do not
    /// reconstruct bytes, decoded request facts, stamps, rows or replies from
    /// the script or a previous capture, and do not simulate the restart.
    /// The adapter owns process cleanup.
    async fn plan_mid_run_apply_restart_observation(
        &self,
        _state_root: &std::path::Path,
        _fixture: &PlanNotesFixture,
        _script: Script,
    ) -> Result<crate::PlanMidRunApplyObservation, HarnessError> {
        Err(HarnessError::new(
            "plan mid-run apply restart experiment hook is not implemented",
        ))
    }

    /// Script at least two real session-bound providers, including one failure
    /// when requested. Observe frozen and currently applied plans independently.
    /// Do not synthesize runner replies, turn termination, or durable storage.
    async fn install_stop_all(
        &self,
        _session: &str,
        _one_provider_fails: bool,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }
    /// Like [`Self::install_stop_all`], with one provider that the session's plan reaches
    /// on two connected computers and that answers on both. Return its two targets, or
    /// `None` when the fixture has only one computer; that case is then inapplicable.
    async fn install_stop_all_on_two_computers(
        &self,
        _session: &str,
    ) -> Result<Option<Vec<crate::StopAllTarget>>, HarnessError> {
        Ok(None)
    }
    /// While `withheld`, keep the runner from making the end of this session's turn
    /// durable, for example by blocking that one write, without failing it. The runner
    /// still receives the stop. With `false` the write goes through. Return false when
    /// the fixture can't do this; that case is then inapplicable.
    async fn withhold_turn_end(
        &self,
        _session: &str,
        _withheld: bool,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }
    /// Read actual stop requests and durable turn/reply commits from outside
    /// the runner, using one monotonically ordered observation log.
    async fn observe_stop_all(
        &self,
        _session: &str,
        _request_id: &str,
    ) -> Result<crate::StopAllObservation, HarnessError> {
        Err(HarnessError::new("no stop-all observation hook"))
    }

    /// Whether the host dispatches a step's tool calls concurrently. This
    /// defaults to true so adapters keep running the two-call `notice_yield`
    /// case as before. Return false for a host that runs one call at a time;
    /// the first held call would prevent the second from starting.
    fn host_runs_step_tool_calls_concurrently(&self) -> bool {
        true
    }

    /// Install a real waiting provider with `call-yield/v1` on its manifest
    /// and session route, `call.yield/v1` on its catalog tool, plus late-results
    /// and held-reply support.
    /// If `block_answer`, withhold the yield answer/final frame until released.
    /// Multiple calls in the same session may install independent fixtures;
    /// keep each answer blocked until that call is released.
    /// The default supplies no fixture; it does not simulate a passing runner.
    async fn install_call_yield(
        &self,
        _session: &str,
        _arguments: &Value,
        _block_answer: bool,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Read actual incoming yield/withdraw requests and durable notice/store
    /// events from outside the runner; never infer these from configuration.
    /// Cancellation cases use the captured call key and all withdrawals the
    /// provider received for the session, including calls with other keys.
    async fn observe_call_yield(
        &self,
        _session: &str,
        _arguments: &Value,
        _send_id: &str,
    ) -> Result<crate::call_yield::CallYieldObservation, HarnessError> {
        Err(HarnessError::new("no call-yield observation hook"))
    }

    /// Make the installed scripted provider refuse `tool.withdraw` with a
    /// `reason` member as `invalid_request` naming `arguments.reason` in its
    /// detail, without withdrawing the call. Accept withdrawal without that
    /// member. Return false if the provider cannot be configured this way.
    async fn reject_tool_withdraw_reason(
        &self,
        _session: &str,
        _arguments: &Value,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Snapshot actual durable admission state and the plan-fetch request log
    /// outside the runner, including baseline creation and send-id reservations.
    /// Notice-yield refusal cases compare these bytes before and after a send.
    /// Return None when the adapter cannot observe these effects independently;
    /// those cases then report inapplicable rather than assuming no write.
    async fn call_yield_admission_state(
        &self,
        _session: &str,
    ) -> Result<Option<Vec<u8>>, HarnessError> {
        Ok(None)
    }

    /// Release the provider's withheld yield answer and call final frame.
    async fn release_call_yield(&self, arguments: &Value) -> Result<(), HarnessError> {
        self.release_tool_call(arguments).await
    }

    /// Install a real provider for this call that answers it with a held
    /// first reply (`held-reply/v1`, reason `running`, not answering a
    /// yield). Its manifest provides `call-yield/v1` and `held-release/v1`,
    /// its catalog tags the tool `call.yield/v1`, and it declares
    /// `late_results`. On an accepted release it records the call's scripted
    /// result as the call's one terminal late entry (kind `result`, no `held`
    /// member) and sends no notice of its own during the case. Report the
    /// call through [`Self::await_held_reply`]. The default supplies no
    /// fixture; it does not simulate a passing runner.
    async fn install_held_release(
        &self,
        _session: &str,
        _arguments: &Value,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Read the actual `tool.yield` requests the held-release provider
    /// received for this call, and the notices durably stored in the session,
    /// from outside the runner; never infer them from configuration.
    async fn observe_held_release(
        &self,
        _session: &str,
        _arguments: &Value,
    ) -> Result<crate::HeldReleaseObservation, HarnessError> {
        Err(HarnessError::new("no held-release observation hook"))
    }
    /// Read the carrying result directly from the host's store, independently
    /// of runner read replies. Required for `Notices`. The returned output
    /// is the native tool's text payload, without wrappers or ride rendering;
    /// identify the carrying message, its stored top-level part index and key.
    async fn notices_stored_output(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _arguments: &Value,
    ) -> Result<(String, u32, String, String), HarnessError> {
        Err(HarnessError::new(
            "native notice result inspection is not implemented",
        ))
    }

    #[deprecated(since = "0.8.11", note = "renamed to notices_stored_output")]
    async fn result_rides_stored_output(
        &self,
        handle: &Self::Handle,
        session: &str,
        arguments: &Value,
    ) -> Result<(String, u32, String, String), HarnessError> {
        self.notices_stored_output(handle, session, arguments).await
    }

    /// Drive one fresh session whose host names an assistant message only
    /// when storing it. Attach with `request` before streaming any words,
    /// capture the message's frames while storage is held, then store it
    /// (`store = true`) or abort without persisting it (`false`). Capture any
    /// later display deltas too; a host that stores only at message end may
    /// have none.
    ///
    /// Return only that message's frames and its `display_reset` signals, not
    /// other messages' or runs' events. Return a loss-free observation: if the
    /// stream reports a `display_gap`, drive the scenario again rather than
    /// returning a capture with a gap. Keep each phase in wire order on the
    /// same subscription. `stored_mid` must come from native storage,
    /// not from the stream. Observe the real runner; do not synthesize frames.
    /// `None` means this host/adapter cannot drive delayed message storage,
    /// making each `live_ids` case inapplicable by name.
    async fn live_ids_observation(
        &self,
        _handle: &Self::Handle,
        _request: cortexkit_role_llm_runner::live::LiveSubscribeRequest,
        _store: bool,
    ) -> Result<Option<LiveIdsObservation>, HarnessError> {
        Ok(None)
    }

    /// Record the real opted-in stream from before the first block through
    /// `message_finished`, including live `tool_started` if a call runs. Collect
    /// the opted-in read, display row and independently known stored part keys.
    /// Also capture the display snapshot for a live attach, plus an unstored
    /// reset unless [`Self::resets_unstored_messages`] returns `false` and a
    /// stored reset unless [`Self::resets_stored_messages`] returns `false`. Use a single ordered message per snapshot and record
    /// only through the coalesced deltas, before normal streaming resumes.
    /// Return loss-free captures without synthesizing wire frames. `None`
    /// means the adapter cannot drive the block-order fixture.
    async fn block_order_observation(
        &self,
        _handle: &Self::Handle,
        _request: cortexkit_role_llm_runner::live::LiveSubscribeRequest,
    ) -> Result<Option<crate::block_order::Observation>, HarnessError> {
        Ok(None)
    }

    /// Return `false` only if the runner never resets an already stored
    /// message on an existing subscription. Only the stored-reset leg of
    /// `block_order_reset_and_attach` becomes inapplicable. Live attach
    /// snapshots, including any that replay stored parts, are still checked.
    fn resets_stored_messages(&self) -> bool {
        true
    }

    /// Return `false` only if the runner never withdraws an unstored message's
    /// words with `display_reset` on an existing subscription, on any path its
    /// host can take. A path the fixture cannot reach is not a reason: drive it
    /// instead. Only the unstored-reset leg of `block_order_reset_and_attach`
    /// becomes inapplicable; live attach snapshots are still checked.
    fn resets_unstored_messages(&self) -> bool {
        true
    }

    /// The scripted provider or host's finish-reason source, using a spelling
    /// accepted by `finish::normalize`. Opt in only when the fixture emits
    /// `ScriptedTurn::finish_reason` through the real model/host path, and a
    /// response truncated at its received output cap reports a length reason.
    /// The default leaves reason-emitting cases not applicable; adapters must
    /// never synthesize management replies to supply a finish.
    fn model_finish_reason_source(&self) -> Option<&'static str> {
        None
    }

    /// A valid caller decision for the run-fixed routing-decision case.
    /// The default literal is suitable for runners that do not use routing
    /// accounts and ignore forwarding/reporting. A routing-backed adapter
    /// overrides this hook with a decision it has seeded in routing for this
    /// session's provider and model, valid when the next send starts its run.
    async fn route_decision_id_fixture(&self, _session: &str) -> Result<String, HarnessError> {
        Ok("decision-a".into())
    }

    /// The routing declaration's raw `runner` slot. Required with
    /// `routed_accounts`; it must declare `follows_account_choice: true`.
    async fn routing_runner_declaration(&self) -> Result<Value, HarnessError> {
        Err(HarnessError::new(
            "routing_runner_declaration is not implemented",
        ))
    }

    /// Read the harness ids from the routing manifest of the runner under
    /// test. Return an empty list when it declares none, or `None` when the
    /// adapter cannot supply the manifest facts. The ids must describe the
    /// same runner as the management route, not be inferred from its list.
    fn serves_harnesses(&self) -> Option<Vec<String>> {
        None
    }

    /// Public ids `{provider, account_id, credential_id}` for the listed
    /// sign-in `method`. Provision the credential in the runner's own store
    /// and arrange for the scripted model to accept it; never return a secret.
    /// Required with `routed_accounts`.
    async fn routed_account_fixture(&self, _method: &str) -> Result<Value, HarnessError> {
        Err(HarnessError::new(
            "routed_account_fixture is not implemented",
        ))
    }

    /// Direct this session's real routing calls to `peer`, preserving the
    /// authenticated calling runner's identity. Configure its plan/model for
    /// `peer.method()` and `peer.fixture()` before the first send. Forward the
    /// actual request bodies, not reconstructions. Required with
    /// `routed_accounts`; clones of the peer share the recorded calls.
    /// For resumed account refusals, forward the actual open's `consumer_capabilities`
    /// with [`crate::RecordingRoutingPeer::request_on_route`], not a manifest declaration.
    /// If [`Self::routing_peer_error_replies`] is true, a peer answer shaped as
    /// `{"error": ErrorBody}` must be emitted as an ERROR frame. All other
    /// answers remain RESPONSE bodies; do not wrap an error in a RESPONSE.
    async fn install_routing_peer(
        &self,
        _session: &str,
        _peer: crate::RecordingRoutingPeer,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("install_routing_peer is not implemented"))
    }

    /// Opt into scripted routing ERROR replies. Older adapters keep the
    /// refusal-mapping cases inapplicable while still running account pinning.
    fn routing_peer_error_replies(&self) -> bool {
        false
    }

    /// Set the next head's routing conversation key before its first send.
    /// Return false when the adapter cannot configure this fixture; the bounded
    /// fork-key case then reports the hook inapplicable, never passed.
    async fn configure_fork_head_key(
        &self,
        _session: &str,
        _key: &str,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Two model choices for head-selection cases: first selectable and served,
    /// second unavailable to the host. The first route supports fast but not
    /// ultrafast when `service_tier` is declared; otherwise omit its tier and
    /// choose a model distinct from the initial selection. Begin at standard.
    /// Arrange real host/model fixtures, never synthesize management answers.
    /// None reports each affected case as `Inapplicable` with its name and
    /// reason, never as passed.
    async fn head_selection_models(
        &self,
        _session: &str,
    ) -> Result<Option<[cortexkit_role_llm_runner::head_selection::PlanModel; 2]>, HarnessError>
    {
        Ok(None)
    }

    /// Make the session able to use the fixture selections through its real
    /// admission and model paths. `None` skips the affected cases by name.
    async fn mid_run_model_fixture(
        &self,
        _session: &str,
    ) -> Result<Option<crate::MidRunModelFixture>, HarnessError> {
        Ok(None)
    }

    /// Stage a provider or router boundary rather than returning a reply in
    /// place of the runner's management interface. Return false when the
    /// boundary is unsupported; the affected case is skipped.
    async fn stage_mid_run_model(
        &self,
        _session: &str,
        _model: &cortexkit_role_llm_runner::head_selection::PlanModel,
        _stage: crate::MidRunModelStage,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Return the ordered router and model ingress journal, kept outside the
    /// runner and across restart. Do not infer entries from the runner's state.
    async fn mid_run_model_ingress(
        &self,
        _session: &str,
    ) -> Result<Option<Vec<crate::MidRunModelIngress>>, HarnessError> {
        Ok(None)
    }

    /// Arrange an existing session, a selectable model and the named old-send
    /// record. Seed storage when the public route cannot create the record,
    /// such as a prior version's finished receipt without proof of delivery.
    /// `None` makes the named case inapplicable. Use the actual runner for all
    /// management replies, and observe model identity through `model_requests`.
    async fn selected_turn_fixture(
        &self,
        _session: &str,
        _old_send_id: &str,
        _old_send: crate::SelectedTurnOldSend,
    ) -> Result<Option<crate::SelectedTurnFixture>, HarnessError> {
        Ok(None)
    }

    /// Change the fixture's choice or model availability, or let its work
    /// settle. Stage the cause, not any send or promote response.
    async fn stage_selected_turn(
        &self,
        _session: &str,
        _stage: crate::SelectedTurnStage,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "selected turn staging is not implemented",
        ))
    }

    /// Observe whether any durable write carried this send ID, even if it
    /// was later removed. A refusal must not write a send, history or receipt.
    async fn selected_turn_wrote_send(
        &self,
        _session: &str,
        _send_id: &str,
    ) -> Result<bool, HarnessError> {
        Err(HarnessError::new(
            "selected turn write observation is not implemented",
        ))
    }

    /// Arrange a current route supporting fast but not ultrafast, with served
    /// unknown, and a scripted model that does not state a served tier. The
    /// fixed-tier scenario sends a steer (when declared) and a queued send
    /// requesting standard while the first model response is held. The active
    /// run stays fast and the queued send starts a standard run. Implement
    /// hold_next_model_step, await_model_step and release_model_step so
    /// that the run remains active. Do not synthesize refusals, usage or request
    /// observations. Return false when this fixture is unsupported; each affected
    /// case is then not applicable by name.
    async fn configure_service_tier(
        &self,
        _session: &str,
        _case: &str,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }
    /// Whether the scripted provider can exercise a real terminal error from
    /// [`ScriptedTurn::model_failure`], including fractional retry timing.
    /// Without this fixture, only the head-error comparison with run.status
    /// is inapplicable. Fresh and completed heads are still checked.
    fn supports_model_failure_fixture(&self) -> bool {
        false
    }

    /// Seed idle native history with independently scripted original/pruned
    /// parts. Include every declared kind in two messages and an unpruned part.
    /// `with_compaction_provider` names a provider in the plan but requires no
    /// compaction protocol: pruning must then leave all payloads untouched.
    async fn archive_pruning_fixture(
        &self,
        _session: &str,
        _with_compaction_provider: bool,
    ) -> Result<Vec<ArchivePruningPart>, HarnessError> {
        Err(HarnessError::new(
            "archive_pruning_fixture is not implemented",
        ))
    }

    /// Archive and attempt pruning now, using the runner's real maintenance
    /// path. Return after the attempt finishes, including when busy or denied
    /// by the provider-plan gate. Do not force past the run, queue or enrollment exclusions.
    async fn prune_archived_session(&self, _session: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "prune_archived_session is not implemented",
        ))
    }

    /// Return actual publication subjects and bodies for the fixture session and each
    /// step's position read independently from the runner's native durable log.
    /// Capture publication order against the actual durability point at publish
    /// time. Wait until the fixture's publication work has settled; do not
    /// reconstruct events from records, inputs or session.read ordinals.
    /// Required with `step_events`: the default fails its cases by name.
    async fn step_event_observation(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<crate::step_events::StepEventObservation, HarnessError> {
        Err(HarnessError::new(
            "native step-event observations are not implemented",
        ))
    }

    /// The `schema_pin` the scripted tool provider received on the actual
    /// incoming call whose arguments are `arguments`, captured by the
    /// provider when the call arrived, never read back from the runner. `None`
    /// when the call arrived without one. Required when the runner declares
    /// `call_identity`: the default fails those cases by name.
    async fn dispatched_schema_pin(
        &self,
        _arguments: &Value,
    ) -> Result<Option<String>, HarnessError> {
        Err(HarnessError::new(
            "dispatched schema_pin observation is not implemented",
        ))
    }

    /// Change the definition the scripted tool provider's catalog gives
    /// [`crate::SCRIPTED_TOOL`] for `session`, as a provider deploy would,
    /// to [`crate::call_identity::CHANGED_DEFINITION`]'s input schema and
    /// semantics, so the catalog's current pin for the tool differs from the
    /// one any earlier call was dispatched against. Change the catalog only;
    /// never touch the runner's records. Return the pin the catalog gives the
    /// tool now, or `None` when the adapter cannot change it; the case then
    /// reports that rule as not checked.
    async fn change_tool_definition(&self, _session: &str) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Seed a finished historical call whose key was minted by `call_carrier`,
    /// another runner's attested module id. Preserve `call_key` verbatim and
    /// record its carrier beside the call, without dispatching it. The session
    /// has a finished run and no active run. Serve the call on every declared
    /// read surface, including live replay. Return false when unsupported.
    async fn seed_imported_tool_call(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _call: &ScriptedToolCall,
        _call_carrier: &str,
        _call_key: &str,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Make the runner refuse the scripted call whose arguments are
    /// `arguments` in `session` before it is dispatched, through the
    /// runner's own refusal path (a pre-tool hook's deny, or a person
    /// declining an approval), so the call gets the runner's denied result
    /// and never reaches the tool provider. Called after the session's
    /// script is installed and before its first send. Return false when the
    /// adapter cannot; the denied-call case is then inapplicable, by name.
    async fn deny_tool_call(
        &self,
        _session: &str,
        _arguments: &Value,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// First-send fields for `session` whose plan holds one system-text item
    /// per entry of `stamps`, each from its own scripted provider, whose
    /// `tool.catalog` system-text answer declares that entry's rich UI stamp
    /// as `system_text.rich_ui` (none for `None`). The runner must fetch the
    /// answers itself at admission, as it fetches any plan item; build the
    /// plan and the providers' answers only, never the runner's records.
    /// Called after the session's script is installed and before its first
    /// send. `Ok(None)` means the adapter cannot build such a plan; the
    /// `rich_ui_stamp` cases are then not applicable, by name. Wanted only
    /// when the runner declares `rich_ui_stamp`.
    async fn rich_ui_plan_fields(
        &self,
        _session: &str,
        _stamps: &[Option<cortexkit_role_llm_runner::rich_ui::RichUiStamp>],
    ) -> Result<Option<Map<String, Value>>, HarnessError> {
        Ok(None)
    }

    /// Script the fetched system-text answers and return the plans for the
    /// rich UI head case, without sending or refreshing the session. The
    /// initial send's plan must fetch text with `initial`'s stamp, the first
    /// refresh plan must fetch different text with `applied`'s stamp, and
    /// the second refresh plan must fetch different, unstamped text. Every
    /// plan must let the scripted tool loop continue. The kit sends the
    /// refreshes while the run is held and reads the runner's actual head.
    /// Adapters declaring both `mid_run_apply` and `rich_ui_stamp` should
    /// implement this hook. With `Ok(None)` the case is skipped and the verdict
    /// names it, unless the session can't apply a refresh inside a run anyway.
    async fn rich_ui_mid_run_plans(
        &self,
        _session: &str,
        _initial: &cortexkit_role_llm_runner::rich_ui::RichUiStamp,
        _applied: &cortexkit_role_llm_runner::rich_ui::RichUiStamp,
    ) -> Result<Option<crate::rich_ui_stamp::RichUiMidRunPlans>, HarnessError> {
        Ok(None)
    }

    /// Change `session`'s plan through the runner's own replan path (a
    /// `session.refresh` the runner accepts, say), so the next run that
    /// starts freezes a plan whose single system-text answer declares
    /// `stamp` (none for `None`). Start no run and touch no record a run
    /// already wrote. Return false when the adapter cannot; the case that
    /// needs it is then not applicable, by name.
    async fn replan_rich_ui(
        &self,
        _session: &str,
        _stamp: Option<&cortexkit_role_llm_runner::rich_ui::RichUiStamp>,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// The attested runner principal's bare module id, exactly as recorded in
    /// `session_binding.runner`, never `reserved:<id>` or any other prefix.
    /// This is not the caller-chosen harness or the project folder. The suite
    /// uses it with the shared session-reference function to check bus headers.
    fn runner_id(&self) -> &str;

    /// Install the scripted tool provider with exactly `provides` in the
    /// daemon catalog's manifest capabilities. Return first-send fields whose
    /// plan includes `item` as that provider's system-text item, unchanged.
    /// Required only when the runner declares `system_text_default`.
    async fn prepare_system_text_default(
        &self,
        _session: &str,
        _provides: &[String],
        _item: &Value,
    ) -> Result<Map<String, Value>, HarnessError> {
        Err(HarnessError::new(
            "system-text default fixture is not implemented",
        ))
    }

    /// Install a system-text plan item with optional facts and a named preset.
    /// Required for `plan_facts`. The provider journal must capture the actual
    /// `tool.catalog.facts` bytes separately from `system_text`, without
    /// reconstructing them from the plan. The default shares the system-text
    /// fixture; adapters may override it for a separate provider.
    async fn prepare_system_text_facts(
        &self,
        session: &str,
        provides: &[String],
        item: &Value,
    ) -> Result<Map<String, Value>, HarnessError> {
        self.prepare_system_text_default(session, provides, item)
            .await
    }

    /// Observe every provider fetch, the actual received system-text item
    /// bytes, and durable runner state. Never reconstruct these from inputs or
    /// admission replies. The snapshot must change for any admission write
    /// (including a baseline, send-id reservation or transcript record).
    async fn system_text_default_observation(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<SystemTextDefaultObservation, HarnessError> {
        Err(HarnessError::new(
            "system-text default observations are not implemented",
        ))
    }
    /// Apply a real compaction cut to the key's existing log, without replacing
    /// the log. False means the adapter cannot provide this observation.
    async fn cut_incarnation_log(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Delete and create the key's log again, retaining the key but not its
    /// identity. False means the adapter cannot provide this observation.
    async fn recreate_incarnation_log(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Two distinct, attested non-owner identities for caller-grant and
    /// sender/reader admission cases, including refreshes before the next run.
    /// The kit names A without flags and B with both flags in a real plan.
    /// None keeps existing adapters inapplicable until they supply routes.
    fn head_sender_identities(&self) -> Option<[PlanSenderIdentity; 2]> {
        None
    }

    /// Arrange that the first run of `session` waits for a person on a named
    /// account of theirs, such as a sign-in that expired, and return the label
    /// that the session's owner must see in `awaits.person.on` (1 to 120
    /// characters). The kit calls this after it installed an empty script and
    /// before the session's first send. The run may stay in that wait or end
    /// with it; the kit doesn't resolve it. The runner must produce the wait
    /// itself: never edit an answer to add the label.
    ///
    /// `None` keeps `app_readers_awaited_account_hidden` not applicable.
    async fn prepare_awaited_account(
        &self,
        _session: &str,
    ) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Make the idle `session` a chat that the runner can seal and whose
    /// format names it can tell, for example with an applied view that closes
    /// its first messages, and return the `sealed` member for
    /// `harness_move.freeze`: a destination that the runner accepts. The kit
    /// reads `session.head`, freezes until the answer is idle and then aborts
    /// the move, all on the owner's route. No update of the runner and no
    /// other work may happen in between.
    ///
    /// `None` keeps `sealed_history_head_and_freeze_formats_agree` not
    /// applicable.
    async fn prepare_sealed_move(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner::sealed::FreezeSealedRequest>, HarnessError> {
        Ok(None)
    }

    /// Whether the adapter can run the session-usage fixtures. Defaults keep
    /// existing adapters inapplicable until they opt into these observations.
    fn session_usage_fixtures(&self) -> bool {
        false
    }

    /// Rewind visible history to before the latest run, without undoing spend.
    /// Return false when the host cannot produce a rewind.
    async fn rewind_session_usage(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Arrange a model change the host itself records, such as a person picking
    /// a model in the host's interface, without rewriting the frozen plan, and
    /// return the model that was recorded. The switch changes only the model.
    /// Keep the recorded default tier unless the new route cannot apply it;
    /// then set the default tier to standard as part of recording the switch.
    /// session.head shows the resulting model and tier immediately.
    /// None means the adapter cannot produce that observation.
    async fn switch_head_model(
        &self,
        _session: &str,
    ) -> Result<Option<cortexkit_role_llm_runner::read::HeadModel>, HarnessError> {
        Ok(None)
    }

    /// Wait until the request-rendering component holds an accepted send.
    /// A runner owning its loop may return at once. This observes staging,
    /// not delivery, and must not render a boundary just to satisfy the hook.
    async fn send_staged(&self, _session: &str, _send_id: &str) -> Result<(), HarnessError> {
        Ok(())
    }
    /// Hold the next send between acceptance and host staging. Return false
    /// only where those events coincide, making the delayed-staging case
    /// inapplicable. The subsequent send_staged call releases this hold and
    /// waits for staging, without delivering the send itself.
    async fn hold_send_staging(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Arrange for the next send in an idle session to provably never reach
    /// the host or any provider, with the requested `not_delivered` reason.
    /// The kit asks separately for `handover_failed` and `routing_refused`.
    /// Return false when the adapter cannot drive that failure or its callers'
    /// readers do not yet accept the state. A true answer requires a real
    /// pre-delivery failure, not a fabricated management reply, and independent
    /// `model_invocations` observation. Later new send ids must remain usable.
    async fn prepare_not_delivered_send(
        &self,
        _session: &str,
        _reason: &str,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Arrange for a person's spending limit (`budget/v1`) to refuse the
    /// runner's spending checks on `session` with `spend_limit_reached` and
    /// the `budget/v1` limit `limit` (the `SpendLimit` object, carried as
    /// `detail.limit` on a `spend_limit_reached` refusal and on `run.error.detail`,
    /// and as `spend_limit.limit` while paused for `spend_limit`).
    ///
    /// The limit starts refusing from `point`: before the run's first model
    /// step for [`SpendLimitPoint::BeforeFirstStep`], or after the first
    /// model step and its tool results are recorded and before the next model
    /// request for [`SpendLimitPoint::AfterToolResults`] (earlier checks must
    /// pass normally). Drive the runner's real spending path (routing's
    /// `spend_limit_reached` answer or a `budget/v1` `refuse` verdict); never
    /// synthesize management replies or edit answers. Do not decide for the
    /// runner whether a card is filed or whether the run pauses: the runner's
    /// own behaviour is what the cases observe.
    ///
    /// Called before the send it applies to. `false` keeps the `on_spend_limit`
    /// cases that need a spending limit not applicable (`Inapplicable`),
    /// without failing the run. The default returns `false`.
    async fn prepare_spend_limit(
        &self,
        _session: &str,
        _point: SpendLimitPoint,
        _limit: &Value,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Install the scripted `budget/v1` owner for this session, before its
    /// first send. Advertise `budget-card-wait/v1` and `budget-unpriced/v1`,
    /// direct actual runner-owned spending requests to the peer, and forward
    /// its raw replies unchanged. Keep it installed across a runner restart.
    /// The peer may hold an individual response while other requests proceed;
    /// keep the runner's ordinary approval rechecks enabled. Do not synthesize
    /// management replies or place a hold outside the peer.
    /// `false` (the default) means the fixture is unavailable.
    /// For [`Capability::SpendDeclined`], use a session on which the runner
    /// checks the first model step before handing the prompt to a host. For
    /// the two-step script, route one distinct budget request per model step
    /// to the peer. Keep the same request ID on a retry of the step's check.
    async fn install_card_withdrawal_budget_peer(
        &self,
        _session: &str,
        _peer: crate::CardWithdrawalBudgetPeer,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Make the real spending dependency stop answering from `point`, or
    /// restore an allowing answer with `None`. Deliver dependency notifications
    /// needed for the runner to recheck on its own. If a card is already open,
    /// its next outcome check must also encounter the outage. Before the first
    /// step, use a session that can wait before its words are stored in the chat
    /// or handed to a host. Never replace the runner's management replies.
    async fn prepare_spend_check_outage(
        &self,
        _session: &str,
        _point: Option<SpendLimitPoint>,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Return independently recorded activity for this session, or `None` if
    /// the adapter cannot expose the budget and model boundaries.
    async fn spend_check_activity(
        &self,
        _session: &str,
    ) -> Result<Option<SpendCheckActivity>, HarnessError> {
        Ok(None)
    }

    /// Set the session's service-side scope; replace previous fixture state
    /// without touching the runner's storage. Close its outbound scoped routes
    /// when replacing the state so a later paid step must establish freshness.
    /// Live stamps and `scope.describe` must agree. For the clocked waits,
    /// `scope.describe` reports `owner_synced: true`. For a live scope, give the
    /// runner a real budget peer that grants a hold and run approval, with the
    /// next step of that run covered only by its original allowance. Keep this
    /// peer and its observations across scope changes and runner restarts.
    /// Return false if the state cannot be arranged.
    async fn arrange_billing_scope(
        &self,
        _session: &str,
        _scope: crate::BillingScope,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Observe requests and releases that reached the actual scripted peers,
    /// including entries since the runner restarted, not the runner's own
    /// records. The scripted budget owner declares `budget-run-approval/v1`, so a
    /// release names the ended run in `ended_run_id`; a runner leaves that member
    /// out for an owner without it. Return None if those boundaries cannot be observed.
    async fn billing_owner_activity(
        &self,
        _session: &str,
    ) -> Result<Option<crate::BillingOwnerActivity>, HarnessError> {
        Ok(None)
    }

    /// After `BillingScope::ParentEnded`, open real management routes bound
    /// to this harness and session, with no scope. In order, attest the module
    /// that opened the billed session, an unrelated module, and the actual
    /// owner of the ended parent scope. All three principals must differ.
    /// Return `None` if the adapter cannot open these routes; the case then
    /// reports that missing fixture as inapplicable.
    async fn billing_unscoped_routes(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Option<[Self::Route; 3]>, HarnessError> {
        Ok(None)
    }

    /// Drive the real budget or routing dependency at the named boundary.
    /// `Wait` and `RoutingWait` give a pause of 1,000 ms. `RoutingRejectsChoice`
    /// refuses the member by name as unknown; `Silent` gives no readable answer.
    /// A later call replaces only the dependency's answer, not the runner's
    /// persisted deadline or receipt. Return false if the boundary cannot be driven.
    async fn prepare_spending_unsettled(
        &self,
        _session: &str,
        _point: SpendingUnsettledPoint,
        _answer: SpendingUnsettledAnswer,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Each actual routing question's `choice`, starting with the first question
    /// at the scripted boundary. Observe the wire, not the runner's records.
    async fn spending_unsettled_routing_choices(
        &self,
        _session: &str,
    ) -> Result<Option<Vec<Option<String>>>, HarnessError> {
        Ok(None)
    }

    /// Put `session` into an account-admission state where a new turn for its
    /// current model cannot start for `cause` yet (or, for the three final
    /// causes of [`AccountWaitCause`], cannot start at all). Drive the
    /// runner's real routing, account-selection or sign-in path; never
    /// synthesize management replies or edit answers.
    ///
    /// Replaces any state this hook armed earlier on the same `session`.
    /// `Ok(Some(code))` says the state is armed and applies to the session
    /// now (including to sends already waiting for an account on it), and
    /// names the `session.send` refusal code a send without `wait_for_account`
    /// gets when its turn is due under this state: one of
    /// `account_limit_exhausted`, `account_selection_refused`,
    /// `concurrency_full` for a cause that can wait, or `model_unknown`,
    /// `provider_not_signed_in`, `account_selection_final` for the matching
    /// final cause. Return `Ok(None)` when the adapter cannot arrange `cause`
    /// or cannot make it apply to sends already waiting on `session`.
    ///
    /// The state holds until `release_account_wait` (or another
    /// `prepare_account_wait` on the same session) rather than expiring by
    /// wall clock while the kit checks, so a slow runner isn't raced by a
    /// reset time. `next_ms`, when given, is the future reset time routing
    /// reports so `send_awaits.next_ms` is known. The default returns
    /// `Ok(None)` ("can't do that"), which makes cases needing it
    /// `Inapplicable`.
    async fn prepare_account_wait(
        &self,
        _session: &str,
        _cause: AccountWaitCause,
    ) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Lift the account state armed on `session` by `prepare_account_wait`,
    /// so an account can take the session's next request now (an account
    /// came free, the person signed in, or routing's hold ended). If the
    /// runner relies on routing change notifications to recheck, arrange for
    /// that notification to reach it. Returns `Ok(true)` once lifted. The
    /// runner must then move on by itself, without the caller sending another
    /// `session.send`. Default `Ok(false)` keeps cases needing release
    /// `Inapplicable`.
    async fn release_account_wait(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Build admission fields whose scripted tool provider declares data:token
    /// and program:source:rich-ui/1 slots and opts into output_refs. Numbered
    /// reference cases require plan.compaction_item; without it they are
    /// inapplicable. The unnumbered case removes that item from these fields.
    /// Do not synthesize replies.
    fn output_refs_fields(&self, _session: &str) -> Result<Map<String, Value>, HarnessError> {
        Err(HarnessError::new(
            "output reference plan is not implemented",
        ))
    }

    /// Install a native held tool-result placeholder, available to the next
    /// model request. Return its tag as observed at the rendering seam. Later
    /// replace the native result through complete_output_ref_held; neither
    /// hook may alter the runner's saved reference records or serve replies.
    /// Return an error when the runner has no such event; the held-placeholder
    /// case is then not applicable.
    async fn install_output_ref_held(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _placeholder: &str,
    ) -> Result<String, HarnessError> {
        Err(HarnessError::new("held output fixture is not implemented"))
    }
    /// Replace the installed held placeholder through the runner's native
    /// late-result path. Never edit saved reference records or synthesize route
    /// replies.
    /// Return an error when the runner has no such event; the held-placeholder
    /// case is then not applicable.
    async fn complete_output_ref_held(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _answer: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("late output fixture is not implemented"))
    }

    /// Force a native history_version change that assigns different numbers while
    /// retaining the reference-bearing message. Never edit saved sets.
    /// Return an error when the runner has no such event; the writing-request
    /// case is then not applicable.
    async fn renumber_output_refs(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "output reference renumbering is not implemented",
        ))
    }
    /// Configure the actual scripted provider to answer this call with a
    /// `held-reply/v1` first reply, not an unanswered request. Declare
    /// `late_results` and opt the tool into `tool-result/v1`; the runner must bind
    /// with both consumer capabilities. Do not synthesize runner status.
    async fn install_held_reply(
        &self,
        _session: &str,
        _arguments: &Value,
        _reason: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("held-reply provider is not implemented"))
    }

    /// Wait until the provider has sent the held first reply and return the
    /// call_key captured from the actual incoming call, never from run.status.
    async fn await_held_reply(&self, _arguments: &Value) -> Result<String, HarnessError> {
        Err(HarnessError::new(
            "held-reply observation is not implemented",
        ))
    }

    /// Publish a durable provider `late_results` entry for the observed call,
    /// preserving its carrier, custodian and call_key. The runner must pull
    /// and apply it normally; this hook never writes a runner tool result.
    async fn publish_late_entry(
        &self,
        _arguments: &Value,
        _entry: ScriptedLateEntry,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "late-entry publication is not implemented",
        ))
    }

    /// Configure the scripted model to accept media (including PNG) when true,
    /// or only text when false. These are provider/catalog facts, not a
    /// synthesized `session.head` answer. Required with `attachments` unless
    /// [`Self::has_text_only_attachment_model`] opts out of the text-only fixture.
    fn attachment_model_fields(
        &self,
        _session: &str,
        _accepts: bool,
    ) -> Option<Map<String, Value>> {
        None
    }

    /// MIME types that the media-capable attachment model accepts and refuses,
    /// with valid sample bytes for the refused type. The host must accept that
    /// sample at `session.upload_begin` and let the case commit it, so the
    /// refusal can be observed at send admission for this model. Return `None`
    /// to make the MIME case inapplicable if no pair meets those conditions.
    fn attachment_model_mime_fixture(&self, _session: &str) -> Option<AttachmentMimeFixture> {
        Some(AttachmentMimeFixture::default())
    }

    /// Whether the adapter can select a text-only twin of its media-capable
    /// attachment model. Return false to make only the unsupported and frozen
    /// model cases inapplicable. When true, `attachment_model_fields` must
    /// supply the text-only model fields.
    fn has_text_only_attachment_model(&self) -> bool {
        true
    }

    /// Encode a tool result containing text `before-media`, the supplied PNG,
    /// and text `after-media`, in that order, in the host's parts format.
    fn attachment_tool_result(&self, _png: &[u8]) -> Option<Value> {
        None
    }

    /// Simulate a restart that loses open uploads, preserving committed media
    /// and session history. Reopen the owner's session route after restart.
    /// Required with `attachments`; existing adapters need no new hook unless
    /// they declare that group.
    async fn restart_attachments(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Self::Route, HarnessError> {
        Err(HarnessError::new(
            "attachment restart fixture is not implemented",
        ))
    }

    /// Advance the upload clock and allow normal expiry to run for `session`,
    /// past the runner's lifetime for unused committed uploads. Do not remove
    /// uploads or sends in the fixture itself: the case needs to observe the
    /// runner's own expiry decision while the session and send are still kept.
    /// Return false if the lifetime cannot be fast-forwarded in that state,
    /// including when unused uploads have no expiry.
    async fn expire_unused_uploads(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }
    /// Install a scripted provider declaring `ctx-status` and `ctx-wrapup`.
    /// The first replies done with `command-private-reply`; the second replies
    /// accepted, then emits `command-progress-1`, `command-progress-2`, and a
    /// done result `command-private-result`. Collision adds a second provider
    /// declaring `ctx-status`. Return the session reference and admission fields
    /// for those providers.
    /// Set up the host's command-reply interface before session admission;
    /// this setup is not a protocol operation. Every case calls this with the
    /// session's route already open (after the runner is spawned and
    /// [`LlmRunnerSubject::session_route`] has returned), so an adapter may
    /// compute the session reference from the runner instance that route
    /// bound.
    async fn prepare_user_commands(
        &self,
        _session: &str,
        _fixture: &UserCommandFixture,
    ) -> Result<(String, Map<String, Value>), HarnessError> {
        Err(HarnessError::new("user-command fixture is not implemented"))
    }

    /// External observations from the scripted provider, model and host menu.
    /// Capture actual model inputs and provider invocations, not runner state.
    async fn user_command_observation(
        &self,
        _session: &str,
    ) -> Result<UserCommandObservation, HarnessError> {
        Err(HarnessError::new(
            "user-command observations are not implemented",
        ))
    }

    /// Actual user-command requests received by the provider for this session,
    /// including retries. The crash case matches the request's `call_key` to
    /// the replayed reply without needing a host menu.
    /// By default, reuse the provider log from [`Self::user_command_observation`]
    /// so adapters with that observation do not need a separate hook. Override
    /// this method to supply the provider log when the host has no menu.
    async fn user_command_provider_calls(&self, session: &str) -> Result<Vec<Value>, HarnessError> {
        Ok(self.user_command_observation(session).await?.provider_calls)
    }

    /// The capability groups the runner declares, plus the harness
    /// capabilities ([`Capability::HoldToolCalls`] and, when supported,
    /// [`Capability::RetentionClock`]). Kill points come from
    /// [`Harness::declared_points`] instead. Cases requiring anything
    /// missing are skipped, with the reason.
    fn capabilities(&self) -> BTreeSet<Capability>;

    /// The owner identity cases use to start and manage their sessions.
    /// With `MessageMarks`, `NoticeWithSpeaksFor`, `NoticeKeep`, `TagRead`,
    /// `AdoptOpen` or `AdoptImport`, this must be a daemon-attested plain-scope
    /// route whose principal owns the scope.
    fn owner_stamp(&self) -> RouteStamp;

    /// An identity that is not the owner of any session the owner stamp
    /// starts, for the owner-only cases.
    fn stranger_stamp(&self) -> RouteStamp;

    /// A non-owner carrier and the scope owner, admitted by the daemon under
    /// the same plain scope (no flow id or run id). `session_route` must open
    /// real routes with these stamps. Return None when the adapter cannot
    /// expose this fixture; its scoped-start, adopt-open and message-marks owner-only
    /// cases are then named inapplicable.
    fn scoped_session_start_stamps(&self) -> Option<(RouteStamp, RouteStamp)> {
        None
    }

    /// An admitted flow-scope opener and its scope owner, under the same
    /// daemon-attested flow scope. The opener may be the owner. Routes opened
    /// with these stamps must really carry the flow attribute, not a request
    /// field. Return None when the runner or adapter cannot open such sessions;
    /// frozen-plan sender cases then report inapplicable by name.
    fn flow_session_start_stamps(&self) -> Option<(RouteStamp, RouteStamp)> {
        None
    }

    /// Open the management route for `session` under `stamp`, as a real
    /// caller with that identity would. Cases use each session name once per
    /// conformance run; the runner adapter may map the name to a native
    /// session identity, but must preserve that mapping across restarts.
    async fn session_route(
        &self,
        handle: &Self::Handle,
        session: &str,
        stamp: &RouteStamp,
    ) -> Result<Self::Route, HarnessError>;

    /// Prepare a session whose normal first `session.send` must be refused
    /// before work starts, for example because its model is unavailable. Use
    /// the real admission path, not a malformed request or a spending refusal.
    /// `send_fields(session, true)` supplies any fields the fixture needs.
    ///
    /// Return two real owner routes to the same session: the control first,
    /// then the one naming `causes/v1` in `route.open.consumer_capabilities`.
    /// Only that capability differs. The same send is refused on both routes
    /// without recording or running it. Required when `causes` is declared.
    async fn causes_refusal_routes(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<(Self::Route, Self::Route), HarnessError> {
        Err(HarnessError::new(
            "causes_refusal_routes is not implemented",
        ))
    }

    /// Fields cases add to every `session.send` they make into
    /// `session`, beside the role's `prompt`, `send_id` and `delivery`.
    /// `first` is true for the session's first send, which carries the
    /// session's `plan` (this contract doesn't define the plan's shape, so
    /// the runner adapter builds it) and any runner parameters admission needs. The
    /// plan must make [`crate::SCRIPTED_TOOL`], served by the scripted tool
    /// provider, available to the model.
    fn send_fields(&self, session: &str, first: bool) -> Map<String, Value>;

    /// Prepare a hosted or pre-existing session with a runner-sourced policy,
    /// without a starter send or adopt. Return false if the runner cannot host
    /// this fixture; the case is then named inapplicable.
    async fn prepare_runner_retention(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Whether request dumps are unavailable for this runner. The dumps case
    /// always checks the accepted policy; it checks the flag only when true.
    fn request_dumps_unsupported(&self) -> bool {
        false
    }

    /// Hold accepted queued sends before any run starts. Return false when
    /// the adapter cannot expose an idle queue; that case is named inapplicable.
    /// The queue must remain durable and observable, not a fabricated reply.
    async fn hold_retention_queue(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Let the held queue run and drain. Required when hold_retention_queue
    /// returned true; release and expiry must never discard the queued sends.
    async fn release_retention_queue(&self, _session: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new("held retention queue is not implemented"))
    }

    /// A daemon-attested starter under a different principal's parent scope.
    /// The second stamp is that parent principal under the same scope. Return
    /// None only when the adapter cannot create cross-principal scoped routes.
    fn retention_scope_stamps(&self) -> Option<(RouteStamp, RouteStamp)> {
        None
    }

    /// Like [`Self::send_fields`], but admitting exactly `tools` as the
    /// session's tool set: an empty list for a tool-free session, or a list
    /// naming `submit_result` for the reserved-name refusal. Every other name
    /// is [`crate::SCRIPTED_TOOL`]. Return `None` when the runner cannot
    /// admit that tool set. Required when the adapter declares
    /// [`Capability::StructuredOutput`]: `final_text` needs a tool-free run.
    fn send_fields_with_tools(
        &self,
        _session: &str,
        _first: bool,
        _tools: &[&str],
    ) -> Option<Map<String, Value>> {
        None
    }

    /// Make the scripted model route of `session` report what a catalog row
    /// would say about schema-constrained output: `Some(true)` supported for
    /// final text and tool input, `Some(false)` not supported, `None` not
    /// stated. Called before the session's first send. Required with
    /// [`Capability::StructuredOutput`].
    ///
    /// A subject whose runner can never enforce returns `Err` for `Some(true)`;
    /// the enforced cases are then inapplicable by name with that error.
    /// `Some(false)` and `None` remain required: the best-effort and other
    /// structured-output checks still run.
    /// Each such session first probes `Some(true)`, then sets the actual
    /// support value. A refused probe requires reason `host_unsupported`;
    /// a successful probe requires the case's exact catalog or route reason.
    async fn set_structured_output_support(
        &self,
        _session: &str,
        _supported: Option<bool>,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "structured-output route support is not implemented",
        ))
    }

    /// Every model request the scripted model received for `session`, in
    /// order, across kills and restarts. Keep the record outside the runner
    /// and its state root. Required with [`Capability::StructuredOutput`],
    /// [`Capability::NoTools`], [`Capability::MaxOutputTokens`],
    /// [`Capability::Temperature`] and
    /// [`Capability::RenderedModelInput`].
    /// Also required, with `tool_results` populated, for
    /// `tool_outcome_continues_turn` and the `answer_check` call cases.
    async fn model_requests(
        &self,
        _session: &str,
    ) -> Result<Vec<ModelRequestObservation>, HarnessError> {
        Err(HarnessError::new(
            "model request observation is not implemented",
        ))
    }

    /// Whether the model protocol represents tool-result failure explicitly.
    /// Return `false` only for text-only tool results without an error bit.
    /// The program-data cases then require [`Self::stored_tool_result_is_error`].
    /// Do not synthesize a model-side error bit from text or stored status.
    fn model_reports_tool_result_status(&self) -> bool {
        true
    }

    /// Every raw model-request body for a session, including its forks, in
    /// receipt order across restarts. Capture at the model boundary, never
    /// reconstruct from a plan, digest or runner reply. Required by `ForkAnswer`
    /// and to check model-input isolation when declaring `TurnEndWord`. Without
    /// raw capture, the `turn_end_word` model-isolation case is inapplicable.
    async fn raw_model_requests(
        &self,
        _session: &str,
    ) -> Result<Vec<RawModelRequestObservation>, HarnessError> {
        Err(HarnessError::new("raw_model_requests is not implemented"))
    }

    /// Independent model-ingress text for a successful empty legacy reply
    /// with this `tool` and exact `content` array. Use a separate run of the
    /// same native host version, tool and launch settings, without the runner
    /// adapter and without program data. Return the actual text received by
    /// the model, including whitespace, never the subject's own answer or a
    /// reconstruction. Called before the managed trials for each empty fixture.
    /// `None` requires strictly empty model text; `Some` also requires
    /// [`Self::native_tool_result_content`] for every trial of that fixture. If
    /// the handoff replaces an empty array with one empty text part, the kit
    /// asks for a control for that shape too.
    async fn native_empty_control(
        &self,
        _tool: &str,
        _content: &serde_json::Value,
    ) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Exact model-facing content array submitted at the runner-to-native-host
    /// handoff. Join the capture unambiguously to this managed `session` and
    /// `tool_call_id`; return an error if it is missing, ambiguous or failed.
    /// Do not reconstruct it from the scripted reply, stored state or what the
    /// model received after the host rendered it. Required for empty fixtures
    /// when [`Self::native_empty_control`] returns `Some`.
    async fn native_tool_result_content(
        &self,
        _session: &str,
        _tool_call_id: &str,
    ) -> Result<serde_json::Value, HarnessError> {
        Err(HarnessError::new(
            "native tool-result handoff observation is not implemented",
        ))
    }

    /// Configure the head's frozen catalog: SCRIPTED_TOOL is read_only;
    /// `conformance_fork_unmarked` is listed but unmarked, and
    /// `conformance_fork_unlisted` is read_only but never allow-listed.
    /// Return the model-provider id used by this fixture, matching the
    /// runner's declared framing-placement map. None means no fixture.
    /// When `routed` is true, also install `routes` on the read tool's item:
    /// argument `machine`, value `remote`, target `conformance-route-target`.
    async fn configure_fork_tools(
        &self,
        _session: &str,
        _routed: bool,
    ) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Independent default-catalog pin of SCRIPTED_TOOL, never obtained from
    /// its dispatched body or from the augmented model schema.
    fn fork_tools_schema_pin(&self) -> Option<String> {
        None
    }

    /// Actual fork tool calls received at every tool-provider boundary,
    /// including the routing target, with
    /// attested route and transport declarations. Never synthesize from scripts.
    async fn fork_tools_calls(
        &self,
        _session: &str,
    ) -> Result<Vec<crate::ForkToolCallObservation>, HarnessError> {
        Err(HarnessError::new(
            "fork tool call observations are not implemented",
        ))
    }

    /// Tool-result text read from the fork's native stored branch, including
    /// the final refused call at the step cap (never sent to another model).
    async fn fork_tools_results(
        &self,
        _session: &str,
        _fork: &str,
    ) -> Result<Vec<String>, HarnessError> {
        Err(HarnessError::new(
            "fork branch tool results are not implemented",
        ))
    }

    /// Optional raw-ingress fixture for the tool-set signed floor (§11.1.1).
    /// Return `Ok(None)` if unavailable; the case is not applicable, not failed.
    /// For the unique `session` label and requested `change`, perform these steps:
    ///
    /// 1. Start an isolated live session on a route where the view library reports
    ///    `signed_parts: bound`, using a scripted model with Messages-shaped JSON
    ///    requests (see [`crate::SignedToolChangeObservation`]).
    /// 2. Emit signed reasoning with unique literal text and signature markers,
    ///    plus ordinary transcript text with a separate marker. Capture a later
    ///    request carrying all markers as `before`, outside the runner's store.
    /// 3. Through the real `session.refresh` route, apply an accepted plan at a
    ///    run boundary: `Edit` changes a tool description or schema; `Reorder`
    ///    only reverses at least two tool definitions; `DeferredAddition` only
    ///    adds new `defer_loading: true` tools referenced nowhere in the request;
    ///    `ToolNote` surfaces an already-declared deferred tool by appending one
    ///    system message with a nonempty content array, keeping `tools` and every
    ///    earlier message byte-identical;
    ///    `Resume` performs the same edit as `Edit`. Keep the earlier transcript.
    /// 4. Capture the first request carrying that tool set as `after`, before
    ///    committing its model response. Do not create a compaction view that
    ///    independently strips the fixture's signed parts.
    /// 5. For `Resume`, restart the host from its durable state and render that
    ///    same pending request without new input or a committed response. Capture
    ///    its bytes as `resumed`; do not copy `after` or reserialize either body.
    ///
    /// Return raw bodies and markers only, never a synthesized verdict or a body
    /// reconstructed from configuration. The kit compares canonical tool triples,
    /// marker retention and exact resume bytes itself. Clean up the live fixture.
    /// Edits and deferred additions must record the floor and strip earlier
    /// signed reasoning; reorders and appended tool notes must preserve it.
    async fn signed_tool_change_observation(
        &self,
        _session: &str,
        _change: crate::SignedToolChange,
    ) -> Result<Option<crate::SignedToolChangeObservation>, HarnessError> {
        Ok(None)
    }

    /// The part's actual model-visible number. The "Tag numbers" chapter (A3)
    /// of cortexkit-role-compaction's CONTRACT.md owns the calculation. Capture
    /// the request's mapping from native part identity to the number shown;
    /// do not recompute it from ordinals or keys. Template and output-reference
    /// fixtures use this mapping without the removed tags group or resolve op.
    fn shown_part_number(&self, _session: &str, _mid: &str, _part: &str) -> Option<u64> {
        None
    }

    /// Insert a person's user message into an idle session, with `marker` in a
    /// nonzero stored part and as its app client_message_id. The entry may come
    /// from a plan sender marked `person: true`, so its sender may be present.
    /// Return its actual message id and part index. The entry must have no
    /// notice or speaks_for mark.
    /// Unsupported adapters leave the person-message cases inapplicable.
    async fn seed_tag_read_person(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _marker: &str,
    ) -> Result<Option<(String, u32)>, HarnessError> {
        Ok(None)
    }

    /// Fixture-only import of a historical stored tool output for the named
    /// call. The output predates the provider-result limit or was imported;
    /// it is not newly returned by a provider. Do not dispatch any tool or
    /// bypass size enforcement on a live call. Return false when unsupported.
    async fn fixture_seed_historical_tool_output(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _tool_call_id: &str,
        _content: &str,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// The fetch plan a host applies to `session` when it starts, in the
    /// shape `session.adopt` carries it (the contract does not pin a plan's
    /// shape, so the runner adapter builds it). The plan must make
    /// [`crate::SCRIPTED_TOOL`] available to the model. With `alternate`, a
    /// different plan, with a different identity, that the runner would
    /// otherwise accept: the drift cases send it to a session started with
    /// the first one. Required with [`Capability::Adopt`].
    fn host_plan(&self, _session: &str, _alternate: bool) -> Option<Map<String, Value>> {
        None
    }

    /// The scripted model to select in `harness.host_start`. Required when
    /// the live describe advertises that extension, together with `host_plan`
    /// (both original and alternate) and a plain-scope owner from `owner_stamp`.
    fn host_start_model(
        &self,
        _session: &str,
    ) -> Option<cortexkit_role_llm_runner::host_start::HostStartModel> {
        None
    }

    /// Start `session` the way a person's own app starts one, outside the
    /// role: the runner applies `plan` at host start, and no role request has
    /// reached the session yet, so it has no recorded owner. With `prompt`,
    /// the person also sends `prompt` as the session's first turn, answered
    /// by the script installed for `session`; return once the turn has
    /// started, without waiting for it to end. Pass `None` for a session
    /// with no message yet. Required by the host adoption cases unless
    /// [`Self::supports_adopt_host_sessions`] opts out of those fixtures.
    async fn start_host_session(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _plan: &Map<String, Value>,
        _prompt: Option<&str>,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "host-started sessions are not implemented",
        ))
    }

    /// Whether the adapter can start a host session with a person's turn
    /// outside the runner. Return false to make the adoption cases that use
    /// this fixture inapplicable. Cases that adopt an unknown session do not
    /// need the host to start it first.
    fn supports_adopt_host_sessions(&self) -> bool {
        true
    }

    /// Whether the adapter can create the unplanned import fixture. The
    /// default leaves the `adopt_import` cases inapplicable.
    fn supports_adopt_import(&self) -> bool {
        false
    }

    /// Import a few messages into `session` for `owner` using the runner's
    /// real import path, not by constructing its stored state by hand. Leave
    /// no run or plan in force: do not send or adopt. Install the session's
    /// view after import if the runner needs one for admission.
    ///
    /// Return a plan and its expected admission error (for example a stale
    /// plan and `plan_stale`). The ordinary and alternate [`Self::host_plan`]
    /// must both be valid for the import. For the sender case,
    /// [`Self::send_fields_with_plan`] supplies a valid explicit `plan.model`
    /// and [`Self::plan_sender`] supplies a non-owner who can open a route to
    /// the chat. [`Self::model_requests`] observes any dispatch on the session.
    async fn import_session_for_adopt(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _owner: &RouteStamp,
    ) -> Result<(Map<String, Value>, String), HarnessError> {
        Err(HarnessError::new("adopt_import fixture is not implemented"))
    }

    /// A plan for a `session.refresh` of `session`, a session admitted with
    /// [`Self::send_fields`]' first plan. Return `None` when the runner
    /// cannot be asked the question: no plan with another tool set it would
    /// accept, or, for [`RefreshVariant::OutsideHostSet`] and
    /// [`RefreshVariant::ChangedDefinition`], a host that does not fix its
    /// tool set at start. The case is then inapplicable, by name. Required
    /// with [`Capability::SessionChange`].
    fn refresh_plan(&self, _session: &str, _variant: RefreshVariant) -> Option<RefreshPlan> {
        None
    }

    /// A valid opening plan with a `compaction_item` this runner can serve,
    /// used only by the compaction-item plan-change cases. It must make
    /// [`crate::SCRIPTED_TOOL`] available, like [`Self::send_fields`]' plan.
    /// Returning `Some` replaces that plan for these cases without enrolling
    /// other cases in compaction. With `None`, the cases fall back to the first
    /// plan from [`Self::send_fields`] and are inapplicable if it has no item.
    fn compaction_change_plan(&self, _session: &str) -> Option<Map<String, Value>> {
        None
    }

    /// A valid replacement plan naming a different `compaction_item` from
    /// the opening plan chosen by the compaction-item plan-change cases.
    /// The switch case uses this ahead of [`Self::refresh_plan`] with
    /// [`RefreshVariant::ChangedTools`]. With neither fixture supplying a
    /// different item, that case is inapplicable. Other cases do not use it.
    fn compaction_switch_plan(&self, _session: &str) -> Option<Map<String, Value>> {
        None
    }

    /// Configure a stable-prefix plan-note scenario; absence grades these
    /// optional cases not applicable. `model_requests` must observe note text
    /// at the model endpoint, not reconstruct it from this fixture.
    fn plan_notes_fixture(&self) -> Option<PlanNotesFixture> {
        None
    }

    /// Start a held initial intake of native host history before any send.
    /// Store only the first supplied text initially; `advance_history_intake`
    /// stores the second, and `finish_history_intake` stores the rest before
    /// releasing queued runs. Return false when this optional fixture is absent.
    async fn begin_history_intake(
        &self,
        _session: &str,
        _texts: &[String],
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Advance a seeded intake by one prefix entry without completing it.
    async fn advance_history_intake(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Complete the seeded intake, then allow accepted sends to start runs.
    async fn finish_history_intake(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Whether this runner implements a contract older than 0.10.95, before
    /// the durable `history_intake_ended` event was specified. This skips only
    /// the event case; an adapter that does not say is checked.
    fn history_intake_predates_ended_event(&self) -> bool {
        false
    }

    /// Arrange the scope and path on the runner's machine. Keep the scope's
    /// owner, ref and recorded identities fixed. Return the epoch's exact
    /// `workdir`, or `None` when the adapter cannot arrange this scenario.
    /// The adapter owns the filesystem fixture and its cleanup.
    ///
    /// For `MissingBeforeQueuedStart`, stage the epoch change now, but raise
    /// it only after the held run ends and before the queued run starts. If
    /// that boundary cannot be held, return `None`. For `OwnerSilent`, leave
    /// the current epoch and its directory untouched and return its path;
    /// the test route must not supply a fresher epoch.
    async fn arrange_follows_folder(
        &self,
        _session: &str,
        _scenario: FollowsFolderScenario,
    ) -> Result<Option<String>, HarnessError> {
        Ok(None)
    }

    /// Give the session a live epoch without a workdir, and return the authentic
    /// owner stamp for it. For `PreviouslyLocal`, raise the epoch of the same
    /// session after the case's first run, leaving its former directory usable.
    /// For `Head` and `Unknown`, supply an existing idle session without adding
    /// local workdir evidence. For `KnownFolderless`, leave starting the session
    /// to the case. Keep `scope.describe` answering and do not implement waiting
    /// by withholding sends or disabling the model. The default (`None`) leaves
    /// the named empty-scope case not checked.
    async fn prepare_follows_folder_empty_scope(
        &self,
        _session: &str,
        _state: FollowsFolderEmptyScope,
    ) -> Result<Option<RouteStamp>, HarnessError> {
        Ok(None)
    }

    /// Name an existing directory in the scope and return its owner stamp and
    /// exact path. With no previous stamp, set up the initial non-`head` scope.
    /// Otherwise raise the epoch without changing the owner or scope ref, keep
    /// the old directory if there was one, and leave the old route usable.
    /// `describe_available` controls the scope service, not route admission:
    /// a silent service must not supply the new epoch even during the change,
    /// but the returned stamp must open a real route at that epoch. Do not send
    /// any runner requests or prepopulate its epoch cache. When switching back
    /// to a responsive owner, let the runner retry pending work on its own.
    /// The default (`None`) leaves these epoch checks not checked.
    async fn prepare_follows_folder_epoch(
        &self,
        _session: &str,
        _previous: Option<&RouteStamp>,
        _describe_available: bool,
    ) -> Result<Option<(RouteStamp, String)>, HarnessError> {
        Ok(None)
    }

    /// Supply an existing idle session imported or restored from another
    /// computer, retaining its persisted epoch/workdir and foreign provenance.
    /// Make the foreign path usable here so filesystem failure cannot reject it
    /// by accident. Keep `scope.describe` silent and return an authentic owner
    /// stamp that supplies no local workdir evidence. Do not mark the imported
    /// epoch locally heard, delete it, or block work independently of the
    /// runner's start check. The default (`None`) leaves this case not checked.
    async fn prepare_follows_folder_foreign(
        &self,
        _session: &str,
    ) -> Result<Option<RouteStamp>, HarnessError> {
        Ok(None)
    }

    /// Arm a hold after the next direct or dequeued start has passed its real
    /// folder check, before it records a run. Do not hold mere queue admission,
    /// change the folder decision, or serialize the owner route in the fixture.
    /// Return `false` (the default) if this boundary cannot be held.
    async fn hold_follows_folder_start(
        &self,
        _session: &str,
        _queued: bool,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Wait until the armed start reaches the hold, without advancing it. The
    /// default (`false`) leaves the in-flight check not checked.
    async fn await_follows_folder_start(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Release or disarm the start hold, including during cleanup. Let the
    /// original start continue normally; do not resend it or save a scope epoch
    /// for the runner. The default (`false`) leaves the in-flight check not checked.
    async fn release_follows_folder_start(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Observe the workdir actually used by a successful run. Read it at
    /// the execution boundary (for example from a tool running there), not
    /// from the scope configuration. Required for the successful-run
    /// scenarios of [`Self::arrange_follows_folder`].
    async fn follows_folder_run_workdir(
        &self,
        _session: &str,
        _run_id: &str,
    ) -> Result<String, HarnessError> {
        Err(HarnessError::new(
            "no run workdir observation is implemented",
        ))
    }

    /// Build first-send fields for a plan with one tool item served by
    /// [`Self::tool_provider_module`] and offering both
    /// [`crate::SCRIPTED_TOOL`] and [`crate::upfront::OTHER_TOOL`]. Apply
    /// `upfront` to that item, or omit the member for `None`; everything else,
    /// including provider params and exclusions, stays the same. The item must
    /// not offer [`crate::upfront::MISSING_TOOL`]. Return `None` when the adapter
    /// cannot create these plan sessions. With `tool_upfront`, the cases also
    /// require [`Self::model_requests`] to observe the model's actual tools.
    fn upfront_plan_fields(
        &self,
        _session: &str,
        _upfront: Option<&[String]>,
    ) -> Option<Map<String, Value>> {
        None
    }

    /// Snapshot durable runner state directly from storage, before and after
    /// upfront admission. The bytes must change for any admission write,
    /// including a baseline, send-id reservation or transcript entry; do not
    /// derive them from the request or reply. Required with `tool_upfront`
    /// when [`Self::upfront_plan_fields`] supplies a plan-session fixture.
    async fn upfront_durable_state(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Vec<u8>, HarnessError> {
        Err(HarnessError::new(
            "upfront durable state observation is not implemented",
        ))
    }

    /// One tool item offering SCRIPTED_TOOL with `remote: true` and input schema
    /// `{type:"object", properties:{marker:{type:"string"}}, required:["marker"]}`.
    /// When `clash` is true, also offer a `machine` property. Apply the supplied
    /// routes verbatim. The routed target is a second scripted provider at
    /// `conformance-route-target`, on the agent's own session route. Declare
    /// [`Capability::ToolRoutesFixture`] to check model step positions using
    /// both providers.
    fn tool_routes_plan_fields(
        &self,
        _session: &str,
        _routes: &Value,
        _clash: bool,
    ) -> Option<Map<String, Value>> {
        None
    }

    /// Pin of the default provider's unaugmented fixture tool, taken from its
    /// catalog fixture rather than from a dispatched call.
    fn tool_routes_schema_pin(&self) -> Option<String> {
        None
    }

    /// Actual augmented input schema received at the model boundary, not a
    /// reconstruction from the plan. Required when the route fixture exists.
    async fn tool_routes_offered_schema(&self, _session: &str) -> Result<Value, HarnessError> {
        Err(HarnessError::new(
            "tool routes model schema observation is not implemented",
        ))
    }

    /// Target provider id and raw tool-call body, captured at each receiving
    /// provider boundary. Never reconstruct these from transcript arguments.
    async fn tool_routes_calls(
        &self,
        _session: &str,
    ) -> Result<Vec<(String, Value)>, HarnessError> {
        Err(HarnessError::new(
            "tool routes dispatch observation is not implemented",
        ))
    }

    /// Native admission state; the same no-write observation as upfront.
    async fn tool_routes_durable_state(
        &self,
        handle: &Self::Handle,
        session: &str,
    ) -> Result<Vec<u8>, HarnessError> {
        self.upfront_durable_state(handle, session).await
    }

    /// Like [`Self::send_fields`], but add `members` to the first send's plan
    /// beside the adapter's own members, such as `senders` for delivery-order
    /// cases. Return `None` when the runner cannot admit such a plan. Required
    /// with [`Capability::DeliveryOrder`].
    fn send_fields_with_plan(
        &self,
        _session: &str,
        _first: bool,
        _members: &Map<String, Value>,
    ) -> Option<Map<String, Value>> {
        None
    }

    /// A module other than the owner and the stranger, which cases name in
    /// a plan's `senders` and use to open an admitted non-owner route.
    /// Required with [`Capability::DeliveryOrder`], including for
    /// `notice_yield`, which sends an urgent steer over that route.
    fn plan_sender(&self) -> Option<PlanSenderIdentity> {
        None
    }

    /// Change only the first byte of a stored attributed text part to `!`,
    /// preserving its recorded attribution metadata. Required with
    /// `SenderAttribution`; mutate storage independently of read replies.
    async fn tamper_attribution_prefix(
        &self,
        _session: &str,
        _mid: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "sender_attribution requires tamper_attribution_prefix",
        ))
    }

    /// Whether the scripted model's route supports a turn-scoped system
    /// message, so `turn_system` can be possible. When `false`, the
    /// delivery-order template case is inapplicable.
    fn turn_system_supported(&self) -> bool {
        false
    }

    /// Opt into cleared-ride cases only with a route confirmed to clear a
    /// system message at the next user-role message. Defaults to skipped.
    fn turn_system_cleared_supported(&self) -> bool {
        false
    }

    /// Configure the scripted model's confirmed or unconfirmed clearing route.
    /// With no session, select the route for the next fixture; otherwise switch
    /// that session's model/provider route through the runner's real plan path,
    /// rebuilding its prompt before its next request. Required by the opt-in
    /// cleared-ride cases; observations must still come from provider ingress.
    async fn configure_turn_system_cleared_route(
        &self,
        _session: Option<&str>,
        _confirmed: bool,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "cleared-ride route configuration is not implemented",
        ))
    }

    /// Hold `session`'s next model request at the context ceiling, as a
    /// session whose compaction view has not arrived would be held, until
    /// [`Self::end_context_ceiling_wait`]. Called before the send that
    /// reaches it. Required by [`Capability::HoldContextCeiling`].
    async fn hold_context_ceiling(&self, _session: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "context-ceiling holds are not implemented",
        ))
    }

    /// End the held wait: with `view_arrived`, a view arrives and the run
    /// goes on; without, the wait's bound passes with no view and the run
    /// ends `context_ceiling`. Required by [`Capability::HoldContextCeiling`].
    async fn end_context_ceiling_wait(
        &self,
        _session: &str,
        _view_arrived: bool,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "context-ceiling holds are not implemented",
        ))
    }

    /// Change `session`'s metadata in the host, outside the role, as a
    /// person's app might (rename it, touch a timestamp), in a way that does
    /// not reach the model. Required by [`Capability::HostMetadataChange`].
    async fn change_host_metadata(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "host metadata changes are not implemented",
        ))
    }

    /// Legacy fixture hook, unused by this release's cases. Return a provider
    /// result holding only an image, with `marker` in its stored bytes so a
    /// reader can locate it, or `None` if the provider cannot produce one.
    fn image_tool_result(&self, _marker: &str) -> Option<Value> {
        None
    }

    /// The finished call's stored result-part key, exactly as the runner serves
    /// it, for the call's result_ordinal entry. No payload marker is required.
    /// The default matches common call-id fields or a single-part result entry.
    /// Override for other native schemas or opaque identity mappings; `None`
    /// names part identity as unchecked.
    fn tool_result_part(
        &self,
        call: &cortexkit_role_llm_runner::tool_calls::RunToolCall,
        result: &cortexkit_role_llm_runner::read::ReadMessage,
    ) -> Option<String> {
        let parts = self.read_parts(&result.message);
        let matching: Vec<_> = parts
            .iter()
            .filter(|(_, part)| {
                ["tool_use_id", "tool_call_id", "callID", "id"]
                    .iter()
                    .any(|field| {
                        part.get(field).and_then(Value::as_str) == Some(call.tool_call_id.as_str())
                    })
                    || call.call_key.as_deref().is_some_and(|key| {
                        part.get("call_key").and_then(Value::as_str) == Some(key)
                    })
            })
            .collect();
        match matching.as_slice() {
            [(key, _)] => Some(key.clone()),
            [] if result.ordinal != call.ordinal && parts.len() == 1 => Some(parts[0].0.clone()),
            _ => None,
        }
    }

    /// An image result in the host's actual schema, with exactly `bytes` as
    /// decoded image bytes. `nested` requests a tool_result containing the
    /// image; otherwise the result is an image block. Unsupported adapters
    /// name the media-fixture cases inapplicable.
    fn media_tool_result(&self, _bytes: &[u8], _nested: bool, _scenario: &str) -> Option<Value> {
        None
    }

    /// Exact JSON pointer, relative to `message`, of the output inside the
    /// tool-result part named by `part_key` from [`Self::read_parts`]. Return it
    /// consistently for inline, blocks, descriptors and media-refs reads,
    /// including `tool_media: "refs"`. Only values
    /// beneath that pointer may omit media refs when unchanged from inline;
    /// the part's envelope and all other values keep the strict comparison.
    /// Flattening adapters must supply this hook. `None` keeps the existing
    /// strict comparison everywhere; never identify a non-tool output here.
    /// Declaring `tool_media_refs` removes the unchanged-inline exception on
    /// opted-in reads: nameable tool media must then be served as references.
    fn media_refs_tool_output_pointer(&self, _message: &Value, _part_key: &str) -> Option<String> {
        None
    }

    /// A tool result containing `texts` as separate text payloads, preserving
    /// their order. Retained for adapter compatibility; descriptor-budget
    /// fixtures use assistant text to avoid oversized provider results.
    fn multipart_tool_result(&self, _texts: &[String]) -> Option<Value> {
        None
    }

    /// Legacy body-shape extractor using native ids or decimal array indexes.
    /// Use this default only when those exactly match the runner's served part
    /// keys. Otherwise override it using the runner's actual identity mapping;
    /// body shape alone does not establish an opaque served key. Return parts
    /// in stored order, keyed as the runner publishes them and replace_read_part
    /// addresses them.
    fn read_parts(&self, message: &Value) -> Vec<(String, Value)> {
        if let Some(parts) = message
            .get("parts")
            .or_else(|| message.get("content"))
            .and_then(Value::as_array)
        {
            parts
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    (
                        p.get("id")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .unwrap_or_else(|| i.to_string()),
                        p.clone(),
                    )
                })
                .collect()
        } else {
            vec![("0".into(), message.clone())]
        }
    }

    /// Replace exactly the part named by `read_parts`, without changing its
    /// neighbors or the message envelope. The pruning re-read check uses this
    /// pure schema operation to compare by identity, even for byte-identical
    /// parts. Override together with `read_parts` for other native schemas.
    fn replace_read_part(&self, message: &mut Value, key: &str, replacement: Value) -> bool {
        let field = if message.get("parts").is_some() {
            "parts"
        } else {
            "content"
        };
        if let Some(parts) = message.get_mut(field).and_then(Value::as_array_mut) {
            if let Some((_, part)) = parts.iter_mut().enumerate().find(|(index, part)| {
                part.get("id")
                    .and_then(Value::as_str)
                    .map_or_else(|| index.to_string() == key, |id| id == key)
            }) {
                *part = replacement;
                return true;
            }
            false
        } else if key == "0" {
            *message = replacement;
            true
        } else {
            false
        }
    }

    /// Legacy fixture hook, unused by this release's cases. Create a host fork
    /// or clone of `parent` under `fork`, or return an error when unsupported.
    /// Compaction-protocol fork detection is outside this kit.
    async fn fork_session(
        &self,
        _handle: &Self::Handle,
        _parent: &str,
        _fork: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("forks are not implemented"))
    }

    /// Write the host's native marker, without installing a compaction provider.
    /// Older active-path entries remain readable from the host's own store.
    async fn compact_in_host(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("host compaction is not implemented"))
    }

    /// Legacy fixture hook, unused by this release's cases. Read the model reply
    /// containing `marker` directly from the host store, outside the runner, or
    /// return `None` when no such reply exists. Return an error if unsupported.
    async fn host_stored_text(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _marker: &str,
    ) -> Result<Option<String>, HarnessError> {
        Err(HarnessError::new(
            "reading the host's store is not implemented",
        ))
    }

    /// End an invocation at the host's session cutoff, just before or just
    /// after forwarding. The adapter holds the invocation at that boundary;
    /// it must not synthesize the runner's answer or status.
    async fn cut_off_user_command(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _after_forward: bool,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("cutting off commands is not implemented"))
    }

    /// The module id the runner records as `dispatched_to` for a call to
    /// the scripted tool provider.
    fn tool_provider_module(&self) -> String;

    /// Install `script` as the model for `session` before its first send.
    /// The runner adapter must preserve the script across kills and restarts.
    /// The scripted model answers a model request of the session with
    /// `script.turns[n]`, where `n` is the number of assistant messages in
    /// the history the request carries. Cases supply enough turns for every
    /// model request they cause.
    /// A native marker may hide earlier assistant entries from model input.
    /// In that case select turns by emitted assistant answers, preserving
    /// the script cursor across held calls and restarts. No compaction
    /// provider fixture is installed by this kit.
    async fn install_script(&self, session: &str, script: Script) -> Result<(), HarnessError>;

    /// Whether `install_script` can stream raw tool argument prefixes without
    /// repairing them or closing the tool call normally. The cut-step cases
    /// also need a source from `model_finish_reason_source`.
    fn supports_tool_argument_prefixes(&self) -> bool {
        false
    }

    /// Whether the host runs a complete sibling tool call in the same step as
    /// a length-cut call. Return false to make `cut_call_not_run` inapplicable;
    /// the three-cut case does not require the sibling.
    fn runs_complete_sibling_of_cut_call(&self) -> bool {
        true
    }

    /// Select a real provider path that takes no request output cap for this
    /// session. The scripted model streams the full answer in small text
    /// deltas unless the runner stops reading. Return false if unsupported.
    async fn configure_runner_enforced_cap(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Whether this runner implements a contract older than 0.10.120, before
    /// `person_stopped` had to reach the tool provider. This skips only the
    /// cases that require the new rule; an adapter that does not say is checked.
    fn run_cancel_predates_person_stopped(&self) -> bool {
        false
    }

    /// Hold the next actual model answer for this session until explicitly
    /// released. Called before the send. Required when describe lists
    /// `run_cancel.at: step_boundary`; do not pause the runner before it sends
    /// the model request, since cancellation must arrive during a step. Also
    /// required by the session_retention active-run and pending-release cases.
    ///
    /// Without it, [`NO_MODEL_HOLD`] skips the reply_method_head_at_cursor and
    /// rich_ui_stamp_head_at_cursor cases of a runner that they apply to, and
    /// the verdict names them. Any other error fails them.
    async fn hold_next_model_step(&self, _session: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new(NO_MODEL_HOLD))
    }

    /// Hold the answer to a particular model request, numbered from one in
    /// receipt order for the scripted session. Arm before its first send so
    /// the provider cannot race the case to that request. Use the ordinary
    /// `await_model_step` and `release_model_step` hooks for the resulting hold.
    /// `false` means this fixture is unavailable.
    async fn hold_model_request(
        &self,
        _session: &str,
        _request: usize,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Whether this scripted route accepts turn-scoped system text directly
    /// after an ordinary assistant reply. Support after user/tool-result
    /// turns alone does not count. `None` leaves authority unobserved.
    fn answer_check_system_after_reply(&self, _session: &str) -> Option<bool> {
        None
    }

    /// Resolve after the scripted model receives the held request, not merely
    /// after installing a script or accepting a send.
    async fn await_model_step(&self, _session: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "held model observation is not implemented",
        ))
    }

    /// Release the held model answer to the runner, even if it has cancelled.
    async fn release_model_step(&self, _session: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new("held model release is not implemented"))
    }

    /// Count requests actually received by the scripted model for this session.
    /// Keep the count outside the runner and its state root; do not infer it
    /// from transcript messages or configured answers, which can hide an extra
    /// model step whose answer was discarded after cancellation. Required by
    /// session_retention queue and pending-release cases to prove queued sends ran.
    async fn model_invocations(&self, _session: &str) -> Result<usize, HarnessError> {
        Err(HarnessError::new(
            "model invocation observation is not implemented",
        ))
    }

    /// Install one native persistent message with no recoverable run or episode
    /// in the existing session. Return its ordinal and a unique marker stored
    /// in its body, derived from fixture construction rather than `session.read`.
    /// Do not synthesize management replies or invent a run for this record.
    /// Return `CannotHoldUnattributable` only if every native write path names
    /// a run, so the runner truly cannot store such a message. The default
    /// `NotSupported` fails the case; it is not a partial conformance pass.
    async fn install_attribution_fixture(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<AttributionFixture, HarnessError> {
        Ok(AttributionFixture::NotSupported)
    }

    /// Seed `messages` finished messages after the session's existing run,
    /// through the runner's own store, then a native marker leaving only `window`
    /// entries in model input. All active-path entries remain readable. The
    /// runner treats these messages as ones it wrote itself. Return an error
    /// when unsupported; the cost case is then not applicable, never passed.
    async fn seed_session_history(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _messages: u64,
        _window: u64,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "seeding session history is not implemented",
        ))
    }

    /// Seed `count` native entries before the first runner send. They join the
    /// same one-based active-path count as later sends. With `cut`, write an
    /// optional native marker that limits model input, not reads. Return an
    /// error when unsupported; cases needing the fixture are not applicable by name.
    async fn seed_host_history(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _count: u64,
        _cut: bool,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("seeding host history is not implemented"))
    }

    /// Put into `session`'s stored history, after its newest message, a
    /// finished call of [`crate::SCRIPTED_TOOL`] with `call`'s id and
    /// arguments and a short text result, the way history stored before the
    /// runner kept tool-call times holds it: nothing records when the call
    /// started or finished. `session` has a finished run behind it and no
    /// run active. The runner must serve the call as one it replays from
    /// that history. Return an error when the adapter cannot: the case that
    /// needs it is then inapplicable, by name.
    async fn seed_untimed_tool_call(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _call: &ScriptedToolCall,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "seeding a tool call without times is not implemented",
        ))
    }

    /// Revert `session` the way its host reverts (an undo), removing the
    /// message `mid` and every later message, while no run is active. The
    /// runner moves the session to a new history_version. Return an error when the
    /// adapter cannot revert: the cases that need one are then inapplicable,
    /// by name.
    async fn revert_session(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _mid: &str,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("reverting a session is not implemented"))
    }

    /// Current Unix epoch milliseconds of the clock also governing delivery
    /// expiry. Paired with `advance_retention_clock` for deterministic retry
    /// deadline checks; `None` makes those checks inapplicable. To exercise a
    /// spending-check deadline, both hooks must also drive its wait clock.
    fn delivery_clock_now_ms(&self) -> Option<u64> {
        None
    }

    /// Whether scripted assistant messages record host finish stamps that can
    /// be exposed as `completed_at`. False makes the completion display-fact
    /// case inapplicable by name, without skipping the other display facts.
    fn reports_read_completed_at(&self) -> bool {
        false
    }

    /// Store exactly `created_at_ms` (Unix epoch milliseconds) as the host's
    /// recorded creation time for the entry `mid` in `session`, independently of
    /// the read route and without changing its write or completion times. Return
    /// `Ok(true)` once seeded, or `Ok(false)` if the adapter can't seed that host
    /// fact; the creation-time case is then inapplicable, never a pass.
    async fn seed_host_created_at(
        &self,
        _session: &str,
        _mid: &str,
        _created_at_ms: u64,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Seed per-call display metadata independently of the read route. The
    /// calls already exist in `session`; use the supplied order and preserve
    /// absent times/outcomes. Return false when the adapter cannot arrange
    /// stored metadata, so display-fact checks are inapplicable, not passes.
    async fn seed_read_tool_times(
        &self,
        _session: &str,
        _times: &[cortexkit_role_llm_runner::read::ToolTime],
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Advance the session's retention clock by `milliseconds`, completing
    /// expiry and any due deletion work before returning, including letting
    /// declared log readers durably read through the due content. Durable activity
    /// timestamps, expiry checks, and deletion deadlines must all use this
    /// same clock. Declare [`Capability::RetentionClock`] only when the
    /// adapter can provide this behavior; otherwise short waits use real time.
    async fn advance_retention_clock(
        &self,
        _session: &str,
        _milliseconds: u64,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "controlled retention clock is not implemented",
        ))
    }

    /// Advance the fork idle clock and finish every expiry due in the span
    /// before returning. Held model calls remain in flight during the advance.
    async fn advance_fork_clock(
        &self,
        _session: &str,
        _milliseconds: u64,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new("advance_fork_clock is not implemented"))
    }

    /// How many times the scripted tool provider was called with
    /// `arguments`, counted across every kill and restart in the run.
    ///
    /// The count must be kept outside the runner's process and outside its
    /// state root: in the adapter's provider process, or on disk somewhere a kill
    /// and restart of the runner cannot touch. A count the runner holds is
    /// reset by every kill, and the at-most-once crash checks would then pass
    /// whatever the runner does.
    async fn tool_invocations(&self, arguments: &Value) -> usize;

    /// Before the first send, configure the scripted provider outcome for the
    /// call in `session` with these `arguments`. Count the dispatch normally
    /// even if the provider closes the route without replying. Required for
    /// `tool_outcome_continues_turn`; the `tool_result_cut_` error and refusal
    /// cases use it too, and are inapplicable when it returns an error.
    async fn set_scripted_tool_outcome(
        &self,
        _session: &str,
        _arguments: &Value,
        _outcome: ScriptedToolOutcome,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "scripted tool outcomes are not implemented",
        ))
    }

    /// Decode a not-executed result for this model call id from a real
    /// `session.read` message body. Override only to locate the native call id
    /// and result content; never infer results from scripts or terminal state.
    /// There is no shared body layout; the default recognizes no results and
    /// therefore cannot pass the input-cap tool-result case.
    fn not_executed_tool_result(
        &self,
        _message: &Value,
        _tool_call_id: &str,
    ) -> Option<ToolResultObservation> {
        None
    }

    /// Locate this call's actual stored result, including the model-visible
    /// error text and measured size fields, in a native read message.
    fn oversized_tool_result(
        &self,
        _message: &Value,
        _tool_call_id: &str,
    ) -> Option<ToolResultLimitObservation> {
        None
    }

    /// Before `session`'s first send, put these providers into every plan the
    /// adapter builds for it, in this order: a step-transform item for each
    /// [`ScriptedPostToolHook::module`](crate::ScriptedPostToolHook::module)
    /// whose subscription freezes
    /// [`declaration`](crate::ScriptedPostToolHook::declaration) unchanged, and
    /// [`grant`](crate::ScriptedPostToolHook::grant) in the plan's
    /// `user_grants`. Serve each module as a real provider: forward every
    /// `transform.hook` request's params to
    /// [`request`](crate::ScriptedPostToolHook::request) unchanged and send
    /// what it returns. `false` (the default) means the adapter can't, which
    /// makes the `tool_result_hooks_first_` cases with a hook inapplicable.
    async fn install_post_tool_hooks(
        &self,
        _session: &str,
        _hooks: &[crate::ScriptedPostToolHook],
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Put exactly these providers into every plan the adapter builds for
    /// `session` from now on, in this order, and none of an earlier call: in
    /// `step_transform_items` one item for each
    /// [`ScriptedHookProvider::module`](crate::ScriptedHookProvider::module)
    /// with its [`subscriptions`](crate::ScriptedHookProvider::subscriptions)
    /// frozen unchanged, and all their
    /// [`grants`](crate::ScriptedHookProvider::grants) in `user_grants`. The
    /// plans are the first one of [`Self::send_fields`] and that of
    /// [`Self::step_hooks_refresh_plan`]. An empty list is a plan without
    /// providers. When a provider
    /// [`is_reduction_owner`](crate::ScriptedHookProvider::is_reduction_owner),
    /// the plan's `compaction_item` names its module.
    ///
    /// Serve each module as a real provider that stays up after a later call:
    /// answer `transform.declare` with its
    /// [`declaration`](crate::ScriptedHookProvider::declaration), and forward
    /// every `transform.hook` request's params to
    /// [`receive`](crate::ScriptedHookProvider::receive) unchanged and send what
    /// it returns. `false` (the default) means the adapter can't do this for
    /// these providers, which makes the case inapplicable.
    async fn install_step_hooks(
        &self,
        _session: &str,
        _providers: &[crate::ScriptedHookProvider],
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// A plan for a `session.refresh` of `session` that differs from its first
    /// plan in two things: it has the providers installed last, and the tool
    /// provider now describes [`crate::SCRIPTED_TOOL`] in other words. `None`
    /// (the default) makes the `hooks_at_acceptance_` cases inapplicable.
    fn step_hooks_refresh_plan(&self, _session: &str) -> Option<crate::HookRefreshPlan> {
        None
    }

    /// Submit one message of `texts[0]`, the PNG `picture` and `texts[1]`, in
    /// this order, to a session that has run before, the way a person does it
    /// in the host's own window or in a client: `session.send` can't carry a
    /// text behind an upload. The runner takes it in like any message of the
    /// person's, with its `pre_user` hooks. `false` (the default) means there is
    /// no such way, which makes `pre_user_replace_picture` inapplicable.
    async fn submit_picture_message(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _texts: &[String; 2],
        _picture: &[u8],
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Whether the runner keeps program data from tool results. The default is
    /// `true`. Return `false` if the runner keeps none of it after the hooks
    /// finish. Hooks that ask for the data still get it.
    fn keeps_program_data(&self) -> bool {
        true
    }

    /// The result the runner has stored for this call, cut or not, from its
    /// store or a real `session.read`; `None` when it has none yet. Required
    /// by [`Capability::ToolResultHooksFirst`] and [`Capability::SavedOutput`].
    async fn stored_tool_result(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _tool_call_id: &str,
    ) -> Result<Option<StoredToolResult>, HarnessError> {
        Ok(None)
    }

    /// Before `session`'s first send, put a tool with the capability tag
    /// `output.read/v1` into every plan the adapter builds for it, whose calls
    /// run on the runner's own computer. The tool is never called. Without
    /// this call no plan may offer such a tool: a cut result's note then names
    /// no file, as every other case expects. `false` (the default) means the
    /// adapter can't, which fails the `saved_output_` cases. Required by
    /// [`Capability::SavedOutput`].
    async fn offer_output_read(&self, _session: &str) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Where the runner saves the outputs of `session`: its data folder, its
    /// module id, and the harness and session of the session's routes. The kit
    /// reads and lists that folder, and in one case puts a file of its own
    /// there. Use a data folder that only this run uses. Required by
    /// [`Capability::SavedOutput`].
    async fn saved_output_place(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Option<crate::SavedOutputPlace>, HarnessError> {
        Ok(None)
    }

    /// Everything the runner has on disk about `session` now, its transcript,
    /// event log, hook records and tool-call records included, decompressed
    /// and decrypted so that text in it can be found. Leave out the scripted
    /// tool provider's own files. The `tool_result_hooks_first_` cases search
    /// it for text a hook removed. `None` (the default) means the adapter
    /// can't look, and the report then says that the store wasn't searched.
    async fn post_tool_durable_state(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Option<Vec<u8>>, HarnessError> {
        Ok(None)
    }

    /// Every page of the compaction contract's `session.entries` for
    /// `session`, as the runner answers them to the session's compaction
    /// provider, the only party it serves them to. `None` (the default) means
    /// the adapter can't read them, and the report then says so.
    async fn session_entries_replies(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<Option<Vec<Value>>, HarnessError> {
        Ok(None)
    }

    /// Before the first send, make the scripted tool provider keep its reply
    /// to this call for a repeated question (`reply_custody`), or not.
    /// Asking for a kept reply doesn't count as an invocation. `false` (the
    /// default) means the adapter can't, which makes that
    /// `tool_result_hooks_first_restart_` case inapplicable.
    async fn set_tool_reply_custody(
        &self,
        _session: &str,
        _arguments: &Value,
        _keeps_replies: bool,
    ) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// End the runner's process at once, as a crash does: no orderly stop, no
    /// further write. The suite drops the handle afterwards and restarts the
    /// runner on the same root. `false` (the default) means the adapter can't,
    /// which leaves the `tool_result_hooks_first_restart_`, billing owner and
    /// folder epoch restart cases unchecked.
    async fn kill_runner(&self, _handle: &Self::Handle) -> Result<bool, HarnessError> {
        Ok(false)
    }

    /// Locate this call's stored result in a native read message when the
    /// runner cut it (llm-runner §11.3.1): its model-visible text, error
    /// state and code, and the `lines_omitted` and `bytes_omitted` the runner
    /// recorded with it. When the runner stores a result's text parts
    /// separately, also report the stored note part with
    /// [`ToolResultCutObservation::with_note_part`]. Return `None` for any
    /// other message, or for a result stored whole. Required by
    /// [`Capability::ToolResultCut`].
    fn cut_tool_result(
        &self,
        _message: &Value,
        _tool_call_id: &str,
    ) -> Option<ToolResultCutObservation> {
        None
    }

    /// Return a matching result's native stored error bit from a real
    /// `session.read` message, including for whole (uncut) results. Return
    /// `None` for unrelated messages or missing status. Decode the stored
    /// result, never use its text, display row, script or model request.
    /// Used only by the program-data cases when the model protocol lacks the bit.
    fn stored_tool_result_is_error(&self, _message: &Value, _tool_call_id: &str) -> Option<bool> {
        None
    }

    /// The host's own limit for failed results that the runner cuts to
    /// (llm-runner §11.3.1), for example
    /// `tool_result_limit::CLAUDE_CODE_TEXT_ERROR_LIMIT`. Required by
    /// [`Capability::ToolResultHostLimit`]: a case gated on it fails when
    /// this returns `None`.
    fn host_error_limit(
        &self,
    ) -> Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit> {
        None
    }

    /// The host's own cap on successful text-only results, when it applies
    /// one. Report the unit, limit and joiner at the host boundary; `None`
    /// leaves successful results subject only to the shared limits.
    fn host_success_limit(
        &self,
    ) -> Option<cortexkit_role_llm_runner::tool_result_limit::HostErrorLimit> {
        None
    }

    /// The text the runner hands its host for a refusal whose stored
    /// message is `message`, exactly as the host receives it, when the
    /// runner renders refusals (for example as a JSON object holding the
    /// code and the message). `None` means the runner hands the host the
    /// plain message, and the cases measure the message itself. Used with
    /// [`Capability::ToolResultHostLimit`].
    fn render_refusal_for_host(&self, _message: &str) -> Option<String> {
        None
    }

    /// Resolve once the scripted tool provider holds the call with
    /// `arguments`. Required by [`Capability::HoldToolCalls`].
    async fn await_tool_call(&self, arguments: &Value) -> Result<(), HarnessError>;

    /// Let the held call with `arguments` answer its scripted result.
    /// Required by [`Capability::HoldToolCalls`].
    async fn release_tool_call(&self, arguments: &Value) -> Result<(), HarnessError>;

    /// Inspect the runner's durable deletion-completion report and its
    /// runner-held transcript/derived stores for this session. Required for
    /// retention cases. Do not infer completion from an `expired` read: a
    /// tombstone hides content before deletion is finished. Return true only
    /// once deletion has actually finished, including after a restart.
    async fn retention_deletion_finished(
        &self,
        _handle: &Self::Handle,
        _session: &str,
    ) -> Result<bool, HarnessError> {
        Err(HarnessError::new(
            "retention deletion inspection is not implemented",
        ))
    }

    /// Classify every advertised non-role op for the retention leak check.
    /// Return `Some` with all request variants needed to export/list/read
    /// content for `session` (including all listing pages), or `None` only
    /// for ops that cannot serve stored session content. Export/list schemas
    /// are runner-specific, so cases cannot construct these requests.
    /// An unclassified advertised op fails the check, never silently skips it.
    fn retention_probe_params(
        &self,
        _session: &str,
        method: &str,
    ) -> Result<Option<Vec<Value>>, HarnessError> {
        Err(HarnessError::new(format!(
            "unclassified retention probe op: {method}"
        )))
    }

    /// The serializer profile (`cortexkit_role_llm_runner::serializer_profile`)
    /// of `session`'s stored bodies, as `session.history` serves them raw, or
    /// `None` when they follow no profile this role defines. The display
    /// case comparing a served row with the profile's projection of the same
    /// entry is then inapplicable, by name.
    fn serializer_profile(&self, _session: &str) -> Option<String> {
        None
    }

    /// Make the scripted model stream the first `parts` parts of its next
    /// answer for `session`, each whole, and then hold the rest of the
    /// answer until [`Self::release_model_step`]; [`Self::await_model_step`]
    /// resolves once those parts are streamed. Called before the send. The
    /// live-event cases that attach while a step is in flight are
    /// inapplicable, by name, when this answers an error.
    async fn hold_next_model_stream(
        &self,
        _session: &str,
        _parts: usize,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "holding a model answer mid-stream is not implemented",
        ))
    }

    /// Change the real model selection so the session's next and subsequent
    /// requests go to `model` (1 to 256 printable ASCII bytes, without spaces),
    /// as the runner's own model switch would. Before the first send this sets
    /// the starting model. Observe the subsequent requests rather than
    /// synthesizing management replies.
    async fn switch_model(&self, _session: &str, _model: &str) -> Result<(), HarnessError> {
        Err(HarnessError::new("switching models is not implemented"))
    }

    /// Make the final options of `session`'s next model requests carry the
    /// prompt-cache lifetime `milliseconds` (`None`: carry none), so the
    /// runner observes that lifetime in its own request, as it would from
    /// a provider adapter that sets one.
    async fn set_observed_cache_lifetime(
        &self,
        _session: &str,
        _milliseconds: Option<u64>,
    ) -> Result<(), HarnessError> {
        Err(HarnessError::new(
            "an observed prompt-cache lifetime is not implemented",
        ))
    }

    /// The prompt-cache lifetime, in milliseconds, that `session`'s model
    /// requests already carry in this fixture, for a runner that takes its
    /// lifetimes from the vendor's cache policy and cannot carry an arbitrary
    /// one. When this returns `Some`, the keep-warm cases skip
    /// `set_observed_cache_lifetime` and size every clock step and expiry
    /// check from the returned lifetime (2 ms to 24 h). `None` keeps the kit's
    /// own 10 s lifetime, set through `set_observed_cache_lifetime`.
    async fn fixture_cache_lifetime(&self, _session: &str) -> Result<Option<u64>, HarnessError> {
        Ok(None)
    }

    /// Install the supplied cache prices in the runner's scripted model fixture
    /// before the session's first send. Return the prices actually used, read
    /// back from the fixture, not an echo of the arguments. The fixture must
    /// support idle warming with an explicit lifetime supplied through
    /// `set_observed_cache_lifetime`; `cache_policy` alone does not promise that
    /// support. Return `None` when this fixture is unavailable. Scripted cache
    /// usage is returned on every request, including repeated request bytes,
    /// without consuming a real assistant turn for a cache touch.
    async fn configure_keep_warm_prices(
        &self,
        _handle: &Self::Handle,
        _session: &str,
        _prices: &crate::KeepWarmPrices,
    ) -> Result<Option<crate::KeepWarmPrices>, HarnessError> {
        Ok(None)
    }

    /// Move the clock governing keep-warm scheduling, processing due timers in
    /// chronological order and settling provider requests and their usage before
    /// returning. Advancing time must not itself send a real request. The same
    /// clock timestamps the provider journal. Return `None` when unavailable;
    /// release builds must not expose a controllable scheduler clock.
    async fn advance_warm_clock(
        &self,
        _handle: &Self::Handle,
        _by: std::time::Duration,
    ) -> Result<Option<()>, HarnessError> {
        Ok(None)
    }

    /// Requests actually received by the scripted provider for this session,
    /// starting at the zero-based `cursor`, and the current scheduler time.
    /// The cursor advances by the number of returned requests. Keep this journal
    /// outside runner state. Record exact request and cache-prefix bytes plus
    /// actual response usage; never infer requests from transcript entries or
    /// label them warm/real. Settle in-flight responses before returning. Return
    /// `None` when the independent provider journal is unavailable.
    async fn keep_warm_requests(
        &self,
        _session: &str,
        _cursor: u64,
    ) -> Result<Option<crate::KeepWarmRequests>, HarnessError> {
        Ok(None)
    }

    /// Wait a short while between polls that check whether a run has ended.
    async fn pause(&self);
}

/// A native fixture's pruning oracle, configured independently of maintenance.
/// The kit matches `original` against actual parts from `read_parts` and checks
/// the exact `served` value, including the format's required fields.
#[derive(Clone, Debug, PartialEq)]
pub struct ArchivePruningPart {
    pub kind: String,
    pub original: Value,
    pub served: Value,
}

/// External observations for the preset-less system-text admission cases.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SystemTextDefaultObservation {
    /// One entry per actual fetch: exact JSON facts bytes, or `None` when the
    /// request has no facts member. Used by the system-text facts cases.
    pub provider_facts: Vec<Option<Vec<u8>>>,
    /// All provider fetches, including requests without system text.
    pub provider_calls: usize,
    pub provider_items: Vec<Vec<u8>>,
    pub durable_state: Vec<u8>,
}

/// Configuration for scripted commands, interactivity and replies outside model history.
#[derive(Clone, Debug)]
pub struct UserCommandFixture {
    pub collision: bool,
    pub interactive: bool,
    pub host_replies_outside_history: bool,
}

#[derive(Clone, Debug, Default)]
pub struct UserCommandObservation {
    /// Each actual request received by the provider, including retries.
    pub provider_calls: Vec<Value>,
    /// Complete requests captured at the model boundary, across all turns.
    pub model_inputs: Vec<Value>,
    /// Names actually registered in the host menu, without a slash.
    pub host_commands: Vec<String>,
}
