//! Checks for loss-free recordings from a subscriber that opted in to block order.

use std::collections::{hash_map::Entry, BTreeMap, HashMap};

use cortexkit_role_llm_runner::{
    display::{DisplayEntry, DisplayPart, ToolCallPart},
    live::{block_kinds as kinds, BlockStarted, LiveEvent, LiveSubscribeRequest, EVENT_FIELD},
    read::ReadMessage,
    subscribe::kinds as lanes,
};
use serde_json::Value;

use crate::{
    cases::{Case, Ending},
    LlmRunnerSubject, RunnerRoute,
};

/// A stream from before the first block through storage, plus reset and attach recordings.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Observation {
    pub frames: Vec<Value>,
    pub stored: StoredMessage,
    pub replays: Vec<Replay>,
}

impl Observation {
    pub fn new(frames: Vec<Value>, stored: StoredMessage, replays: Vec<Replay>) -> Self {
        Self {
            frames,
            stored,
            replays,
        }
    }
}

/// Independent storage observations for an ordered assistant message.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct StoredMessage {
    /// The `session.read` entry with `include_display_facts`.
    pub entry: ReadMessage,
    pub display: DisplayEntry,
    /// Native stored part keys, in order, including parts the row omits.
    pub part_keys: Vec<String>,
}

impl StoredMessage {
    pub fn new(entry: ReadMessage, display: DisplayEntry, part_keys: Vec<String>) -> Self {
        Self {
            entry,
            display,
            part_keys,
        }
    }
}

/// A single step just before and just after a reset or attach cut.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Replay {
    /// The original subscriber's frames through the cut.
    pub before: Vec<Value>,
    /// Only the snapshot: optional replayed control, display reset, then display
    /// announcements and coalesced deltas through the end of the snapshot.
    pub snapshot: Vec<Value>,
    pub source: ReplaySource,
    /// Storage facts observed before the reset or attach, not after it.
    pub stored: Option<StoredMessage>,
}

impl Replay {
    pub fn new(before: Vec<Value>, snapshot: Vec<Value>, source: ReplaySource) -> Self {
        Self {
            before,
            snapshot,
            source,
            stored: None,
        }
    }

    pub fn with_stored(mut self, stored: StoredMessage) -> Self {
        self.stored = Some(stored);
        self
    }
}

/// How the display snapshot was requested and what preceded it.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum ReplaySource {
    Reset {
        /// Independently observed provider or host withdrawal of the live words.
        /// The runner sending `display_reset` is not evidence of withdrawal.
        words_withdrawn: bool,
    },
    LiveAttach {
        /// The number of durable control frames before the display snapshot.
        replayed_control: usize,
    },
}

pub(crate) async fn run<S>(case: &Case<'_, S>, name: &str) -> Result<Ending, String>
where
    S: LlmRunnerSubject,
    S::Route: RunnerRoute,
{
    let request = LiveSubscribeRequest::default().with_block_order(true);
    let Some(observed) = case
        .subject
        .block_order_observation(case.handle.inner(), request)
        .await
        .map_err(|e| format!("block_order_observation: {e}"))?
    else {
        return Ok(Ending::Inapplicable(
            "block_order_observation: the adapter cannot record ordered streams".into(),
        ));
    };
    match name {
        "block_order_announcements" => {
            let messages = record(&observed.frames, 0)?;
            if !messages
                .values()
                .any(|message| message.ordered == Some(true))
            {
                return Err("rule 5: the fixture did not announce any ordered blocks".into());
            }
        }
        "block_order_storage" => check_storage(&observed.frames, &observed.stored)?,
        "block_order_reset_and_attach" => {
            for replay in &observed.replays {
                check_replay(replay)?;
            }
            let resets_stored_messages = case.subject.resets_stored_messages();
            let resets_unstored_messages = case.subject.resets_unstored_messages();
            let recorded_reset = |stored: bool| {
                observed.replays.iter().any(|replay| {
                    matches!(replay.source, ReplaySource::Reset { .. })
                        && replay.stored.is_some() == stored
                })
            };
            let recorded_stored_reset = recorded_reset(true);
            let recorded_unstored_reset = recorded_reset(false);
            for (recorded, kind) in [
                (
                    recorded_unstored_reset || !resets_unstored_messages,
                    "unstored reset",
                ),
                (
                    recorded_stored_reset || !resets_stored_messages,
                    "stored reset",
                ),
                (
                    observed
                        .replays
                        .iter()
                        .any(|replay| matches!(replay.source, ReplaySource::LiveAttach { .. })),
                    "live attach",
                ),
            ] {
                if !recorded {
                    return Err(format!("rule 8: no {kind} snapshot was recorded"));
                }
            }
            let mut inapplicable = Vec::new();
            for (resets, recorded, kind, article) in [
                (
                    resets_unstored_messages,
                    recorded_unstored_reset,
                    "unstored",
                    "an",
                ),
                (resets_stored_messages, recorded_stored_reset, "stored", "a"),
            ] {
                if resets {
                    continue;
                }
                if recorded {
                    return Err(format!("rule 8: recorded {article} {kind} reset despite the adapter declaring that the runner never resets {article} {kind} message"));
                }
                inapplicable.push(format!("rule 8: {kind}-reset leg: the adapter declares that the runner never resets {article} {kind} message"));
            }
            if !inapplicable.is_empty() {
                return Ok(Ending::PassedWithInapplicableRule(inapplicable.join("; ")));
            }
        }
        _ => return Err(format!("unknown block order check {name}")),
    }
    Ok(Ending::Passed)
}

fn decode(frame: &Value) -> Result<LiveEvent, String> {
    let wire = frame
        .get(EVENT_FIELD)
        .ok_or("a stream frame has no event")?;
    let event = LiveEvent::decode_strict(wire)?;
    if matches!(event, LiveEvent::DisplayGap(_)) {
        return Err("a block order recording must not contain a display_gap".into());
    }
    let lane = match event {
        LiveEvent::BlockStarted(_)
        | LiveEvent::TextDelta(_)
        | LiveEvent::ReasoningDelta(_)
        | LiveEvent::ToolInputDelta(_)
        | LiveEvent::DisplayReset => lanes::DISPLAY,
        LiveEvent::MessageStarted(_)
        | LiveEvent::MessageFinished(_)
        | LiveEvent::ToolStarted(_) => lanes::CONTROL,
        _ => return Ok(event),
    };
    if frame.get("kind").and_then(Value::as_str) != Some(lane) {
        return Err(format!("{} was sent on the wrong lane", event.type_name()));
    }
    Ok(event)
}

#[derive(Default)]
struct Message {
    ordered: Option<bool>,
    finished: bool,
    replaying_stored: bool,
    saw_unordered_tool: bool,
    blocks: BTreeMap<u32, BlockStarted>,
    parts: HashMap<String, u32>,
    keys_by_order: HashMap<u32, String>,
}

impl Message {
    fn announce(&mut self, block: BlockStarted) -> Result<(), String> {
        if self.ordered == Some(false) {
            return Err("rules 2 and 5: block_started mixed with unordered deltas".into());
        }
        if self.saw_unordered_tool {
            return Err("rule 6: live tool_started preceded the ordered message's announcements without an order".into());
        }
        if self.finished && !self.replaying_stored {
            return Err(
                "rules 4 and 8: a new announcement followed message_finished without a reset"
                    .into(),
            );
        }
        let valid = if self.replaying_stored {
            self.blocks
                .last_key_value()
                .is_none_or(|(last, _)| *last < block.order)
        } else {
            self.blocks.len() == block.order as usize
        };
        if !valid {
            return Err(format!(
                "rule 5: announcement order {} is repeated or out of sequence",
                block.order
            ));
        }
        self.ordered = Some(true);
        self.blocks.insert(block.order, block);
        Ok(())
    }

    fn delta(&mut self, part: Option<String>, order: Option<u32>) -> Result<(), String> {
        match (self.ordered, order) {
            (Some(false), Some(_)) | (Some(true), None) => {
                return Err("rules 2 and 5: ordered and unordered deltas mixed".into());
            }
            (_, None) => self.ordered = Some(false),
            (_, Some(order)) => {
                if !self.blocks.contains_key(&order) {
                    return Err(format!(
                        "rules 5 and 6: delta before announcement of order {order}"
                    ));
                }
                if let Some(part) = part {
                    if self
                        .parts
                        .insert(part.clone(), order)
                        .is_some_and(|earlier| earlier != order)
                    {
                        return Err("rule 6: a part's delta changed order".into());
                    }
                    if self
                        .keys_by_order
                        .insert(order, part.clone())
                        .is_some_and(|key| key != part)
                    {
                        return Err("rule 6: different parts streamed under the same order".into());
                    }
                }
            }
        }
        Ok(())
    }
}

type Messages = HashMap<String, Message>;

fn message_key(mid: Option<String>, live_id: Option<String>) -> Result<String, String> {
    mid.or(live_id)
        .ok_or_else(|| "display frame has neither mid nor live_id".into())
}

fn frame_event(messages: &mut Messages, event: LiveEvent, replayed: bool) -> Result<(), String> {
    match event {
        LiveEvent::MessageStarted(start) => {
            if let Some(id) = start.live_id {
                if let Some(state) = messages.remove(&id) {
                    messages.insert(start.mid, state);
                }
            }
        }
        LiveEvent::MessageFinished(end) => messages.entry(end.mid).or_default().finished = true,
        LiveEvent::BlockStarted(block) => {
            let key = message_key(block.mid.clone(), block.live_id.clone())?;
            messages.entry(key).or_default().announce(block)?;
        }
        LiveEvent::TextDelta(d) | LiveEvent::ReasoningDelta(d) => {
            messages
                .entry(message_key(d.mid, d.live_id)?)
                .or_default()
                .delta(d.part, d.order)?;
        }
        LiveEvent::ToolInputDelta(d) => {
            messages
                .entry(message_key(d.mid, d.live_id)?)
                .or_default()
                .delta(d.part, d.order)?;
        }
        LiveEvent::ToolStarted(call) if !replayed => {
            let message = messages.get(&call.mid);
            match call.order {
                Some(order) => {
                    let block = message.and_then(|m| m.blocks.get(&order)).ok_or_else(|| {
                        format!("rule 6: live tool_started before announcement of order {order}")
                    })?;
                    if block.kind != kinds::TOOL_CALL
                        || block
                            .tool_call_id
                            .as_ref()
                            .is_some_and(|id| id != &call.tool_call_id)
                        || block.name.as_ref().is_some_and(|name| name != &call.name)
                    {
                        return Err(
                            "rule 6: live tool_started does not match its announced call".into(),
                        );
                    }
                }
                None if message.is_some_and(|m| m.ordered == Some(true)) => {
                    return Err(
                        "rule 6: live tool_started has no order on an ordered message".into(),
                    );
                }
                None => messages.entry(call.mid).or_default().saw_unordered_tool = true,
            }
        }
        LiveEvent::DisplayReset => {
            for message in messages.values_mut() {
                message.blocks.clear();
                message.parts.clear();
                message.keys_by_order.clear();
                message.replaying_stored = message.finished;
            }
        }
        _ => {}
    }
    Ok(())
}

fn record(frames: &[Value], replayed_control: usize) -> Result<Messages, String> {
    if replayed_control > frames.len() {
        return Err("replayed control prefix exceeds the recording".into());
    }
    let mut messages = Messages::new();
    for (index, frame) in frames.iter().enumerate() {
        let replayed = index < replayed_control;
        if replayed && frame.get("kind").and_then(Value::as_str) != Some(lanes::CONTROL) {
            return Err("replayed control prefix contains a non-control frame".into());
        }
        frame_event(&mut messages, decode(frame)?, replayed)?;
    }
    Ok(messages)
}

/// Check per-message announcement and delta order. The prefix count excludes
/// durable attach/cursor replay from live `tool_started` ordering checks.
pub fn check_announcement_order(frames: &[Value], replayed_control: usize) -> Result<(), String> {
    record(frames, replayed_control).map(|_| ())
}

fn part_kind(part: Option<&DisplayPart>) -> &'static str {
    match part {
        Some(DisplayPart::Text(_)) => kinds::TEXT,
        Some(DisplayPart::Reasoning(_)) => kinds::REASONING,
        Some(DisplayPart::ToolCall(_)) => kinds::TOOL_CALL,
        Some(DisplayPart::ToolResult(_)) => kinds::TOOL_RESULT,
        Some(DisplayPart::File(_)) => kinds::FILE,
        _ => kinds::OTHER,
    }
}

impl StoredMessage {
    fn parts(&self) -> Result<impl Iterator<Item = (u32, &str, Option<&DisplayPart>)>, String> {
        let keys: Vec<_> = self.part_keys.iter().map(String::as_str).collect();
        if self.entry.mid != self.display.mid {
            return Err("the read entry and display row name different messages".into());
        }
        if self.entry.part_orders.is_empty() {
            return Err("the ordered read entry has no part_orders".into());
        }
        self.entry
            .check_part_orders(&self.display.row.role, &keys)?;
        let mut projected = HashMap::new();
        for part in &self.display.row.parts {
            let key = part.part();
            if !keys.contains(&key) {
                continue;
            }
            match projected.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(part);
                }
                // The first display part represents the block. The inline
                // result carries its files rather than projecting them separately.
                Entry::Occupied(slot) => match (*slot.get(), part) {
                    (DisplayPart::ToolCall(call), DisplayPart::ToolResult(result)) => {
                        if call.tool_call_id != result.tool_call_id {
                            return Err(format!(
                                "inline tool result for stored part {key:?} has tool_call_id {:?}, expected {:?}",
                                result.tool_call_id, call.tool_call_id
                            ));
                        }
                    }
                    (first, _) => {
                        return Err(format!(
                            "the display row repeats stored part key {key:?} with {} after {}; only a tool call's inline result may reuse its key",
                            part_kind(Some(part)),
                            part_kind(Some(first))
                        ));
                    }
                },
            }
        }
        Ok(self.entry.part_orders.iter().map(move |fact| {
            (
                fact.order,
                fact.part.as_str(),
                projected.get(fact.part.as_str()).copied(),
            )
        }))
    }
}

fn agrees_with_part(block: &BlockStarted, part: Option<&DisplayPart>) -> Result<(), String> {
    if block.kind != part_kind(part) {
        return Err(format!(
            "order {} has a different kind in the display row",
            block.order
        ));
    }
    if let Some(DisplayPart::ToolCall(call)) = part {
        if block
            .tool_call_id
            .as_ref()
            .is_some_and(|id| id != &call.tool_call_id)
            || block.name.as_ref().is_some_and(|name| name != &call.name)
        {
            return Err(format!(
                "order {} has a different tool_call_id or name in the display row",
                block.order
            ));
        }
    }
    Ok(())
}

/// By `message_finished`, the stored orders must be an ascending subsequence
/// of the announced blocks, with kinds matching the row by stored part key.
pub fn check_storage(frames: &[Value], stored: &StoredMessage) -> Result<(), String> {
    storage(frames, stored).map_err(|why| format!("rule 7: {why}"))
}

fn storage(frames: &[Value], stored: &StoredMessage) -> Result<(), String> {
    let mid = &stored.entry.mid;
    let mut through_finish = Messages::new();
    let mut finished = false;
    let mut calls = Vec::new();
    for frame in frames {
        let event = decode(frame)?;
        if let LiveEvent::ToolStarted(call) = &event {
            if &call.mid == mid {
                calls.push(call.clone());
            }
        }
        if !finished {
            finished = matches!(&event, LiveEvent::MessageFinished(end) if &end.mid == mid);
            frame_event(&mut through_finish, event, false)?;
        }
    }
    if !finished {
        return Err("the recording never finished the stored message".into());
    }
    let message = &through_finish[mid];
    let mut tool_orders: HashMap<&str, (u32, &ToolCallPart)> = HashMap::new();
    for (order, key, part) in stored.parts()? {
        let block = message.blocks.get(&order).ok_or_else(|| {
            format!("stored order {order} was not announced before message_finished")
        })?;
        agrees_with_part(block, part)?;
        if message
            .parts
            .get(key)
            .is_some_and(|announced| *announced != order)
        {
            return Err(format!("stored part {key} changed its streamed order"));
        }
        if let Some(DisplayPart::ToolCall(call)) = part {
            tool_orders.insert(&call.tool_call_id, (order, call));
        }
    }
    for call in &calls {
        if !tool_orders
            .get(call.tool_call_id.as_str())
            .is_some_and(|(order, part)| call.order == Some(*order) && call.name == part.name)
        {
            return Err(format!(
                "rule 6: tool_started does not match the stored order of {}",
                call.tool_call_id
            ));
        }
    }
    Ok(())
}

/// Check a reset or live-attach snapshot of a single ordered message. The
/// original recording and the read facts let the check distinguish a dropped
/// announcement from an empty block that never streamed a delta.
pub fn check_replay(replay: &Replay) -> Result<(), String> {
    check_snapshot(replay).map_err(|why| format!("rule 8: {why}"))
}

fn check_snapshot(replay: &Replay) -> Result<(), String> {
    let mut messages = record(&replay.before, 0)?;
    let mut ordered = messages
        .iter()
        .filter(|(_, message)| message.ordered == Some(true));
    let (key, before) = ordered
        .next()
        .ok_or("the original recording has no ordered message")?;
    if ordered.next().is_some() {
        return Err("a snapshot fixture must isolate one ordered message".into());
    }
    let key = key.clone();
    let expected: Vec<_> = before.blocks.values().cloned().collect();
    let prefix = match replay.source {
        ReplaySource::Reset { words_withdrawn } => {
            if !words_withdrawn {
                return Err(
                    "display_reset did not withdraw the ordered message's earlier words".into(),
                );
            }
            0
        }
        ReplaySource::LiveAttach { replayed_control } => replayed_control,
    };
    if before.finished && replay.stored.is_none() {
        return Err("a stored snapshot requires the read entry and display row".into());
    }
    if let Some(stored) = &replay.stored {
        if stored.entry.mid != key {
            return Err("snapshot storage facts name a different message".into());
        }
        messages
            .get_mut(&key)
            .expect("message was observed")
            .finished = true;
    }
    let (control, display) = replay
        .snapshot
        .split_at_checked(prefix)
        .ok_or("snapshot is missing display replay")?;
    for frame in control {
        if frame.get("kind").and_then(Value::as_str) != Some(lanes::CONTROL) {
            return Err("a display frame preceded the attach snapshot".into());
        }
        frame_event(&mut messages, decode(frame)?, true)?;
    }
    let (reset, rest) = display
        .split_first()
        .ok_or("snapshot is missing display_reset")?;
    let reset = decode(reset)?;
    if !matches!(reset, LiveEvent::DisplayReset) {
        return Err("snapshot must start with display_reset after control replay".into());
    }
    frame_event(&mut messages, reset, false)?;
    let mut saw_delta = false;
    for frame in rest {
        let event = decode(frame)?;
        match event {
            LiveEvent::BlockStarted(_) if saw_delta => {
                return Err("snapshot sent a delta before all block announcements".into());
            }
            LiveEvent::BlockStarted(_) => {}
            LiveEvent::TextDelta(_)
            | LiveEvent::ReasoningDelta(_)
            | LiveEvent::ToolInputDelta(_) => {
                saw_delta = true;
            }
            other => {
                return Err(format!(
                    "snapshot contained something other than an announcement or delta: {} on the {} lane after display_reset",
                    other.type_name(),
                    frame.get("kind").and_then(Value::as_str).unwrap_or("unnamed"),
                ))
            }
        }
        frame_event(&mut messages, event, false)?;
    }
    if messages
        .iter()
        .any(|(id, m)| id != &key && (m.ordered.is_some() || !m.blocks.is_empty()))
    {
        return Err("snapshot frames changed message identity".into());
    }
    let message = messages
        .get(&key)
        .ok_or("snapshot changed message identity")?;
    let blocks = &message.blocks;
    if let Some(stored) = &replay.stored {
        if blocks.len() != stored.entry.part_orders.len() {
            return Err("snapshot did not announce exactly the stored orders".into());
        }
        for (order, key, part) in stored.parts()? {
            let block = blocks
                .get(&order)
                .ok_or("snapshot changed a stored order")?;
            agrees_with_part(block, part)?;
            if message
                .keys_by_order
                .get(&order)
                .is_some_and(|streamed| streamed != key)
            {
                return Err("snapshot used a stored order for the wrong part's delta".into());
            }
        }
    } else if matches!(replay.source, ReplaySource::LiveAttach { .. })
        && (blocks.len() != expected.len()
            || expected.iter().any(|prior| {
                !blocks.get(&prior.order).is_some_and(|block| {
                    block.kind == prior.kind
                        && prior
                            .tool_call_id
                            .as_ref()
                            .is_none_or(|id| block.tool_call_id.as_ref() == Some(id))
                        && prior
                            .name
                            .as_ref()
                            .is_none_or(|name| block.name.as_ref() == Some(name))
                })
            }))
    {
        return Err("attach snapshot changed or omitted earlier announcements".into());
    }
    Ok(())
}
