use cortexkit_causes::{
    compatible, AllowError, As, CauseDefinition, CauseList, Group, Join, ListError, Phrase,
    PhraseDefinition, Problem, StaticCauseDefinition, StaticCauseList, StaticPhraseDefinition,
    StaticValueSpec, Text, TextError, Value, ValueSpec, ValueType,
};
use serde_json::json;

fn assert_rejected(text: &Text, expected: TextError) {
    assert_eq!(text.check(), Err(expected.clone()));
    let json = serde_json::to_value(text).unwrap();
    assert_eq!(Text::from_json(&json), Err(expected));
    assert!(serde_json::from_value::<Text>(json).is_err());
}

#[test]
fn phrases_reject_a_third_join_level() {
    let inner = Text::joined(Join::COMMAS, vec![Text::written("Pine Lane")]);
    let two = Text::joined(Join::SENTENCES, vec![inner]);
    assert_eq!(two.check(), Ok(()));
    assert_eq!(
        Text::from_json(&serde_json::to_value(&two).unwrap()),
        Ok(two.clone())
    );
    assert_rejected(
        &Text::joined(Join::PARAGRAPHS, vec![two]),
        TextError::JoinTooDeep,
    );
}

#[test]
fn phrases_reject_as_written_inside_join() {
    assert_eq!(Text::from_json(&json!("as_written")), Ok(Text::AsWritten));
    let text = Text::joined(
        Join::SENTENCES,
        vec![
            Text::Phrase(Phrase::new("delivery_requested")),
            Text::AsWritten,
        ],
    );
    assert_rejected(&text, TextError::AsWrittenInJoin);
}

#[test]
fn phrases_reject_written_outside_join() {
    assert_rejected(&Text::written("Pine Lane"), TextError::WrittenOutsideJoin);
}

#[test]
fn phrases_reject_thing_without_name() {
    let text =
        Text::Phrase(Phrase::new("parcel_ready").with_value("locker", Value::thing("locker-a")));
    assert_rejected(
        &text,
        TextError::InvalidValue {
            name: "locker".into(),
            reason: "a thing in a phrase needs its name",
        },
    );
}

#[test]
fn phrases_reject_33_join_parts() {
    let mut parts = vec![Text::written("Pine Lane"); 32];
    let full = Text::joined(Join::LINES, parts.clone());
    assert_eq!(full.check(), Ok(()));
    assert_eq!(
        Text::from_json(&serde_json::to_value(&full).unwrap()),
        Ok(full)
    );
    parts.push(Text::written("Locker A"));
    assert_rejected(
        &Text::joined(Join::LINES, parts),
        TextError::InvalidJoinLength { count: 33 },
    );
}

#[test]
fn phrases_preserve_unknown_join_on_read() {
    let json = json!({"join": "future_separator", "of": [{"written": "Pine Lane"}]});
    let text = Text::from_json(&json).unwrap();
    let Text::Joined { join, .. } = &text else {
        panic!("expected a join")
    };
    assert!(!join.known());
    assert_eq!(join.as_str(), "future_separator");
    assert_eq!(text.check(), Ok(()));
    assert_eq!(serde_json::to_value(&text).unwrap(), json);
    assert_eq!(serde_json::from_value::<Text>(json).unwrap(), text);
}

#[test]
fn phrases_ignore_unknown_members_but_refuse_malformed_known_members() {
    let text = Text::from_json(&json!({"join": "lines", "extra": null, "of": [
        {"code": "parcel_ready", "extra": []},
        {"written": "Pine Lane", "extra": {"nested": true}}
    ]}))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&text).unwrap(),
        json!({"join": "lines", "of": [
            {"code": "parcel_ready"}, {"written": "Pine Lane"}
        ]})
    );
    for bad in [
        json!({"code": "parcel_ready", "module": null}),
        json!({"code": "parcel_ready", "values": null}),
        json!({"code": "parcel_ready", "values": {"locker": {"id": "x", "name": 3}}}),
        json!({"code": "BAD_CODE"}),
        json!({"code": "parcel_ready", "written": "Pine Lane"}),
        json!({"join": " padded ", "of": [{"code": "parcel_ready"}]}),
    ] {
        assert!(Text::from_json(&bad).is_err(), "read {bad} as a text");
    }
}

#[test]
fn phrases_list_refuses_a_thing_without_name() {
    let list = CauseList::new("parcel-desk").with_phrase(
        definition("parcel_ready", As::SENTENCE).with_value(ValueSpec::thing("locker", "place")),
    );
    let ready = |locker| Phrase::new("parcel_ready").with_value("locker", locker);
    assert_eq!(
        list.allows_phrase(&ready(Value::thing_named("locker-a", "Pine Lane"))),
        Ok(())
    );
    assert!(matches!(
        list.allows_phrase(&ready(Value::thing("locker-a"))),
        Err(AllowError::InvalidValue { .. })
    ));
}

fn definition(code: &str, usage: &str) -> PhraseDefinition {
    PhraseDefinition::new(code, usage, "Words for the parcel delivery.")
}

#[test]
fn phrases_reject_code_shared_with_cause() {
    let list = CauseList::new("parcel-desk")
        .with_cause(CauseDefinition::new(
            "parcel_ready",
            Group::OTHER,
            "A parcel is ready.",
        ))
        .with_phrase(definition("parcel_ready", As::TITLE));
    let expected = ListError::DuplicateCode {
        code: "parcel_ready".into(),
    };
    assert_eq!(list.check(), Err(expected.clone()));
    assert_eq!(CauseList::parse(list.to_json()), Err(expected));
}

#[test]
fn phrases_reject_unknown_option() {
    let list = CauseList::new("parcel-desk").with_phrases([
        definition("delivery_window", As::VALUE)
            .with_value(ValueSpec::choice("window", ["morning", "afternoon"])),
        definition("delivery_windows", As::VALUE)
            .with_value(ValueSpec::choices("windows", ["morning", "afternoon"])),
    ]);
    for (code, name, value) in [
        ("delivery_window", "window", Value::choice("midnight")),
        (
            "delivery_windows",
            "windows",
            Value::choices(["morning", "midnight"], 2),
        ),
    ] {
        let phrase = Phrase::new(code).with_value(name, value);
        let expected = Err(AllowError::ChoiceNotInOptions {
            code: code.into(),
            value: name.into(),
            found: "midnight".into(),
        });
        assert_eq!(list.allows_phrase(&phrase), expected);
        assert_eq!(
            list.allows_text(&Text::Phrase(phrase)),
            expected.map(|()| 0)
        );
    }
}

#[test]
fn phrases_check_only_own_codes_in_text_order() {
    let list = CauseList::new("parcel-desk")
        .with_phrase(definition("parcel_title", As::TITLE))
        .with_phrase(
            definition("delivery_window", As::VALUE)
                .with_value(ValueSpec::choice("window", ["morning"])),
        );
    let parts = vec![
        Text::Phrase(Phrase::new("parcel_title")),
        Text::joined(
            Join::LINES,
            vec![
                Text::Phrase(Phrase::new("outside_notice").with_module("another-desk")),
                Text::written("Pine Lane"),
                Text::Phrase(
                    Phrase::new("delivery_window")
                        .with_module("parcel-desk")
                        .with_value("window", Value::choice("morning")),
                ),
            ],
        ),
        Text::Phrase(Phrase::new("another_notice").with_module("another-desk")),
    ];
    let text = Text::joined(Join::PARAGRAPHS, parts);
    assert_eq!(
        text.phrases().map(|p| p.code.as_str()).collect::<Vec<_>>(),
        [
            "parcel_title",
            "outside_notice",
            "delivery_window",
            "another_notice"
        ]
    );
    assert_eq!(list.allows_text(&text), Ok(2));
    assert_eq!(list.allows_text(&Text::AsWritten), Ok(0));
    assert!(matches!(
        list.allows_phrase(&Phrase::new("parcel_title").with_module("another-desk")),
        Err(AllowError::ModuleMismatch { .. })
    ));
    for (phrase, expected) in [
        (
            Phrase::new("delivery_window"),
            AllowError::MissingValue {
                code: "delivery_window".into(),
                value: "window".into(),
            },
        ),
        (
            Phrase::new("parcel_title").with_value("unexpected", Value::count(1)),
            AllowError::UndeclaredValue {
                code: "parcel_title".into(),
                value: "unexpected".into(),
            },
        ),
        (
            Phrase::new("delivery_window").with_value("window", Value::count(1)),
            AllowError::ValueTypeMismatch {
                code: "delivery_window".into(),
                value: "window".into(),
                expected: ValueType::Choice,
            },
        ),
        (
            Phrase::new("unknown"),
            AllowError::UnknownCode {
                code: "unknown".into(),
            },
        ),
    ] {
        assert_eq!(list.allows_text(&Text::Phrase(phrase)), Err(expected));
    }
}

#[test]
fn phrases_static_list_sorts_and_preserves_open_as() {
    const LIST: StaticCauseList = StaticCauseList {
        owner: "parcel-desk",
        causes: &[StaticCauseDefinition::new(
            "locker_unavailable",
            Group::NOT_FOUND,
            "Choose another locker.",
        )],
    };
    const PHRASES: &[StaticPhraseDefinition] = &[
        StaticPhraseDefinition::new("parcel_title", "future_usage", "Title of the approval.")
            .retired(),
        StaticPhraseDefinition::new(
            "delivery_window",
            As::VALUE,
            "The selected delivery window.",
        )
        .with_values(&[StaticValueSpec::choice("window", &["morning"])]),
    ];
    let list = LIST.to_list_with_phrases(PHRASES);
    assert_eq!(list.check(), Ok(()));
    let unsorted = serde_json::to_vec(&list).unwrap();
    assert!(matches!(
        CauseList::parse(unsorted),
        Err(ListError::CodesNotSorted { .. })
    ));
    let json = list.to_json();
    let parsed = CauseList::parse(&json).unwrap();
    assert_eq!(parsed.to_json(), json);
    assert_eq!(parsed.causes, LIST.to_list().causes);
    assert_eq!(parsed.phrases[0].code, "delivery_window");
    assert_eq!(
        parsed.phrases[0].values,
        [ValueSpec::choice("window", ["morning"])]
    );
    assert_eq!(parsed.phrases[1].r#as.as_str(), "future_usage");
    assert_eq!(parsed.phrases[1].r#as.for_reader(), "sentence");
    assert_eq!(
        As::KNOWN,
        [
            "title",
            "label",
            "button",
            "sentence",
            "value",
            "system_reason"
        ]
    );
    for known in As::KNOWN {
        assert_eq!(As::from(*known).for_reader(), *known);
    }
    assert!(matches!(
        parsed.allows_phrase(&Phrase::new("parcel_title")),
        Err(AllowError::RetiredCode { .. })
    ));
    assert!(serde_json::to_value(LIST.to_list())
        .unwrap()
        .get("phrases")
        .is_none());
    assert!(matches!(
        CauseList::new("parcel-desk")
            .with_phrase(definition("parcel_title", " padded "))
            .check(),
        Err(ListError::InvalidAs { .. })
    ));
}

#[test]
fn phrases_compatibility_checks_roles_values_and_moves_in_both_directions() {
    let old = CauseList::new("parcel-desk")
        .with_cause(CauseDefinition::new(
            "z_moved_cause",
            Group::OTHER,
            "A cause that moves.",
        ))
        .with_phrases([
            definition("a_moved_phrase", As::TITLE),
            definition("delivery_window", As::LABEL)
                .retired()
                .with_value(ValueSpec::choice("window", ["morning"]))
                .with_value(ValueSpec::thing("locker", "place")),
        ]);
    let new = CauseList::new("parcel-desk")
        .with_cause(CauseDefinition::new(
            "a_moved_phrase",
            Group::OTHER,
            "A phrase that moves.",
        ))
        .with_phrases([
            definition("z_moved_cause", As::TITLE),
            definition("delivery_window", As::VALUE)
                .with_value(ValueSpec::choice("window", ["morning", "afternoon"]).optional())
                .with_value(ValueSpec::new("count", ValueType::Count)),
        ]);
    let problems = compatible(&old, &new);
    assert_eq!(
        problems
            .iter()
            .map(|p| (p.code().unwrap(), p.kind()))
            .collect::<Vec<_>>(),
        [
            ("a_moved_phrase", "removed_code"),
            ("delivery_window", "unretired_code"),
            ("delivery_window", "changed_as"),
            ("delivery_window", "removed_value"),
            ("delivery_window", "changed_choice_options"),
            ("delivery_window", "changed_optional"),
            ("delivery_window", "added_required_value"),
            ("z_moved_cause", "removed_code"),
        ]
    );
    assert_eq!(
        problems[2],
        Problem::ChangedAs {
            code: "delivery_window".into(),
            old: "label".into(),
            new: "value".into(),
        }
    );

    let before =
        CauseList::new("parcel-desk").with_phrase(definition("delivery_requested", As::SENTENCE));
    let after = CauseList::new("parcel-desk").with_phrases([
        definition("parcel_title", As::TITLE),
        definition("delivery_requested", As::SENTENCE)
            .retired()
            .with_value(ValueSpec::new("count", ValueType::Count).optional()),
    ]);
    assert!(compatible(&before, &after).is_empty());
}
