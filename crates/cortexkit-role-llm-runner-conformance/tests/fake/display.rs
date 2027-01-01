//! Display rows and live events of the durable-log fake: the
//! `history_display` and `live_events` groups.
//!
//! Sessions the display and provider-descriptor cases mint
//! (`cf-display` and `cf-descriptor-provider`)
//! default to `anthropic-messages` and can use other shared profiles to
//! exercise their projections. Other sessions keep the fake's own schema.
use super::*;
use cortexkit_role_llm_runner::{
    display::{
        self as display_rows, DisplayEntry, DisplayPage, DisplayPart, DisplayRow, Limits,
        APP_LIMITS,
    },
    history::{HistoryEntry, HistoryPage},
    live::{
        self, LiveEvent, LiveSubscribeRequest, MessageEvent, RunEnded, RunStarted, TextDelta,
        ToolFinished, ToolInputDelta, ToolStarted,
    },
    subscribe::{kinds, SubscribeEvent},
};

/// Whether `session` serves bodies in a shared profile.
pub(super) fn profiled(session: &str) -> bool {
    session.starts_with("cf-display")
        || session.starts_with("cf-descriptor-provider")
        || session.starts_with("cf-part-edit")
}

/// Whether `session` serves `gemini-steps` bodies when the gemini profile
/// defect is set. Media cases mint `cf-media` sessions, so include those too
/// for the kit's media checks to read steps of this profile.
pub(super) fn gemini_steps_profiled(session: &str, defects: &Defects) -> bool {
    defects.display_gemini_steps_profile
        && (profiled(session)
            || session.starts_with("cf-media-")
            || session.starts_with("cf-descriptor-largest-first-")
            || session.starts_with("cf-tool-media-params-"))
}

/// Whether the fake stores `session`'s intermediate bodies in the Anthropic
/// block shape that `gemini_steps_body` and the other profile encoders convert.
pub(super) fn anthropic_shaped(session: &str, defects: &Defects) -> bool {
    profiled(session) || gemini_steps_profiled(session, defects)
}

/// The `anthropic-messages` body of an assistant step from the fake's parts.
pub(super) fn anthropic_assistant(parts: &Value) -> Value {
    let blocks: Vec<Value> = parts
        .as_array()
        .into_iter()
        .flatten()
        .map(|part| match part["type"].as_str() {
            Some("reasoning") => {
                json!({ "type": "thinking", "thinking": part["text"], "signature": "fake" })
            }
            Some("tool_call") => json!({ "type": "tool_use", "id": part["id"],
                                         "name": part["tool"], "input": part["arguments"] }),
            _ => json!({ "type": "text", "text": part["text"] }),
        })
        .collect();
    json!({ "role": "assistant", "content": blocks })
}

/// A tool result's text: a string result as it is, any other as compact
/// JSON.
pub(super) fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        other => large::encoded(other),
    }
}

/// The message holding the call `key`, and the name of the tool it calls.
fn call_holder(sess: &Sess, key: &str) -> (String, String) {
    let Some(message) = sess
        .messages
        .iter()
        .find(|m| m.calls.iter().any(|k| k == key))
    else {
        return (String::new(), SCRIPTED_TOOL.to_owned());
    };
    let id = sess
        .calls
        .get(key)
        .map(|c| c.tool_call_id.as_str())
        .unwrap_or_default();
    let parts = message.body["parts"]
        .as_array()
        .or_else(|| message.body["content"].as_array());
    let name = parts
        .into_iter()
        .flatten()
        .find(|part| part["id"] == id)
        .and_then(|part| part["tool"].as_str().or_else(|| part["name"].as_str()))
        .unwrap_or(SCRIPTED_TOOL);
    (message.mid.clone(), name.to_owned())
}

/// The carrier recorded for an imported call, with the fake's identity faults.
pub(super) fn call_carrier(world: &World, sess: &Sess, key: &str) -> Option<String> {
    let carrier = sess.calls.get(key)?.call_carrier.clone();
    if world.defects.call_identity_drops_carrier {
        None
    } else if carrier.is_none() && world.defects.call_identity_own_carrier {
        Some("conformance-runner".into())
    } else {
        carrier
    }
}

/// The `call_key` and `schema_pin` a display entry of call `key` carries on
/// a runner declaring `call_identity`, with the fake's deliberate breaks.
/// `live` is set for a live tool event and clear for a display history row,
/// so a break can hit one surface and leave the other right, as a runner
/// whose two code paths disagree would.
fn call_identity(
    world: &World,
    session: &str,
    sess: &Sess,
    key: &str,
    live: bool,
) -> (Option<String>, Option<String>) {
    let defects = &world.defects;
    let Some(call) = sess.calls.get(key) else {
        return (None, None);
    };
    let shown_key = if defects.call_identity_omits_key
        || (live && defects.call_identity_live_omits_key)
    {
        None
    } else if defects.call_identity_swaps_keys || (live && defects.call_identity_live_swaps_keys) {
        let siblings = sess
            .messages
            .iter()
            .find(|m| m.calls.iter().any(|k| k == key))
            .map(|m| m.calls.clone())
            .unwrap_or_default();
        siblings
            .into_iter()
            .find(|k| k != key)
            .or_else(|| Some(key.to_owned()))
    } else {
        Some(key.to_owned())
    };
    let pin = if call.denied {
        (defects.call_identity_pin_on_denied || (live && defects.call_identity_live_pin_on_denied))
            .then(|| world.catalog_pin(session))
    } else if call.intent && defects.call_identity_pin_from_catalog {
        Some(world.catalog_pin(session))
    } else {
        call.schema_pin.clone()
    };
    (shown_key, pin)
}

/// The stored live event's member naming the call it is about, which the
/// fake removes before serving the event.
const EVENT_CALL_KEY: &str = "fake_call_key";

/// Record the typed live events the record just applied maps onto: the
/// run's start and end, a call's start and finish, and every message it
/// wrote, each started then finished.
pub(super) fn live_events(
    sess: &mut Sess,
    kind: &str,
    record: &Value,
    before: &BTreeSet<String>,
    world: &World,
) {
    let defects = &world.defects;
    let index = sess.events.len() - 1;
    let at = record["at"].as_u64();
    let mut out: Vec<Value> = Vec::new();
    let event = |e: LiveEvent| serde_json::to_value(e).expect("events serialize");
    match kind {
        "order_delivered" if defects.notices != Some("event") => {
            if let Some(queued) = record["id"].as_str().and_then(|id| sess.ordered.get(id)) {
                for message in &sess.messages {
                    for ride in message
                        .notices
                        .iter()
                        .filter(|ride| ride.send_id == queued.send_id)
                    {
                        let mut delivered = live::NoticeDelivered::new(
                            &message.mid,
                            ride.part,
                            message.body["call_key"].as_str().unwrap(),
                            &ride.send_id,
                            &ride.sender,
                        )
                        .with_text(&ride.text);
                        delivered.speaks_for = ride.speaks_for.clone();
                        if ride.delivered_as != "tool_result" {
                            delivered.delivered_as = Some(ride.delivered_as.clone());
                        }
                        out.push(event(LiveEvent::NoticeDelivered(delivered)));
                    }
                }
            }
        }
        "send" if record["no_run"] != json!(true) => {
            if let Some(run_id) = record["run_id"].as_str().filter(|id| !id.is_empty()) {
                // A run a send started names that send; a host turn has none.
                let mut started = RunStarted::new(run_id);
                if let Some(cause) = record["cause"].as_str() {
                    started = started.with_send_id(cause);
                }
                if let Some(stamp) = super::rich_ui::run_stamp(defects, sess, run_id) {
                    started = started.with_rich_ui(stamp);
                }
                if defects.reply_method != Some(("reply_method_run_started", "omit_run_started")) {
                    started.reply_method = sess.change.applied_reply_method;
                }
                if super::turn_end_stamp::fault(world) != Some("omit_run_started") {
                    started.turn_end_word = super::turn_end_stamp::in_force(world, sess);
                }
                out.push(event(LiveEvent::RunStarted(started)));
            }
        }
        "change_applied" => {
            if record["reply_method_changed"] == true {
                let method = serde_json::from_value(record["reply_method"].clone()).unwrap();
                out.push(event(LiveEvent::ReplyMethodChanged(
                    live::ReplyMethodChanged::new(method),
                )));
            }
            if record["turn_end_word_changed"] == true {
                let stamp = super::turn_end_stamp::stamp(record["turn_end_word"].as_str());
                out.push(event(LiveEvent::TurnEndWordChanged(
                    live::TurnEndWordChanged::new(stamp),
                )));
            }
            if record["rich_ui_changed"] == true {
                let stamp = serde_json::from_value(record["rich_ui"].clone()).unwrap();
                out.push(event(LiveEvent::RichUiChanged(live::RichUiChanged::new(
                    stamp,
                ))));
            }
        }
        "intent" => {
            let key = record["call_key"].as_str().unwrap_or_default();
            if let Some(call) = sess.calls.get(key) {
                let (mid, name) = call_holder(sess, key);
                // The arguments are cut per subscription, so the whole value
                // is kept here beside the event.
                let mut started = event(LiveEvent::ToolStarted(ToolStarted::new(
                    mid,
                    &call.tool_call_id,
                    name,
                    &call.arguments,
                    None,
                    at,
                )));
                started["arguments_value"] = call.arguments.clone();
                started[EVENT_CALL_KEY] = json!(key);
                out.push(started);
            }
        }
        "result" if !defects.live_tool_finished_missing => {
            let key = record["call_key"].as_str().unwrap_or_default();
            if let Some(call) = sess.calls.get(key) {
                let (mid, _) = call_holder(sess, key);
                let outcome = if record["call_outcomes"] == true {
                    call_outcomes::outcome(record)
                } else if call.denied {
                    live::tool_outcomes::DENIED
                } else {
                    live::tool_outcomes::OK
                };
                let mut finished = event(LiveEvent::ToolFinished(ToolFinished::new(
                    mid,
                    &call.tool_call_id,
                    outcome,
                    result_text(&record["content"]).len() as u64,
                    at,
                )));
                finished[EVENT_CALL_KEY] = json!(key);
                out.push(finished);
            }
        }
        "legacy_call" => {
            // The stored call has no recorded times, so its events carry
            // none, unless the defect stamps the replay's own time on both.
            let invented = at.filter(|_| defects.live_tool_time_invented);
            let key = record["call_key"].as_str().unwrap_or_default();
            if let Some(call) = sess.calls.get(key) {
                let (mid, name) = call_holder(sess, key);
                let mut started = event(LiveEvent::ToolStarted(ToolStarted::new(
                    &mid,
                    &call.tool_call_id,
                    name,
                    &call.arguments,
                    None,
                    invented,
                )));
                started["arguments_value"] = call.arguments.clone();
                if call.call_carrier.is_some() {
                    started[EVENT_CALL_KEY] = json!(key);
                }
                out.push(started);
                if !defects.live_tool_finished_missing {
                    let mut finished = event(LiveEvent::ToolFinished(ToolFinished::new(
                        mid,
                        &call.tool_call_id,
                        live::tool_outcomes::OK,
                        result_text(&record["content"]).len() as u64,
                        invented,
                    )));
                    if call.call_carrier.is_some() {
                        finished[EVENT_CALL_KEY] = json!(key);
                    }
                    out.push(finished);
                }
            }
        }
        _ => {}
    }
    for message in sess.messages.iter().filter(|m| !before.contains(&m.mid)) {
        out.push(event(LiveEvent::MessageStarted(MessageEvent::new(
            &message.mid,
        ))));
        out.push(event(LiveEvent::MessageFinished(MessageEvent::new(
            &message.mid,
        ))));
    }
    if kind == "terminal" && !defects.live_run_finished_missing {
        out.push(event(LiveEvent::RunFinished(RunEnded::new(
            record["run_id"].as_str().unwrap_or_default(),
            record["state"].as_str().unwrap_or_default(),
        ))));
    }
    sess.live.extend(out.into_iter().map(|e| (index, e)));
}

/// The row of a body in the fake's own schema.
fn own_row(body: &Value, limits: Option<&Limits>) -> DisplayRow {
    let role = body["role"].as_str().unwrap_or("unknown");
    let cut = |text: String, bound: Option<u64>| match bound {
        Some(bound) => display_rows::cut(&text, bound),
        None => (text, false),
    };
    let mut parts: Vec<Value> = Vec::new();
    if let Some(text) = body["text"].as_str() {
        parts.push(json!({ "type": "text", "part": "0", "text": text }));
    }
    for (index, part) in body["parts"].as_array().into_iter().flatten().enumerate() {
        let key = index.to_string();
        match part["type"].as_str() {
            Some("tool_call") => {
                let (arguments, truncated) = cut(
                    part["arguments"].to_string(),
                    limits.map(|l| l.arguments_bytes),
                );
                parts.push(
                    json!({ "type": "tool_call", "part": key, "tool_call_id": part["id"],
                                   "name": part["tool"], "arguments": arguments,
                                   "arguments_truncated": truncated }),
                );
            }
            Some(kind @ ("text" | "reasoning")) => {
                parts.push(json!({ "type": kind, "part": key, "text": part["text"] }))
            }
            other => parts.push(json!({ "type": "other", "part": key, "kind": other })),
        }
    }
    if role == "tool" && !body["parts"].is_array() {
        let (content, truncated) = cut(
            result_text(&body["content"]),
            limits.map(|l| l.result_bytes),
        );
        // A cut result's row names the model's call id, as the cut cases
        // look it up; other rows keep the fake's call key.
        let id = if body.get("cut").is_some() {
            body["tool_call_id"].as_str()
        } else {
            body["call_key"]
                .as_str()
                .or_else(|| body["tool_call_id"].as_str())
        };
        parts.push(
            json!({ "type": "tool_result", "part": "0", "tool_call_id": id.unwrap_or_default(),
                           "content": content, "truncated": truncated, "cut": body.get("cut") }),
        );
    }
    let parts: Vec<DisplayPart> = parts
        .into_iter()
        .map(|part| serde_json::from_value(part).expect("display parts decode"))
        .collect();
    DisplayRow::new(role, parts)
}

/// Keep exactly `bound` bytes of `text`, splitting a character when the
/// bound falls inside one: the cut a display case must catch.
fn lossy(text: &str, bound: u64) -> String {
    let end = (bound as usize).min(text.len());
    String::from_utf8_lossy(&text.as_bytes()[..end]).into_owned()
}

fn fake_profile_body(m: &Msg, session: &str, defects: &Defects) -> Value {
    let mut body = m.body.clone();
    if anthropic_shaped(session, defects) {
        if defects.display_pi_profile {
            body = pi_body(&m.mid, &body);
        } else if defects.display_opencode_v2_profile {
            body = opencode_v2_body(&m.mid, &body);
        } else if defects.display_gemini_steps_profile {
            body = gemini_steps_body(&m.mid, &body, defects);
        }
    }
    body
}

/// The served `message` body with reasoning kept outside it removed, and the
/// matching `display_reasoning` blocks in reply order. Shared by
/// `read_message` and display rows so their bodies and positions never drift.
pub(super) fn display_reasoning_body_and_blocks(
    m: &Msg,
    session: &str,
    defects: &Defects,
) -> (
    Value,
    Vec<cortexkit_role_llm_runner::read::DisplayReasoning>,
) {
    use cortexkit_role_llm_runner::read::DisplayReasoning;

    let mut body = fake_profile_body(m, session, defects);
    let mut blocks: Vec<DisplayReasoning> = Vec::new();
    let enabled = defects.display_reasoning.is_some();
    let gemini = profiled(session)
        && !defects.display_pi_profile
        && !defects.display_opencode_v2_profile
        && defects.display_gemini_steps_profile;
    let anthropic = profiled(session)
        && !defects.display_pi_profile
        && !defects.display_opencode_v2_profile
        && !defects.display_gemini_steps_profile;

    let mut stored_count = 0_usize;
    if enabled && m.body["role"] == "assistant" && (gemini || anthropic) {
        if gemini {
            let parts = body["parts"].as_array().cloned().unwrap_or_default();
            let mut kept = Vec::new();
            let mut texts = Vec::new();
            for part in parts {
                if part["thought"] == json!(true) {
                    if let Some(text) = part["text"].as_str() {
                        texts.push(text.to_owned());
                    }
                } else {
                    kept.push(part);
                }
            }
            stored_count = kept.len();
            body["parts"] = json!(kept);
            if !texts.is_empty() {
                blocks.push(DisplayReasoning::new("thought", 0, texts.join("\n")));
            }
        } else {
            let content = body["content"].as_array().cloned().unwrap_or_default();
            let mut kept = Vec::new();
            for block in content {
                if block["type"] == "thinking" {
                    if let Some(text) = block["thinking"].as_str().filter(|t| !t.is_empty()) {
                        blocks.push(DisplayReasoning::new(
                            format!("left_out:{}", blocks.len()),
                            kept.len() as u32,
                            text.to_owned(),
                        ));
                        continue;
                    }
                }
                kept.push(block);
            }
            stored_count = kept.len();
            body["content"] = json!(kept);
        }
    } else if enabled {
        stored_count = body
            .get("parts")
            .or_else(|| body.get("content"))
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
    }

    if let Some(mode) = defects.display_reasoning {
        let is_assistant = m.body["role"] == "assistant" && (gemini || anthropic);
        if mode == "on_user" && m.body["role"] == "user" && (gemini || anthropic) {
            blocks = vec![DisplayReasoning::new(
                "left_out:0",
                0,
                "An invented reasoning block on a non-reply entry.",
            )];
        } else if is_assistant {
            match mode {
                "empty_text" => {
                    if blocks.is_empty() {
                        blocks.push(DisplayReasoning::new("left_out:0", 0, "fallback text"));
                    }
                    blocks[0].text = String::new();
                }
                "stored_part_key" => {
                    if blocks.is_empty() {
                        blocks.push(DisplayReasoning::new("thought", 0, "fallback text"));
                    }
                    blocks[0].part = "0".into();
                }
                "duplicate_part" => {
                    if blocks.is_empty() {
                        blocks.push(DisplayReasoning::new("thought", 0, "First text."));
                    }
                    let mut repeated = blocks[0].clone();
                    repeated.text = "Another block with a repeated key.".into();
                    blocks.insert(1, repeated);
                }
                "before_falling" => {
                    let high = u32::from(stored_count >= 1);
                    blocks = vec![
                        DisplayReasoning::new("left_out:0", high, "First block text."),
                        DisplayReasoning::new("left_out:1", 0, "Second block text."),
                    ];
                }
                "before_past_end" => {
                    blocks = vec![DisplayReasoning::new(
                        "left_out:0",
                        (stored_count + 1) as u32,
                        "Thought beyond the last stored part.",
                    )];
                }
                _ => {}
            }
        }
    }
    (body, blocks)
}

impl Module {
    /// The `display_reasoning` blocks a read serves. The texts count towards
    /// `max_bytes` like the message, and the whole member is left out when the
    /// entry fits within `max_bytes` only without it (`cortexkit-role-llm-runner`
    /// `CONTRACT.md` §4.2).
    pub(super) fn served_display_reasoning(
        &self,
        session: &str,
        m: &Msg,
        include_display_facts: bool,
        cap: usize,
    ) -> Vec<cortexkit_role_llm_runner::read::DisplayReasoning> {
        let Some(mode) = self.world.defects.display_reasoning else {
            return Vec::new();
        };
        if !include_display_facts && mode != "default_leak" {
            return Vec::new();
        }
        let (body, blocks) = display_reasoning_body_and_blocks(m, session, &self.world.defects);
        if blocks.is_empty() {
            return blocks;
        }
        let texts_bytes: usize = blocks.iter().map(|block| block.text.len()).sum();
        let without = large::encoded_len(&body);
        if without <= cap && without + texts_bytes > cap {
            return Vec::new();
        }
        blocks
    }

    /// The display row of `entry`, a raw history entry of `session`.
    fn display_row(
        &self,
        session: &str,
        sess: &Sess,
        entry: &HistoryEntry,
        limits: Option<&Limits>,
    ) -> DisplayRow {
        let defects = &self.world.defects;
        let limits = match limits {
            None if defects.display_default_limits => Some(&APP_LIMITS),
            limits => limits,
        };
        let project = |limits: Option<&Limits>| {
            if profiled(session) {
                let message = sess.messages.iter().find(|m| m.mid == entry.mid);
                let fact = message
                    .and_then(|m| attribution::fact(m, defects))
                    .filter(|_| defects.attribution != Some("display_leak"));
                let blocks = message
                    .map(|m| display_reasoning_body_and_blocks(m, session, defects).1)
                    .unwrap_or_default();
                let mut projection = display_rows::ProjectionFacts::default();
                if let Some(fact) = &fact {
                    projection = projection.with_attribution(fact);
                }
                if !blocks.is_empty() {
                    projection = projection.with_display_reasoning(&blocks);
                }
                let mut row = display_rows::project_with_facts(
                    if defects.display_pi_profile {
                        "pi"
                    } else if defects.display_opencode_v2_profile {
                        "opencode-v2"
                    } else if defects.display_gemini_steps_profile {
                        cortexkit_role_llm_runner::serializer_profile::GEMINI_STEPS
                    } else {
                        "anthropic-messages"
                    },
                    &entry.message,
                    limits,
                    &projection,
                )
                .unwrap_or_else(|_| DisplayRow::new("unknown", Vec::new()));
                if defects.display_reasoning == Some("misplaced_block") && !blocks.is_empty() {
                    // Put the fact's reasoning blocks at the end instead of
                    // their `before` places; `row.text` joins only text parts.
                    let keys: std::collections::HashSet<&str> =
                        blocks.iter().map(|b| b.part.as_str()).collect();
                    let (from_blocks, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut row.parts)
                        .into_iter()
                        .partition(|part| keys.contains(part.part()));
                    row.parts = rest.into_iter().chain(from_blocks).collect();
                }
                row
            } else {
                own_row(&entry.message, limits)
            }
        };
        let mut row = project(limits);
        if defects.cut_display_missing {
            for part in &mut row.parts {
                if let DisplayPart::ToolResult(result) = part {
                    result.cut = None;
                }
            }
        }
        if let Some(mode) = defects.model_fallback {
            if mode != "read_only" && row.role == if mode == "user" { "user" } else { "assistant" }
            {
                row.model_fallback = Some(fallback_fact(mode));
            }
        }
        if let Some(mode) = defects.display_host {
            let target = if matches!(mode, "assistant" | "code_non_user") {
                "assistant"
            } else {
                "user"
            };
            if row.role == target && mode != "read_only" {
                if let Some(part) = row.parts.first_mut() {
                    *part = part.clone().with_host(true);
                    if matches!(
                        mode,
                        "code" | "code_without_host" | "code_non_user" | "code_mismatch"
                    ) {
                        *part = part.clone().with_host_code("interrupted");
                    }
                    if mode == "code_without_host" {
                        if let DisplayPart::Text(text) = part {
                            text.host = false;
                        }
                    }
                }
                if mode == "projection" {
                    row.text.push_str("not in the stored body");
                }
                if mode == "code_non_user" {
                    row.role = "system".into();
                }
            }
        }
        if let Some(message) = sess
            .messages
            .iter()
            .find(|message| message.mid == entry.mid)
        {
            row.notices = super::notices::facts(message, defects);
        }
        if defects.display_pi_wrong_role && row.role == "toolResult" {
            row.role = "user".into();
        }
        if defects.display_opencode_v2_wrong_role && row.role == "system" {
            row.role = "user".into();
        }
        if defects.display_gemini_steps_wrong_role && row.role == "tool" {
            row.role = "user".into();
        }
        if let Some(bounds) =
            limits.filter(|_| defects.display_cut_lossy || defects.display_cut_unflagged)
        {
            let whole = project(None);
            for (part, full) in row.parts.iter_mut().zip(&whole.parts) {
                match (part, full) {
                    (DisplayPart::ToolCall(call), DisplayPart::ToolCall(full))
                        if call.arguments_truncated =>
                    {
                        if defects.display_cut_lossy {
                            call.arguments = lossy(&full.arguments, bounds.arguments_bytes);
                        }
                        call.arguments_truncated = !defects.display_cut_unflagged;
                    }
                    (DisplayPart::ToolResult(result), DisplayPart::ToolResult(full))
                        if result.truncated =>
                    {
                        let bound = if result.is_error {
                            bounds.error_result_bytes
                        } else {
                            bounds.result_bytes
                        };
                        if defects.display_cut_lossy {
                            result.content = lossy(&full.content, bound);
                        }
                        result.truncated = !defects.display_cut_unflagged;
                    }
                    _ => {}
                }
            }
        }
        if row.role == "assistant"
            && !defects.display_drops_model
            && sess.messages.iter().any(|m| m.mid == entry.mid)
        {
            row = row.with_model(self.session_model(session));
            if defects.reply_model == Some("valid") {
                row.model = Some(reply_model_fact("valid").display());
            }
        }
        if let Some(message) = sess.messages.iter().find(|m| m.mid == entry.mid) {
            if let Some(id) = &message.client_message_id {
                row = row.with_client_message_id(id);
            }
            if let Some(sender) = message.sender.as_ref().filter(|_| row.role == "user") {
                row = row.with_sender(sender);
            }
            self.add_joined_facts_to_row(session, message, &entry.message, &mut row);
        }
        let affected = !defects.message_senders_join_only
            || sess.messages.iter().any(|message| {
                message.mid == entry.mid
                    && message
                        .delivered_as
                        .as_ref()
                        .is_some_and(|mode| mode["mode"] == "steer")
            });
        if defects.declare_message_senders && session.contains("message-senders") && affected {
            if row.role == "user" && defects.message_senders_omit {
                row.sender = None;
            } else if row.role == "user" && defects.message_senders_owner {
                row.sender = Some(sess.owner.clone());
            }
            if row.role == "assistant" && defects.message_senders_model {
                row.sender = Some(sess.owner.clone());
            }
            if defects.message_senders_no_client_id {
                row.client_message_id = None;
            }
        }
        if let Some(times) = self.world.read_tool_times.lock().unwrap().get(session) {
            for call in row.tool_calls_mut() {
                if let Some(time) = times
                    .iter()
                    .find(|time| time.tool_call_id == call.tool_call_id)
                {
                    call.started_at = time.started_at;
                    call.finished_at = time.finished_at;
                    call.unanswered = time.unanswered.clone();
                }
            }
        }
        if let Some(message) = sess.messages.iter().find(|m| m.mid == entry.mid) {
            for call in row.tool_calls_mut() {
                if let Some(finish) = message
                    .calls
                    .iter()
                    .find(|key| sess.calls[*key].tool_call_id == call.tool_call_id)
                    .and_then(|key| self.shown_finish(sess, key))
                {
                    call.finished_at = Some(finish.at);
                    call.outcome = Some(finish.outcome.into());
                    call.output_bytes = Some(finish.bytes);
                    call.unanswered = finish.unanswered.map(str::to_owned);
                }
            }
        }
        output_refs::decorate(sess, &entry.mid, &mut row);
        if self.world.serves(groups::MESSAGE_MARKS) && defects.message_marks != Some("drop") {
            row.speaks_for = entry.speaks_for.clone();
            row.notice = entry.notice;
            row.keep = entry.keep;
        }
        self.stamp_row(sess, &entry.mid, &mut row);
        row.reply_method = match super::reply_method::fault(self) {
            Some("omit_display") => None,
            Some("guess_method") if row.role == "assistant" => {
                Some(super::reply_method::ReplyMethod::Text)
            }
            _ => sess
                .messages
                .iter()
                .find(|m| m.mid == entry.mid)
                .and_then(|m| m.reply_method),
        };
        row.turn_end_word = sess
            .messages
            .iter()
            .find(|m| m.mid == entry.mid)
            .and_then(|m| super::turn_end_stamp::served(&self.world, sess, m));
        if self.world.serves(groups::CALL_IDENTITY) {
            if let Some(message) = sess.messages.iter().find(|m| m.mid == entry.mid) {
                for call in row.tool_calls_mut() {
                    let key = message.calls.iter().find(|key| {
                        sess.calls
                            .get(*key)
                            .is_some_and(|c| c.tool_call_id == call.tool_call_id)
                    });
                    if let Some(key) = key {
                        let (call_key, pin) = call_identity(&self.world, session, sess, key, false);
                        call.call_key = call_key;
                        call.call_carrier = call_carrier(&self.world, sess, key);
                        call.schema_pin = pin;
                    }
                }
            }
        }
        row
    }

    /// `page` in display form.
    pub(super) fn display_reply(
        &self,
        session: &str,
        sess: &Sess,
        page: &HistoryPage,
        limits: Option<&Limits>,
    ) -> Reply {
        let mut shown = DisplayPage::from_history(page, |entry| {
            Ok::<_, ()>(self.display_row(session, sess, entry, limits))
        })
        .expect("rows never fail");
        if self.world.defects.display_in_progress_row
            && self.world.held_models.lock().unwrap().contains_key(session)
        {
            let row =
                DisplayRow::new("assistant", Vec::new()).with_model(self.session_model(session));
            shown.messages.push(
                DisplayEntry::new(
                    sess.base + sess.messages.len() as u64,
                    format!("{}.in-progress", sess.lineage),
                    self.world.now(),
                    row,
                )
                .with_ordinal(sess.base + sess.messages.len() as u64),
            );
        }
        respond(shown)
    }

    /// `session.subscribe` on a runner declaring `live_events`: every
    /// durable record from the attach point, one control frame per typed
    /// event it maps onto, then the attach replay of the step in flight,
    /// every frame numbered by `seq`.
    pub(super) fn live_subscribe(&self, session: &str, params: Value) -> SubscribeOutcome {
        let request = match subscribe_lanes::parse(self, params) {
            Ok(request) => request,
            Err(error) => return SubscribeOutcome::Refused(error),
        };
        self.render_live(session, &request, true)
    }

    pub(super) fn render_live(
        &self,
        session: &str,
        request: &LiveSubscribeRequest,
        attaching: bool,
    ) -> SubscribeOutcome {
        use subscribe_lanes::Fault;

        let fault = self.world.defects.subscribe_lanes;
        let wants_display = request.wants_display();
        let is_live = request.attach_point() == SubscribeFrom::Live;
        let snapshot = attaching && (wants_display || (is_live && fault == Some(Fault::Snapshot)));
        let sessions = self.sessions.lock().unwrap();
        let (events, recorded) = sessions
            .get(session)
            .map(|s| (s.events.clone(), s.live.clone()))
            .unwrap_or_default();
        // Model holds precede storage; tool holds use the already-stored
        // assistant step. Derive the latter from unfinished durable calls so
        // releasing a call cannot leave a stale snapshot behind.
        let in_flight = (attaching && (snapshot || is_live || fault == Some(Fault::SeqGap)))
            .then(|| self.world.in_flight.lock().unwrap().get(session).cloned()
            .or_else(|| {
                let sess = sessions.get(session)?;
                let (key, call) = sess.calls.iter().find(|(_, call)| call.intent && !call.result)?;
                let (mid, _) = call_holder(sess, key);
                let scripts = self.world.scripts.lock().unwrap();
                let turn = scripts.get(session)?.turns.iter().find(|turn| {
                    turn.parts.iter().any(|part| {
                        matches!(part, ScriptedPart::ToolCall(tool) if tool.arguments == call.arguments)
                    })
                })?;
                Some((mid, turn.parts.clone()))
            })).flatten();
        let during_step = in_flight.is_some();
        let after = match request.attach_point() {
            SubscribeFrom::Start => (0, u64::MAX),
            SubscribeFrom::Live => {
                let first = in_flight.as_ref().and_then(|(mid, _)| {
                    recorded.iter().position(|(_, event)| {
                        event["type"] == "message_started" && event["mid"] == *mid
                    })
                });
                if (in_flight.is_some() && self.world.defects.live_attach_earlier_controls)
                    || (in_flight.is_none() && self.world.defects.live_attach_idle_replays)
                {
                    (0, u64::MAX)
                } else if self.world.defects.live_attach_skips_controls {
                    (events.len() as u64, u64::MAX)
                } else if let Some(first) = first {
                    let index = recorded[first].0;
                    let sub = recorded[..first]
                        .iter()
                        .filter(|(at, _)| *at == index)
                        .count();
                    if sub == 0 {
                        (index as u64, u64::MAX)
                    } else {
                        (index as u64 + 1, sub as u64 - 1)
                    }
                } else {
                    (events.len() as u64, u64::MAX)
                }
            }
            SubscribeFrom::After(position) => {
                if let Err(error) = check_subscribe_cursor(
                    &position,
                    session,
                    events.len(),
                    self.world.defects.subscribe_foreign_cursor_invalid_params,
                ) {
                    return SubscribeOutcome::Refused(error);
                }
                (
                    position["seq"].as_u64().unwrap(),
                    position
                        .get("sub")
                        .and_then(Value::as_u64)
                        .unwrap_or(u64::MAX),
                )
            }
        };
        let mut frames: Vec<SubscribeEvent> = Vec::new();
        for (index, kind) in events.iter().enumerate() {
            let seq = index as u64 + 1;
            let mapped: Vec<&Value> = recorded
                .iter()
                .filter(|(at, _)| *at == index)
                .map(|(_, event)| event)
                .collect();
            let mut unit = Map::new();
            unit.insert("record".into(), json!(kind));
            if mapped.is_empty() {
                if (seq, u64::MAX) > after {
                    if kind == history_intake::COMPLETION {
                        frames.push(history_intake::completion_frame(
                            &self.world,
                            cursor(session, index + 1),
                        ));
                        continue;
                    }
                    let mut frame = SubscribeEvent::new(kinds::CONTROL);
                    frame.cursor = Some(cursor(session, index + 1));
                    frame.body = unit;
                    if let Some(body) = sessions
                        .get(session)
                        .and_then(|s| s.held_status_events.get(&index))
                    {
                        frame.body.extend(body.clone());
                    }
                    frames.push(frame);
                }
                continue;
            }
            for (sub, event) in mapped.into_iter().enumerate() {
                if (seq, sub as u64) <= after {
                    continue;
                }
                let mut event = event.clone();
                let call_key = event
                    .as_object_mut()
                    .and_then(|e| e.remove(EVENT_CALL_KEY))
                    .and_then(|key| key.as_str().map(str::to_owned));
                if let Some(arguments) = event
                    .as_object_mut()
                    .and_then(|e| e.remove("arguments_value"))
                {
                    let started = ToolStarted::new(
                        event["mid"].as_str().unwrap_or_default(),
                        event["tool_call_id"].as_str().unwrap_or_default(),
                        event["name"].as_str().unwrap_or_default(),
                        &arguments,
                        request.limits.as_ref(),
                        event["started_at"].as_u64(),
                    );
                    event = serde_json::to_value(LiveEvent::ToolStarted(started)).unwrap();
                }
                if let (Some(key), Some(sess), true) = (
                    call_key,
                    sessions.get(session),
                    self.world.serves(groups::CALL_IDENTITY),
                ) {
                    let (call_key, pin) = call_identity(&self.world, session, sess, &key, true);
                    if let Some(carrier) = call_carrier(&self.world, sess, &key) {
                        event["call_carrier"] = json!(carrier);
                    }
                    if let Some(call_key) = call_key {
                        event["call_key"] = json!(call_key);
                    }
                    if let Some(pin) = pin {
                        event["schema_pin"] = json!(pin);
                    }
                }
                if !wants_display {
                    if request.live_ids
                        && fault == Some(Fault::LiveId)
                        && event["type"] == "message_started"
                    {
                        event["live_id"] = json!("live:fake-leak");
                    }
                    if request.block_order
                        && fault == Some(Fault::Order)
                        && event["type"] == "tool_started"
                    {
                        event["order"] = json!(0);
                    }
                }
                let mut position = cursor(session, index + 1);
                position.insert("sub".into(), json!(sub));
                let mut frame = SubscribeEvent::new(kinds::CONTROL);
                frame.cursor = Some(position);
                frame.body = unit.clone();
                frame.body.insert(live::EVENT_FIELD.into(), event);
                frames.push(frame);
            }
        }
        drop(sessions);
        if !wants_display
            && is_live
            && fault == Some(Fault::DropAttachControl)
            && !frames.is_empty()
        {
            frames.remove(0);
        }
        let controls_len = frames.len();
        let delay_controls = is_live
            && in_flight.is_some()
            && self.world.defects.live_attach_controls_after_snapshot;
        if let Some((mid, parts)) =
            in_flight.filter(|_| snapshot && !self.world.defects.live_attach_skips_replay)
        {
            let display = |event: LiveEvent| SubscribeEvent::new(kinds::DISPLAY).with_event(&event);
            frames.push(display(LiveEvent::DisplayReset));
            for (index, part) in parts.iter().enumerate() {
                let key = index.to_string();
                frames.push(display(match part {
                    ScriptedPart::Text(text) => {
                        LiveEvent::TextDelta(TextDelta::new("", text, &mid, key))
                    }
                    ScriptedPart::Reasoning(text) => {
                        LiveEvent::ReasoningDelta(TextDelta::new("", text, &mid, key))
                    }
                    ScriptedPart::ToolCall(call) => LiveEvent::ToolInputDelta(ToolInputDelta::new(
                        &call.tool_call_id,
                        large::encoded(&call.arguments),
                        &mid,
                        key,
                    )),
                }));
            }
        }
        if delay_controls {
            frames.rotate_left(controls_len);
        }
        let mut next = (live::FIRST_SEQ, live::FIRST_SEQ);
        SubscribeOutcome::Events(
            frames
                .into_iter()
                .map(|frame| {
                    if !wants_display
                        && during_step
                        && fault == Some(Fault::SeqGap)
                        && next.0 == live::FIRST_SEQ + 1
                    {
                        next.0 += 1;
                    }
                    let display =
                        frame.kind == kinds::DISPLAY && self.world.defects.live_seq_per_lane;
                    let counter = if display { &mut next.1 } else { &mut next.0 };
                    let seq = *counter;
                    *counter += 1;
                    if !self.world.defects.live_seq_per_lane {
                        next.1 = next.0;
                    }
                    serde_json::to_value(frame.with_seq(seq)).expect("frames serialize")
                })
                .collect(),
        )
    }
}

/// Convert the fake's Anthropic fixture into a wrapped Pi body for the
/// profile-projection case. The fixture's stored source remains unchanged.
pub(super) fn pi_body(id: &str, body: &Value) -> Value {
    let mut message = body.clone();
    if body["role"] == "user" {
        if let Some(result) = body["content"]
            .as_array()
            .and_then(|parts| parts.first())
            .filter(|part| part["type"] == "tool_result")
        {
            message = json!({"role":"toolResult", "toolCallId":result["tool_use_id"],
                "content":[{"type":"text", "text":result["content"]}]});
        }
    }
    if let Some(parts) = message["content"].as_array_mut() {
        for part in parts {
            if part["type"] == "tool_use" {
                *part = json!({"type":"toolCall", "id":part["id"],
                    "name":part["name"], "arguments":part["input"]});
            }
        }
    }
    json!({"type":"message", "id":id, "parentId":null, "message":message})
}

/// Synthetic decoded OpenCode 2 fixtures for the profile-projection case.
/// Ordinary prompts become system notices to exercise notice-role preservation.
pub(super) fn opencode_v2_body(id: &str, body: &Value) -> Value {
    let blocks = body["content"].as_array().cloned().unwrap_or_default();
    if body["role"] == "user" {
        if let Some(result) = blocks.first().filter(|part| part["type"] == "tool_result") {
            return json!({"id":id, "type":"assistant", "content":[{
                "type":"tool", "id":result["tool_use_id"], "name":"fixture_tool",
                "state":{"status":"completed", "input":{}, "content":[{"type":"text", "text":result["content"]}]}
            }]});
        }
        let text = body["content"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| {
                blocks
                    .iter()
                    .filter_map(|part| part["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        return json!({"id":id, "type":"system", "text":text, "description":"Synthetic instruction notice"});
    }
    let content: Vec<Value> = blocks.into_iter().map(|part| {
        if part["type"] == "tool_use" {
            json!({"type":"tool", "id":part["id"], "name":part["name"], "state":{"status":"running", "input":part["input"]}})
        } else if part["type"] == "thinking" {
            json!({"type":"reasoning", "text":part["thinking"]})
        } else { part }
    }).collect();
    json!({"id":id, "type":"assistant", "content":content})
}

/// Convert the fake's Anthropic bodies to Gemini agent steps for the same
/// raw-history and display-history comparison. A tool result carrying base64
/// `image` blocks puts them in `functionResponse.parts` in stored order.
pub(super) fn gemini_steps_body(id: &str, body: &Value, defects: &Defects) -> Value {
    let blocks = body["content"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let Some(result) = blocks.first().filter(|part| part["type"] == "tool_result") {
        let (output, media_parts) = match result["content"].as_array() {
            Some(items) => {
                let texts: Vec<&str> = items
                    .iter()
                    .filter(|item| item["type"] == "text")
                    .filter_map(|item| item["text"].as_str())
                    .collect();
                let media: Vec<Value> = items
                    .iter()
                    .filter(|item| item["type"] == "image" && item["source"]["type"] == "base64")
                    .map(|item| {
                        json!({"inlineData": {
                            "mimeType": item["source"]["media_type"],
                            "data": item["source"]["data"],
                        }})
                    })
                    .collect();
                (texts.join("\n"), media)
            }
            None => (result_text(&result["content"]), Vec::new()),
        };
        let response = if result["is_error"] == true {
            json!({"error": output})
        } else {
            json!({"output": output})
        };
        let mut function_response = json!({
            "id": result["tool_use_id"],
            "name": SCRIPTED_TOOL,
            "response": response,
        });
        if !media_parts.is_empty() {
            function_response["parts"] = json!(media_parts);
        }
        // Deliberate faults of `functionResponse.parts`, applied only where
        // the result has pictures so each breaks one rule on real media.
        if function_response.get("parts").is_some() {
            match defects.media {
                Some("gemini_parts_empty") => function_response["parts"] = json!([]),
                Some("gemini_part_without_inline_data") => {
                    function_response["parts"] = json!([{"text": "not a picture"}])
                }
                _ => {}
            }
        }
        return json!({"id": id, "kind": "tool", "role": "user",
            "toolCallId": result["tool_use_id"], "toolName": SCRIPTED_TOOL,
            "parts": [{"functionResponse": function_response}]
        });
    }
    let (kind, role) = if body["role"] == "assistant" {
        ("model", "model")
    } else {
        ("prompt", "user")
    };
    let parts: Vec<_> = if let Some(text) = body["content"].as_str() {
        vec![json!({"text": text})]
    } else {
        blocks
            .iter()
            .map(|part| match part["type"].as_str() {
                Some("tool_use") => json!({"functionCall": {
                    "id": part["id"], "name": part["name"], "args": part["input"]
                }}),
                Some("thinking") => json!({"text": part["thinking"], "thought": true}),
                _ => json!({"text": part["text"]}),
            })
            .collect()
    };
    json!({"id": id, "kind": kind, "role": role, "parts": parts})
}

pub(super) fn reply_model_fact(mode: &str) -> cortexkit_role_llm_runner::read::ReplyModel {
    let mut fact =
        cortexkit_role_llm_runner::read::ReplyModel::new("test-provider", "test-answering")
            .unwrap();
    match mode {
        "empty_model" => fact.model = String::new(),
        "bad_provider" => fact.provider = "Bad-Provider".into(),
        _ => {}
    }
    fact
}

pub(super) fn fallback_fact(mode: &str) -> display_rows::ModelFallback {
    let mut fact = display_rows::ModelFallback::new("test/requested", "test/answered").unwrap();
    if mode == "equal" {
        fact.answered = fact.requested.clone();
    }
    if matches!(
        mode,
        "reason_without_category" | "empty_category" | "bad_category"
    ) {
        let step = cortexkit_role_llm_runner::step_events::Fallback::new(
            "client",
            "test/requested",
            "",
            "refused_here",
        );
        fact = fact.with_reason(&step);
        if mode == "empty_category" {
            fact.category = Some(String::new());
        } else if mode == "bad_category" {
            fact.category = Some("not a category id".into());
        }
    }
    fact
}
