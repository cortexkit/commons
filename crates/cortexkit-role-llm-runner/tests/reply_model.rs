use cortexkit_role_llm_runner::{
    display::{self, DisplayRow},
    harness_move::Decoder,
    read::{role, ReadMessage, ReadPage, ReplyModel},
};
use serde_json::{json, Value};

fn fact() -> ReplyModel {
    ReplyModel::new("sample-provider", "sample-answer-model").unwrap()
}

fn read_wire_with(reply_model: Value) -> Value {
    let mut wire = serde_json::to_value(ReadMessage::new(1, "m", json!({"opaque": true}))).unwrap();
    wire["reply_model"] = reply_model;
    wire
}

#[test]
fn reply_model_constructor_decode_and_display_round_trip() {
    let built = fact();
    assert_eq!(built.provider, "sample-provider");
    assert_eq!(built.model, "sample-answer-model");
    assert_eq!(built.display(), "sample-provider/sample-answer-model");

    let wire = json!({"provider": "sample-provider", "model": "sample-answer-model"});
    assert_eq!(serde_json::to_value(&built).unwrap(), wire);
    let decoded: ReplyModel = serde_json::from_value(wire).unwrap();
    assert_eq!(decoded, built);

    let read = ReadMessage::new(2, "m2", json!({"native": "body"}))
        .with_role(role::ASSISTANT)
        .with_reply_model(built.clone());
    assert_eq!(read.check_reply_model(role::ASSISTANT), Ok(()));
    let encoded = serde_json::to_value(&read).unwrap();
    assert_eq!(
        encoded["reply_model"],
        json!({"provider": "sample-provider", "model": "sample-answer-model"})
    );
    assert_eq!(encoded["message"], json!({"native": "body"}));
    assert_eq!(
        serde_json::from_value::<ReadMessage>(encoded).unwrap(),
        read
    );
}

#[test]
fn reply_model_absent_is_omitted_and_allowed_on_every_role() {
    for role in [
        role::USER,
        role::ASSISTANT,
        role::TOOL,
        role::SYSTEM,
        "future_role",
    ] {
        let plain = ReadMessage::new(1, "m", json!({})).with_role(role);
        assert!(plain.reply_model.is_none());
        assert!(plain.check_reply_model(role).is_ok());
        assert!(serde_json::to_value(&plain)
            .unwrap()
            .get("reply_model")
            .is_none());
        // An explicit null on a read decodes as absent, like other optional facts.
        let null_fact: ReadMessage = serde_json::from_value(read_wire_with(Value::Null)).unwrap();
        assert!(null_fact.reply_model.is_none());
    }
}

#[test]
fn reply_model_allowed_only_on_an_assistant_role() {
    for other in [
        "user",
        "system",
        "tool",
        "synthetic",
        "developer",
        "future_role",
    ] {
        let read = ReadMessage::new(1, "m", json!({}))
            .with_role(other)
            .with_reply_model(fact());
        assert!(read.check_reply_model(other).is_err(), "{other}");
        assert!(read.check_reply_model("assistant").is_err(), "{other}");
        assert!(read
            .check_reply_model(other)
            .unwrap_err()
            .contains("reply_model"));

        let assistant_arg = ReadMessage::new(1, "m", json!({}))
            .with_role("assistant")
            .with_reply_model(fact());
        assert!(assistant_arg.check_reply_model(other).is_err(), "{other}");

        // Value checks alone also refuse a non-assistant role.
        assert!(fact().check(other).is_err(), "{other}");
        assert!(fact().check("assistant").is_ok());
    }
}

#[test]
fn reply_model_refuses_empty_or_malformed_model_and_invalid_provider() {
    for bad_model in [
        String::new(),
        "a".repeat(257),
        "has space".into(),
        "tab\there".into(),
        "new\nline".into(),
        "ctrl\u{0}char".into(),
    ] {
        assert!(
            ReplyModel::new("sample-provider", bad_model.clone()).is_err(),
            "model {bad_model:?} must be refused by new"
        );
        assert!(serde_json::from_value::<ReplyModel>(
            json!({"provider": "sample-provider", "model": bad_model})
        )
        .is_err());
        assert!(serde_json::from_value::<ReadMessage>(read_wire_with(
            json!({"provider": "sample-provider", "model": bad_model})
        ))
        .is_err());

        // A fact mutated after construction fails check_reply_model and package decode.
        let mut mutated = fact();
        mutated.model = bad_model;
        let read = ReadMessage::new(1, "m", json!({}))
            .with_role("assistant")
            .with_reply_model(mutated);
        assert!(read.check_reply_model("assistant").is_err());
    }

    for bad_provider in [
        "",
        "Sample-Provider",
        "302AI",
        "-ai",
        ".ai",
        "_ai",
        "302 ai",
        "sample provider",
        "a".repeat(65).as_str(),
    ] {
        assert!(
            ReplyModel::new(bad_provider, "sample-model").is_err(),
            "provider {bad_provider:?} must be refused by new"
        );
        assert!(serde_json::from_value::<ReplyModel>(
            json!({"provider": bad_provider, "model": "sample-model"})
        )
        .is_err());
        assert!(serde_json::from_value::<ReadMessage>(read_wire_with(
            json!({"provider": bad_provider, "model": "sample-model"})
        ))
        .is_err());

        let mut mutated = fact();
        mutated.provider = bad_provider.to_owned();
        let read = ReadMessage::new(1, "m", json!({}))
            .with_role("assistant")
            .with_reply_model(mutated);
        assert!(read.check_reply_model("assistant").is_err());
    }

    // Shapes and member types are enforced on decode, and 256-byte ids and
    // digit-leading provider ids (§2.1) are accepted.
    for invalid in [
        Value::Null,
        json!(true),
        json!("sample-model"),
        json!({}),
        json!({"provider": "sample-provider"}),
        json!({"model": "sample-model"}),
        json!({"provider": null, "model": "sample-model"}),
        json!({"provider": "sample-provider", "model": null}),
        json!({"provider": 7, "model": "sample-model"}),
        json!({"provider": "sample-provider", "model": 7}),
    ] {
        assert!(
            serde_json::from_value::<ReplyModel>(invalid.clone()).is_err(),
            "{invalid}"
        );
        if invalid.is_null() {
            // On a ReadMessage, `reply_model: null` decodes as absent, like
            // every optional read envelope member; only packages refuse it.
            let read: ReadMessage = serde_json::from_value(read_wire_with(invalid)).unwrap();
            assert!(read.reply_model.is_none());
        } else {
            assert!(serde_json::from_value::<ReadMessage>(read_wire_with(invalid)).is_err());
        }
    }
    assert!(ReplyModel::new("302ai", "a".repeat(256)).is_ok());
}

#[test]
fn reply_model_unknown_members_are_ignored_on_reads_like_model_fallback() {
    let decoded: ReplyModel = serde_json::from_value(json!({
        "provider": "sample-provider", "model": "sample-answer-model", "future": true
    }))
    .unwrap();
    assert_eq!(decoded, fact());
    assert_eq!(
        serde_json::to_value(decoded).unwrap(),
        json!({
            "provider": "sample-provider", "model": "sample-answer-model"
        })
    );
}

#[test]
fn reply_model_display_helper_fills_model_without_projections_setting_it() {
    let fact = fact();
    let row = DisplayRow::new("assistant", vec![]).with_model(fact.display());
    assert_eq!(
        row.model.as_deref(),
        Some("sample-provider/sample-answer-model")
    );

    // Shared projections never set `model` themselves; the runner fills it.
    let body = json!({"role": "assistant", "content": [{"type": "text", "text": "Hi."}]});
    let projected = display::project("anthropic-messages", &body, None).unwrap();
    assert!(projected.model.is_none());
    assert_eq!(
        projected.with_model(fact.display()).model.as_deref(),
        Some("sample-provider/sample-answer-model")
    );
}

#[test]
fn reply_model_sample_page_round_trips_without_changing_message_bytes() {
    let facts: Value = serde_json::from_str(include_str!(
        "../test-vectors/llm-runner-v1/read-display-facts.json"
    ))
    .unwrap();
    let plain: ReadPage = serde_json::from_value(facts["assistant_page"].clone()).unwrap();
    let page: ReadPage = serde_json::from_value(facts["reply_model_page"].clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&page).unwrap(),
        facts["reply_model_page"]
    );
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].reply_model.as_ref(), Some(&fact()));
    page.messages[0].check_reply_model("assistant").unwrap();
    assert!(page.messages[0].check_reply_model("user").is_err());

    let mut stripped = serde_json::to_value(&page).unwrap();
    stripped["messages"][0]
        .as_object_mut()
        .unwrap()
        .remove("reply_model");
    assert_eq!(stripped, facts["assistant_page"]);
    let stripped_page: ReadPage = serde_json::from_value(stripped).unwrap();
    assert_eq!(
        serde_json::to_vec(&stripped_page).unwrap(),
        serde_json::to_vec(&plain).unwrap()
    );
}

#[test]
fn reply_model_package_refusals_samples_all_carry_reply_model() {
    // Every vector refusal named for reply_model is refused by the package
    // decoder, and each case's facts member is the only fault.
    let file: Value = serde_json::from_str(include_str!(
        "../test-vectors/harness-move-facts-v1/refusals.json"
    ))
    .unwrap();
    let mut seen = 0;
    for case in file["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if !name.contains("reply_model") {
            continue;
        }
        seen += 1;
        let entries = case["entries"].as_array().unwrap();
        let mut header = file["header"].clone();
        header["entries"] = json!(entries.len());
        header["through"] = json!({"mid": entries.last().unwrap()["source_mid"], "source_entry": entries.last().unwrap()["source_entry"]});
        let text = std::iter::once(&header)
            .chain(entries.iter())
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        let error = Decoder::new(text.as_bytes())
            .and_then(Decoder::finish)
            .expect_err(name);
        assert_eq!(error.line, case["line"].as_u64().unwrap(), "{name}");
        assert_eq!(
            error.reason.as_str(),
            case["reason"].as_str().unwrap(),
            "{name}"
        );
    }
    assert!(
        seen >= 6,
        "expected the reply_model refusal samples, saw {seen}"
    );
}
