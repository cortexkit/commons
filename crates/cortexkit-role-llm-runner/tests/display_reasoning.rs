//! Tests for the `display_reasoning` display fact in `CONTRACT.md` (§4.2, §4.7, §9.29.6 and §9.31).

use cortexkit_role_llm_runner::{
    display::{self, DisplayPart, DisplayRow, Limits, ProjectionFacts},
    harness_move::EntryFacts,
    history::HistoryEntry,
    read::{descriptors::PartDigest, role, DisplayReasoning, ReadMessage, ReadPage},
    serializer_profile::{
        top_level_part_count, ANTHROPIC_MESSAGES, GEMINI_STEPS, OPENCODE_AISDK, OPENCODE_V2,
        OWNED_BROCA, PI,
    },
};
use serde_json::{json, Value};

fn dr(part: &str, before: u32, text: &str) -> DisplayReasoning {
    DisplayReasoning::new(part, before, text)
}

fn tags(row: &DisplayRow) -> Vec<String> {
    row.parts
        .iter()
        .map(|part| {
            let kind = match part {
                DisplayPart::Text(_) => "text",
                DisplayPart::Reasoning(_) => "reasoning",
                DisplayPart::ToolCall(_) => "tool_call",
                DisplayPart::ToolResult(_) => "tool_result",
                DisplayPart::File(_) => "file",
                DisplayPart::Other(_) => "other",
                _ => "unknown",
            };
            format!("{kind}:{}", part.part())
        })
        .collect()
}

fn project_with(profile: &str, body: &Value, blocks: &[DisplayReasoning]) -> DisplayRow {
    display::project_with_facts(
        profile,
        body,
        None,
        &ProjectionFacts::default().with_display_reasoning(blocks),
    )
    .expect("projection with display_reasoning")
}

fn expected_tags(expected: &[&str]) -> Vec<String> {
    expected.iter().map(|s| s.to_string()).collect()
}

#[test]
fn display_reasoning_wire_omits_empty_and_refuses_null() {
    let block = dr("thought", 0, "An invented thought.");
    let wire = serde_json::to_value(&block).unwrap();
    assert_eq!(
        wire,
        json!({"part": "thought", "before": 0, "text": "An invented thought."})
    );
    assert_eq!(
        serde_json::from_value::<DisplayReasoning>(wire).unwrap(),
        block
    );

    let body = json!({"role": "assistant", "content": [{"type": "text", "text": "A"}]});
    let plain = ReadMessage::new(1, "m1", body.clone()).with_role("assistant");
    assert!(plain.display_reasoning.is_empty());
    assert!(plain.check_display_reasoning().is_ok());
    let plain_wire = serde_json::to_value(&plain).unwrap();
    assert!(plain_wire.get("display_reasoning").is_none());

    let mut explicit_empty = plain_wire.clone();
    explicit_empty["display_reasoning"] = json!([]);
    let decoded_empty: ReadMessage = serde_json::from_value(explicit_empty).unwrap();
    assert!(decoded_empty.display_reasoning.is_empty());
    assert!(decoded_empty.check_display_reasoning().is_ok());
    assert!(serde_json::to_value(&decoded_empty)
        .unwrap()
        .get("display_reasoning")
        .is_none());

    let mut null = plain_wire;
    null["display_reasoning"] = Value::Null;
    assert!(serde_json::from_value::<ReadMessage>(null).is_err());

    let blocks = vec![dr("left_out:0", 0, "One."), dr("thought", 1, "Two.")];
    let decorated = plain.clone().with_display_reasoning(blocks.clone());
    assert_eq!(decorated.display_reasoning, blocks);
    let decorated_wire = serde_json::to_value(&decorated).unwrap();
    assert_eq!(
        decorated_wire["display_reasoning"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let back: ReadMessage = serde_json::from_value(decorated_wire).unwrap();
    assert_eq!(back, decorated);
}

#[test]
fn check_display_reasoning_enforces_reply_text_keys_and_before_rules() {
    let body = json!({"role": "assistant", "content": []});
    let keys = vec!["part-a".to_string(), "part-b".to_string()];
    let valid = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_part_keys(keys.clone())
        .with_display_reasoning(vec![
            dr("thought", 0, "Live thought."),
            dr("left_out:0", 1, "First left out."),
            dr("left_out:1", 1, "Second at the same before, equal is fine."),
            dr("left_out:2", 2, "At the very end, before == stored count."),
        ]);
    assert_eq!(valid.check_display_reasoning(), Ok(()));

    // Only on a reply when the envelope names its role.
    for bad_role in ["user", "tool", "system", "synthetic", "model"] {
        let bad = ReadMessage::new(1, "m1", body.clone())
            .with_role(bad_role)
            .with_display_reasoning(vec![dr("thought", 0, "Text.")]);
        assert!(
            bad.check_display_reasoning().unwrap_err().contains("reply"),
            "{bad_role}"
        );
    }
    // Unknown envelope role leaves role to the caller, other rules still apply.
    let unknown_role = ReadMessage::new(1, "m1", body.clone())
        .with_display_reasoning(vec![dr("thought", 0, "Text.")]);
    assert!(unknown_role.check_display_reasoning().is_ok());

    // Empty text refused.
    let empty_text = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_display_reasoning(vec![dr("thought", 0, "")]);
    assert!(empty_text
        .check_display_reasoning()
        .unwrap_err()
        .contains("text"));

    // Duplicate `part` refused.
    let duplicate = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_part_keys(keys.clone())
        .with_display_reasoning(vec![dr("same", 0, "One."), dr("same", 1, "Two.")]);
    assert!(duplicate
        .check_display_reasoning()
        .unwrap_err()
        .contains("unique"));

    // Bare numbers refused even when keys are not served.
    for number in ["0", "12", "00", "99999999999999999999999"] {
        let bare = ReadMessage::new(1, "m1", body.clone())
            .with_role(role::ASSISTANT)
            .with_display_reasoning(vec![dr(number, 0, "Text.")]);
        assert!(
            bare.check_display_reasoning()
                .unwrap_err()
                .contains("number"),
            "{number}"
        );
    }

    // Stored part key refused when part_keys (or part_digests) is served.
    let stored_key = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_part_keys(keys.clone())
        .with_display_reasoning(vec![dr("part-b", 0, "Text.")]);
    assert!(stored_key
        .check_display_reasoning()
        .unwrap_err()
        .contains("stored part key"));

    let digest_rows = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_display_reasoning(vec![dr("part-a", 0, "Text.")]);
    let mut with_digests = digest_rows;
    with_digests.part_digests = Some(vec![
        PartDigest::new("part-a", &json!(1)),
        PartDigest::new("part-b", &json!(2)),
    ]);
    assert!(with_digests
        .check_display_reasoning()
        .unwrap_err()
        .contains("stored part key"));
    with_digests.display_reasoning = vec![dr("left_out:0", 3, "Past end.")];
    assert!(with_digests
        .check_display_reasoning()
        .unwrap_err()
        .contains("stored parts"));

    // `before` never falling (strictly smaller fails, equal passes).
    let falling = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_display_reasoning(vec![dr("left_out:0", 2, "A."), dr("left_out:1", 1, "B.")]);
    assert!(falling
        .check_display_reasoning()
        .unwrap_err()
        .contains("before"));

    // `before` past stored part count refused when keys served, `before == count` ok.
    let past_end = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_part_keys(keys.clone())
        .with_display_reasoning(vec![dr("left_out:0", 3, "Past end.")]);
    assert!(past_end
        .check_display_reasoning()
        .unwrap_err()
        .contains("before"));
    let at_end = ReadMessage::new(1, "m1", body.clone())
        .with_role(role::ASSISTANT)
        .with_part_keys(keys)
        .with_display_reasoning(vec![dr("left_out:0", 2, "At end.")]);
    assert!(at_end.check_display_reasoning().is_ok());

    // Without served part keys or digests, count and membership cannot be checked
    // from the opaque body; bare-number, uniqueness and order still are.
    let no_keys = ReadMessage::new(1, "m1", body)
        .with_role(role::ASSISTANT)
        .with_display_reasoning(vec![dr(
            "part-a",
            99,
            "Large before without keys is unchecked.",
        )]);
    assert!(no_keys.check_display_reasoning().is_ok());
}

#[test]
fn anthropic_and_gemini_rows_place_blocks_by_position() {
    let anthropic = json!({"role":"assistant","content":[
        {"type":"text","text":"A"},
        {"type":"tool_use","id":"c1","name":"echo","input":{"x":"ééé"}},
        {"type":"text","text":"B"}
    ]});
    let gemini = json!({"kind":"model","role":"model","parts":[
        {"text":"A"},
        {"functionCall":{"id":"c1","name":"echo","args":{"x":"ééé"}}},
        {"text":"B"}
    ]});
    for (profile, body) in [(ANTHROPIC_MESSAGES, &anthropic), (GEMINI_STEPS, &gemini)] {
        assert_eq!(
            tags(&project_with(profile, body, &[])),
            expected_tags(&["text:0", "tool_call:1", "text:2"])
        );
        // Start.
        assert_eq!(
            tags(&project_with(profile, body, &[dr("thought", 0, "t")])),
            expected_tags(&["reasoning:thought", "text:0", "tool_call:1", "text:2"])
        );
        // Middle.
        assert_eq!(
            tags(&project_with(profile, body, &[dr("left_out:0", 1, "t")])),
            expected_tags(&["text:0", "reasoning:left_out:0", "tool_call:1", "text:2"])
        );
        // End (`before` = stored part count).
        assert_eq!(
            tags(&project_with(profile, body, &[dr("left_out:0", 3, "t")])),
            expected_tags(&["text:0", "tool_call:1", "text:2", "reasoning:left_out:0"])
        );
        // Two blocks at the same place keep list order.
        assert_eq!(
            tags(&project_with(
                profile,
                body,
                &[dr("left_out:0", 1, "first"), dr("left_out:1", 1, "second")]
            )),
            expected_tags(&[
                "text:0",
                "reasoning:left_out:0",
                "reasoning:left_out:1",
                "tool_call:1",
                "text:2"
            ])
        );
    }

    // `anthropic-messages` string content is one stored part and one text part.
    let string_body = json!({"role":"assistant","content":"only string"});
    assert_eq!(
        tags(&project_with(
            ANTHROPIC_MESSAGES,
            &string_body,
            &[dr("dr-a", 0, "x"), dr("dr-b", 1, "y")]
        )),
        expected_tags(&["reasoning:dr-a", "text:0", "reasoning:dr-b"])
    );

    // Every stored gemini/anthropic part projects to a part (unknown kinds become
    // `other`, which is shown); `before` past the last shown part goes to the end.
    // Projection itself also places blocks on a non-`model` gemini row without
    // refusing it (entry-level role gating belongs to check_display_reasoning).
    let prompt_step = json!({"kind":"prompt","role":"user","parts":[{"text":"Hi"}]});
    assert_eq!(
        tags(&project_with(
            GEMINI_STEPS,
            &prompt_step,
            &[dr("dr-a", 0, "x"), dr("dr-b", 1, "y")]
        )),
        expected_tags(&["reasoning:dr-a", "text:0", "reasoning:dr-b"])
    );
}

#[test]
fn opencode_aisdk_handles_bookkeeping_drops_and_tool_splits() {
    let body = json!({"info":{"role":"assistant"},"parts":[
        {"id":"step-a","type":"step-start"},
        {"id":"txt-1","type":"text","text":"First"},
        {"id":"tool-1","type":"tool","callID":"call-1","tool":"echo",
         "state":{"status":"completed","input":{"k":1},"output":"done"}},
        {"id":"step-b","type":"step-finish"},
        {"id":"txt-2","type":"text","text":"Last"}
    ]});
    let base = project_with(OPENCODE_AISDK, &body, &[]);
    assert_eq!(
        tags(&base),
        expected_tags(&[
            "text:txt-1",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "text:txt-2"
        ])
    );
    let count = top_level_part_count(OPENCODE_AISDK, &body).unwrap();
    assert_eq!(count, 5, "stored part count includes bookkeeping parts");

    // Start, in front of stored part 1 (shown as text:txt-1).
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &body,
            &[dr("left_out:0", 1, "t")]
        )),
        expected_tags(&[
            "reasoning:left_out:0",
            "text:txt-1",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "text:txt-2"
        ])
    );
    // Middle: in front of split tool slot 2 goes before tool_call, not between call and result.
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &body,
            &[dr("left_out:0", 2, "t")]
        )),
        expected_tags(&[
            "text:txt-1",
            "reasoning:left_out:0",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "text:txt-2"
        ])
    );
    // End (`before` = 5).
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &body,
            &[dr("left_out:0", 5, "t")]
        )),
        expected_tags(&[
            "text:txt-1",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "text:txt-2",
            "reasoning:left_out:0"
        ])
    );
    // Two blocks at the same place before the split part.
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &body,
            &[dr("left_out:0", 2, "a"), dr("left_out:1", 2, "b")]
        )),
        expected_tags(&[
            "text:txt-1",
            "reasoning:left_out:0",
            "reasoning:left_out:1",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "text:txt-2"
        ])
    );
    // In front of a hidden part in the middle (`step-finish` slot 3): next shown is
    // slot 4 (`text:txt-2`), so the block goes after BOTH halves of split slot 2.
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &body,
            &[dr("left_out:0", 3, "t")]
        )),
        expected_tags(&[
            "text:txt-1",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "reasoning:left_out:0",
            "text:txt-2"
        ])
    );
    // In front of a hidden leading part (`step-start` slot 0): next shown is slot 1.
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &body,
            &[dr("left_out:0", 0, "t")]
        )),
        expected_tags(&[
            "reasoning:left_out:0",
            "text:txt-1",
            "tool_call:tool-1",
            "tool_result:tool-1",
            "text:txt-2"
        ])
    );
    // In front of a trailing hidden part with no later shown part: at the end.
    let trailing_hidden = json!({"info":{"role":"assistant"},"parts":[
        {"type":"text","text":"Only"},
        {"type":"step-start"}
    ]});
    assert_eq!(
        tags(&project_with(
            OPENCODE_AISDK,
            &trailing_hidden,
            &[dr("left_out:0", 1, "t")]
        )),
        expected_tags(&["text:0", "reasoning:left_out:0"])
    );
}

#[test]
fn opencode_v2_handles_splits_filtered_units_and_empty_rows() {
    let body = json!({"type":"assistant","content":[
        {"type":"text","text":"One"},
        {"type":"tool","id":"call_v2","name":"echo",
         "state":{"status":"completed","input":{"k":1},"content":[{"type":"text","text":"out"}]}},
        {"type":"text","text":"Two"}
    ]});
    assert_eq!(
        tags(&project_with(OPENCODE_V2, &body, &[])),
        expected_tags(&["text:0", "tool_call:1", "tool_result:1", "text:2"])
    );
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &body,
            &[dr("left_out:0", 0, "t")]
        )),
        expected_tags(&[
            "reasoning:left_out:0",
            "text:0",
            "tool_call:1",
            "tool_result:1",
            "text:2"
        ])
    );
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &body,
            &[dr("left_out:0", 1, "t")]
        )),
        expected_tags(&[
            "text:0",
            "reasoning:left_out:0",
            "tool_call:1",
            "tool_result:1",
            "text:2"
        ])
    );
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &body,
            &[dr("left_out:0", 3, "t")]
        )),
        expected_tags(&[
            "text:0",
            "tool_call:1",
            "tool_result:1",
            "text:2",
            "reasoning:left_out:0"
        ])
    );
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &body,
            &[dr("left_out:0", 1, "a"), dr("left_out:1", 1, "b")]
        )),
        expected_tags(&[
            "text:0",
            "reasoning:left_out:0",
            "reasoning:left_out:1",
            "tool_call:1",
            "tool_result:1",
            "text:2"
        ])
    );
    // `before` 2 is after the whole split slot 1 (both call and result).
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &body,
            &[dr("left_out:0", 2, "t")]
        )),
        expected_tags(&[
            "text:0",
            "tool_call:1",
            "tool_result:1",
            "reasoning:left_out:0",
            "text:2"
        ])
    );

    // Filtered user skill/text units keep stored-unit positions aligned.
    let user = json!({"type":"user","skills":[{"text":"Skill words"},{"name":"no-text"}],"text":"Prompt text"});
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &user,
            &[dr("left_out:0", 1, "t")]
        )),
        expected_tags(&["text:0", "reasoning:left_out:0", "text:1"])
    );

    // A row showing no parts (model-switched counts zero stored parts): blocks go
    // at the end in list order, the only place with no following shown part.
    let hidden_row = json!({"type":"model-switched"});
    assert_eq!(
        tags(&project_with(
            OPENCODE_V2,
            &hidden_row,
            &[dr("left_out:0", 0, "a"), dr("left_out:1", 0, "b")]
        )),
        expected_tags(&["reasoning:left_out:0", "reasoning:left_out:1"])
    );
}

#[test]
fn pi_rows_place_blocks_and_handle_tool_result_merge() {
    let body = json!({"type":"message","id":"m-pi","message":{"role":"assistant","content":[
        {"type":"text","text":"One"},
        {"type":"thinking","thinking":"Stored thinking"},
        {"type":"toolCall","id":"pi-call","name":"echo","arguments":{"a":1}}
    ]}});
    assert_eq!(
        tags(&project_with(PI, &body, &[])),
        expected_tags(&["text:0", "reasoning:1", "tool_call:2"])
    );
    assert_eq!(
        tags(&project_with(PI, &body, &[dr("dr-a", 0, "t")])),
        expected_tags(&["reasoning:dr-a", "text:0", "reasoning:1", "tool_call:2"])
    );
    assert_eq!(
        tags(&project_with(PI, &body, &[dr("dr-a", 1, "t")])),
        expected_tags(&["text:0", "reasoning:dr-a", "reasoning:1", "tool_call:2"])
    );
    assert_eq!(
        tags(&project_with(PI, &body, &[dr("dr-a", 3, "t")])),
        expected_tags(&["text:0", "reasoning:1", "tool_call:2", "reasoning:dr-a"])
    );
    assert_eq!(
        tags(&project_with(
            PI,
            &body,
            &[dr("left_out:0", 1, "a"), dr("left_out:1", 1, "b")]
        )),
        expected_tags(&[
            "text:0",
            "reasoning:left_out:0",
            "reasoning:left_out:1",
            "reasoning:1",
            "tool_call:2"
        ])
    );

    // toolResult merges its stored blocks into one tool_result part: blocks for
    // any stored part inside the merge (before < n) go in front of it, before = n at end.
    let tool_result = json!({"type":"message","id":"m-tr","message":{
        "role":"toolResult","toolCallId":"c1","isError":false,
        "content":[{"type":"text","text":"zero"},{"type":"text","text":"one"}]
    }});
    assert_eq!(top_level_part_count(PI, &tool_result).unwrap(), 2);
    assert_eq!(
        tags(&project_with(PI, &tool_result, &[])),
        expected_tags(&["tool_result:0"])
    );
    assert_eq!(
        tags(&project_with(
            PI,
            &tool_result,
            &[dr("left_out:0", 0, "a"), dr("left_out:1", 1, "b")]
        )),
        expected_tags(&[
            "reasoning:left_out:0",
            "reasoning:left_out:1",
            "tool_result:0"
        ])
    );
    assert_eq!(
        tags(&project_with(
            PI,
            &tool_result,
            &[dr("left_out:0", 2, "end")]
        )),
        expected_tags(&["tool_result:0", "reasoning:left_out:0"])
    );

    // Empty toolResult: zero stored parts, block goes at the end.
    let empty_tool_result = json!({"type":"message","id":"m-tr0","message":{
        "role":"toolResult","toolCallId":"c2","isError":false,"content":[]
    }});
    assert_eq!(top_level_part_count(PI, &empty_tool_result).unwrap(), 0);
    assert_eq!(
        tags(&project_with(
            PI,
            &empty_tool_result,
            &[dr("left_out:0", 0, "t")]
        )),
        expected_tags(&["tool_result:0", "reasoning:left_out:0"])
    );
}

#[test]
fn projection_keeps_limits_and_unknown_profile_refusal() {
    let body = json!({"kind":"model","role":"model","parts":[
        {"functionCall":{"id":"c1","name":"sample","args":{"text":"éééé"}}}
    ]});
    let blocks = vec![dr(
        "thought",
        0,
        "A reasoning text far longer than any tool limit here.",
    )];
    let limits = Limits::new(7, 8, 8);
    let row = display::project_with_facts(
        GEMINI_STEPS,
        &body,
        Some(&limits),
        &ProjectionFacts::default().with_display_reasoning(&blocks),
    )
    .unwrap();
    assert_eq!(
        tags(&row),
        expected_tags(&["reasoning:thought", "tool_call:0"])
    );
    match &row.parts[1] {
        DisplayPart::ToolCall(call) => {
            assert!(call.arguments_truncated);
            assert!(call.arguments.len() as u64 <= limits.arguments_bytes);
        }
        other => panic!("expected tool call, got {other:?}"),
    }
    assert!(row.text.is_empty());

    // Unknown / non-projected profile is still refused by project.
    assert!(display::project_with_facts(
        OWNED_BROCA,
        &json!({"content": []}),
        None,
        &ProjectionFacts::default().with_display_reasoning(&blocks),
    )
    .is_err());
}

#[test]
fn merge_and_extract_round_trip_exporter_and_importer_orders() {
    // Exporter: merge display_reasoning blocks into stored parts at `before`.
    let stored = vec![
        "stored:s0".to_string(),
        "stored:s1".to_string(),
        "stored:s2".to_string(),
    ];
    let blocks = vec![
        dr("left_out:0", 0, "t0"),
        dr("left_out:1", 0, "t0b"),
        dr("left_out:2", 2, "t2"),
        dr("thought", 3, "t3"),
    ];
    let merged: Vec<String> =
        DisplayReasoning::merge(&stored, &blocks, |b| format!("{}|{}", b.part, b.text));
    assert_eq!(
        merged,
        vec![
            "left_out:0|t0",
            "left_out:1|t0b",
            "stored:s0",
            "stored:s1",
            "left_out:2|t2",
            "stored:s2",
            "thought|t3",
        ]
    );

    // Direct merge -> extract round trip recovers identical stored parts and blocks.
    let (extracted_stored, extracted_blocks) = DisplayReasoning::extract(&merged, |item| {
        item.split_once('|')
            .map(|(part, text)| (part.to_owned(), text.to_owned()))
    });
    assert_eq!(extracted_stored, stored);
    assert_eq!(extracted_blocks, blocks);

    // Importer simulation: only signed reasoning is kept in storage; unsigned
    // parts are left out as display_reasoning with left_out:N keys and before
    // equal to the number of kept stored parts preceding them.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Item {
        Stored(&'static str),
        Reasoning(String),
    }
    let imported = vec![
        Item::Reasoning("first thought".into()),
        Item::Reasoning("second thought also before s0".into()),
        Item::Stored("s0"),
        Item::Reasoning("between s0 and s1".into()),
        Item::Stored("s1"),
        Item::Stored("s2"),
        Item::Reasoning("trailing thought".into()),
    ];
    let counter = std::cell::RefCell::new(0_usize);
    let (kept, left_out) = DisplayReasoning::extract(&imported, |item| match item {
        Item::Reasoning(text) => {
            let index = *counter.borrow();
            *counter.borrow_mut() = index + 1;
            Some((format!("left_out:{index}"), text.to_string()))
        }
        Item::Stored(_) => None,
    });
    assert_eq!(
        kept,
        vec![Item::Stored("s0"), Item::Stored("s1"), Item::Stored("s2")]
    );
    assert_eq!(
        left_out.iter().map(|b| b.before).collect::<Vec<_>>(),
        vec![0, 0, 1, 3]
    );
    assert_eq!(
        left_out.iter().map(|b| b.part.as_str()).collect::<Vec<_>>(),
        vec!["left_out:0", "left_out:1", "left_out:2", "left_out:3"]
    );

    // Merging the left-out blocks back into the kept stored parts restores the
    // exact interleaved item order of the imported package.
    let restored = DisplayReasoning::merge(&kept, &left_out, |b| Item::Reasoning(b.text.clone()));
    assert_eq!(restored, imported);
}

#[test]
fn recorded_display_reasoning_vectors_match_and_leave_bodies_alone() {
    let file: Value = serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/read-display-facts.json"
    ))
    .unwrap();
    for (page_key, row_key, profile) in [
        (
            "display_reasoning_page",
            "display_reasoning_row",
            GEMINI_STEPS,
        ),
        (
            "display_reasoning_claude_page",
            "display_reasoning_claude_row",
            ANTHROPIC_MESSAGES,
        ),
    ] {
        let page: ReadPage = serde_json::from_value(file[page_key].clone()).unwrap();
        assert_eq!(serde_json::to_value(&page).unwrap(), file[page_key]);
        let entry = &page.messages[0];
        assert_eq!(entry.role.as_deref(), Some(role::ASSISTANT));
        assert_eq!(entry.check_display_reasoning(), Ok(()));
        assert_eq!(
            entry.display_reasoning.len(),
            if profile == GEMINI_STEPS { 1 } else { 2 }
        );

        let row = display::project_with_facts(
            profile,
            &entry.message,
            None,
            &ProjectionFacts::default().with_display_reasoning(&entry.display_reasoning),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(&row).unwrap(),
            file[row_key],
            "{page_key}"
        );
        let decoded_row: DisplayRow = serde_json::from_value(file[row_key].clone()).unwrap();
        assert_eq!(decoded_row, row);

        // Empty slice projection equals bare project.
        assert_eq!(
            display::project_with_facts(
                profile,
                &entry.message,
                None,
                &ProjectionFacts::default().with_display_reasoning(&[]),
            )
            .unwrap(),
            display::project(profile, &entry.message, None).unwrap()
        );

        // Without the fact, message and part keys are unchanged.
        let mut plain_wire = file[page_key].clone();
        plain_wire["messages"][0]
            .as_object_mut()
            .unwrap()
            .remove("display_reasoning");
        let plain: ReadPage = serde_json::from_value(plain_wire).unwrap();
        assert_eq!(plain.messages[0].message, entry.message);
        assert_eq!(plain.messages[0].part_keys, entry.part_keys);
        assert_eq!(plain.messages[0].digest, entry.digest);

        let mut with_time = entry.clone();
        with_time.written_at = Some(100);
        let raw = HistoryEntry::from_read(with_time.clone()).unwrap();
        assert!(serde_json::to_value(&raw)
            .unwrap()
            .get("display_reasoning")
            .is_none());
        assert!(raw.matches_read(&with_time));
    }

    // Claude sample specifically has two blocks in different places on a reply
    // with opaque part_keys.
    let claude: ReadPage =
        serde_json::from_value(file["display_reasoning_claude_page"].clone()).unwrap();
    let befores: Vec<u32> = claude.messages[0]
        .display_reasoning
        .iter()
        .map(|b| b.before)
        .collect();
    assert_eq!(befores, vec![1, 3]);
    assert_eq!(claude.messages[0].part_keys.as_ref().unwrap().len(), 3);
}

#[test]
fn move_facts_never_carry_display_reasoning() {
    let source = ReadMessage::new(1, "m1", json!({})).with_display_reasoning(vec![dr(
        "thought",
        0,
        "An invented thought.",
    )]);
    assert!(EntryFacts::from_read(source).is_none());

    let source = ReadMessage::new(1, "m1", json!({}))
        .with_sender("module-sender")
        .with_display_reasoning(vec![dr("thought", 0, "An invented thought.")]);
    let facts = EntryFacts::from_read(source).unwrap();
    let wire = serde_json::to_value(&facts).unwrap();
    assert!(wire.get("display_reasoning").is_none());
    assert_eq!(wire["sender"], "module-sender");

    let target = ReadMessage::new(1, "m2", json!({})).with_display_reasoning(vec![dr(
        "target",
        0,
        "kept on destination",
    )]);
    let applied = facts.apply_to(target);
    assert_eq!(applied.display_reasoning.len(), 1);
    assert_eq!(applied.display_reasoning[0].part, "target");

    for bad in [
        json!({"display_reasoning": [{"part": "thought", "before": 0, "text": "x"}]}),
        json!({"display_reasoning": []}),
    ] {
        assert!(serde_json::from_value::<EntryFacts>(bad).is_err());
    }
}
