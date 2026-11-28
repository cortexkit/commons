use cortexkit_role_compaction::{
    notice::{Event, NoticeRequest},
    part::{body_digest, Part, PartBody, ToolPart, ToolStatus},
    provides_omitted_parts,
    read::{entry_digest, Entry, Role},
    view::{ApplyViewAnswer, ApplyViewRequest, EditOp, ViewRefusal},
    COMPACTION_OMITTED_PARTS_PROVIDES, COMPACTION_PROVIDES,
};
use serde_json::{json, Value};

fn tool(status: ToolStatus) -> Part {
    Part::new(
        "call",
        PartBody::Tool(ToolPart::new("c", "read", json!({}), status)),
    )
}

#[test]
fn omitted_part_serializes_true_only_in_full_and_compact() {
    let mut part = tool(ToolStatus::Error);
    if let PartBody::Tool(tool) = &mut part.body {
        tool.output = Some("not run".into());
        tool.output_bytes = Some(7);
    }
    let plain = serde_json::to_value(&part).unwrap();
    assert_eq!(plain.get("omitted"), None);
    for marker in [None, Some(false), Some(true)] {
        let mut wire = plain.clone();
        if let Some(value) = marker {
            wire["omitted"] = json!(value);
        }
        let decoded: Part = serde_json::from_value(wire).unwrap();
        let compact = serde_json::to_value(decoded.compact()).unwrap();
        let full = serde_json::to_value(decoded).unwrap();
        let expected = marker.filter(|&value| value).map(|_| json!(true));
        assert_eq!(full.get("omitted"), expected.as_ref());
        assert_eq!(compact.get("omitted"), expected.as_ref());
        assert_eq!(full["output"], "not run");
        assert_eq!(compact.get("output"), None);
        assert_eq!(compact["output_bytes"], 7);
    }
}

#[test]
fn omitted_part_marker_rejects_non_booleans() {
    for marker in [Value::Null, json!(1), json!("true")] {
        let mut wire = serde_json::to_value(tool(ToolStatus::Error)).unwrap();
        wire["omitted"] = marker;
        assert!(serde_json::from_value::<Part>(wire).is_err());
    }
}

#[test]
fn omitted_ignores_only_envelope_marker_for_checksums() {
    let original = Part::new(
        "call",
        PartBody::Tool(ToolPart::new(
            "c",
            "read",
            json!({"omitted": true}),
            ToolStatus::Error,
        )),
    );
    let mut wire = serde_json::to_value(&original).unwrap();
    wire["omitted"] = json!(true);
    let mut marked: Part = serde_json::from_value(wire).unwrap();
    assert_eq!(serde_json::to_value(&marked).unwrap()["omitted"], true);
    assert_eq!(
        body_digest(marked.seal.clone(), &marked.body),
        original.digest
    );
    assert_ne!(marked.digest, tool(ToolStatus::Error).digest);
    let checksum = |part: &Part| entry_digest(Role::Assistant, None, std::slice::from_ref(part));
    assert_eq!(checksum(&marked), checksum(&original));
    marked.tag = Some(9);
    assert_ne!(checksum(&marked), checksum(&original));
}

#[test]
fn omitted_settlement_changes_checksum_even_in_an_unknown_number_stretch() {
    let before = Entry::new(
        1,
        "m1",
        Role::Assistant,
        0,
        vec![
            tool(ToolStatus::Running),
            Part::new(
                "text",
                PartBody::Text {
                    text: "later".into(),
                },
            ),
        ],
    );
    let mut wire = serde_json::to_value(&before).unwrap();
    wire["numbers_unknown"] = json!(true);
    let before: Entry = serde_json::from_value(wire.clone()).unwrap();
    let mut part = serde_json::to_value(tool(ToolStatus::Error)).unwrap();
    part["omitted"] = json!(true);
    wire["parts"][0] = part;
    let after: Entry = serde_json::from_value(wire).unwrap();
    assert_eq!(
        serde_json::to_value(&after).unwrap()["parts"][0]["omitted"],
        true
    );
    assert_eq!(before.parts[0].tag, None);
    assert_eq!(after.parts[0].tag, None);
    assert_ne!(before.parts[0].digest, after.parts[0].digest);
    assert_ne!(before.digest, entry_digest(after.role, None, &after.parts));
}

#[test]
fn omitted_parts_declaration_is_exact_and_provider_declared() {
    assert_eq!(
        COMPACTION_OMITTED_PARTS_PROVIDES,
        "compaction-omitted-parts/v1"
    );
    for capabilities in [
        vec![],
        vec![COMPACTION_PROVIDES.into()],
        vec!["compaction-omitted-parts/v2".into()],
        vec!["compaction-omitted-parts/v1-extra".into()],
    ] {
        assert!(!provides_omitted_parts(&capabilities));
    }
    assert!(provides_omitted_parts(&[
        COMPACTION_PROVIDES.into(),
        COMPACTION_OMITTED_PARTS_PROVIDES.into(),
    ]));
}

const BORN: &str = include_str!("../test-vectors/compaction-v2/omitted-parts-born.json");
const SETTLEMENT: &str =
    include_str!("../test-vectors/compaction-v2/notice-omitted-settlement.json");
const REFUSAL: &str = include_str!("../test-vectors/compaction-v2/view-omitted-part-refused.json");

fn verify_digests(entry: &Entry) {
    for part in &entry.parts {
        assert_eq!(body_digest(part.seal.clone(), &part.body), part.digest);
    }
    assert_eq!(
        entry_digest(entry.role.clone(), entry.notice.as_ref(), &entry.parts),
        entry.digest
    );
}

#[test]
fn omitted_born_example_keeps_stored_parts_and_skips_their_numbers() {
    let wire: Value = serde_json::from_str(BORN).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(wire["entries"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&entries).unwrap(), wire["entries"]);
    for entry in &entries {
        verify_digests(entry);
    }
    assert_eq!(entries[1].parts.len(), 2);
    assert_eq!(entries[3].parts.len(), 1);
    for part in entries[1].parts.iter().chain(&entries[3].parts) {
        assert!(part.omitted);
        assert_eq!(part.tag, None);
        assert_eq!(part.tokens, None);
    }
    let checkpoint = wire["checkpoint"].as_u64().unwrap();
    assert_eq!(entries[0].parts[0].tag, Some(checkpoint + 1));
    assert_eq!(entries[2].parts[0].tag, Some(checkpoint + 2));
    let final_visible = entries
        .iter()
        .rfind(|entry| entry.parts.iter().any(|part| !part.omitted))
        .unwrap();
    assert_eq!(final_visible.mid, wire["protected_final"].as_str().unwrap());
}

#[test]
fn omitted_settlement_example_resends_compact_entries_as_a_transcript_change() {
    let wire: Value = serde_json::from_str(SETTLEMENT).unwrap();
    let parse = |which: &str| -> NoticeRequest {
        let notice = &wire[which];
        assert_eq!(notice["method"], "compaction.notice");
        let decoded: NoticeRequest = serde_json::from_value(notice["params"].clone()).unwrap();
        assert_eq!(serde_json::to_value(&decoded).unwrap(), notice["params"]);
        for entry in &decoded.entries {
            // The example has no withheld output, so full digests can be
            // checked from the compact entries too.
            verify_digests(entry);
            for part in &entry.parts {
                assert_eq!(part.compact(), *part);
            }
        }
        let last = decoded.entries.last().unwrap();
        let newest = decoded.newest.as_ref().unwrap();
        assert_eq!(
            (newest.ordinal, &newest.mid, &newest.digest),
            (last.ordinal, &last.mid, &last.digest)
        );
        decoded
    };
    let before = parse("before");
    let after = parse("after");
    assert!(before.events.is_empty());
    assert_eq!(after.seq, before.seq + 1);
    assert_eq!(
        after.events,
        [Event::TranscriptChanged {
            from_ordinal: before.entries[0].ordinal
        }]
    );
    let running = &before.entries[0].parts[1];
    let settled = &after.entries[0].parts[1];
    assert_eq!(before.entries[0].mid, after.entries[0].mid);
    assert_eq!(running.id, settled.id);
    assert!(matches!(&running.body, PartBody::Tool(tool) if tool.status == ToolStatus::Running));
    assert!(matches!(&settled.body, PartBody::Tool(tool) if tool.status == ToolStatus::Error));
    assert!(!running.omitted);
    assert!(settled.omitted);
    assert_eq!(
        (running.tag, settled.tag, settled.tokens),
        (Some(3), None, None)
    );
    assert_ne!(running.digest, settled.digest);
    assert_ne!(before.entries[0].digest, after.entries[0].digest);
    assert_eq!(
        (
            before.entries[1].parts[0].tag,
            after.entries[1].parts[0].tag
        ),
        (Some(4), Some(3))
    );
    assert_eq!(
        before.entries[1].parts[0].digest,
        after.entries[1].parts[0].digest
    );
    assert_ne!(before.entries[1].digest, after.entries[1].digest);
}

#[test]
fn omitted_edit_example_names_a_stored_omitted_part_and_has_a_typed_refusal() {
    let wire: Value = serde_json::from_str(REFUSAL).unwrap();
    assert_eq!(wire["request"]["method"], "session.apply_view");
    let request: ApplyViewRequest =
        serde_json::from_value(wire["request"]["params"].clone()).unwrap();
    assert!(request.view.verify());
    let EditOp::Drop {
        mid,
        part: Some(part),
    } = &request.view.edits[0].op
    else {
        panic!("expected a drop naming a part");
    };
    let born: Value = serde_json::from_str(BORN).unwrap();
    let entries: Vec<Entry> = serde_json::from_value(born["entries"].clone()).unwrap();
    let target = entries.iter().find(|entry| &entry.mid == mid).unwrap();
    assert!(
        target
            .parts
            .iter()
            .find(|candidate| &candidate.id == part)
            .unwrap()
            .omitted
    );
    let refusal: ApplyViewAnswer = serde_json::from_value(wire["answer"].clone()).unwrap();
    assert_eq!(
        refusal,
        ApplyViewAnswer::Refused {
            refusal: ViewRefusal::OmittedPart {
                mid: mid.clone(),
                part: part.clone()
            }
        }
    );
    assert_eq!(serde_json::to_value(refusal).unwrap(), wire["answer"]);
}
