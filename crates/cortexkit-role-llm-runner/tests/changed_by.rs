//! `changed_by` on read entries, history entries, display rows and live events
//! (CONTRACT §11.2, `message_changed_by`).

use cortexkit_role_llm_runner::{
    display::{self, DisplayRow, ProjectionFacts},
    history::HistoryEntry,
    live::LiveEvent,
    read::{role, ReadMessage},
};
use serde_json::{json, Value};

fn samples() -> Value {
    serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/changed-by.json"
    ))
    .unwrap()
}

#[test]
fn every_surface_names_the_same_modules_in_the_same_order() {
    let file = samples();
    let read: ReadMessage = serde_json::from_value(file["read_entry"].clone()).unwrap();
    assert_eq!(json!(read), file["read_entry"]);
    assert_eq!(read.changed_by, ["hide-phones", "hide-names"]);
    assert_eq!(read.check_changed_by(role::USER), Ok(()));

    let history: HistoryEntry = serde_json::from_value(file["history_entry"].clone()).unwrap();
    assert_eq!(json!(history), file["history_entry"]);
    assert_eq!(HistoryEntry::from_read(read.clone()).unwrap(), history);
    assert!(history.matches_read(&read));
    assert!(!history.with_changed_by(vec![]).matches_read(&read));

    let facts = ProjectionFacts::default().with_changed_by(&read.changed_by);
    let profile = file["body_profile"].as_str().unwrap();
    let row = display::project_with_facts(profile, &read.message, None, &facts).unwrap();
    let mut wire = json!(row);
    assert_eq!(wire["parts"].as_array().unwrap().len(), 3);
    wire["parts"] = json!([]);
    assert_eq!(wire, file["display_row"]);
    let row: DisplayRow = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(json!(row), wire);

    for event in file["events"].as_array().unwrap() {
        let decoded = LiveEvent::decode_strict(event).unwrap();
        assert_eq!(json!(decoded), *event);
        let (LiveEvent::MessageStarted(message) | LiveEvent::MessageFinished(message)) = decoded
        else {
            panic!("{event} is a message event");
        };
        assert_eq!(message.changed_by, read.changed_by);
    }
}

#[test]
fn an_unchanged_message_has_no_member_at_all() {
    let file = samples();
    let mut wire = file["read_entry"].clone();
    wire.as_object_mut().unwrap().remove("changed_by");
    let read: ReadMessage = serde_json::from_value(wire.clone()).unwrap();
    assert!(read.changed_by.is_empty());
    assert_eq!(json!(read), wire);
    let facts = ProjectionFacts::default().with_changed_by(&read.changed_by);
    let row = display::project_with_facts("anthropic-messages", &read.message, None, &facts);
    assert!(json!(row.unwrap()).get("changed_by").is_none());
}

#[test]
fn a_malformed_list_is_refused_everywhere() {
    let file = samples();
    for case in file["refused"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let reason = case["reason"].as_str().unwrap();
        let with = |mut wire: Value| {
            wire["changed_by"] = case["changed_by"].clone();
            wire
        };
        let read = with(file["read_entry"].clone());
        if case["at"] == "check" {
            let read: ReadMessage = serde_json::from_value(read).unwrap();
            let role = case["role"].as_str().unwrap();
            assert_eq!(read.check_changed_by(role), Err(reason), "{name}");
            continue;
        }
        let event = with(file["events"][0].clone());
        for error in [
            serde_json::from_value::<ReadMessage>(read).map_err(|e| e.to_string()),
            serde_json::from_value::<HistoryEntry>(with(file["history_entry"].clone()))
                .map(|_| ReadMessage::new(1, "", Value::Null))
                .map_err(|e| e.to_string()),
            serde_json::from_value::<DisplayRow>(with(file["display_row"].clone()))
                .map(|_| ReadMessage::new(1, "", Value::Null))
                .map_err(|e| e.to_string()),
            LiveEvent::decode_strict(&event).map(|_| ReadMessage::new(1, "", Value::Null)),
        ] {
            let error = error.expect_err(name);
            assert!(error.contains(reason), "{name}: {error}");
        }
    }
}
