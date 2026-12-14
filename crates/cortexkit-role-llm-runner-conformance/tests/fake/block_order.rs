use cortexkit_role_llm_runner::{
    display::{DisplayPart, FilePart},
    live::LiveSubscribeRequest,
};
use cortexkit_role_llm_runner_conformance::block_order::{
    Observation, Replay, ReplaySource, StoredMessage,
};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Defect {
    SkipOrder,
    RepeatOrder,
    DeltaBeforeAnnouncement,
    DeltaWithNoOrder,
    AnnounceAfterUnorderedDelta,
    ToolBeforeAnnouncement,
    UnorderedToolBeforeAnnouncement,
    UnannouncedStoredOrder,
    StoredKind,
    StoredOrderReversed,
    WrongAnnouncedToolName,
    DuplicateStoredText,
    TopLevelInlineFile,
    WrongInlineResultCallId,
    LateAttachAnnouncement,
    MissingAttachAnnouncement,
    StoredResetDroppedBlock,
    StoredResetChangedKind,
    StoredResetWrongDelta,
    RenumberingReset,
    ControlAfterAttachReset,
}

fn frames(events: Vec<Value>) -> Vec<Value> {
    let mut cursor = 0;
    events.into_iter().enumerate().map(|(i, event)| {
        let control = matches!(event["type"].as_str(), Some("message_started" | "message_finished" | "tool_started"));
        if control {
            cursor += 1;
            json!({"kind":"control","seq":i+1,"cursor":{"wal_seq":cursor,"sub_index":0},"event":event})
        } else {
            json!({"kind":"display","seq":i+1,"event":event})
        }
    }).collect()
}

fn block(order: u32, kind: &str) -> Value {
    json!({"type":"block_started","mid":"m1","order":order,"kind":kind})
}

fn call_block() -> Value {
    json!({"type":"block_started","mid":"m1","order":2,"kind":"tool_call","tool_call_id":"call-1","name":"echo"})
}

fn text(order: u32) -> Value {
    json!({"type":"text_delta","mid":"m1","part":"text","delta":"answer","order":order})
}

fn reset() -> Value {
    json!({"type":"display_reset"})
}

fn stored(order: u32, first_kind: &str, first_order: u32) -> StoredMessage {
    StoredMessage::new(
        serde_json::from_value(json!({
            "ordinal":1,"mid":"m1","message":{},"role":"assistant",
            "part_orders":[{"part":"text","order":first_order},{"part":"tool","order":order}]
        })).unwrap(),
        serde_json::from_value(json!({
            "ordinal":1,"mid":"m1","written_at":10,
            "row":{"role":"assistant","text":"answer","parts":[{"type":first_kind,"part":"text","text":"answer"},
                {"type":"tool_call","part":"tool","tool_call_id":"call-1","name":"echo","arguments":"{}"},
                {"type":"tool_result","part":"tool","tool_call_id":"call-1","content":"answer"}]
            }
        })).unwrap(),
        vec!["text".into(), "tool".into()],
    )
}

pub(super) fn observe(
    request: LiveSubscribeRequest,
    defect: Option<Defect>,
    record_stored_reset: bool,
    record_unstored_reset: bool,
) -> Observation {
    use Defect as D;

    let start = json!({"type":"message_started","mid":"m1"});
    let finish = json!({"type":"message_finished","mid":"m1"});
    let tool = json!({"type":"tool_started","mid":"m1","tool_call_id":"call-1","name":"echo","arguments":"{}","order":2});
    let plain = json!({"type":"text_delta","mid":"m2","part":"other-text","delta":"plain"});
    let mut initial = vec![
        start.clone(),
        block(0, "text"),
        text(0),
        block(1, "reasoning"),
        call_block(),
        finish.clone(),
        tool.clone(),
        plain,
    ];
    let before_storage = frames(initial[..4].to_vec());
    let before_stored_reset = frames(initial[..7].to_vec());

    let mut stored_snapshot = vec![reset(), block(0, "text"), call_block(), text(0)];
    let mut attach_snapshot = vec![
        start.clone(),
        reset(),
        block(0, "text"),
        block(1, "reasoning"),
        text(0),
    ];
    let mut stored_order = 2;
    let mut stored_first_order = 0;
    let mut stored_kind = "text";
    match defect {
        Some(D::SkipOrder) => initial[3]["order"] = json!(2),
        Some(D::RepeatOrder) => initial[3]["order"] = json!(0),
        Some(D::DeltaBeforeAnnouncement) => initial.swap(1, 2),
        Some(D::DeltaWithNoOrder) => {
            initial[2].as_object_mut().unwrap().remove("order");
        }
        Some(D::AnnounceAfterUnorderedDelta) => {
            initial.push(json!({"type":"block_started","mid":"m2","order":0,"kind":"text"}))
        }
        Some(D::ToolBeforeAnnouncement | D::UnorderedToolBeforeAnnouncement) => {
            let mut call = initial.remove(6);
            if defect == Some(D::UnorderedToolBeforeAnnouncement) {
                call.as_object_mut().unwrap().remove("order");
            }
            let index = if defect == Some(D::UnorderedToolBeforeAnnouncement) {
                1
            } else {
                4
            };
            initial.insert(index, call);
        }
        Some(D::UnannouncedStoredOrder) => stored_order = 3,
        Some(D::StoredKind) => stored_kind = "reasoning",
        Some(D::StoredOrderReversed) => stored_first_order = 3,
        Some(D::WrongAnnouncedToolName) => initial[4]["name"] = "different".into(),
        Some(D::LateAttachAnnouncement) => attach_snapshot.swap(3, 4),
        Some(D::MissingAttachAnnouncement) => {
            attach_snapshot.remove(3);
        }
        Some(D::ControlAfterAttachReset) => attach_snapshot.push(tool.clone()),
        Some(D::StoredResetDroppedBlock) => stored_snapshot.insert(2, block(1, "reasoning")),
        Some(D::StoredResetChangedKind) => stored_snapshot[1]["kind"] = "reasoning".into(),
        Some(D::StoredResetWrongDelta) => stored_snapshot[3]["order"] = json!(2),
        Some(
            D::RenumberingReset
            | D::DuplicateStoredText
            | D::TopLevelInlineFile
            | D::WrongInlineResultCallId,
        )
        | None => {}
    }

    if !request.block_order {
        initial.retain(|event| event["type"] != "block_started");
        for event in &mut initial {
            event.as_object_mut().unwrap().remove("order");
        }
    }

    let mut replays = Vec::new();
    if record_unstored_reset {
        replays.push(Replay::new(
            before_storage.clone(),
            frames(vec![
                reset(),
                block(0, "reasoning"),
                block(1, "text"),
                text(1),
            ]),
            ReplaySource::Reset {
                words_withdrawn: defect != Some(D::RenumberingReset),
            },
        ));
    }
    replays.push(Replay::new(
        before_storage,
        frames(attach_snapshot),
        ReplaySource::LiveAttach {
            replayed_control: 1,
        },
    ));
    if record_stored_reset {
        replays.push(
            Replay::new(
                before_stored_reset.clone(),
                frames(stored_snapshot.clone()),
                ReplaySource::Reset {
                    words_withdrawn: true,
                },
            )
            .with_stored(stored(2, "text", 0)),
        );
    }
    replays.push(
        Replay::new(
            before_stored_reset,
            frames([vec![start, finish, tool], stored_snapshot].concat()),
            ReplaySource::LiveAttach {
                replayed_control: 3,
            },
        )
        .with_stored(stored(2, "text", 0)),
    );

    let mut stored = stored(stored_order, stored_kind, stored_first_order);
    let parts = &mut stored.display.row.parts;
    match defect {
        Some(D::DuplicateStoredText) => parts.insert(1, parts[0].clone()),
        Some(D::TopLevelInlineFile) => parts.push(DisplayPart::File(FilePart::url(
            "tool",
            "https://example.test/output.txt",
            None,
        ))),
        Some(D::WrongInlineResultCallId) => {
            let Some(DisplayPart::ToolResult(result)) = parts.last_mut() else {
                panic!("the fake tool call should have an inline result");
            };
            result.tool_call_id = "call-2".into();
        }
        _ => {}
    }
    Observation::new(frames(initial), stored, replays)
}
