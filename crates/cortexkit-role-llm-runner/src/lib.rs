//! Wire contract of the `llm-runner/v1` role.
//!
//! An LLM runner is a module that runs model sessions: it calls the session's
//! providers (compaction, step transforms, tools) and serves the reads and
//! prompts it declares. It claims the role by listing [`PROVIDES`] in its
//! manifest's `capabilities.provides` and answers every op in
//! [`REQUIRED_OPS`]. Everything else is a declared capability group
//! ([`capabilities`]): a runner serves a group only if `role.describe` lists
//! it, and serves every op of a group it lists.
//!
//! `CONTRACT.md`, next to this crate's `Cargo.toml`, is the role document: it
//! marks every item pinned or open, and defines the role's terms
//! (admission, baseline, rungs, hooks, scopes). The types here are the wire
//! shapes it describes. Shapes a consumer decodes are lenient (unknown fields ignored,
//! enumerations decoded as open strings); request shapes whose missing field
//! would silently change the question are strict. The content-free step-finished
//! hint is also closed: unknown members must not become a user-content channel.
//!
//! The session an op acts on is the session the route is bound to; no
//! request selects its session. The legacy `session_ref` that
//! `session.user_command` still accepts in 0.8.1 is discarded.

#![forbid(unsafe_code)]

// Brings the comparisons of `bytes` into the test build, so that code which only
// compiles without them is found here and not in a consumer.
#[cfg(test)]
use bytes as _;

pub mod adopt;
pub mod answer_check;
pub mod app_readers;
pub mod archive_prunes_reasoning;
pub mod attachments;
pub mod attribution;
pub mod awaits;
pub mod baseline;
pub mod billing_owner;
pub use billing_owner::BillingOwner;
pub mod cache;
mod call_carrier;
pub mod call_input_receipt;
pub mod call_yield;
#[cfg(feature = "causes")]
pub mod causes;
pub mod pool_reset;
#[cfg(feature = "causes")]
pub use causes::CAUSES_JSON;
pub mod compaction;
pub mod content_digest;
pub mod delivery_order;
pub mod describe;
pub mod directives;
pub mod display;
pub mod errors;
pub mod finish;
pub mod fork_answer;
pub mod harness_move;
pub mod head_backup;
pub mod head_selection;
pub mod history;
pub mod hooked_message;
pub mod host_start;
pub mod kept_parts;
pub mod live;
pub mod message_marks;
pub mod outline;
pub mod output_refs;
pub mod plan_notes;
pub mod plan_view;
pub mod points;
pub mod promote;
pub mod read;
pub mod reply_method;
pub mod retract;
pub mod rich_ui;
pub mod rides;
pub mod run;
pub mod saved_output;
pub mod scope_admission;
pub mod sealed;
pub mod selected_turn;
pub mod send;
pub mod send_state;
pub mod send_status;
pub mod sender_succession;
pub mod serializer_profile;
pub mod served_bytes;
pub mod serves;
pub mod service_tier;
pub mod session_change;
pub mod session_hold;
pub mod session_ref;
pub mod session_retention;
pub mod step_events;
pub mod stop_all;
pub mod structured_output;
pub mod subscribe;
pub mod system_text_facts;
pub mod tag_read;
pub mod tool_calls;
pub mod tool_result_limit;
pub mod tool_routes;
pub mod turn_end_stamp;
pub mod turn_end_word;
pub mod upfront;
pub mod usage;
pub mod user_commands;
#[cfg(any(test, feature = "test-vectors"))]
pub mod vectors;
pub mod wait_for_account;
pub mod watermark;
pub mod wire;

pub use run::{
    COMPACTION_WAIT_REPORT_AFTER_MS, RUN_REASON_COMPACTION_WAIT, RUN_REASON_CONTEXT_CEILING_WAIT,
};

pub use send_state::{
    send_state_message_id, send_state_msg_id, SendStateNotice, SEND_STATE_EVENT, SEND_STATE_VERSION,
};

#[allow(deprecated)]
pub use session_ref::{session_ref, session_ref_v1, SessionIdentity};

/// The role name as `role.describe` reports it.
pub const ROLE: &str = "llm-runner";

/// The only major this crate defines.
pub const VERSION: &str = "v1";

/// The string a runner lists in its manifest's `capabilities.provides`.
pub const PROVIDES: &str = "llm-runner/v1";

/// The largest encoded frame the transport delivers, in bytes, its 21-byte
/// header included: the limit a `reply_too_large` refusal names
/// (`errors::ReplyTooLargeDetail::limit`). A reply whose complete encoded
/// frame is longer is refused, never cut short.
///
/// It equals `subc_protocol::MAX_DELIVERED_FRAME_LEN`, the subconscious
/// daemon's limit on a frame it delivers. This crate states the number
/// itself rather than depending on `subc-protocol`, so the two must be kept
/// equal by hand.
pub const TRANSPORT_FRAME_LIMIT: usize = 4_194_304;

/// Names of the ops a runner serves.
pub mod ops {
    /// Start a head with a frozen plan and model, without a message or run.
    /// Advertised only through `role.describe.extensions`.
    pub const HARNESS_HOST_START: &str = "harness.host_start";
    /// Freeze the newest served head request, plus its finished no-tool-call
    /// answer when present, as a question-answering branch.
    pub const SESSION_FORK_PREPARE: &str = "session.fork_prepare";
    /// Ask on a prepared branch without changing the head.
    pub const SESSION_FORK_ASK: &str = "session.fork_ask";
    pub const SESSION_HOLD: &str = "session.hold";
    /// End a prepared branch, retaining completed answers for replay.
    pub const SESSION_FORK_END: &str = "session.fork_end";
    pub const SESSION_RELEASE: &str = "session.release";
    pub const SESSION_OUTPUT_REFS: &str = "session.output_refs";
    pub const SESSION_OUTPUT_REF_READ: &str = "session.output_ref_read";
    pub const SESSION_UPLOAD_BEGIN: &str = "session.upload_begin";
    pub const SESSION_UPLOAD_APPEND: &str = "session.upload_append";
    pub const SESSION_UPLOAD_STATUS: &str = "session.upload_status";
    pub const SESSION_UPLOAD_COMMIT: &str = "session.upload_commit";
    pub const SESSION_MEDIA_READ: &str = "session.media_read";
    pub const SESSION_KEPT_PARTS: &str = "session.kept_parts";
    pub const SESSION_KEPT_PART_FILE: &str = "session.kept_part_file";
    pub const SESSION_KEPT_PART_READ: &str = "session.kept_part_read";
    pub const SESSION_KEPT_PART_DROP: &str = "session.kept_part_drop";
    /// Discovery before use: the role's majors, ops and capabilities.
    /// Required.
    pub const ROLE_DESCRIBE: &str = "role.describe";
    /// Ask `role.describe` for the current list of placeable providers and models.
    pub fn role_describe_serves_params() -> serde_json::Value {
        serde_json::json!({ "serves": true })
    }
    /// The session's current baseline, answered only to the session's owner.
    /// Required.
    pub const SESSION_BASELINE: &str = "session.baseline";
    /// Invoke a command made available at admission; only the owner may invoke it.
    pub const SESSION_USER_COMMAND: &str = "session.user_command";
    /// Read person-only command state; admitted only from the session's owner.
    pub const SESSION_USER_COMMAND_STATUS: &str = "session.user_command_status";
    /// A page of the transcript. In `transcript_reads`, and in every group
    /// that adds fields to a page.
    pub const SESSION_READ: &str = "session.read";
    /// Applied plan system text and tools, admitted like `session.read`.
    pub const SESSION_PLAN_VIEW: &str = "session.plan_view";
    /// The transcript's head metadata, without message bodies. In
    /// `transcript_reads`.
    pub const SESSION_HEAD: &str = "session.head";
    /// The session's whole active-path history, including entries below native
    /// markers, paged by opaque cursors. On demand only. In `host_history`.
    pub const SESSION_HISTORY: &str = "session.history";
    /// A page of transcript facts without message contents, in `session_outline`.
    pub const SESSION_OUTLINE: &str = "session.outline";
    /// A run's terminal state and final message. In `run_ops`.
    pub const RUN_RESULT: &str = "run.result";
    /// A run's current state without reading its transcript. In `run_status`.
    pub const RUN_STATUS: &str = "run.status";
    /// Stop an active or paused run. In `run_cancel`.
    pub const RUN_CANCEL: &str = "run.cancel";
    /// End the turn and stop the session's provider and runner work. In `stop_all`.
    pub const SESSION_STOP_ALL: &str = "session.stop_all";
    /// Withdraw a submission that has not started. In `retract`.
    pub const SESSION_RETRACT: &str = "session.retract";
    /// The session's event stream, attachable at a page's `head`. In
    /// `streaming`.
    pub const SESSION_SUBSCRIBE: &str = "session.subscribe";
    /// A prompt from the session's owner, with a delivery mode. In `steer`,
    /// `queue` and `interrupt`.
    pub const SESSION_SEND: &str = "session.send";
    /// A mid-session change: fetch a new plan's items and hold them as the
    /// pending change, with its policy and generation. In `session_change`.
    pub const SESSION_REFRESH: &str = "session.refresh";
    /// Costs of taking a selection at the next request or the next run.
    pub const SESSION_MODEL_CHANGE_COSTS: &str = "session.model_change_costs";
    /// A new policy for the pending change. In `session_change`.
    pub const SESSION_REFRESH_POLICY: &str = "session.refresh_policy";
    /// Drop the frozen prefix and apply the rest of any pending change at the
    /// next run, whatever its policy. Admission lists already govern at
    /// acceptance. In `session_change`.
    pub const SESSION_FLUSH_PREFIX: &str = "session.flush_prefix";
    /// Make the caller the owner of a session the host started with a plan
    /// already applied, without a prompt: no run starts and nothing is
    /// written to the transcript. In `adopt`.
    pub const SESSION_ADOPT: &str = "session.adopt";
    /// Every tool call a run made, in order, without message bodies. In
    /// `run_tool_calls`.
    pub const RUN_TOOL_CALLS: &str = "run.tool_calls";
    /// A runner's own operation; this contract fixes only who may read it
    /// (`app_readers.run_reads`, CONTRACT §9.19). In no group.
    pub const RUN_ADMISSION: &str = "run.admission";
    /// What a re-send of a `send_id` would answer, from the runner's durable
    /// record of the send, without its body. In `send_status`.
    pub const SESSION_SEND_STATUS: &str = "session.send_status";
    /// Read evidence that a send contributed to an exact call's model input.
    /// In `call_input_receipt`.
    pub const SESSION_CALL_INPUT_RECEIPT: &str = "session.call_input_receipt";
    /// Atomically move the caller's queued send into the active run. In `send_promote`.
    pub const SESSION_PROMOTE: &str = "session.promote";
    /// Compatibility alias, served with `session.send_status` until the next breaking release.
    pub const SEND_STATUS: &str = "send.status";
    /// Stop new sends to the source session and report when it is idle. In
    /// `harness_move`.
    pub const HARNESS_MOVE_FREEZE: &str = "harness_move.freeze";
    /// Write the frozen session as a `harness-move/v1` package. In `harness_move`.
    pub const HARNESS_MOVE_EXPORT: &str = "harness_move.export";
    /// One page of a package's bytes. In `harness_move`.
    pub const HARNESS_MOVE_PACKAGE_PAGE: &str = "harness_move.package_page";
    /// One page of a media item a package references. In `harness_move`.
    pub const HARNESS_MOVE_MEDIA_PAGE: &str = "harness_move.media_page";
    /// Create a staged session from another runner's package. In `harness_move`.
    pub const HARNESS_MOVE_IMPORT: &str = "harness_move.import";
    /// Undo a move before the new session starts. In `harness_move`.
    pub const HARNESS_MOVE_ABORT: &str = "harness_move.abort";
    /// Drop an exported package. In `harness_move`.
    pub const HARNESS_MOVE_RELEASE_PACKAGE: &str = "harness_move.release_package";
    pub const SEALED_HISTORY_LEAVE: &str = "sealed_history.leave";
    pub const SEALED_HISTORY_RELEASE_PART: &str = "sealed_history.release_part";
}

/// Ops every `llm-runner/v1` module must list in `role.describe`. A consumer
/// refuses a module missing any of them, by name, before routing anything.
pub const REQUIRED_OPS: &[&str] = &[ops::ROLE_DESCRIBE, ops::SESSION_BASELINE];

/// The provider manifest capability required to admit preset-less system text.
/// Read from the daemon catalog, not from a provider's crate version.
pub const SYSTEM_TEXT_DEFAULT_PROVIDER_CAPABILITY: &str = "system-text-default/v1";

/// A consumer names this in the `consumer_capabilities` of its routes to a runner once it reads
/// the neutral words in a read entry's `role` (§5). A runner whose published versions sent its
/// harness's own words keeps sending those to every other consumer.
pub const SESSION_NEUTRAL_ROLES_CAPABILITY: &str = "session-neutral-roles/v1";

/// A runner names this in its manifest's `capabilities.provides` when no `session.read` asks the
/// program that runs the chat, so a read neither waits for a running turn nor slows one (§4.1).
pub const SESSION_READ_DIRECT_CAPABILITY: &str = "session-read-direct/v1";

/// Capability names: the module-level groups `role.describe` declares, and
/// the session-level capabilities a session's admission reply or baseline
/// declares.
pub mod capabilities {
    /// The runner supplies its current provider and model list on request.
    pub const SERVES: &str = "serves";
    /// Active runs and stored cursors survive a runner restart with their host.
    /// Requires `interrupt_reason` and `live_events` (CONTRACT §14.4).
    pub const RESTART_SURVIVAL: &str = "restart_survival";
    /// Person-steer hand-back of waiting tools, with durable late-result notices.
    pub const CALL_YIELD: &str = "call_yield";
    /// Hand-back of waiting tools for urgent messages from plan-marked senders.
    pub const NOTICE_YIELD: &str = "notice_yield";
    /// Release of a held call (a run waiting on a hold) on the person's steer
    /// or an urgent message, through `tool.yield` under the provider's
    /// `held-release/v1`. Requires [`CALL_YIELD`].
    pub const HELD_RELEASE: &str = "held_release";
    /// Session-wide work stop, admitted like interrupt-granted cancellation.
    pub const STOP_ALL: &str = "stop_all";
    /// Questions on an isolated, prepared base of the head's newest served
    /// request, including its finished no-tool-call answer when present.
    pub const FORK_ANSWER: &str = "fork_answer";
    /// Cache-preserving, lowering-only effort hints on `session.fork_ask`.
    /// Requires [`FORK_ANSWER`].
    pub const FORK_EFFORT: &str = "fork_effort";
    /// Read-only tools and per-provider framing placement on fork asks.
    pub const FORK_TOOLS: &str = "fork_tools";
    /// Optional per-argument provider routing on plan tool items.
    pub const TOOL_ROUTES: &str = "tool_routes";
    /// Provider service levels, route support and truthful served-tier usage.
    pub const SERVICE_TIER: &str = "service_tier";
    /// The runner serves explicit persistent reasoning on supported models and planes.
    pub const PERSISTENT_REASONING: &str = "persistent_reasoning";
    /// Durable owner-selected model and default tier for subsequent runs.
    /// Requires `plans`; refreshing the choice also requires `session_change`.
    pub const HEAD_SELECTION: &str = "head_selection";
    /// A session may use a newly accepted selection inside a running turn.
    pub const MID_RUN_MODEL: &str = "mid_run_model";
    use crate::ops;

    /// In-place pruning of declared reasoning kinds in archived sessions at rest.
    pub const ARCHIVE_PRUNES_REASONING: &str = "archive_prunes_reasoning";

    /// Immutable output references captured against the writing request.
    pub const OUTPUT_REFS: &str = "output_refs";

    /// Per-item hints that keep selected offered tool definitions loaded.
    pub const TOOL_UPFRONT: &str = "tool_upfront";

    /// Plan-carried system-text facts accepted and forwarded to opt-in providers.
    pub const PLAN_FACTS: &str = "plan_facts";

    /// Plan template datetime slots rendered as pinned UTC text on sends.
    pub const TEMPLATE_DATETIME: &str = "template_datetime";

    /// Session-scoped uploads, upload references on sends and media by digest.
    pub const ATTACHMENTS: &str = "attachments";
    /// Non-template sends may omit or empty `prompt` when `content` is
    /// non-empty, storing media parts alone. Requires [`ATTACHMENTS`].
    pub const MEDIA_ONLY_SEND: &str = "media_only_send";
    /// Inline reads with references for media only. Requires attachments and
    /// transcript reads; large non-media payloads remain inline.
    pub const MEDIA_REFS: &str = "media_refs";
    /// Opt-in structured tool-output media references on media-refs reads.
    /// Requires [`MEDIA_REFS`].
    pub const TOOL_MEDIA_REFS: &str = "tool_media_refs";
    /// Head metadata marks a growing initial intake of host history. No group dependencies.
    pub const HISTORY_INTAKE: &str = "history_intake";

    /// Tail, range and after-message reads, head metadata and `history_version`
    /// on every page.
    pub const TRANSCRIPT_READS: &str = "transcript_reads";
    /// `session.history`: the session's surviving history from its first
    /// message, including entries below native markers, paged by opaque
    /// cursors and served on demand (an app's reader, raw recovery). A
    /// runner that is its own host declares it; a runner on a host may, and
    /// then serves history from the host's own storage.
    pub const HOST_HISTORY: &str = "host_history";
    /// `session.history` with `form: "display"`: each entry as a canonical
    /// row (`display::DisplayRow`), cut only by the caller's `limits`.
    pub const HISTORY_DISPLAY: &str = "history_display";
    /// Transcript facts and display history by an explicit list of ordinals.
    pub const SESSION_OUTLINE: &str = "session_outline";
    /// Opt-in client ids, per-call times, assistant completion times and
    /// reasoning summaries beside `session.read` message bodies.
    pub const READ_DISPLAY_FACTS: &str = "read_display_facts";
    /// Records each call's finish time, outcome and output size before publishing
    /// its finish event. Requires [`READ_DISPLAY_FACTS`] or [`HISTORY_DISPLAY`].
    pub const CALL_OUTCOMES: &str = "call_outcomes";
    /// Guarantees caller-visible send ids on module-send read entries.
    /// Requires [`MESSAGE_SENDERS`] and [`READ_DISPLAY_FACTS`].
    pub const SEND_IDS: &str = "send_ids";
    /// Positive agent/notice marks on sends and their display facts.
    /// Requires [`READ_DISPLAY_FACTS`] and [`HISTORY_DISPLAY`].
    pub const MESSAGE_MARKS: &str = "message_marks";
    /// Combined notice/agent marks and optional display names on agent marks.
    /// Requires [`MESSAGE_MARKS`].
    pub const NOTICE_WITH_SPEAKS_FOR: &str = "notice_with_speaks_for";
    /// Owner-marked notices carrying a person's words, protected from automatic drops.
    /// Requires [`MESSAGE_MARKS`].
    pub const NOTICE_KEEP: &str = "notice_keep";
    /// Call-fixed model tag resolution on the session owner's route.
    /// Requires [`MESSAGE_SENDERS`], [`MESSAGE_MARKS`], [`CLIENT_MESSAGE_ID`]
    /// and [`READ_DISPLAY_FACTS`].
    pub const TAG_READ: &str = "tag_read";
    /// Resolve a tag below the citing request's window with `window: "history"`.
    /// Requires [`TAG_READ`].
    pub const TAG_READ_HISTORY: &str = "tag_read_history";
    /// Opt-in trusted relay headers and verified, header-free display facts.
    pub const SENDER_ATTRIBUTION: &str = "sender_attribution";
    /// Notice display facts and live delivery events, without transcript entries.
    /// Requires [`READ_DISPLAY_FACTS`], [`HISTORY_DISPLAY`] and [`LIVE_EVENTS`].
    pub const NOTICES: &str = "notices";
    #[deprecated(since = "0.8.11", note = "renamed to NOTICES")]
    pub const RESULT_RIDES: &str = NOTICES;
    /// The pinned live events on `session.subscribe` (`live::LiveEvent`):
    /// durable message, tool and run lifecycle events, display deltas with
    /// `part` and `mid` (or a provisional `live_id` under the separate
    /// [`LIVE_IDS`] opt-in), `seq` on every frame, and the attach replay of
    /// the step in flight.
    pub const LIVE_EVENTS: &str = "live_events";
    /// Opt-in provisional display ids for hosts that name a message only
    /// when storing it. Requires [`LIVE_EVENTS`]; see [`crate::live::LiveSubscribeRequest`].
    pub const LIVE_IDS: &str = "live_ids";
    /// Opt-in block announcements and `order` on live frames, with stored `part_orders`.
    pub const BLOCK_ORDER: &str = "block_order";
    /// A subscription to the control lane alone, without the live words
    /// ([`crate::live::SubscribeLanes`]). Requires [`LIVE_EVENTS`].
    pub const SUBSCRIBE_LANES: &str = "subscribe_lanes";
    /// Module-principal sends have their attested sender and any supplied
    /// client message id on the display row before `message_started`.
    /// Requires both [`HISTORY_DISPLAY`] and [`LIVE_EVENTS`].
    pub const MESSAGE_SENDERS: &str = "message_senders";
    /// `client_message_id` on `session.send`, kept beside the user message
    /// and shown on its display row. A caller never sends the member to a
    /// runner without the group, whose strict decoding may refuse it.
    pub const CLIENT_MESSAGE_ID: &str = "client_message_id";
    /// `on_spend_limit` on `session.send`: a send can ask its run to end at a
    /// person's spending limit instead of pausing on a card (`send::OnSpendLimit`,
    /// CONTRACT §9.33). Adds no op of its own beyond `session.send` and no
    /// discovery metadata.
    pub const ON_SPEND_LIMIT: &str = "on_spend_limit";
    /// Retry a step on another key after the current key reaches its own limit.
    /// Takes effect only with routing's `account_for_other_key` group (§9.41).
    pub const OTHER_KEY_AT_LIMIT: &str = "other_key_at_limit";
    /// Work under a caller's decision uses only an account granted for that run.
    pub const DECISION_ACCOUNTS_ONLY: &str = "decision_accounts_only";
    /// A question about spending that an ended run leaves open is withdrawn after
    /// the run's end, also over a restart (CONTRACT §6.2). No op of its own.
    pub const CARD_WITHDRAWAL: &str = "card_withdrawal";
    /// Keep the last answer of an unchanged optional item when its provider
    /// gives no answer on refresh (CONTRACT §10.2). Requires [`SESSION_CHANGE`].
    pub const KEPT_ITEMS: &str = "kept_items";
    /// One reminder in the same run when a person's message got no answer through
    /// the plan's tool (CONTRACT §9.42). Requires [`CALL_YIELD`].
    pub const ANSWER_CHECK: &str = "answer_check";
    /// Structured causes beside the runner's existing codes and states.
    pub const CAUSES: &str = "causes";
    /// Opaque session storage/backup/cost labels with listed backup classes.
    pub const SESSION_CLASS: &str = "session_class";
    /// Read the system text and tools exactly as the session's plan built them.
    pub const PLAN_VIEW: &str = "plan_view";
    /// Display-only end-of-turn word on the plan and its applied view.
    pub const TURN_END_WORD: &str = "turn_end_word";
    /// A display-only reply method on the plan and the assistant messages it writes.
    /// Requires [`PLANS`] and [`PLAN_VIEW`].
    pub const REPLY_METHOD: &str = "reply_method";
    /// The end-of-turn word of the plan that a reply was written under, stored
    /// with the reply, and what the plan in force says about replies on
    /// `session.head`. Requires [`TURN_END_WORD`] and [`REPLY_METHOD`].
    pub const TURN_END_STAMP: &str = "turn_end_stamp";
    /// `send_id` on the live `run_started` event: the send that started the
    /// run, left out only for a turn the host started with no send. On a
    /// runner declaring it, an absent `send_id` means no send started the
    /// run; on any other runner it may only mean an older runner. Requires
    /// [`LIVE_EVENTS`], whose event it extends.
    pub const RUN_CAUSE: &str = "run_cause";

    /// Content-free, non-stored `step.finished.v1` hints after durable recording.
    pub const STEP_EVENTS: &str = "step_events";
    /// Sign-in methods whose accounts the runner admits, renews and releases
    /// through routing, listed in `role.describe.routed_accounts`.
    pub const ROUTED_ACCOUNTS: &str = "routed_accounts";
    /// Named in `consumer_capabilities` on routes to routing by runners that end
    /// a resumed run when its earlier spending check no longer covers it.
    pub const ACCOUNT_FINAL_ON_RESUME: &str = "account-final-on-resume/v1";
    /// The runner holds each run's routing admission and sends blocking account
    /// observations itself. Independent of `routed_accounts` declaration.
    pub const ADMISSION_REPORTS: &str = "admission_reports";
    /// Accept routing's provider and model names for run account admission.
    /// Requires `routed_accounts`.
    pub const ACCOUNT_ROUTE: &str = "account_route";
    /// `call_key` and `schema_pin` on display tool calls (`display::ToolCallPart`)
    /// and on the live `tool_started` and `tool_finished` events: the call's
    /// key once prepared or dispatched, and the pin of the tool definition it
    /// was dispatched against, frozen at dispatch. Adds no op of its own; it
    /// requires [`HISTORY_DISPLAY`] or [`LIVE_EVENTS`], whose entries it
    /// extends.
    pub const CALL_IDENTITY: &str = "call_identity";
    /// The rich UI stamp (`rich_ui::RichUiStamp`): the runner copies it,
    /// verbatim, from the system-text answers a run's frozen plan fetched,
    /// and serves it on every assistant display row the run writes, on the
    /// run's `run_started`, as `session.head`'s `last_run_rich_ui` while
    /// `last_run_state` names the run, and on the run's assistant
    /// `session.read` entries when the read asks with `include_rich_ui`. A
    /// plan whose fetched answers declare two different stamps is refused at
    /// admission `plan_stale`. Absent means unstamped on a runner declaring
    /// it, and says nothing on any other runner.
    pub const RICH_UI_STAMP: &str = "rich_ui_stamp";
    /// `run.result` and per-message run attribution.
    pub const RUN_OPS: &str = "run_ops";
    /// Poll a run's current state, independent of transcript reads.
    pub const RUN_STATUS: &str = "run_status";
    /// Reader-facing waits shared across served run surfaces (§6.1.1).
    pub const RUN_AWAITS: &str = "run_awaits";
    /// Held tool calls on run status and status events; requires `run_status`.
    pub const HELD_CALLS: &str = "held_calls";
    /// Cancel an active or paused run.
    pub const RUN_CANCEL: &str = "run_cancel";
    /// Plan-named senders with a current interrupt grant may cancel `now`.
    /// Requires [`RUN_CANCEL`] and [`DELIVERY_ORDER`].
    pub const RUN_CANCEL_BY_INTERRUPT: &str = "run_cancel_by_interrupt";
    /// Withdraw a queued submission or a pending steer on a confirm runner.
    pub const RETRACT: &str = "retract";
    /// A daemon-attested sender may withdraw its own pending submission,
    /// identified by the sender principal the runner recorded on it; requires [`RETRACT`].
    pub const RETRACT_OWN_SEND: &str = "retract_own_send";
    /// Per tool call: the module it was dispatched to, its `call_key`, and
    /// whether it is still indeterminate.
    pub const DISPATCH_ATTRIBUTION: &str = "dispatch_attribution";
    /// `session.subscribe` with the snapshot handoff from a page's `head`.
    pub const STREAMING: &str = "streaming";
    /// `session.send` with `delivery: "steer"` from the session's owner.
    pub const STEER: &str = "steer";
    /// Promote the caller's queued send; declared only where [`STEER`] is declared.
    pub const SEND_PROMOTE: &str = "send_promote";
    /// `session.send` with `delivery: "queue"` from the session's owner.
    pub const QUEUE: &str = "queue";
    /// `session.send` with `delivery: "interrupt"` from the session's owner:
    /// cancel the running turn and start the message. A separate group from
    /// `steer` and `queue`, so a runner that cannot abort a model stream can
    /// still declare those two.
    pub const INTERRUPT: &str = "interrupt";
    /// Accept a fetch plan on a session's first `session.send`, freeze the
    /// fetched manifest, and report its composition digest and items through
    /// `session.baseline`. Identical later plans do not fetch again; different
    /// plans are refused to preserve the session's frozen manifest.
    pub const PLANS: &str = "plans";
    /// Accept session cache lifetime, warming and routing-key requests; no discovery metadata.
    pub const CACHE_POLICY: &str = "cache_policy";
    /// Accept `keep_warm: tool_waits`: warm only during a run's tool waits.
    /// Requires [`CACHE_POLICY`]; no discovery metadata.
    pub const CACHE_TOOL_WAITS: &str = "cache_tool_waits";
    /// Admit preset-less system text only for a provider declaring
    /// `system-text-default/v1`, and forward the item unchanged.
    pub const SYSTEM_TEXT_DEFAULT: &str = "system_text_default";
    /// Mid-session changes from the session's owner: `session.refresh`,
    /// `session.refresh_policy` and `session.flush_prefix`. A runner without
    /// it gets no mid-session changes; its owner applies them at the next
    /// session instead.
    pub const SESSION_CHANGE: &str = "session_change";
    /// Versioned tool admission, refresh refetches and compatible tool changes.
    /// Requires [`SESSION_CHANGE`] and [`LIVE_EVENTS`].
    pub const TOOL_VERSIONS: &str = "tool_versions";
    /// Relaunch a session's private host to apply tools outside its fixed set.
    /// Requires [`SESSION_CHANGE`] and the `session.subscribe` operation.
    pub const REFRESH_RELAUNCH: &str = "refresh_relaunch";
    /// Runner-owned plan-change notes until a full apply at a reconcile point.
    /// Requires [`SESSION_CHANGE`].
    pub const PLAN_NOTES: &str = "plan_notes";
    /// Caller-chosen whole-session transcript retention, with limits in
    /// `role.describe.retention`.
    pub const RETENTION: &str = "retention";
    /// Per-session storage policy and owner release, separate from legacy retention.
    pub const SESSION_RETENTION: &str = "session_retention";
    /// The owner can prevent the session from starting or resuming turns (§9.34).
    pub const SESSION_HOLD: &str = "session_hold";
    /// `wait_for_account: true` on `session.send` and `waiting_send` on
    /// `session.head`: the runner keeps a message that no account can take
    /// yet and sends it once an account can (CONTRACT §9.35). Serves
    /// `session.send` and `session.head` and adds no other op.
    pub const WAIT_FOR_ACCOUNT: &str = "wait_for_account";
    /// Send a proved undelivered message again on the session's chosen model.
    pub const SELECTED_TURN: &str = "selected_turn";
    /// Spending checks that cannot be answered are reported as runner-owned waits (§9.36).
    pub const SPEND_CHECK_WAIT: &str = "spend_check_wait";
    /// Wait for earlier spending to be added up before making a paid request.
    pub const SPENDING_UNSETTLED: &str = "spending_unsettled";
    /// Durable, lower-only session input-token budgets on `session.send`.
    pub const INPUT_TOKEN_CAP: &str = "input_token_cap";
    /// Positive model-response limit in `stop_when.max_steps`.
    pub const MAX_STEPS: &str = "max_steps";
    /// Positive per-response output cap in `generation.max_output_tokens`.
    pub const MAX_OUTPUT_TOKENS: &str = "max_output_tokens";
    /// Per-response sampling temperature in `generation.temperature`.
    pub const TEMPERATURE: &str = "temperature";
    /// `tools: []` suppresses all tools, including plan tools and built-ins.
    pub const NO_TOOLS: &str = "no_tools";
    /// Stable trailing tags parsed from a completed run's stored final text.
    pub const TURN_DIRECTIVES: &str = "turn_directives";
    /// An interrupted run records why it was sealed (`reason`), durably. A run
    /// sealed before the runner adopted this group has none, and none is guessed.
    pub const INTERRUPT_REASON: &str = "interrupt_reason";
    /// Schema-shaped run output on `session.send` (`structured_output`),
    /// reported on `run.result` and `run.status`.
    pub const STRUCTURED_OUTPUT: &str = "structured_output";
    /// A runner whose host dispatches calls as they stream may retain
    /// dispatched results for calls emitted before `submit_result`. Calls
    /// emitted after it are still never dispatched. Requires [`STRUCTURED_OUTPUT`].
    pub const SUBMIT_STREAMED_SIBLINGS: &str = "submit_streamed_siblings";
    /// The first admitted send fixes `structured_output`, present or absent,
    /// for the whole session. Later sends must also omit an omitted first
    /// member, or match a present first member's whole-member JCS bytes.
    /// Requires [`STRUCTURED_OUTPUT`].
    pub const STRUCTURED_OUTPUT_PER_SESSION: &str = "structured_output_per_session";
    /// `session.adopt`: the owner takes over a session the host started
    /// with a plan already applied, before or during the person's own turns,
    /// without sending a prompt.
    pub const ADOPT: &str = "adopt";
    /// `session.adopt` can open an unknown session for its plain scope's
    /// owner, applying the plan without a prompt or a run. Requires `adopt`
    /// and `plans`.
    pub const ADOPT_OPEN: &str = "adopt_open";
    /// `session.adopt` can give an imported chat its first plan, with the checks
    /// of the owner's first send and without a message or a run. Requires
    /// `adopt` and `plans`.
    pub const ADOPT_IMPORT: &str = "adopt_import";
    /// `run.tool_calls`: a run's tool calls as a paged list, read without
    /// decoding message bodies.
    pub const RUN_TOOL_CALLS: &str = "run_tool_calls";
    /// Per-run token usage (`usage`) on `run.result`, and on `run.status`
    /// where the runner serves it. Adds no op of its own.
    pub const RUN_USAGE: &str = "run_usage";
    /// Normalized finish of the last model step on run results and ended status.
    pub const FINISH_REASON: &str = "finish_reason";
    /// Current model-step phase and deadlines in `run.status` (§6.7).
    pub const STEP_LIVENESS: &str = "step_liveness";
    /// Durable, incrementally maintained session spend on `session.head`.
    pub const SESSION_USAGE: &str = "session_usage";
    /// The caller's effective grant on `session.head`; absence means no grant.
    pub const HEAD_SENDER: &str = "head_sender";
    /// The refusal recovery round in force on `session.head`; absence means no round.
    pub const HEAD_FALLBACK: &str = "head_fallback";
    /// `backup` on `session.head` when this computer doesn't back the chat up;
    /// absence means there is nothing to say (§9.43).
    pub const HEAD_BACKUP: &str = "head_backup";
    /// Earlier parts of a chat that can't be joined with it: list, save as a
    /// document, delete (§9.44).
    pub const KEPT_PARTS: &str = "kept_parts";
    /// `session.send` with `delivery_order`: an ordered list of delivery
    /// modes, plan-named senders and plan templates for system-authority
    /// text.
    pub const DELIVERY_ORDER: &str = "delivery_order";
    /// One-hop retry and status lookup through a plan sender's predecessor.
    pub const SENDER_SUCCESSION: &str = "sender_succession";
    /// Optional plan-named read admission. Adds no read operation of its own.
    pub const APP_READERS: &str = "app_readers";
    /// Every step-transform hook call names the plan it is made under
    /// (`plan_id`), so a provider can ask for whom it is working (CONTRACT
    /// §11.2). Adds no op: it describes calls the runner makes. A provider
    /// that needs the id lists this name in its `runner_groups`.
    pub const HOOK_PLAN_ID: &str = "hook_plan_id";
    /// A `post_tool` hook that asks for it gets a result's structured data, too,
    /// and may replace it (CONTRACT §11.3.1). Adds no op. A provider that needs
    /// the data lists this name in its `runner_groups`.
    pub const HOOK_STRUCTURED: &str = "hook_structured";
    /// The runner takes the user's grants to `replace` on the `pre_user` hook:
    /// the granted providers are asked first, nothing of the text from before
    /// them is kept, and the message carries `changed_by` (CONTRACT §11.2).
    /// Without it a plan with such a grant is refused. Requires [`PLANS`] and
    /// `pre_user` among the runner's `step_hooks`.
    pub const PRE_USER_REPLACE: &str = "pre_user_replace";
    /// A refreshed plan's step-transform items and user grants decide the
    /// hooks from its acceptance on, while the rest of the plan may still wait
    /// (CONTRACT §10.2, [`crate::session_change::hook_plan`]). Requires
    /// [`SESSION_CHANGE`].
    pub const HOOKS_AT_ACCEPTANCE: &str = "hooks_at_acceptance";
    /// A session works in the folder that its scope's live epoch names. The runner
    /// looks before every start, that of a queued send included, and refuses with
    /// [`crate::errors::WorkdirMissingDetail`] when it isn't there (CONTRACT §9.37).
    pub const FOLLOWS_FOLDER: &str = "follows_folder";
    /// A session billed to its parent keeps its original billing owner (§9.40).
    pub const BILLING_OWNER: &str = "billing_owner";
    /// A run whose session's scope has ended waits 60 seconds for a later
    /// epoch, then ends with [`crate::errors::provider_codes::SCOPE_ENDED`]
    /// (§9).
    pub const SCOPE_END_WAIT: &str = "scope_end_wait";
    /// The unfinished reply of a stopped step is neither kept nor sent to the
    /// model, and the model isn't told of the stop (CONTRACT §6.2). A reader
    /// tells a person that the model doesn't have such a part only when the
    /// runner declares this. Adds no op.
    pub const STOPPED_REPLY: &str = "stopped_reply";
    /// The whole text of a cut tool result is saved in a file for up to seven
    /// days, and the note names it (CONTRACT §11.3.1). Adds no op. The files'
    /// names and the writer are in [`crate::saved_output`].
    pub const SAVED_OUTPUT: &str = "saved_output";
    /// `send.status`: what a re-send of a `send_id` would answer, read
    /// without re-sending the send's body.
    pub const SEND_STATUS: &str = "send_status";
    /// Owner-only lookup of exact call input evidence (CONTRACT §9.30).
    pub const CALL_INPUT_RECEIPT: &str = "call_input_receipt";
    /// Owner relay for user commands, whose output never enters model history.
    /// A host menu is optional; its replies must stay outside model history.
    pub const USER_COMMANDS: &str = "user_commands";
    /// Hook phases run in their fixed order for every session. Module-level
    /// on a runner where that holds for every session; otherwise it is a
    /// session-level capability.
    pub const ORDERED_HOOK_PHASES: &str = "ordered_hook_phases";
    /// Moving a head's whole history to another harness (CONTRACT §9.29),
    /// declared with the `harness_move` describe member
    /// (`harness_move::HarnessMove`). Its seven ops are required only when
    /// that member's `exports` or `imports` is non-empty; a runner that lists
    /// only `within` pairs serves none of them. No group dependencies.
    pub const HARNESS_MOVE: &str = "harness_move";

    /// Moves and reads that leave closed history in its original stores.
    pub const SEALED_HISTORY: &str = "sealed_history";
    /// Read sealed messages from their sealed store first.
    pub const SEALED_FIRST: &str = "sealed_first";

    /// Every capability group, with the ops a runner that declares the group
    /// must serve. A group adds no op of its own when it only adds fields to
    /// another group's reply, so it names the op it extends.
    pub const GROUPS: &[(&str, &[&str])] = &[
        (
            RESTART_SURVIVAL,
            &[
                ops::SESSION_HEAD,
                ops::SESSION_READ,
                ops::SESSION_SUBSCRIBE,
                ops::RUN_RESULT,
                ops::RUN_STATUS,
            ],
        ),
        (FORK_EFFORT, &[ops::SESSION_FORK_ASK]),
        (FORK_TOOLS, &[ops::SESSION_FORK_ASK]),
        (TOOL_ROUTES, &[ops::SESSION_SEND]),
        (CALL_YIELD, &[ops::SESSION_SEND]),
        (NOTICE_YIELD, &[ops::SESSION_SEND]),
        (HELD_RELEASE, &[ops::SESSION_SEND]),
        (STOP_ALL, &[ops::SESSION_STOP_ALL]),
        (SEND_PROMOTE, &[ops::SESSION_PROMOTE]),
        (
            FORK_ANSWER,
            &[
                ops::SESSION_FORK_PREPARE,
                ops::SESSION_FORK_ASK,
                ops::SESSION_FORK_END,
            ],
        ),
        (TOOL_UPFRONT, &[ops::SESSION_SEND]),
        (PLAN_FACTS, &[ops::SESSION_SEND, ops::SESSION_REFRESH]),
        (SERVICE_TIER, &[ops::SESSION_SEND]),
        (PERSISTENT_REASONING, &[ops::SESSION_SEND]),
        (HEAD_SELECTION, &[ops::SESSION_SEND, ops::SESSION_HEAD]),
        (MID_RUN_MODEL, &[ops::SESSION_MODEL_CHANGE_COSTS]),
        (
            SESSION_RETENTION,
            &[ops::SESSION_SEND, ops::SESSION_HEAD, ops::SESSION_RELEASE],
        ),
        (SYSTEM_TEXT_DEFAULT, &[ops::SESSION_SEND]),
        (
            OUTPUT_REFS,
            &[ops::SESSION_OUTPUT_REFS, ops::SESSION_OUTPUT_REF_READ],
        ),
        (
            ATTACHMENTS,
            &[
                ops::SESSION_UPLOAD_BEGIN,
                ops::SESSION_UPLOAD_APPEND,
                ops::SESSION_UPLOAD_STATUS,
                ops::SESSION_UPLOAD_COMMIT,
                ops::SESSION_MEDIA_READ,
                ops::SESSION_SEND,
                ops::SESSION_READ,
            ],
        ),
        (MEDIA_ONLY_SEND, &[ops::SESSION_SEND]),
        (MEDIA_REFS, &[ops::SESSION_READ]),
        (TOOL_MEDIA_REFS, &[ops::SESSION_READ]),
        (HISTORY_INTAKE, &[ops::SESSION_HEAD]),
        (
            USER_COMMANDS,
            &[ops::SESSION_USER_COMMAND, ops::SESSION_USER_COMMAND_STATUS],
        ),
        (TRANSCRIPT_READS, &[ops::SESSION_READ, ops::SESSION_HEAD]),
        (HOST_HISTORY, &[ops::SESSION_HISTORY]),
        (HISTORY_DISPLAY, &[ops::SESSION_HISTORY]),
        (
            SESSION_OUTLINE,
            &[ops::SESSION_OUTLINE, ops::SESSION_HISTORY],
        ),
        (
            SEALED_FIRST,
            &[ops::SESSION_READ, ops::SESSION_HISTORY, ops::SESSION_HEAD],
        ),
        (READ_DISPLAY_FACTS, &[ops::SESSION_READ]),
        (CALL_OUTCOMES, &[]),
        (SEND_IDS, &[ops::SESSION_READ, ops::SESSION_HISTORY]),
        (
            MESSAGE_MARKS,
            &[ops::SESSION_SEND, ops::SESSION_READ, ops::SESSION_HISTORY],
        ),
        (
            NOTICE_KEEP,
            &[ops::SESSION_SEND, ops::SESSION_READ, ops::SESSION_HISTORY],
        ),
        (
            NOTICE_WITH_SPEAKS_FOR,
            &[ops::SESSION_SEND, ops::SESSION_READ, ops::SESSION_HISTORY],
        ),
        (TAG_READ, &[ops::SESSION_READ]),
        (TAG_READ_HISTORY, &[ops::SESSION_READ]),
        (
            NOTICES,
            &[
                ops::SESSION_READ,
                ops::SESSION_HISTORY,
                ops::SESSION_SUBSCRIBE,
            ],
        ),
        (
            SENDER_ATTRIBUTION,
            &[ops::SESSION_SEND, ops::SESSION_READ, ops::SESSION_HISTORY],
        ),
        (LIVE_EVENTS, &[ops::SESSION_SUBSCRIBE]),
        (LIVE_IDS, &[ops::SESSION_SUBSCRIBE]),
        (BLOCK_ORDER, &[ops::SESSION_SUBSCRIBE, ops::SESSION_READ]),
        (SUBSCRIBE_LANES, &[ops::SESSION_SUBSCRIBE]),
        (
            MESSAGE_SENDERS,
            &[ops::SESSION_HISTORY, ops::SESSION_SUBSCRIBE],
        ),
        (CLIENT_MESSAGE_ID, &[ops::SESSION_SEND]),
        (ON_SPEND_LIMIT, &[ops::SESSION_SEND]),
        (OTHER_KEY_AT_LIMIT, &[]),
        (CARD_WITHDRAWAL, &[]),
        (KEPT_ITEMS, &[]),
        (ANSWER_CHECK, &[ops::SESSION_SEND]),
        (DECISION_ACCOUNTS_ONLY, &[]),
        (CAUSES, &[ops::SESSION_SEND, ops::SESSION_HEAD]),
        (SESSION_CLASS, &[ops::SESSION_SEND]),
        (SESSION_HOLD, &[ops::SESSION_HOLD]),
        (WAIT_FOR_ACCOUNT, &[ops::SESSION_SEND, ops::SESSION_HEAD]),
        (SELECTED_TURN, &[]),
        (
            SPEND_CHECK_WAIT,
            &[
                ops::RUN_STATUS,
                ops::SESSION_HEAD,
                ops::SESSION_SEND,
                ops::SESSION_SEND_STATUS,
                ops::SEND_STATUS,
            ],
        ),
        (
            SPENDING_UNSETTLED,
            &[
                ops::RUN_STATUS,
                ops::SESSION_HEAD,
                ops::SESSION_SEND,
                ops::SESSION_SEND_STATUS,
                ops::SEND_STATUS,
            ],
        ),
        (PLAN_VIEW, &[ops::SESSION_PLAN_VIEW]),
        (TURN_END_WORD, &[ops::SESSION_SEND, ops::SESSION_PLAN_VIEW]),
        (RUN_CAUSE, &[ops::SESSION_SUBSCRIBE]),
        (STEP_EVENTS, &[]),
        (ROUTED_ACCOUNTS, &[]),
        (ACCOUNT_ROUTE, &[ops::SESSION_SEND]),
        (ADMISSION_REPORTS, &[]),
        (ARCHIVE_PRUNES_REASONING, &[ops::SESSION_READ]),
        // Extends whichever display surface the runner serves; `check_describe`
        // requires at least one of them by name.
        (CALL_IDENTITY, &[]),
        // Extends `session.read` (the opt-in entry member) and `session.head`
        // (the last run's stamp); the display and live surfaces carry it
        // where the runner serves them.
        (RICH_UI_STAMP, &[ops::SESSION_READ, ops::SESSION_HEAD]),
        (
            REPLY_METHOD,
            &[
                ops::SESSION_SEND,
                ops::SESSION_READ,
                ops::SESSION_HEAD,
                ops::SESSION_PLAN_VIEW,
            ],
        ),
        (TURN_END_STAMP, &[ops::SESSION_READ, ops::SESSION_HEAD]),
        (RUN_OPS, &[ops::RUN_RESULT, ops::SESSION_READ]),
        (RUN_STATUS, &[ops::RUN_STATUS]),
        (RUN_AWAITS, &[]),
        (HELD_CALLS, &[ops::RUN_STATUS]),
        (RUN_CANCEL, &[ops::RUN_CANCEL]),
        (RUN_CANCEL_BY_INTERRUPT, &[ops::RUN_CANCEL]),
        (REFRESH_RELAUNCH, &[ops::SESSION_SUBSCRIBE]),
        (PLAN_NOTES, &[ops::SESSION_REFRESH]),
        (RETRACT, &[ops::SESSION_RETRACT]),
        (RETRACT_OWN_SEND, &[ops::SESSION_RETRACT]),
        (DISPATCH_ATTRIBUTION, &[ops::SESSION_READ]),
        (STREAMING, &[ops::SESSION_READ, ops::SESSION_SUBSCRIBE]),
        (STEER, &[ops::SESSION_SEND]),
        (QUEUE, &[ops::SESSION_SEND]),
        (INTERRUPT, &[ops::SESSION_SEND]),
        (PLANS, &[ops::SESSION_SEND]),
        (CACHE_POLICY, &[ops::SESSION_SEND]),
        (CACHE_TOOL_WAITS, &[ops::SESSION_SEND]),
        (RETENTION, &[ops::SESSION_SEND]),
        (INPUT_TOKEN_CAP, &[ops::SESSION_SEND]),
        (MAX_STEPS, &[ops::SESSION_SEND]),
        (MAX_OUTPUT_TOKENS, &[ops::SESSION_SEND]),
        (TEMPERATURE, &[ops::SESSION_SEND]),
        (NO_TOOLS, &[ops::SESSION_SEND]),
        (TURN_DIRECTIVES, &[ops::SESSION_SEND, ops::RUN_RESULT]),
        (INTERRUPT_REASON, &[ops::RUN_RESULT]),
        (STRUCTURED_OUTPUT, &[ops::SESSION_SEND]),
        (SUBMIT_STREAMED_SIBLINGS, &[ops::SESSION_SEND]),
        (STRUCTURED_OUTPUT_PER_SESSION, &[ops::SESSION_SEND]),
        (ADOPT, &[ops::SESSION_ADOPT]),
        (ADOPT_OPEN, &[ops::SESSION_ADOPT]),
        (ADOPT_IMPORT, &[ops::SESSION_ADOPT]),
        (RUN_TOOL_CALLS, &[ops::RUN_TOOL_CALLS]),
        (RUN_USAGE, &[ops::RUN_RESULT]),
        (FINISH_REASON, &[ops::RUN_RESULT]),
        (STEP_LIVENESS, &[ops::RUN_STATUS]),
        (SESSION_USAGE, &[ops::SESSION_HEAD]),
        (HEAD_SENDER, &[ops::SESSION_HEAD]),
        (HEAD_FALLBACK, &[ops::SESSION_HEAD]),
        (HEAD_BACKUP, &[ops::SESSION_HEAD]),
        (
            KEPT_PARTS,
            &[
                ops::SESSION_HEAD,
                ops::SESSION_KEPT_PARTS,
                ops::SESSION_KEPT_PART_FILE,
                ops::SESSION_KEPT_PART_READ,
                ops::SESSION_KEPT_PART_DROP,
            ],
        ),
        (DELIVERY_ORDER, &[ops::SESSION_SEND]),
        (TEMPLATE_DATETIME, &[ops::SESSION_SEND]),
        (SENDER_SUCCESSION, &[ops::SESSION_SEND]),
        (APP_READERS, &[]),
        (HOOK_PLAN_ID, &[]),
        (HOOK_STRUCTURED, &[]),
        (PRE_USER_REPLACE, &[ops::SESSION_READ]),
        (HOOKS_AT_ACCEPTANCE, &[ops::SESSION_REFRESH]),
        (FOLLOWS_FOLDER, &[]),
        (BILLING_OWNER, &[]),
        (SCOPE_END_WAIT, &[]),
        (STOPPED_REPLY, &[]),
        (SAVED_OUTPUT, &[]),
        (SEND_STATUS, &[ops::SESSION_SEND_STATUS, ops::SEND_STATUS]),
        (CALL_INPUT_RECEIPT, &[ops::SESSION_CALL_INPUT_RECEIPT]),
        (
            TOOL_VERSIONS,
            &[ops::SESSION_REFRESH, ops::SESSION_SUBSCRIBE],
        ),
        (
            SESSION_CHANGE,
            &[
                ops::SESSION_REFRESH,
                ops::SESSION_REFRESH_POLICY,
                ops::SESSION_FLUSH_PREFIX,
            ],
        ),
        // Required only when the describe member's `exports` or `imports` is
        // non-empty: `check_describe` skips them for a `within`-only runner.
        (
            HARNESS_MOVE,
            &[
                ops::HARNESS_MOVE_FREEZE,
                ops::HARNESS_MOVE_EXPORT,
                ops::HARNESS_MOVE_PACKAGE_PAGE,
                ops::HARNESS_MOVE_MEDIA_PAGE,
                ops::HARNESS_MOVE_IMPORT,
                ops::HARNESS_MOVE_ABORT,
                ops::HARNESS_MOVE_RELEASE_PACKAGE,
            ],
        ),
        (
            SEALED_HISTORY,
            &[ops::SEALED_HISTORY_LEAVE, ops::SEALED_HISTORY_RELEASE_PART],
        ),
    ];

    /// The ops a declared group requires, or `None` for a name that is not a
    /// group (a module-level capability such as `ordered_hook_phases`, or an
    /// unknown one).
    pub fn group_ops(name: &str) -> Option<&'static [&'static str]> {
        GROUPS
            .iter()
            .find(|(group, _)| *group == name)
            .map(|(_, ops)| *ops)
    }

    /// Session-level capabilities, keyed by name in an admission reply's or a
    /// baseline's `session_capabilities`. A capability is declared by the
    /// value `true`; any other value is not a declaration.
    pub mod session {
        /// The session can apply a mid-session tool or instruction change
        /// without rebuilding its prefix. Depends on the provider family and
        /// model, and is re-evaluated on a model switch.
        pub const MID_SESSION_APPENDS: &str = "mid_session_appends";
        /// Hook phases run in their fixed order for this session.
        pub const ORDERED_HOOK_PHASES: &str = super::ORDERED_HOOK_PHASES;
        /// A pending tools and system-text change may apply at a riding
        /// point inside a run, not only at a run's first request (CONTRACT
        /// §10.2). Declared per session because it depends on whether the
        /// session's host can change those surfaces between two model steps.
        pub const MID_RUN_APPLY: &str = "mid_run_apply";
        /// The session can take another model between two model steps.
        pub const MID_RUN_MODEL: &str = super::MID_RUN_MODEL;
    }

    /// Where a runner's session-level capabilities come from, as
    /// `role.describe` declares it in `session_capabilities_from`.
    pub mod source {
        /// The reply to the send that admitted the session.
        pub const ADMISSION: &str = "admission";
        /// `session.baseline`, on a runner that has no admission reply.
        pub const BASELINE: &str = "baseline";
    }
}

/// The change-policy rungs a session may support, per surface, as a
/// baseline's `rungs` lists them. Ordered from cheapest to dearest to apply.
pub mod rungs {
    pub const ON_PREFIX_REBUILD: &str = "on_prefix_rebuild";
    pub const ON_SYSTEM_REBUILD: &str = "on_system_rebuild";
    pub const ON_HISTORY_REBUILD: &str = "on_history_rebuild";
    /// Applies at the next request that renders a newer compaction view of
    /// any kind, mid-run on `mid_run_apply` sessions (CONTRACT §10.2, "The
    /// `on_next_view` rung"). Dearer than `on_history_rebuild` because a
    /// history refresh or drop-only view keeps the first history message.
    pub const ON_NEXT_VIEW: &str = "on_next_view";
    pub const IMMEDIATELY: &str = "immediately";
    pub const ALL: &[&str] = &[
        ON_PREFIX_REBUILD,
        ON_SYSTEM_REBUILD,
        ON_HISTORY_REBUILD,
        ON_NEXT_VIEW,
        IMMEDIATELY,
    ];
}

/// Decoding helpers for request fields whose VALUE is strict: an unknown
/// value is refused naming the field, rather than read as the default,
/// because the default would answer a different question.
pub(crate) mod strict {
    use serde::{de::DeserializeOwned, Deserialize, Deserializer};
    use serde_json::Value;

    /// Decode an optional field as `T`, reading JSON `null` as absent and
    /// refusing any other undecodable value with a message that names
    /// `field` and the `accepted` spellings.
    pub fn optional<'de, D, T>(
        deserializer: D,
        field: &str,
        accepted: &str,
    ) -> Result<Option<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: DeserializeOwned,
    {
        let Some(value) = Option::<Value>::deserialize(deserializer)? else {
            return Ok(None);
        };
        serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|_| {
                serde::de::Error::custom(format!("{field} must be {accepted}; got {value}"))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_change_vectors_name_group_ops_and_refusals() {
        let file = vectors::load("session-change.json");
        let group = capabilities::group_ops(capabilities::SESSION_CHANGE).unwrap();
        for case in vectors::cases(&file, "refusals") {
            let name = case["name"].as_str().unwrap();
            let op = case["op"].as_str().unwrap();
            assert!(group.contains(&op), "{name}: {op} is not in session_change");
            let code = case["refusal"]["code"].as_str().unwrap();
            assert!(errors::CODES.contains(&code), "{name}: {code}");
            assert_eq!(
                errors::is_retryable(code),
                case["retryable"].as_bool().unwrap(),
                "{name}"
            );
        }
        let declared: Vec<&str> = vectors::cases(&file, "refusals")
            .iter()
            .map(|case| case["refusal"]["code"].as_str().unwrap())
            .collect();
        for code in errors::SESSION_CHANGE_CODES.iter().chain(&[
            errors::FETCH_UNAVAILABLE,
            errors::PLAN_STALE,
            errors::TOOL_NAME_COLLISION,
        ]) {
            assert!(declared.contains(code), "{code} has no vector");
        }
    }

    #[test]
    fn the_transport_frame_limit_is_the_daemon_delivered_frame() {
        // The daemon's `subc_protocol::MAX_DELIVERED_FRAME_LEN`, 4 MiB.
        assert_eq!(TRANSPORT_FRAME_LIMIT, 4 * 1024 * 1024);
    }
}
