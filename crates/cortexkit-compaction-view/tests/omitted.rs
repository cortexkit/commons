use cortexkit_compaction_view::{render, rules, tags, vectors};
use cortexkit_role_compaction::{
    digest::content_digest,
    part::{Part, PartBody, ToolPart, ToolStatus},
    read::{Entry, Role},
    rules::{EditCost, ProviderRules, RuleBreak, SignedParts},
    view::{Edit, EditOp, InsertAt, InsertedMessage, View, ViewRefusal},
};
use serde_json::json;

fn text(id: &str) -> Part {
    Part::new(id, PartBody::Text { text: id.into() })
}

fn tool(id: &str, status: ToolStatus) -> Part {
    Part::new(
        id,
        PartBody::Tool(ToolPart::new(id, "read", json!({}), status)),
    )
}

fn marked(part: Part, key: &str, value: serde_json::Value) -> Part {
    let mut wire = serde_json::to_value(part).unwrap();
    wire[key] = value;
    serde_json::from_value(wire).unwrap()
}

fn omitted(part: Part) -> Part {
    marked(part, "omitted", json!(true))
}

fn entry(n: u64, parts: Vec<Part>) -> Entry {
    Entry::new(n, format!("m{n}"), Role::Assistant, 0, parts)
}

fn drop(mid: &str, part: Option<&str>) -> Edit {
    Edit::new(
        1,
        EditOp::Drop {
            mid: mid.into(),
            part: part.map(str::to_owned),
        },
    )
}

fn cut(through: &str) -> Edit {
    Edit::new(
        1,
        EditOp::Cut {
            through: through.into(),
        },
    )
}

fn before(mid: &str) -> Edit {
    Edit::new(
        1,
        EditOp::Insert {
            at: InsertAt::Before(mid.into()),
            message: InsertedMessage::new("head", Role::User, vec!["inserted".into()]),
        },
    )
}

fn signed(id: &str) -> Part {
    marked(text(id), "seal", json!("signed"))
}

fn check_signed(entries: &[Entry], edit: Edit) -> Result<(), RuleBreak> {
    let rules = ProviderRules::new(SignedParts::Bound, EditCost::Suffix);
    rules::check(entries, &[edit], &rules, rules::Floor::none())
}

fn final_turn_removed() -> ViewRefusal {
    ViewRefusal::Rule(RuleBreak::FinalTurnRemoved { index: 0 })
}

#[test]
fn omitted_numbering_recounts_after_a_running_tool_settles() {
    let mut entries = [
        entry(
            1,
            vec![text("a"), tool("call", ToolStatus::Running), text("b")],
        ),
        entry(2, vec![text("c")]),
    ];
    tags::assign_tags(5, &mut entries);
    let numbered = entries.clone();
    assert_eq!(numbered[0].parts[1].tag, Some(7));
    assert_eq!(numbered[0].parts[2].tag, Some(8));
    assert_eq!(numbered[1].parts[0].tag, Some(9));
    entries[0].parts[1] = omitted(tool("call", ToolStatus::Error));
    tags::assign_tags(5, &mut entries);
    assert_eq!(
        entries[0].parts.iter().map(|p| p.tag).collect::<Vec<_>>(),
        [Some(6), None, Some(7)]
    );
    assert_eq!(entries[1].parts[0].tag, Some(8));
    assert_eq!(entries[1].parts[0].digest, numbered[1].parts[0].digest);
    assert_ne!(entries[1].digest, numbered[1].digest);
}

#[test]
fn omitted_parts_are_not_in_the_applied_view_or_plan() {
    let entries = [
        entry(1, vec![text("visible"), omitted(text("hidden"))]),
        entry(2, vec![omitted(text("cut-reply"))]),
    ];
    let rendered = render::apply(&entries, &View::seal(1, vec![])).unwrap();
    assert_eq!(rendered.len(), 1);
    assert_eq!(rendered[0].parts, vec![text("visible")]);
    assert_eq!(render::plan(&entries, &[]).unwrap().items.len(), 1);
}

#[test]
fn omitted_part_addresses_are_refused_for_drop_and_replace() {
    let entries = [
        entry(1, vec![omitted(text("hidden"))]),
        entry(2, vec![text("end")]),
    ];
    for edit in [
        drop("m1", Some("hidden")),
        Edit::new(
            1,
            EditOp::Replace {
                mid: "m1".into(),
                part: "hidden".into(),
                field: "text".into(),
                value: json!("new"),
                expect: entries[0].parts[0].digest.clone(),
            },
        ),
    ] {
        let error = render::plan(&entries, &[edit]).unwrap_err();
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            json!({"code":"omitted_part", "mid":"m1", "part":"hidden"})
        );
    }
    assert_eq!(
        render::plan(&entries, &[drop("m1", Some("missing"))]),
        Err(ViewRefusal::UnknownPart {
            mid: "m1".into(),
            part: "missing".into()
        })
    );
}

#[test]
fn omitted_final_entry_leaves_the_previous_entry_protected() {
    let entries = [
        entry(1, vec![text("visible")]),
        entry(2, vec![omitted(text("cut-reply"))]),
    ];
    assert_eq!(
        render::plan(&entries, &[drop("m1", None)]),
        Err(final_turn_removed())
    );
    assert_eq!(
        render::plan(&entries, &[cut("m2")]),
        Err(final_turn_removed())
    );
    assert_eq!(
        render::plan(&entries, &[drop("m2", None)]),
        render::plan(&entries, &[])
    );
}

#[test]
fn omitted_parts_do_not_satisfy_the_final_entry_remainder() {
    let entries = [entry(1, vec![text("visible"), omitted(text("hidden"))])];
    assert_eq!(
        render::plan(&entries, &[drop("m1", Some("visible"))]),
        Err(final_turn_removed())
    );
    assert_eq!(
        render::plan(&entries, &[drop("m1", None)]),
        Err(final_turn_removed())
    );
}

#[test]
fn omitted_tool_is_not_the_protected_last_call() {
    let entries = [entry(
        1,
        vec![
            tool("visible", ToolStatus::Completed),
            omitted(tool("hidden", ToolStatus::Error)),
        ],
    )];
    assert_eq!(
        render::plan(&entries, &[drop("m1", Some("visible"))]),
        Err(final_turn_removed())
    );
}

#[test]
fn omitted_whole_entry_drop_is_not_a_signed_prefix_edit() {
    let entries = [
        entry(1, vec![omitted(signed("hidden"))]),
        entry(2, vec![signed("kept")]),
    ];
    let edit = drop("m1", None);
    assert_eq!(check_signed(&entries, edit.clone()), Ok(()));
    assert_eq!(
        render::plan(&entries, std::slice::from_ref(&edit)),
        render::plan(&entries, &[])
    );
    let mixed = [
        entry(1, vec![text("visible"), omitted(signed("hidden"))]),
        entries[1].clone(),
    ];
    assert_eq!(
        check_signed(&mixed, edit),
        Err(RuleBreak::SignedPartInvalid {
            mid: "m2".into(),
            part: "kept".into()
        })
    );
}

#[test]
fn absent_omitted_empty_entry_drop_keeps_legacy_signed_refusal() {
    let entries = [entry(1, vec![]), entry(2, vec![signed("kept")])];
    assert_eq!(
        check_signed(&entries, drop("m1", None)),
        Err(RuleBreak::SignedPartInvalid {
            mid: "m2".into(),
            part: "kept".into()
        })
    );
}

#[test]
fn omitted_signed_part_is_not_a_kept_signature() {
    let entries = [entry(1, vec![omitted(signed("hidden"))])];
    assert_eq!(check_signed(&entries, before("m1")), Ok(()));
}

#[test]
fn omitted_entry_still_anchors_cuts_and_inserts() {
    let entries = [
        entry(1, vec![text("old")]),
        entry(2, vec![omitted(text("anchor"))]),
        entry(3, vec![signed("kept")]),
    ];
    let cut = cut("m2");
    let before = before("m2");
    let rendered = render::apply_edits(&entries, std::slice::from_ref(&cut)).unwrap();
    assert_eq!(rendered.len(), 1);
    assert_eq!(rendered[0].parts[0].id, "kept");
    let rendered = render::apply_edits(&entries, std::slice::from_ref(&before)).unwrap();
    assert_eq!(rendered.len(), 3);
    assert_eq!(rendered[0].parts[0].id, "old");
    assert_eq!(
        rendered[1].parts[0].body,
        PartBody::Text {
            text: "inserted".into()
        }
    );
    assert_eq!(rendered[2].parts[0].id, "kept");
    for edit in [cut, before] {
        assert_eq!(
            check_signed(&entries, edit),
            Err(RuleBreak::SignedPartInvalid {
                mid: "m3".into(),
                part: "kept".into()
            })
        );
    }
}

#[test]
fn absent_omitted_matches_base_numbering_and_rendering() {
    let mut bytes = Vec::new();
    for case in 0..64u64 {
        let mut entries = [
            entry(1, vec![text("one"), text("two")]),
            entry(2, vec![tool("call", ToolStatus::Completed), text("three")]),
            entry(3, vec![text("final")]),
        ];
        entries[0].role = [
            Role::User,
            Role::System,
            Role::Assistant,
            Role::Unknown("future".into()),
        ][(case as usize) % 4]
            .clone();
        if let PartBody::Tool(tool) = &mut entries[1].parts[0].body {
            tool.provider_executed = case & 4 != 0;
            tool.output = Some(format!("result {case}").into());
        }
        entries[1].parts[0].digest = cortexkit_role_compaction::part::body_digest(
            entries[1].parts[0].seal.clone(),
            &entries[1].parts[0].body,
        );
        if case & 8 != 0 {
            entries[0].parts.push(Part::new(
                "reasoning",
                PartBody::Reasoning {
                    text: None,
                    text_bytes: Some(case),
                },
            ));
        }
        tags::assign_tags(case * 10, &mut entries);
        let edits = match case >> 4 {
            0 => vec![],
            1 => vec![drop("m1", Some("two"))],
            2 => vec![cut("m1")],
            _ => vec![
                before("m2"),
                Edit::new(
                    1,
                    EditOp::Replace {
                        mid: "m2".into(),
                        part: "three".into(),
                        field: "text".into(),
                        value: json!(format!("replacement {case}")),
                        expect: entries[1].parts[1].digest.clone(),
                    },
                ),
            ],
        };
        let rendered = render::apply(&entries, &View::seal(1, edits.clone())).unwrap();
        let wire_text: Vec<_> = rendered
            .iter()
            .flat_map(|message| message.parts.iter().map(|part| message.wire_text(part)))
            .collect();
        let plan = vectors::call(
            "plan_at",
            json!({"version": 4, "entries": entries, "edits": edits}),
        );
        assert!(plan.get("ok").is_some(), "{plan}");
        bytes.extend([
            serde_json::to_string(&entries).unwrap(),
            serde_json::to_string(&rendered).unwrap(),
            serde_json::to_string(&wire_text).unwrap(),
            serde_json::to_string(&plan).unwrap(),
        ]);
    }
    // Captured with compaction-view 0.5.0. Hash JSON strings, not parsed
    // objects, to catch changes to emitted bytes.
    assert_eq!(
        content_digest(&json!(bytes)),
        "9628621b810a46d8c17d9d2b2c0ac869a37f6a697b3dc4f7aab62719c2341950"
    );
}
