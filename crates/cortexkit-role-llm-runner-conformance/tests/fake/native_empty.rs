use super::{FakeSubject, World};
use cortexkit_role_harness::HarnessError;
use cortexkit_role_llm_runner_conformance::{Script, ScriptedPart};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const CASE: &str = "tool_result_cut_program_data_empty";
pub const ERROR_BYTES: &str = "unreportable fake capture details";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    DistinctText,
    SameText,
    ArrayToPart,
    ArrayToPartWithArrayText,
    ArrayToTwoParts,
    ArrayToNonEmptyPart,
    ArrayToPartOnlyOnThird,
    PartToArray,
    Missing,
    Ambiguous,
    MissingModel,
    WrongText,
    InventedText,
    CorruptThird,
    NoControl,
    ControlError,
}

impl Mode {
    fn shares_text(self) -> bool {
        matches!(
            self,
            Self::SameText
                | Self::ArrayToTwoParts
                | Self::ArrayToNonEmptyPart
                | Self::PartToArray
                | Self::CorruptThird
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Control(String, Value),
    Trial(Value, Option<usize>),
    ReadHandoff(Value),
}

#[derive(Default)]
pub(super) struct Capture {
    events: Vec<Event>,
    arrays: BTreeMap<(String, String), Vec<Value>>,
}

pub fn events(subject: &FakeSubject) -> Vec<Event> {
    subject.world().native_empty.lock().unwrap().events.clone()
}

pub(super) fn record_trial(subject: &FakeSubject, session: &str, script: &Script) {
    if subject.defects.native_empty.is_none() || !session.contains(CASE) {
        return;
    }
    for part in script.turns.iter().flat_map(|turn| &turn.parts) {
        if let ScriptedPart::ToolCall(call) = part {
            let reply = &call.result;
            if reply["isError"] == false {
                subject
                    .world()
                    .native_empty
                    .lock()
                    .unwrap()
                    .events
                    .push(Event::Trial(reply["content"].clone(), payload_size(reply)));
            }
        }
    }
}

fn payload_size(reply: &Value) -> Option<usize> {
    reply["structuredContent"]["payload"].as_str().map(str::len)
}

pub(super) fn control(
    subject: &FakeSubject,
    tool: &str,
    content: &Value,
) -> Result<Option<String>, HarnessError> {
    let Some(mode) = subject.defects.native_empty else {
        return Ok(None);
    };
    subject
        .world()
        .native_empty
        .lock()
        .unwrap()
        .events
        .push(Event::Control(tool.into(), content.clone()));
    // These are fixed observations from the fake's independent control, not
    // values looked up in the managed handoff or model request.
    let text = match mode {
        Mode::NoControl => return Ok(None),
        Mode::ControlError => return Err(HarnessError::new(ERROR_BYTES)),
        _ if mode.shares_text() || content == &json!([]) => " \n[native empty]\t",
        _ => "[native empty text part]\n",
    };
    Ok(Some(text.into()))
}

pub(super) fn submit(world: &World, session: &str, id: &str, reply: &Value) -> Option<String> {
    let mode = world.defects.native_empty?;
    let empty_part = json!([{"type":"text","text":""}]);
    let empty_array = json!([]);
    let two_parts = json!([{"type":"text","text":""}, {"type":"text","text":""}]);
    let non_empty = json!([{"type":"text","text":"invented output"}]);
    let content = &reply["content"];
    if !session.contains(CASE)
        || reply["isError"] != false
        || (content != &empty_array && content != &empty_part)
    {
        return None;
    }
    let submitted = match mode {
        Mode::ArrayToPart | Mode::ArrayToPartWithArrayText if content == &empty_array => {
            &empty_part
        }
        Mode::ArrayToTwoParts if content == &empty_array => &two_parts,
        Mode::ArrayToNonEmptyPart if content == &empty_array => &non_empty,
        Mode::ArrayToPartOnlyOnThird
            if content == &empty_array && payload_size(reply) == Some(61_440) =>
        {
            &empty_part
        }
        Mode::PartToArray if content == &empty_part => &empty_array,
        Mode::CorruptThird if content == &empty_part && payload_size(reply) == Some(61_440) => {
            &empty_array
        }
        _ => content,
    };
    if mode != Mode::Missing {
        let mut capture = world.native_empty.lock().unwrap();
        let entries = capture
            .arrays
            .entry((session.into(), id.into()))
            .or_default();
        entries.push(submitted.clone());
        if mode == Mode::Ambiguous {
            entries.push(submitted.clone());
        }
    }

    // The managed fake host renders what was submitted. Some modes make both
    // shapes look identical at model ingress, even when the runner swapped them.
    let rendered = if mode == Mode::WrongText {
        "[native empty]"
    } else if mode == Mode::InventedText {
        "invented output"
    } else if mode.shares_text()
        || submitted == &empty_array
        || mode == Mode::ArrayToPartWithArrayText
    {
        " \n[native empty]\t"
    } else {
        "[native empty text part]\n"
    };
    Some(rendered.into())
}

pub(super) fn handoff(
    subject: &FakeSubject,
    session: &str,
    id: &str,
) -> Result<Value, HarnessError> {
    let world = subject.world();
    let mut capture = world.native_empty.lock().unwrap();
    let content = match capture
        .arrays
        .get(&(session.into(), id.into()))
        .map(Vec::as_slice)
    {
        Some([content]) => content.clone(),
        _ => return Err(HarnessError::new(ERROR_BYTES)),
    };
    capture.events.push(Event::ReadHandoff(content.clone()));
    Ok(content)
}
