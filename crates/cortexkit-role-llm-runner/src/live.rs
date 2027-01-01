//! Live events on `session.subscribe` (the `live_events` group,
//! CONTRACT.md §7.1).
//!
//! A runner that declares the group puts a typed `event: {type, ...}` on its
//! stream frames, beside its own members:
//!
//! - durable `control` frames carry the message, tool and run lifecycle
//!   (`message_started`, `message_finished`, `tool_started`,
//!   `tool_finished`, `run_started`, `run_finished`, `run_paused`), each
//!   mapped onto a record the runner already writes durably, so they replay
//!   after a reconnect;
//! - best-effort `display` frames carry coalesced deltas of the step in
//!   flight (`text_delta`, `reasoning_delta`, `tool_input_delta`) and the
//!   stream's own signals (`display_gap`, `display_reset`, `run_status`).
//!
//! Every frame of one stream carries `seq`, starting at [`FIRST_SEQ`] and
//! rising by one per frame across both lanes. A jump in `seq`, or a
//! `display_gap`, means frames were lost: the reader drops its live rows and
//! attaches again. A reader decodes an event type it does not know as
//! `display_reset` ([`LiveEvent`]'s lenient decoding).

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::display::Limits;
use crate::subscribe::{SubscribeEvent, SubscribeFrom, SubscribeRequest};

/// The `seq` of a stream's first frame.
pub const FIRST_SEQ: u64 = 1;

/// The frame member carrying the stream position.
pub const SEQ_FIELD: &str = "seq";

/// The frame member carrying the typed event.
pub const EVENT_FIELD: &str = "event";

/// Why a provisional display id is not a valid `live_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LiveIdError {
    /// Ids must contain between 1 and 128 bytes.
    Length,
    /// Every byte must be printable ASCII, excluding space (0x21–0x7E).
    Character,
}

impl std::fmt::Display for LiveIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Length => "live_id must contain 1–128 bytes",
            Self::Character => "live_id must contain only ASCII bytes 0x21–0x7E",
        })
    }
}

impl std::error::Error for LiveIdError {}

/// Validate the wire form of an opaque, runner-minted provisional display id.
/// Session-wide uniqueness and separation from stored ids are the runner's
/// responsibility; a single id cannot establish those properties.
pub fn validate_live_id(live_id: &str) -> Result<(), LiveIdError> {
    if live_id.is_empty() || live_id.len() > 128 {
        return Err(LiveIdError::Length);
    }
    if !live_id.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
        return Err(LiveIdError::Character);
    }
    Ok(())
}

/// Decode an optional `live_id` of a stored message, refusing a malformed one.
pub(crate) fn deserialize_live_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let live_id = Option::<String>::deserialize(d)?;
    if let Some(live_id) = &live_id {
        validate_live_id(live_id).map_err(serde::de::Error::custom)?;
    }
    Ok(live_id)
}

/// The event types, as `type` spells them.
pub mod event_types {
    pub const SESSION_REFRESH_FAILED: &str = "session_refresh_failed";
    pub const TOOL_CHANGED: &str = "tool_changed";
    pub const RICH_UI_CHANGED: &str = "rich_ui_changed";
    pub const REPLY_METHOD_CHANGED: &str = "reply_method_changed";
    pub const TURN_END_WORD_CHANGED: &str = "turn_end_word_changed";
    pub const MODEL_CHANGED: &str = "model_changed";
    pub const MODEL_CHANGE_FAILED: &str = "model_change_failed";
    pub const MESSAGE_STARTED: &str = "message_started";
    pub const MESSAGE_FINISHED: &str = "message_finished";
    pub const TOOL_STARTED: &str = "tool_started";
    pub const TOOL_FINISHED: &str = "tool_finished";
    pub const NOTICE_DELIVERED: &str = "notice_delivered";
    #[deprecated(since = "0.8.11", note = "renamed to NOTICE_DELIVERED")]
    pub const RIDE_DELIVERED: &str = NOTICE_DELIVERED;
    pub const RUN_STARTED: &str = "run_started";
    pub const RUN_FINISHED: &str = "run_finished";
    pub const RUN_PAUSED: &str = "run_paused";
    pub const RUN_STATUS: &str = "run_status";
    pub const BLOCK_STARTED: &str = "block_started";
    pub const TEXT_DELTA: &str = "text_delta";
    pub const REASONING_DELTA: &str = "reasoning_delta";
    pub const TOOL_INPUT_DELTA: &str = "tool_input_delta";
    pub const DISPLAY_GAP: &str = "display_gap";
    pub const DISPLAY_RESET: &str = "display_reset";
}

/// Types a block can have in the stored display row.
pub mod block_kinds {
    pub const TEXT: &str = "text";
    pub const REASONING: &str = "reasoning";
    pub const TOOL_CALL: &str = "tool_call";
    pub const TOOL_RESULT: &str = "tool_result";
    pub const FILE: &str = "file";
    pub const OTHER: &str = "other";

    /// Interpret an unknown kind as an undrawn block.
    pub fn normalize(kind: &str) -> &'static str {
        match kind {
            TEXT => TEXT,
            REASONING => REASONING,
            TOOL_CALL => TOOL_CALL,
            TOOL_RESULT => TOOL_RESULT,
            FILE => FILE,
            _ => OTHER,
        }
    }

    /// Whether a reader draws this block, including when its kind is unknown.
    pub fn is_drawn(kind: &str) -> bool {
        normalize(kind) != OTHER
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<String, D::Error> {
        use serde::Deserialize;

        String::deserialize(deserializer).map(|kind| normalize(&kind).into())
    }
}

/// Known `tool_finished.outcome` values. The member is an open string.
pub mod tool_outcomes {
    pub const OK: &str = "ok";
    pub const ERROR: &str = "error";
    /// A caller asked for the call to stop.
    pub const CANCELLED: &str = "cancelled";
    /// A restart cut the call, and it was never sent again.
    pub const INTERRUPTED: &str = "interrupted";
    /// An approval or a hook refused the call.
    pub const DENIED: &str = "denied";
}

/// Known `run_finished.reason` and `run_paused.reason` values. The member is
/// an open string.
pub mod run_reasons {
    pub const COMPLETED: &str = "completed";
    pub const CANCELLED: &str = "cancelled";
    pub const INTERRUPTED: &str = "interrupted";
    pub const MAX_STEPS: &str = "max_steps";
    pub const ERROR: &str = "error";
    pub const BUDGET_EXHAUSTED: &str = "budget_exhausted";
    pub const SPEND_LIMIT: &str = "spend_limit";
    pub const SPEND_CHECK: &str = "spend_check";
    pub const SPENDING_UNSETTLED: &str = crate::capabilities::SPENDING_UNSETTLED;
    pub const CONTEXT_CEILING: &str = "context_ceiling";
}

/// The `session.subscribe` request a runner declaring `live_events` reads:
/// [`SubscribeRequest`]'s `from`, plus the optional `limits` that bound
/// `tool_started.arguments` as they bound a display row, and the separate
/// `live_ids` and `block_order` opt-ins (both false by default), and the
/// choice of `lanes`.
/// Strict, like [`SubscribeRequest`]: a runner without the matching group
/// refuses an extension field it does not know, so a caller sends each
/// only to a runner declaring that group.
///
/// Non-exhaustive: build one with [`LiveSubscribeRequest::new`],
/// [`LiveSubscribeRequest::with_limits`], [`LiveSubscribeRequest::with_live_ids`],
/// [`LiveSubscribeRequest::with_block_order`] and
/// [`LiveSubscribeRequest::with_lanes`], or decode one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct LiveSubscribeRequest {
    /// Absent means [`SubscribeFrom::Live`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SubscribeFrom>,
    /// Absent means whole arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    /// Opt in to provisional display ids. Send `true` only to a runner
    /// declaring `live_ids`: older runners refuse the unknown request field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live_ids: bool,
    /// Opt in to block announcements and orders. Send `true` only to a
    /// runner declaring `block_order`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub block_order: bool,
    /// Which lanes to send; absent means both. Send it only to a runner
    /// declaring `subscribe_lanes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes: Option<SubscribeLanes>,
}

/// The lanes of one subscription (`subscribe_lanes`, CONTRACT §7.1).
///
/// The durable control lane is always part of it, because the words alone
/// don't say which message or run they belong to once one of them is stored
/// or ends. So there are two choices and not a free list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubscribeLanes {
    /// `["control"]`: stored messages, tool calls, runs and changes of the
    /// session, without the live words and without the snapshot at attach.
    Control,
    /// `["control", "display"]`, the same as leaving `lanes` out.
    ControlAndDisplay,
}

impl SubscribeLanes {
    /// Whether the subscription gets the best-effort display lane.
    pub fn display(self) -> bool {
        self == Self::ControlAndDisplay
    }
}

impl Serialize for SubscribeLanes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Control => ["control"].serialize(serializer),
            Self::ControlAndDisplay => ["control", "display"].serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for SubscribeLanes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let lanes = Vec::<String>::deserialize(deserializer)?;
        let lanes: Vec<&str> = lanes.iter().map(String::as_str).collect();
        match lanes[..] {
            ["control"] => Ok(Self::Control),
            ["control", "display"] | ["display", "control"] => Ok(Self::ControlAndDisplay),
            _ => Err(serde::de::Error::custom(
                "lanes is [\"control\"] or [\"control\", \"display\"]",
            )),
        }
    }
}

impl LiveSubscribeRequest {
    pub fn new(from: SubscribeFrom) -> Self {
        Self {
            from: Some(from),
            limits: None,
            live_ids: false,
            block_order: false,
            lanes: None,
        }
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = Some(limits);
        self
    }

    pub fn with_live_ids(mut self, live_ids: bool) -> Self {
        self.live_ids = live_ids;
        self
    }

    pub fn with_block_order(mut self, block_order: bool) -> Self {
        self.block_order = block_order;
        self
    }

    pub fn with_lanes(mut self, lanes: SubscribeLanes) -> Self {
        self.lanes = Some(lanes);
        self
    }

    /// Whether this subscription gets the display lane. Absent `lanes` does.
    pub fn wants_display(&self) -> bool {
        self.lanes.is_none_or(SubscribeLanes::display)
    }

    /// The attach point the request selects.
    pub fn attach_point(&self) -> SubscribeFrom {
        self.from.clone().unwrap_or(SubscribeFrom::Live)
    }

    /// The base [`SubscribeRequest`]: only `from`, without extension fields.
    pub fn base(&self) -> SubscribeRequest {
        SubscribeRequest {
            from: self.from.clone(),
        }
    }
}

/// `message_started` and `message_finished`: the message's `mid`, the one
/// its stored entry carries. Only `message_started` may also name the
/// provisional `live_id` whose display words the reader rekeys to `mid`. Both
/// carry `changed_by` for a user message that has it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct MessageEvent {
    pub mid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_id: Option<String>,
    /// As on the stored entry ([`crate::read::ReadMessage::changed_by`]), with
    /// the same value on both events and on every replay. Empty means absent.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::hooked_message::deserialize_changed_by"
    )]
    pub changed_by: Vec<String>,
}

impl MessageEvent {
    pub fn new(mid: impl Into<String>) -> Self {
        Self {
            mid: mid.into(),
            live_id: None,
            changed_by: Vec::new(),
        }
    }

    /// Name the modules that changed this user message before it was stored.
    pub fn with_changed_by(mut self, changed_by: Vec<String>) -> Self {
        self.changed_by = changed_by;
        self
    }

    /// Link a `message_started` to its pre-storage display words.
    pub fn with_live_id(mut self, live_id: impl Into<String>) -> Self {
        self.live_id = Some(live_id.into());
        self
    }
}

/// `tool_started`: a call of message `mid` went to its tool. `arguments` is
/// the call's arguments as JSON text, cut by the subscription's `limits`
/// like a display row's.
///
/// `started_at` is the time the runner recorded when the call started. It is
/// `None`, and left out of the event, only when the runner recorded no time
/// for the call, such as a call replayed from history stored before the
/// runner kept times. A runner never puts an invented time there (now, zero,
/// or the message's time), and a reader never makes one up for it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolStarted {
    pub mid: String,
    /// The model's id for the call, as the stored row carries it.
    pub tool_call_id: String,
    pub name: String,
    pub arguments: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub arguments_truncated: bool,
    /// Milliseconds since the Unix epoch; `None` when no time was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    /// As on the display row's tool call ([`crate::display::ToolCallPart::call_key`]),
    /// on a runner declaring `call_identity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_key: Option<String>,
    /// The attested module id of the runner that minted this imported call's key.
    /// Only with `call_identity`; absent for the serving runner's own calls (§9.16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
    /// As on the display row's tool call ([`crate::display::ToolCallPart::schema_pin`]),
    /// on a runner declaring `call_identity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_pin: Option<String>,
    /// The order announced for the matching `tool_call` block, only for an
    /// opted-in subscriber and an ordered message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
}

impl ToolStarted {
    /// Name the other runner that minted the call's key; never set for local calls.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    /// `started_at` is the recorded start time, or `None` when the runner
    /// recorded none; never a substitute.
    pub fn new(
        mid: impl Into<String>,
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        arguments: &Value,
        limits: Option<&Limits>,
        started_at: Option<u64>,
    ) -> Self {
        let text = serde_json::to_string(arguments).expect("JSON values serialize");
        let (arguments, arguments_truncated) = match limits {
            Some(limits) => crate::display::cut(&text, limits.arguments_bytes),
            None => (text, false),
        };
        Self {
            mid: mid.into(),
            tool_call_id: tool_call_id.into(),
            name: name.into(),
            arguments,
            arguments_truncated,
            started_at,
            call_key: None,
            call_carrier: None,
            schema_pin: None,
            order: None,
        }
    }

    /// Name the call's key, once the call is prepared or dispatched.
    pub fn with_call_key(mut self, call_key: impl Into<String>) -> Self {
        self.call_key = Some(call_key.into());
        self
    }

    /// Name the pin of the definition the call was dispatched against.
    pub fn with_schema_pin(mut self, schema_pin: impl Into<String>) -> Self {
        self.schema_pin = Some(schema_pin.into());
        self
    }

    pub fn with_order(mut self, order: u32) -> Self {
        self.order = Some(order);
        self
    }
}

/// `tool_finished`: the call of message `mid` ended with `outcome`
/// ([`tool_outcomes`]). `output_bytes` is the byte length of its recorded
/// result content, after any intake cut but before display clipping.
///
/// `finished_at` follows [`ToolStarted::started_at`]'s rule: the recorded
/// time, or `None` and left out when the runner recorded none. `call_outcomes`
/// requires a time for calls this runner closed under that group (CONTRACT §4.7.2).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolFinished {
    pub mid: String,
    pub tool_call_id: String,
    pub outcome: String,
    pub output_bytes: u64,
    /// Milliseconds since the Unix epoch; `None` when no time was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    /// As on [`ToolStarted::call_key`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_key: Option<String>,
    /// The attested module id of the runner that minted this imported call's key.
    /// Only with `call_identity`; absent for the serving runner's own calls (§9.16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
    /// As on [`ToolStarted::schema_pin`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_pin: Option<String>,
}

impl ToolFinished {
    /// Name the other runner that minted the call's key; never set for local calls.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    /// `finished_at` is the recorded finish time, or `None` when the runner
    /// recorded none; never a substitute.
    pub fn new(
        mid: impl Into<String>,
        tool_call_id: impl Into<String>,
        outcome: impl Into<String>,
        output_bytes: u64,
        finished_at: Option<u64>,
    ) -> Self {
        Self {
            mid: mid.into(),
            tool_call_id: tool_call_id.into(),
            outcome: outcome.into(),
            output_bytes,
            finished_at,
            call_key: None,
            call_carrier: None,
            schema_pin: None,
        }
    }

    /// Name the call's key, once the call is prepared or dispatched.
    pub fn with_call_key(mut self, call_key: impl Into<String>) -> Self {
        self.call_key = Some(call_key.into());
        self
    }

    /// Name the pin of the definition the call was dispatched against.
    pub fn with_schema_pin(mut self, schema_pin: impl Into<String>) -> Self {
        self.schema_pin = Some(schema_pin.into());
        self
    }
}

/// `run_started`. On a runner declaring `run_cause`
/// ([`crate::capabilities::RUN_CAUSE`]), `send_id` names the send that
/// started the run: for a queued send, that send's own `send_id`, never an
/// id the runner made for its queue; for an interrupt, the interrupting
/// send, never the one it interrupted. It is left out only for a turn the
/// host started with no send (a person typing in the host's own app on an
/// adopted session), and is never an empty string or a guess. On a runner
/// without the group an absent `send_id` says nothing about the cause.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunStarted {
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_id: Option<String>,
    /// On a runner declaring `rich_ui_stamp`: the rich UI stamp the run's
    /// frozen plan carries, which every assistant row the run writes repeats
    /// (CONTRACT §9.17). Absent there means the run is unstamped; on any
    /// other runner absence says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_ui: Option<crate::rich_ui::RichUiStamp>,
    /// The method of the plan the run started with, absent when that plan
    /// carries none (CONTRACT §9.28).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::reply_method::deserialize_optional"
    )]
    pub reply_method: Option<crate::reply_method::ReplyMethod>,
    /// What that plan says about its end-of-turn word, on a runner declaring
    /// `turn_end_stamp` (CONTRACT §9.32).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::turn_end_stamp::deserialize_optional"
    )]
    pub turn_end_word: Option<crate::turn_end_stamp::TurnEndStamp>,
}

impl RunStarted {
    pub fn new(run_id: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            send_id: None,
            rich_ui: None,
            reply_method: None,
            turn_end_word: None,
        }
    }

    /// Name the rich UI stamp the run's frozen plan carries.
    pub fn with_rich_ui(mut self, rich_ui: crate::rich_ui::RichUiStamp) -> Self {
        self.rich_ui = Some(rich_ui);
        self
    }

    /// Name the method of the plan the run started with.
    pub fn with_reply_method(mut self, reply_method: crate::reply_method::ReplyMethod) -> Self {
        self.reply_method = Some(reply_method);
        self
    }

    /// Name what that plan says about its end-of-turn word.
    pub fn with_turn_end_word(
        mut self,
        turn_end_word: crate::turn_end_stamp::TurnEndStamp,
    ) -> Self {
        self.turn_end_word = Some(turn_end_word);
        self
    }

    /// Name the send that started the run.
    pub fn with_send_id(mut self, send_id: impl Into<String>) -> Self {
        self.send_id = Some(send_id.into());
        self
    }
}

/// `run_finished` (the run ended) and `run_paused` (the run stopped and can
/// resume under the same `run_id`), with `reason` ([`run_reasons`]).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunEnded {
    pub run_id: String,
    /// Reader-facing wait on `run_paused`; absent means no information.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaits: Option<crate::awaits::RunAwaits>,
    /// Kept beside `awaits` until the next breaking release, once every reader reads it.
    pub reason: String,
    /// The spending limit and optional open card on `run_paused` for `spend_limit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_limit: Option<cortexkit_role_budget::SpendLimitReached>,
    /// Earliest automatic resume time, in Unix-epoch milliseconds, on a
    /// `run_paused` event for `account_limit`, when the runner knows one.
    /// Absent on `run_finished`.
    /// Kept beside `awaits` until the next breaking release, once every reader reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_not_before_ms: Option<u64>,
}

impl RunEnded {
    pub fn new(run_id: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            run_id: run_id.into(),
            reason: reason.into(),
            awaits: None,
            spend_limit: None,
            resume_not_before_ms: None,
        }
    }

    pub fn with_resume_not_before_ms(mut self, resume_not_before_ms: u64) -> Self {
        self.resume_not_before_ms = Some(resume_not_before_ms);
        self
    }

    pub fn with_spend_limit(mut self, detail: cortexkit_role_budget::SpendLimitReached) -> Self {
        self.spend_limit = Some(detail);
        self
    }

    pub fn with_awaits(mut self, awaits: crate::awaits::RunAwaits) -> Self {
        self.awaits = Some(awaits);
        self
    }
}

/// `block_started`: announce a block's stored position and display kind
/// before its deltas. Exactly one of `mid` and `live_id` identifies the message.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct BlockStarted {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_id: Option<String>,
    pub order: u32,
    #[serde(deserialize_with = "block_kinds::deserialize")]
    pub kind: String,
    /// The stored tool call id, if known when the call block is announced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// The stored tool name, if known when the call block is announced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl BlockStarted {
    pub fn new(mid: impl Into<String>, order: u32, kind: impl Into<String>) -> Self {
        Self {
            mid: Some(mid.into()),
            live_id: None,
            order,
            kind: kind.into(),
            tool_call_id: None,
            name: None,
        }
    }

    /// Announce under a provisional id, instead of under `mid`.
    pub fn with_live_id(mut self, live_id: impl Into<String>) -> Self {
        self.mid = None;
        self.live_id = Some(live_id.into());
        self
    }

    pub fn with_tool_call_id(mut self, tool_call_id: impl Into<String>) -> Self {
        self.tool_call_id = Some(tool_call_id.into());
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

/// `text_delta` and `reasoning_delta`: a coalesced chunk of a text or
/// reasoning part of the step in flight. `message_id` is the model
/// provider's id and may be empty. A `live_events` runner sends exactly one
/// of the stored `mid` or (with `live_ids` opt-in) a provisional `live_id`.
/// `part` is the key the stored row gives the part. A runner without
/// `live_events` can omit these keys, so they decode as optional.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct TextDelta {
    #[serde(default)]
    pub message_id: String,
    pub delta: String,
    /// On `text_delta` only: text that belongs to a tool call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The block's announced order, only with the opt-in on an ordered message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
}

impl TextDelta {
    pub fn new(
        message_id: impl Into<String>,
        delta: impl Into<String>,
        mid: impl Into<String>,
        part: impl Into<String>,
    ) -> Self {
        Self {
            message_id: message_id.into(),
            delta: delta.into(),
            tool_call_id: None,
            mid: Some(mid.into()),
            live_id: None,
            part: Some(part.into()),
            order: None,
        }
    }

    pub fn with_order(mut self, order: u32) -> Self {
        self.order = Some(order);
        self
    }
}

/// `tool_input_delta`: a coalesced chunk of a tool call's arguments text.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolInputDelta {
    pub tool_call_id: String,
    pub delta: String,
    /// The called tool's name, if known, on the chunk that begins the call's
    /// arguments text after `display_reset` or in an attach snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The block's announced order, only with the opt-in on an ordered message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
}

impl ToolInputDelta {
    pub fn new(
        tool_call_id: impl Into<String>,
        delta: impl Into<String>,
        mid: impl Into<String>,
        part: impl Into<String>,
    ) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            delta: delta.into(),
            tool_name: None,
            mid: Some(mid.into()),
            live_id: None,
            part: Some(part.into()),
            order: None,
        }
    }

    /// Name the tool on the first chunk of the call's arguments text.
    pub fn with_tool_name(mut self, tool_name: impl Into<String>) -> Self {
        self.tool_name = Some(tool_name.into());
        self
    }

    pub fn with_order(mut self, order: u32) -> Self {
        self.order = Some(order);
        self
    }
}

/// `display_gap`: the runner dropped `dropped` display frames.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct DisplayGap {
    pub dropped: u64,
}

impl DisplayGap {
    pub fn new(dropped: u64) -> Self {
        Self { dropped }
    }
}

/// A live run's state changed; re-read the head. An absent wait means the wait ended.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RunStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaits: Option<crate::awaits::RunAwaits>,
}

impl RunStatus {
    pub fn new(awaits: Option<crate::awaits::RunAwaits>) -> Self {
        Self { awaits }
    }
}

/// A typed stream event. Decoded leniently: an event whose `type` this
/// crate does not know, or a known type whose members do not decode, is
/// [`LiveEvent::DisplayReset`], so a reader drops only its display-lane state
/// rather than show something it cannot place. Applied durable control state
/// survives this reset. [`LiveEvent::decode_strict`] is the
/// strict decoding a conformance check uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum LiveEvent {
    SessionRefreshFailed(SessionRefreshFailed),
    ToolChanged(ToolChanged),
    RichUiChanged(RichUiChanged),
    ReplyMethodChanged(ReplyMethodChanged),
    TurnEndWordChanged(TurnEndWordChanged),
    ModelChanged(ModelChanged),
    ModelChangeFailed(ModelChangeFailed),
    MessageStarted(MessageEvent),
    MessageFinished(MessageEvent),
    ToolStarted(ToolStarted),
    ToolFinished(ToolFinished),
    NoticeDelivered(NoticeDelivered),
    RunStarted(RunStarted),
    RunFinished(RunEnded),
    RunPaused(RunEnded),
    RunStatus(RunStatus),
    BlockStarted(BlockStarted),
    TextDelta(TextDelta),
    ReasoningDelta(TextDelta),
    ToolInputDelta(ToolInputDelta),
    DisplayGap(DisplayGap),
    /// Drop live words, reasoning, tool-input deltas and unstored block
    /// announcements. Applied durable state (stored messages, calls and the run in
    /// flight) survives. If the step continues or is rebuilt, its current
    /// deltas stream again; after an unstored message is abandoned, none follow.
    DisplayReset,
}

impl LiveEvent {
    /// Decode `value` strictly: an unknown `type`, or members that do not
    /// decode for a known one, is an error naming the problem.
    pub fn decode_strict(value: &Value) -> Result<Self, String> {
        let event = Self::decode_unvalidated(value)?;
        if let Self::ModelChangeFailed(failure) = &event {
            failure
                .causes
                .check()
                .map_err(|error| format!("model_change_failed: causes: {error}"))?;
        }
        let (mid, live_id) = match &event {
            Self::MessageStarted(message) => (None, message.live_id.as_deref()),
            Self::MessageFinished(message) if message.live_id.is_some() => {
                return Err("message_finished must not carry live_id".into());
            }
            Self::TextDelta(delta) | Self::ReasoningDelta(delta) => {
                (delta.mid.as_deref(), delta.live_id.as_deref())
            }
            Self::ToolInputDelta(delta) => (delta.mid.as_deref(), delta.live_id.as_deref()),
            Self::BlockStarted(block) => {
                if block.mid.is_none() && block.live_id.is_none() {
                    return Err("block_started: missing mid or live_id".into());
                }
                if block.kind != block_kinds::TOOL_CALL
                    && (block.tool_call_id.is_some() || block.name.is_some())
                {
                    return Err("block_started: only tool_call carries tool_call_id or name".into());
                }
                (block.mid.as_deref(), block.live_id.as_deref())
            }
            _ => (None, None),
        };
        if let Some(live_id) = live_id {
            validate_live_id(live_id).map_err(|e| format!("{}: {e}", event.type_name()))?;
            if mid.is_some() {
                return Err(format!(
                    "{}: mid and live_id are mutually exclusive",
                    event.type_name()
                ));
            }
        }
        Ok(event)
    }

    fn decode_unvalidated(value: &Value) -> Result<Self, String> {
        use event_types as t;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or("an event without a type")?;
        fn typed<T: serde::de::DeserializeOwned>(kind: &str, value: &Value) -> Result<T, String> {
            T::deserialize(value).map_err(|e| format!("{kind}: {e}"))
        }
        Ok(match kind {
            t::SESSION_REFRESH_FAILED => Self::SessionRefreshFailed(typed(kind, value)?),
            t::TOOL_CHANGED => Self::ToolChanged(typed(kind, value)?),
            t::RICH_UI_CHANGED => Self::RichUiChanged(typed(kind, value)?),
            t::REPLY_METHOD_CHANGED => Self::ReplyMethodChanged(typed(kind, value)?),
            t::TURN_END_WORD_CHANGED => Self::TurnEndWordChanged(typed(kind, value)?),
            t::MODEL_CHANGED => Self::ModelChanged(typed(kind, value)?),
            t::MODEL_CHANGE_FAILED => Self::ModelChangeFailed(typed(kind, value)?),
            t::MESSAGE_STARTED => Self::MessageStarted(typed(kind, value)?),
            t::MESSAGE_FINISHED => Self::MessageFinished(typed(kind, value)?),
            t::TOOL_STARTED => Self::ToolStarted(typed(kind, value)?),
            t::TOOL_FINISHED => Self::ToolFinished(typed(kind, value)?),
            t::NOTICE_DELIVERED => Self::NoticeDelivered(typed(kind, value)?),
            t::RUN_STARTED => Self::RunStarted(typed(kind, value)?),
            t::RUN_FINISHED => Self::RunFinished(typed(kind, value)?),
            t::RUN_PAUSED => Self::RunPaused(typed(kind, value)?),
            t::RUN_STATUS => Self::RunStatus(typed(kind, value)?),
            t::BLOCK_STARTED => Self::BlockStarted(typed(kind, value)?),
            t::TEXT_DELTA => Self::TextDelta(typed(kind, value)?),
            t::REASONING_DELTA => Self::ReasoningDelta(typed(kind, value)?),
            t::TOOL_INPUT_DELTA => Self::ToolInputDelta(typed(kind, value)?),
            t::DISPLAY_GAP => Self::DisplayGap(typed(kind, value)?),
            t::DISPLAY_RESET => Self::DisplayReset,
            other => return Err(format!("an unknown event type {other}")),
        })
    }

    /// The type as `type` spells it.
    pub fn type_name(&self) -> &'static str {
        use event_types as t;
        match self {
            Self::SessionRefreshFailed(_) => t::SESSION_REFRESH_FAILED,
            Self::ToolChanged(_) => t::TOOL_CHANGED,
            Self::RichUiChanged(_) => t::RICH_UI_CHANGED,
            Self::ReplyMethodChanged(_) => t::REPLY_METHOD_CHANGED,
            Self::TurnEndWordChanged(_) => t::TURN_END_WORD_CHANGED,
            Self::ModelChanged(_) => t::MODEL_CHANGED,
            Self::ModelChangeFailed(_) => t::MODEL_CHANGE_FAILED,
            Self::MessageStarted(_) => t::MESSAGE_STARTED,
            Self::MessageFinished(_) => t::MESSAGE_FINISHED,
            Self::ToolStarted(_) => t::TOOL_STARTED,
            Self::ToolFinished(_) => t::TOOL_FINISHED,
            Self::NoticeDelivered(_) => t::NOTICE_DELIVERED,
            Self::RunStarted(_) => t::RUN_STARTED,
            Self::RunFinished(_) => t::RUN_FINISHED,
            Self::RunPaused(_) => t::RUN_PAUSED,
            Self::RunStatus(_) => t::RUN_STATUS,
            Self::BlockStarted(_) => t::BLOCK_STARTED,
            Self::TextDelta(_) => t::TEXT_DELTA,
            Self::ReasoningDelta(_) => t::REASONING_DELTA,
            Self::ToolInputDelta(_) => t::TOOL_INPUT_DELTA,
            Self::DisplayGap(_) => t::DISPLAY_GAP,
            Self::DisplayReset => t::DISPLAY_RESET,
        }
    }
}

/// A dispatched call was refused because the provider now serves a different
/// major (`tool_major_changed`) or can no longer honour the call's digest pin
/// (`tool_schema_changed`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ToolChanged {
    pub provider: String,
    pub tool: String,
    /// The pin the refused call carried.
    pub expected: String,
    /// The provider's current pin, as the refusal named it.
    pub current: String,
}

impl ToolChanged {
    pub fn new(
        provider: impl Into<String>,
        tool: impl Into<String>,
        expected: impl Into<String>,
        current: impl Into<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            tool: tool.into(),
            expected: expected.into(),
            current: current.into(),
        }
    }
}

/// A mid-run plan apply changed the stamp for the run's later live words.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RichUiChanged {
    /// The new stamp, or explicit `null` to clear it. The member is required.
    #[serde(deserialize_with = "Option::deserialize")]
    pub rich_ui: Option<crate::rich_ui::RichUiStamp>,
}

impl RichUiChanged {
    pub fn new(rich_ui: Option<crate::rich_ui::RichUiStamp>) -> Self {
        Self { rich_ui }
    }
}

/// A mid-run plan apply changed the method for the run's later live words.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ReplyMethodChanged {
    /// The required new method. `null` clears it; readers also treat an
    /// unrecognized method as unknown.
    #[serde(deserialize_with = "crate::reply_method::deserialize_optional")]
    pub reply_method: Option<crate::reply_method::ReplyMethod>,
}

impl ReplyMethodChanged {
    pub fn new(reply_method: Option<crate::reply_method::ReplyMethod>) -> Self {
        Self { reply_method }
    }
}

/// A mid-run plan apply changed the end-of-turn word for the run's later live
/// words (CONTRACT §9.32).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct TurnEndWordChanged {
    /// The required new word. `null` when the applied plan has none.
    pub turn_end_word: crate::turn_end_stamp::TurnEndStamp,
}

impl TurnEndWordChanged {
    pub fn new(turn_end_word: crate::turn_end_stamp::TurnEndStamp) -> Self {
        Self { turn_end_word }
    }
}

/// A run began using the accepted selection, with no way back to its old one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelChanged {
    pub run_id: String,
    #[serde(deserialize_with = "crate::head_selection::read_model")]
    pub model: crate::head_selection::PlanModel,
}

impl ModelChanged {
    pub fn new(run_id: impl Into<String>, model: crate::head_selection::PlanModel) -> Self {
        Self {
            run_id: run_id.into(),
            model,
        }
    }
}

/// The new selection could not take over this run.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ModelChangeFailed {
    pub run_id: String,
    #[serde(deserialize_with = "crate::head_selection::read_model")]
    pub model: crate::head_selection::PlanModel,
    pub causes: cortexkit_causes::Causes,
}

// Causes compare by JSON values, which have reflexive equality.
impl Eq for ModelChangeFailed {}

impl ModelChangeFailed {
    pub fn new(
        run_id: impl Into<String>,
        model: crate::head_selection::PlanModel,
        causes: cortexkit_causes::Causes,
    ) -> Self {
        Self {
            run_id: run_id.into(),
            model,
            causes,
        }
    }
}

/// A notice became durable beside an existing tool-result part. This event
/// creates no transcript entry and does not change `history_version`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct NoticeDelivered {
    /// Optional agent label; every delivery event is already a notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaks_for: Option<crate::message_marks::SpeaksFor>,
    /// Open rendering-form name, as on a notices read fact. Absence means
    /// `tool_result`; serve another known form without waiting for a read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_as: Option<String>,
    pub mid: String,
    pub part: u32,
    pub call_key: String,
    /// The attested module id of the runner that minted this imported call's key.
    /// Only with `call_identity`; absent for the serving runner's own calls (§9.16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::call_carrier::deserialize"
    )]
    pub call_carrier: Option<String>,
    pub send_id: String,
    pub sender: String,
    pub text: String,
}

impl NoticeDelivered {
    pub fn with_delivered_as(mut self, delivered_as: impl Into<String>) -> Self {
        self.delivered_as = Some(delivered_as.into());
        self
    }

    /// Name the other runner that minted the call's key; never set for local calls.
    pub fn with_call_carrier(mut self, call_carrier: impl Into<String>) -> Self {
        self.call_carrier = Some(call_carrier.into());
        self
    }

    pub fn with_speaks_for(mut self, speaks_for: crate::message_marks::SpeaksFor) -> Self {
        self.speaks_for = Some(speaks_for);
        self
    }
    /// Construct a delivery event. Set the notice text with [`Self::with_text`]
    /// before serving it.
    pub fn new(
        mid: impl Into<String>,
        part: u32,
        call_key: impl Into<String>,
        send_id: impl Into<String>,
        sender: impl Into<String>,
    ) -> Self {
        Self {
            mid: mid.into(),
            part,
            call_key: call_key.into(),
            call_carrier: None,
            send_id: send_id.into(),
            sender: sender.into(),
            text: String::new(),
            speaks_for: None,
            delivered_as: None,
        }
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }
}

#[deprecated(since = "0.8.11", note = "renamed to NoticeDelivered")]
pub type RideDelivered = NoticeDelivered;

/// Owner-only durable control notice; `session.baseline.pending_failure`
/// remains the recovery record when the owner misses the live notice.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SessionRefreshFailed {
    pub session: String,
    pub generation: u64,
    pub reason: String,
}

impl SessionRefreshFailed {
    pub fn new(session: impl Into<String>, generation: u64, reason: impl Into<String>) -> Self {
        Self {
            session: session.into(),
            generation,
            reason: reason.into(),
        }
    }
}

impl<'de> Deserialize<'de> for LiveEvent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(Self::decode_unvalidated(&value).unwrap_or(Self::DisplayReset))
    }
}

impl SubscribeEvent {
    /// A frame on lane `kind` with no other member yet.
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            cursor: None,
            body: serde_json::Map::new(),
        }
    }

    /// The frame's stream position, on a `live_events` runner's stream.
    pub fn seq(&self) -> Option<u64> {
        self.body.get(SEQ_FIELD).and_then(Value::as_u64)
    }

    /// The frame's typed event, decoded leniently; `None` for a frame
    /// without one.
    pub fn live_event(&self) -> Option<LiveEvent> {
        self.body
            .get(EVENT_FIELD)
            .map(|event| LiveEvent::decode_unvalidated(event).unwrap_or(LiveEvent::DisplayReset))
    }

    pub fn with_seq(mut self, seq: u64) -> Self {
        self.body.insert(SEQ_FIELD.into(), Value::from(seq));
        self
    }

    pub fn with_event(mut self, event: &LiveEvent) -> Self {
        self.body.insert(
            EVENT_FIELD.into(),
            serde_json::to_value(event).expect("events serialize"),
        );
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectors;

    #[test]
    fn run_status_display_round_trips_both_wait_edges() {
        for value in [
            serde_json::json!({"type": "run_status", "awaits": {"party": "runner", "since_ms": 123}}),
            serde_json::json!({"type": "run_status"}),
        ] {
            let event = LiveEvent::decode_strict(&value).unwrap();
            assert!(matches!(event, LiveEvent::RunStatus(_)));
            assert_eq!(event.type_name(), "run_status");
            assert_eq!(serde_json::to_value(&event).unwrap(), value);
            assert_eq!(serde_json::from_value::<LiveEvent>(value).unwrap(), event);
        }
    }

    #[test]
    fn live_ids_absent_preserve_wire_bytes() {
        assert_eq!(
            serde_json::to_string(&LiveEvent::TextDelta(TextDelta::new("", "hi", "m1", "p1")))
                .unwrap(),
            r#"{"type":"text_delta","message_id":"","delta":"hi","mid":"m1","part":"p1"}"#
        );
        assert_eq!(
            serde_json::to_string(&LiveEvent::MessageStarted(MessageEvent::new("m1"))).unwrap(),
            r#"{"type":"message_started","mid":"m1"}"#
        );
        assert_eq!(
            serde_json::to_string(
                &LiveSubscribeRequest::new(SubscribeFrom::Start).with_live_ids(false)
            )
            .unwrap(),
            r#"{"from":"start"}"#
        );
        let request: LiveSubscribeRequest = serde_json::from_str("{}").unwrap();
        assert!(!request.live_ids);
        assert_eq!(
            serde_json::to_string(&request.with_live_ids(true)).unwrap(),
            r#"{"live_ids":true}"#
        );
    }

    #[test]
    fn subscribe_lanes_are_control_with_or_without_display() {
        let request = LiveSubscribeRequest::new(SubscribeFrom::Start);
        assert!(request.wants_display());
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"from":"start"}"#
        );
        for (wire, lanes, display) in [
            (r#"["control"]"#, SubscribeLanes::Control, false),
            (
                r#"["control","display"]"#,
                SubscribeLanes::ControlAndDisplay,
                true,
            ),
        ] {
            let wire = format!(r#"{{"from":"start","lanes":{wire}}}"#);
            let request = request.clone().with_lanes(lanes);
            assert_eq!(serde_json::to_string(&request).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<LiveSubscribeRequest>(&wire).unwrap(),
                request
            );
            assert_eq!(request.wants_display(), display);
        }
        assert_eq!(
            serde_json::from_str::<SubscribeLanes>(r#"["display","control"]"#).unwrap(),
            SubscribeLanes::ControlAndDisplay
        );
        for wrong in [
            "[]",
            r#"["display"]"#,
            r#"["control","control"]"#,
            r#"["control","words"]"#,
            r#""control""#,
        ] {
            let wire = format!(r#"{{"lanes":{wrong}}}"#);
            assert!(
                serde_json::from_str::<LiveSubscribeRequest>(&wire).is_err(),
                "{wire}"
            );
        }
    }

    #[test]
    fn live_ids_validate_form_and_strict_events_only() {
        assert_eq!(validate_live_id(""), Err(LiveIdError::Length));
        assert_eq!(validate_live_id(&"x".repeat(129)), Err(LiveIdError::Length));
        for id in [" ", "a\nb", "\x7f", "é"] {
            assert_eq!(validate_live_id(id), Err(LiveIdError::Character));
        }
        for id in ["!".to_owned(), "~".repeat(128)] {
            assert_eq!(validate_live_id(&id), Ok(()));
        }
        for kind in [
            "text_delta",
            "reasoning_delta",
            "tool_input_delta",
            "message_started",
        ] {
            let mut wire = serde_json::json!({"type":kind, "live_id":"live-1", "delta":"hi", "tool_call_id":"c1", "part":"p1"});
            if kind == "message_started" {
                wire["mid"] = "m1".into();
            }
            let decoded = LiveEvent::decode_strict(&wire).unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap()["live_id"], "live-1");
            wire["live_id"] = "bad id".into();
            assert!(LiveEvent::decode_strict(&wire)
                .unwrap_err()
                .contains("live_id"));
            // Lenient readers still decode known shapes without validating ids.
            let lenient: LiveEvent = serde_json::from_value(wire).unwrap();
            assert_ne!(lenient, LiveEvent::DisplayReset);
        }
        assert!(LiveEvent::decode_strict(&serde_json::json!({
            "type":"text_delta", "delta":"hi", "mid":"m1", "live_id":"live-1"
        }))
        .is_err());
        assert!(LiveEvent::decode_strict(&serde_json::json!({
            "type":"message_finished", "mid":"m1", "live_id":"live-1"
        }))
        .is_err());
    }

    #[test]
    fn event_vectors_decode_strictly_and_round_trip() {
        let file = vectors::load("live-events.json");
        for case in vectors::cases(&file, "events") {
            let name = case["name"].as_str().unwrap();
            let event =
                LiveEvent::decode_strict(&case["event"]).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(event.type_name(), case["event"]["type"], "{name}");
            assert_eq!(
                serde_json::to_value(&event).unwrap(),
                case["event"],
                "{name}"
            );
        }
        for case in vectors::cases(&file, "frames") {
            let name = case["name"].as_str().unwrap();
            let frame: SubscribeEvent = vectors::round_trip(name, &case["frame"]);
            assert_eq!(frame.seq(), case["seq"].as_u64(), "{name}");
            assert_eq!(
                frame.live_event().map(|e| e.type_name()),
                case["type"].as_str(),
                "{name}"
            );
        }
    }

    #[test]
    fn tool_input_delta_reads_an_optional_name_and_ignores_unknown_members() {
        let delta = ToolInputDelta::new("call-1", "{}", "m1", "0");
        let unnamed = serde_json::to_value(LiveEvent::ToolInputDelta(delta.clone())).unwrap();
        assert!(unnamed.get("tool_name").is_none());

        let named = LiveEvent::ToolInputDelta(delta.with_tool_name("search"));
        let mut wire = serde_json::to_value(&named).unwrap();
        assert_eq!(wire["tool_name"], "search");
        wire["future_member"] = serde_json::json!({"extra": true});
        assert_eq!(LiveEvent::decode_strict(&wire).unwrap(), named);

        let frame: SubscribeEvent =
            serde_json::from_value(serde_json::json!({"kind": "display", "event": wire})).unwrap();
        assert_eq!(frame.live_event(), Some(named));
    }

    #[test]
    fn run_started_names_its_cause_or_none() {
        let file = vectors::load("live-events.json");
        for case in vectors::cases(&file, "run_causes") {
            let name = case["name"].as_str().unwrap();
            let LiveEvent::RunStarted(started) =
                LiveEvent::decode_strict(&case["event"]).unwrap_or_else(|e| panic!("{name}: {e}"))
            else {
                panic!("{name}: not a run_started event");
            };
            assert_eq!(
                started.send_id.as_deref(),
                case["send_id"].as_str(),
                "{name}"
            );
            // A send id is never empty: absence is how "no send" is said.
            assert_ne!(started.send_id.as_deref(), Some(""), "{name}");
            let mut built = RunStarted::new(&started.run_id);
            if let Some(send_id) = &started.send_id {
                built = built.with_send_id(send_id);
            }
            assert_eq!(
                serde_json::to_value(LiveEvent::RunStarted(built)).unwrap(),
                case["event"],
                "{name}"
            );
        }
    }

    /// Each `tool_times` case names a `tool_started` and a `tool_finished`
    /// vector and the times a reader gets from them: the recorded number, or
    /// `None` when the event leaves the member out. The bytes themselves are
    /// pinned by the `events` round trip above.
    #[test]
    fn tool_times_are_recorded_or_left_out() {
        let file = vectors::load("live-events.json");
        let events = vectors::cases(&file, "events");
        let event = |name: &str| {
            let case = events
                .iter()
                .find(|c| c["name"] == name)
                .unwrap_or_else(|| panic!("no event vector named {name}"));
            LiveEvent::decode_strict(&case["event"]).unwrap_or_else(|e| panic!("{name}: {e}"))
        };
        for case in vectors::cases(&file, "tool_times") {
            let name = case["name"].as_str().unwrap();
            let LiveEvent::ToolStarted(started) = event(case["started"].as_str().unwrap()) else {
                panic!("{name}: not a tool_started event");
            };
            let LiveEvent::ToolFinished(finished) = event(case["finished"].as_str().unwrap())
            else {
                panic!("{name}: not a tool_finished event");
            };
            assert_eq!(started.started_at, case["started_at"].as_u64(), "{name}");
            assert_eq!(finished.finished_at, case["finished_at"].as_u64(), "{name}");
            let arguments: Value = serde_json::from_str(&started.arguments).unwrap();
            let built = ToolStarted::new(
                &started.mid,
                &started.tool_call_id,
                &started.name,
                &arguments,
                None,
                case["started_at"].as_u64(),
            );
            assert_eq!(built, started, "{name}");
            let built = ToolFinished::new(
                &finished.mid,
                &finished.tool_call_id,
                &finished.outcome,
                finished.output_bytes,
                case["finished_at"].as_u64(),
            );
            assert_eq!(built, finished, "{name}");
        }
    }

    /// Each `call_identity` event decodes strictly to the members its case
    /// names and round-trips, and the setters rebuild it from the event
    /// without them; an event without them keeps the bytes it had before
    /// the group.
    #[test]
    fn call_identity_events_carry_their_members_or_leave_them_out() {
        let file = vectors::load("call-identity.json");
        for case in vectors::cases(&file, "events") {
            let name = case["name"].as_str().unwrap();
            let event =
                LiveEvent::decode_strict(&case["event"]).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(
                serde_json::to_value(&event).unwrap(),
                case["event"],
                "{name}"
            );
            let (call_key, schema_pin, rebuilt) = match &event {
                LiveEvent::ToolStarted(started) => {
                    let arguments: Value = serde_json::from_str(&started.arguments).unwrap();
                    let mut built = ToolStarted::new(
                        &started.mid,
                        &started.tool_call_id,
                        &started.name,
                        &arguments,
                        None,
                        started.started_at,
                    );
                    if let Some(key) = &started.call_key {
                        built = built.with_call_key(key);
                    }
                    if let Some(pin) = &started.schema_pin {
                        built = built.with_schema_pin(pin);
                    }
                    (
                        &started.call_key,
                        &started.schema_pin,
                        LiveEvent::ToolStarted(built),
                    )
                }
                LiveEvent::ToolFinished(finished) => {
                    let mut built = ToolFinished::new(
                        &finished.mid,
                        &finished.tool_call_id,
                        &finished.outcome,
                        finished.output_bytes,
                        finished.finished_at,
                    );
                    if let Some(key) = &finished.call_key {
                        built = built.with_call_key(key);
                    }
                    if let Some(pin) = &finished.schema_pin {
                        built = built.with_schema_pin(pin);
                    }
                    (
                        &finished.call_key,
                        &finished.schema_pin,
                        LiveEvent::ToolFinished(built),
                    )
                }
                other => panic!("{name}: not a tool event: {other:?}"),
            };
            assert_eq!(call_key.as_deref(), case["call_key"].as_str(), "{name}");
            assert_eq!(schema_pin.as_deref(), case["schema_pin"].as_str(), "{name}");
            assert_eq!(rebuilt, event, "{name}");
        }
    }

    #[test]
    fn an_unknown_or_malformed_event_reads_as_display_reset() {
        let file = vectors::load("live-events.json");
        for case in vectors::cases(&file, "reset_on_read") {
            let name = case["name"].as_str().unwrap();
            assert!(LiveEvent::decode_strict(&case["event"]).is_err(), "{name}");
            let read: LiveEvent = serde_json::from_value(case["event"].clone()).unwrap();
            assert_eq!(read, LiveEvent::DisplayReset, "{name}");
        }
        // A legacy delta, without `mid` and `part`, still decodes.
        let deployed: LiveEvent = serde_json::from_value(serde_json::json!({
            "type": "text_delta", "message_id": "", "delta": "hi"
        }))
        .unwrap();
        assert!(matches!(
            deployed,
            LiveEvent::TextDelta(TextDelta {
                mid: None,
                part: None,
                ..
            })
        ));
    }

    #[test]
    fn subscribe_requests_with_limits_are_strict() {
        let file = vectors::load("live-events.json");
        for case in vectors::cases(&file, "requests") {
            let name = case["name"].as_str().unwrap();
            let request: LiveSubscribeRequest = vectors::round_trip(name, &case["request"]);
            assert_eq!(
                request.limits.is_some(),
                case["limits"].as_bool().unwrap(),
                "{name}"
            );
            // A runner without the group refuses `limits` by name.
            let base = serde_json::from_value::<SubscribeRequest>(case["request"].clone());
            assert_eq!(base.is_err(), request.limits.is_some(), "{name}");
            if let Err(error) = base {
                assert!(error.to_string().contains("limits"), "{name}: {error}");
            }
        }
        for case in vectors::cases(&file, "refused_requests") {
            let name = case["name"].as_str().unwrap();
            let error = serde_json::from_value::<LiveSubscribeRequest>(case["request"].clone())
                .expect_err(name);
            let field = case["field"].as_str().unwrap();
            assert!(error.to_string().contains(field), "{name}: {error}");
        }
        let cut = ToolStarted::new(
            "m1",
            "c1",
            "echo",
            &serde_json::json!({"t": "ééé"}),
            Some(&Limits::new(9, 0, 0)),
            Some(5),
        );
        assert_eq!(
            (cut.arguments.as_str(), cut.arguments_truncated),
            ("{\"t\":\"é", true)
        );
    }
}

#[cfg(test)]
mod refresh_failure_tests {
    use super::*;

    #[test]
    fn session_refresh_failed_control_event_round_trips() {
        let event = LiveEvent::SessionRefreshFailed(SessionRefreshFailed::new(
            "session-a",
            4,
            "host_start_failed",
        ));
        let wire = serde_json::json!({"type":"session_refresh_failed", "session":"session-a",
            "generation":4, "reason":"host_start_failed"});
        assert_eq!(serde_json::to_value(&event).unwrap(), wire);
        assert_eq!(LiveEvent::decode_strict(&wire).unwrap(), event);
        assert_eq!(event.type_name(), event_types::SESSION_REFRESH_FAILED);
        assert_eq!(serde_json::from_value::<LiveEvent>(wire).unwrap(), event);
        assert!(LiveEvent::decode_strict(&serde_json::json!({
            "type":"session_refresh_failed", "session":"session-a", "generation":4
        }))
        .is_err());
    }
}
