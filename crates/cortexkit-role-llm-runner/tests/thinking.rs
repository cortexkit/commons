//! The `thinking` display fact of `gemini-steps` `model` replies (CONTRACT §4.2, §4.7).

use cortexkit_role_llm_runner::{
    display::{self, DisplayPart, DisplayRow, Limits, ProjectionFacts, TextPart},
    harness_move::EntryFacts,
    history::HistoryEntry,
    read::{ReadMessage, ReadPage, Thinking},
    serializer_profile::{ANTHROPIC_MESSAGES, GEMINI_STEPS, PI},
};
use serde_json::{json, Value};

fn model_body() -> Value {
    json!({
        "id": "step-9",
        "kind": "model",
        "role": "model",
        "parts": [
            {"text": "Answer", "thoughtSignature": "opaque"},
            {"functionCall": {"id": "call-1", "name": "sample", "args": {"text": "éééé"}}}
        ]
    })
}

#[test]
fn thinking_wire_omits_none_and_refuses_null() {
    let fact = Thinking::new("thought", "An invented thought.");
    let wire = serde_json::to_value(&fact).unwrap();
    assert_eq!(
        wire,
        json!({"part": "thought", "text": "An invented thought."})
    );
    let decoded: Thinking = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded, fact);

    let body = model_body();
    let plain = ReadMessage::new(1, "m1", body.clone()).with_role("assistant");
    let plain_wire = serde_json::to_value(&plain).unwrap();
    assert!(plain_wire.get("thinking").is_none());
    assert_eq!(
        serde_json::from_str::<Value>(&serde_json::to_string(&plain).unwrap()).unwrap(),
        plain_wire
    );
    let from_wire: ReadMessage = serde_json::from_value(plain_wire.clone()).unwrap();
    assert_eq!(from_wire.thinking, None);
    assert_eq!(from_wire, plain);

    let decorated = plain.clone().with_thinking(fact.clone());
    let decorated_wire = serde_json::to_value(&decorated).unwrap();
    assert_eq!(
        decorated_wire["thinking"],
        json!({"part":"thought","text":"An invented thought."})
    );
    let back: ReadMessage = serde_json::from_value(decorated_wire.clone()).unwrap();
    assert_eq!(back, decorated);
    assert_eq!(serde_json::to_value(back).unwrap(), decorated_wire);

    let mut null = plain_wire;
    null["thinking"] = Value::Null;
    assert!(serde_json::from_value::<ReadMessage>(null).is_err());

    // Absent `thinking` decodes as none and never writes `null`.
    let absent: ReadMessage = serde_json::from_value(json!({
        "ordinal": 1, "mid": "m1", "message": body
    }))
    .unwrap();
    assert!(absent.thinking.is_none());
    assert!(serde_json::to_value(absent)
        .unwrap()
        .get("thinking")
        .is_none());
}

#[test]
fn check_thinking_validates_role_text_and_known_keys() {
    let base = ReadMessage::new(1, "m1", model_body())
        .with_role("assistant")
        .with_thinking(Thinking::new("thought", "An invented thought."));
    let keys = ["0", "1"];
    assert_eq!(base.check_thinking("assistant", &keys), Ok(()));
    assert!(base.check_thinking("user", &keys).is_err());
    assert!(base.check_thinking("tool", &keys).is_err());
    assert!(base.check_thinking("system", &keys).is_err());
    assert!(base.check_thinking("model", &keys).is_err());

    // The envelope's own `role`, when present, must agree too.
    let mut wrong_envelope_role = base.clone();
    wrong_envelope_role.role = Some("user".into());
    assert!(wrong_envelope_role
        .check_thinking("assistant", &keys)
        .is_err());

    // Without envelope `role`, the caller's known role is enough.
    let mut no_role = base.clone();
    no_role.role = None;
    assert_eq!(no_role.check_thinking("assistant", &keys), Ok(()));

    // An absent fact makes no claim.
    let empty = ReadMessage::new(1, "m1", model_body()).with_role("user");
    assert_eq!(empty.check_thinking("user", &keys), Ok(()));

    // Empty text and a stored part key are refused.
    let empty_text = ReadMessage::new(1, "m1", model_body())
        .with_role("assistant")
        .with_thinking(Thinking::new("thought", ""));
    assert!(empty_text.check_thinking("assistant", &keys).is_err());
    for key in keys {
        let stored_key = ReadMessage::new(1, "m1", model_body())
            .with_role("assistant")
            .with_thinking(Thinking::new(key, "An invented thought."));
        assert!(stored_key.check_thinking("assistant", &keys).is_err());
    }
    // A non-stored key passes even when `part_keys` is empty (no stored parts).
    assert_eq!(base.check_thinking("assistant", &[]), Ok(()));
}

#[test]
fn projection_prepends_thinking_and_keeps_ids_text_and_limits() {
    let body = model_body();
    let fact = Thinking::new(
        "thought",
        "A whole invented thought that no tool limit cuts.",
    );
    let limits = Limits::new(7, 8, 8);

    let without = display::project_with_facts(
        GEMINI_STEPS,
        &body,
        Some(&limits),
        &ProjectionFacts::default(),
    )
    .unwrap();
    assert_eq!(
        without,
        display::project(GEMINI_STEPS, &body, Some(&limits)).unwrap()
    );

    let row = display::project_with_facts(
        GEMINI_STEPS,
        &body,
        Some(&limits),
        &ProjectionFacts::default().with_thinking(&fact),
    )
    .unwrap();
    assert_eq!(row.role, "assistant");
    assert_eq!(row.text, "Answer", "reasoning never joins into row text");
    assert_eq!(
        row.parts.first(),
        Some(&DisplayPart::Reasoning(TextPart::new(
            "thought", &fact.text
        )))
    );
    assert_eq!(row.parts[1].part(), "0");
    assert_eq!(row.parts[2].part(), "1");
    match &row.parts[2] {
        DisplayPart::ToolCall(call) => {
            assert!(call.arguments_truncated, "tool limits still cut tool parts");
            assert!(call.arguments.len() as u64 <= limits.arguments_bytes);
        }
        other => panic!("expected tool call third, got {other:?}"),
    }

    // Stored reasoning parts and the fact's reasoning part obey limits alike:
    // neither is cut by tool-payload limits.
    let mut body_with_stored_thought = body.clone();
    body_with_stored_thought["parts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"text": fact.text, "thought": true}));
    let stored_row = display::project_with_facts(
        GEMINI_STEPS,
        &body_with_stored_thought,
        Some(&limits),
        &ProjectionFacts::default().with_thinking(&fact),
    )
    .unwrap();
    assert_eq!(
        stored_row.parts[3],
        DisplayPart::Reasoning(TextPart::new("2", &fact.text)),
        "a stored reasoning part is uncut, exactly like the fact's part"
    );

    // Round-trips on the wire as an ordinary reasoning part.
    let decoded: DisplayRow = serde_json::from_value(serde_json::to_value(&row).unwrap()).unwrap();
    assert_eq!(decoded, row);
}

#[test]
fn projection_refuses_thinking_on_other_profiles_or_kinds() {
    let fact = Thinking::new("thought", "An invented thought.");
    let body = model_body();
    for profile in [ANTHROPIC_MESSAGES, PI, "owned-broca", "future-profile"] {
        assert!(
            display::project_with_facts(
                profile,
                &body,
                None,
                &ProjectionFacts::default().with_thinking(&fact),
            )
            .is_err(),
            "{profile} must refuse thinking"
        );
    }
    for kind in ["prompt", "tool", "checkpoint", "other"] {
        let step = json!({"kind": kind, "role": "user", "parts": []});
        assert!(
            display::project_with_facts(
                GEMINI_STEPS,
                &step,
                None,
                &ProjectionFacts::default().with_thinking(&fact),
            )
            .is_err(),
            "{kind} step must refuse thinking"
        );
    }
    let empty = Thinking::new("thought", "");
    assert!(display::project_with_facts(
        GEMINI_STEPS,
        &body,
        None,
        &ProjectionFacts::default().with_thinking(&empty),
    )
    .is_err());
}

#[test]
fn recorded_vector_matches_read_entry_and_display_projection() {
    let file: Value = serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/read-display-facts.json"
    ))
    .unwrap();
    let page: ReadPage = serde_json::from_value(file["thinking_page"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&page).unwrap(), file["thinking_page"]);
    let entry = &page.messages[0];
    assert_eq!(entry.message["kind"], "model");
    assert_eq!(entry.check_thinking("assistant", &["0", "1"]), Ok(()));

    let fact = entry.thinking.as_ref().unwrap();
    let row = display::project_with_facts(
        GEMINI_STEPS,
        &entry.message,
        None,
        &ProjectionFacts::default().with_thinking(fact),
    )
    .unwrap();
    assert_eq!(serde_json::to_value(&row).unwrap(), file["thinking_row"]);
    let decoded_row: DisplayRow = serde_json::from_value(file["thinking_row"].clone()).unwrap();
    assert_eq!(decoded_row, row);

    // Removing the fact leaves message bytes, part keys and digests untouched,
    // and the bare body projects without the leading reasoning part.
    let mut plain_wire = file["thinking_page"].clone();
    plain_wire["messages"][0]
        .as_object_mut()
        .unwrap()
        .remove("thinking");
    let plain: ReadPage = serde_json::from_value(plain_wire).unwrap();
    assert_eq!(plain.messages[0].message, entry.message);
    assert_eq!(plain.messages[0].part_keys, entry.part_keys);
    assert_eq!(plain.messages[0].digest, entry.digest);
    let plain_row = display::project(GEMINI_STEPS, &plain.messages[0].message, None).unwrap();
    let keys: Vec<&str> = plain_row.parts.iter().map(DisplayPart::part).collect();
    assert_eq!(keys, vec!["0", "1"]);

    // Raw history entries do not carry the `thinking` fact.
    let mut with_time = entry.clone();
    with_time.written_at = Some(1797287655469);
    let raw = HistoryEntry::from_read(with_time.clone()).unwrap();
    assert!(serde_json::to_value(&raw)
        .unwrap()
        .get("thinking")
        .is_none());
    assert!(raw.matches_read(&with_time));
}

#[test]
fn move_facts_never_carry_thinking() {
    let source = ReadMessage::new(1, "m1", model_body())
        .with_thinking(Thinking::new("thought", "An invented thought."));
    assert!(EntryFacts::from_read(source).is_none());

    let source = ReadMessage::new(1, "m1", model_body())
        .with_sender("module-sender")
        .with_thinking(Thinking::new("thought", "An invented thought."));
    let facts = EntryFacts::from_read(source).unwrap();
    let wire = serde_json::to_value(&facts).unwrap();
    assert!(wire.get("thinking").is_none());
    assert_eq!(wire["sender"], "module-sender");

    let target = ReadMessage::new(1, "m2", json!({}));
    assert!(facts.apply_to(target).thinking.is_none());

    for bad in [
        json!({"thinking": {"part": "thought", "text": "x"}}),
        json!({"sender": "module-sender", "thinking": {"part": "thought", "text": "x"}}),
    ] {
        assert!(serde_json::from_value::<EntryFacts>(bad).is_err());
    }
}
