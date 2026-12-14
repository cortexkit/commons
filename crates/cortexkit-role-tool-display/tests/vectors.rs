use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use cortexkit_role_tool_display::{
    canonical_body, check_writer, idempotency_key, live_write_outcome, not_ready, schema::*,
    validate_message, validate_write, write_outcome, DisplayKind, DisplayLimits, DisplayRead,
    DisplayRecordReady, DisplayWrite, MessageRecord, Principal, RecordSchema, ViewReadRequest,
    WriteReply, DISPLAY_READ, DISPLAY_READ_DENIED, DISPLAY_RECORD_READY_EVENT,
    DISPLAY_RECORD_READY_VERSION, DISPLAY_RECORD_UNKNOWN, DISPLAY_WRITE, DISPLAY_WRITER_UNVERIFIED,
    MAX_COMPLETION_BYTES, MAX_DETAIL_BYTES, MAX_LIVE_BYTES, MAX_RECORD_BYTES,
    MAX_WRITE_FRAME_BYTES,
};
use serde_json::{json, Map, Value};

fn vector(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("test-vectors/tool-display-v1")
        .join(name);
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn object(value: &Value) -> &Map<String, Value> {
    value.as_object().unwrap()
}

#[test]
fn every_json_vector_is_exercised() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-vectors/tool-display-v1");
    let actual: BTreeSet<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".json"))
        .collect();
    let expected = [
        "canonical.json",
        "field-kinds.json",
        "records.json",
        "details.json",
        "writes.json",
        "reads.json",
        "views.json",
        "view-tools.json",
        "wakes.json",
        "messages.json",
        "notices.json",
        "running.json",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(actual, expected);
}

#[test]
fn canonical_vectors_have_independent_exact_expected_bytes() {
    let fixture = vector("canonical.json");
    for input in fixture["inputs"].as_array().unwrap() {
        let body: Map<String, Value> = serde_json::from_str(input.as_str().unwrap()).unwrap();
        assert_eq!(
            canonical_body(&body).unwrap(),
            fixture["canonical"].as_str().unwrap().as_bytes()
        );
    }
}

#[test]
fn field_kind_vectors_validate_every_scalar_kind() {
    let fixture = vector("field-kinds.json");
    let mut kinds = BTreeSet::new();
    for case in fixture.as_array().unwrap() {
        let kind: FieldKind = serde_json::from_value(case["kind"].clone()).unwrap();
        kinds.insert(case["kind"].as_str().unwrap());
        let expected = case["valid"].as_bool().unwrap();
        assert_eq!(kind.validate_scalar(&case["value"]), expected, "{case}");
        assert_eq!(kind.validate(&case["value"]), expected, "{case}");
        assert!(!kind.validate(&Value::Null));
        assert!(!kind.validate(&json!({"field":"value"})));
    }
    assert_eq!(kinds.len(), 10);
}

#[test]
fn label_counts_scalars_and_rejects_format_characters() {
    let label = FieldKind::Label;
    assert!(label.validate_scalar(&json!("🐈".repeat(200))));
    assert!(!label.validate_scalar(&json!("🐈".repeat(201))));
    for format in ['\u{00ad}', '\u{2069}', '\u{1343f}', '\u{e007f}'] {
        assert!(!label.validate_scalar(&json!(format!("a{format}b"))));
    }
    assert!(label.validate_scalar(&json!("Cafe\u{0301} notes")));
    assert!(label.validate_scalar(&json!("a\u{2065}b")));
}

#[test]
fn start_records_are_declared_bounded_and_write_once() {
    let fixture = vector("running.json");
    let schema: RecordSchema = serde_json::from_value(fixture["schema"].clone()).unwrap();
    let mut write: DisplayWrite = serde_json::from_value(fixture["start"].clone()).unwrap();
    assert_eq!(write.kind, DisplayKind::Start);
    assert_eq!(serde_json::to_value(&write).unwrap(), fixture["start"]);
    validate_start(&write.body, &schema).unwrap();
    validate_start(&Map::new(), &schema).unwrap();
    validate_record(
        object(&json!({"durationMs":2,"outcome":"success","title":"Read notes"})),
        &schema,
    )
    .unwrap();
    validate_completion(
        object(&json!({"outcome":"success","finished":"Done"})),
        &schema,
    )
    .unwrap();
    for case in fixture["start_refusals"].as_array().unwrap() {
        assert_eq!(
            validate_start(object(&case["body"]), &schema)
                .unwrap_err()
                .field,
            case["field"]
        );
    }
    let writer = Principal::Reserved {
        module_id: "provider".into(),
    };
    let key = idempotency_key(&writer, &write).unwrap();
    assert_eq!(key, br#"[{"kind":"reserved","module_id":"provider"},{"kind":"reserved","module_id":"runner"},"call:1","start"]"#);
    let mut limits = DisplayLimits::new(
        MAX_RECORD_BYTES,
        MAX_DETAIL_BYTES,
        MAX_COMPLETION_BYTES,
        1000,
    );
    limits.start = true;
    let first = validate_write(&write, &limits).unwrap();
    assert_eq!(
        write.write_outcome(None, &first).unwrap(),
        WriteReply::Stored
    );
    assert_eq!(
        write.write_outcome(Some(&first), &first).unwrap(),
        WriteReply::AlreadyStored
    );
    write.body = object(&fixture["start_conflict"]["body"]).clone();
    let changed = validate_write(&write, &limits).unwrap();
    assert_eq!(
        write
            .write_outcome(Some(&first), &changed)
            .unwrap_err()
            .code,
        fixture["start_conflict"]["code"]
    );
    write.kind = DisplayKind::Record;
    assert_ne!(idempotency_key(&writer, &write).unwrap(), key);
}

#[test]
fn live_writes_follow_sequences_until_detail_is_stored() {
    let fixture = vector("running.json");
    let mut write: DisplayWrite = serde_json::from_value(fixture["start"].clone()).unwrap();
    let mut limits = DisplayLimits::new(
        MAX_RECORD_BYTES,
        MAX_DETAIL_BYTES,
        MAX_COMPLETION_BYTES,
        1000,
    );
    limits.max_live_bytes = Some(MAX_LIVE_BYTES);
    write.kind = serde_json::from_value(json!("live")).unwrap();
    assert_eq!(write.kind, DisplayKind::Live);
    let writer = Principal::Reserved {
        module_id: "provider".into(),
    };
    assert_eq!(idempotency_key(&writer, &write).unwrap(), br#"[{"kind":"reserved","module_id":"provider"},{"kind":"reserved","module_id":"runner"},"call:1","live"]"#);
    let mut previous_seq = None;
    for case in fixture["live_writes"].as_array().unwrap() {
        write.body = object(&case["body"]).clone();
        validate_write(&write, &limits).unwrap();
        let seq = write.body["seq"].as_u64().unwrap();
        assert_eq!(validate_live(&write.body).unwrap(), seq);
        let detail = case["detail_stored"].as_bool().unwrap_or(false);
        let expected: WriteReply =
            serde_json::from_value(json!({"result":case["result"]})).unwrap();
        if detail {
            previous_seq = None;
        }
        assert_eq!(live_write_outcome(previous_seq, seq, detail), expected);
        if expected == WriteReply::Stored {
            previous_seq = Some(seq);
        }
    }
    for case in fixture["live_refusals"].as_array().unwrap() {
        write.body = object(&case["body"]).clone();
        let error = validate_write(&write, &limits).unwrap_err();
        assert_eq!(error.code, "invalid_params");
        assert_eq!(error.detail.unwrap()["field"], case["field"]);
    }

    write.body = object(&json!({"seq":9_007_199_254_740_991u64})).clone();
    let incoming = validate_write(&write, &limits).unwrap();
    assert_eq!(incoming, br#"{"seq":9007199254740991}"#);
    assert_eq!(
        live_write_outcome(
            Some(9_007_199_254_740_990),
            validate_live(&write.body).unwrap(),
            false
        ),
        WriteReply::Stored
    );
    assert_eq!(
        write
            .write_outcome(None, &incoming)
            .unwrap_err()
            .detail
            .unwrap(),
        json!({"field":"kind"})
    );
}

#[test]
fn running_describe_bytes_and_optional_kind_refusals() {
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Describe {
        tool_display: DisplayLimits,
    }

    let fixture = vector("running.json");
    for sample in fixture["describe"].as_array().unwrap() {
        let wire = sample.as_str().unwrap();
        let describe: Describe = serde_json::from_str(wire).unwrap();
        describe.tool_display.validate().unwrap();
        assert_eq!(serde_json::to_string(&describe).unwrap(), wire);
    }
    let legacy: Value = serde_json::from_str(fixture["describe"][0].as_str().unwrap()).unwrap();
    let mut explicit_false = legacy["tool_display"].clone();
    explicit_false["start"] = json!(false);
    let limits: DisplayLimits = serde_json::from_value(explicit_false).unwrap();
    assert_eq!(
        serde_json::to_value(&limits).unwrap(),
        legacy["tool_display"]
    );
    let mut invalid_limits = limits.clone();
    invalid_limits.max_live_bytes = Some(MAX_LIVE_BYTES + 1);
    assert_eq!(
        invalid_limits.validate().unwrap_err().field,
        "max_live_bytes"
    );
    for case in fixture["write_refusals"].as_array().unwrap() {
        let mut wire = legacy["tool_display"].clone();
        wire.as_object_mut()
            .unwrap()
            .extend(object(&case["limits"]).clone());
        let limits = serde_json::from_value(wire).unwrap();
        let mut write: DisplayWrite = serde_json::from_value(fixture["start"].clone()).unwrap();
        write.kind = serde_json::from_value(case["kind"].clone()).unwrap();
        if write.kind == DisplayKind::Live {
            write.body = object(&fixture["live_writes"][0]["body"]).clone();
        }
        let error = validate_write(&write, &limits).unwrap_err();
        assert_eq!(error.code, case["code"]);
        assert_eq!(error.detail.unwrap(), case["detail"]);
    }
}

#[test]
fn declared_view_read_requests_use_the_opaque_field_rule() {
    let fixture = vector("running.json");
    let mut read: ViewReadRequest = serde_json::from_value(fixture["read"].clone()).unwrap();
    read.validate().unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), fixture["read"]);
    for case in fixture["read_refusals"].as_array().unwrap() {
        let mut wire = fixture["read"].clone();
        *wire.pointer_mut(case["path"].as_str().unwrap()).unwrap() = case["value"].clone();
        let read: ViewReadRequest = serde_json::from_value(wire).unwrap();
        let error = read.validate().unwrap_err().refusal();
        assert_eq!(error.code, "invalid_params");
        assert_eq!(error.detail.unwrap()["field"], case["field"]);
    }
    read.ids = vec!["!".repeat(256); 50];
    read.validate().unwrap();
    read.ids.push("id".into());
    assert_eq!(read.validate().unwrap_err().field, "ids");
    read.ids = vec!["~".repeat(257)];
    assert_eq!(read.validate().unwrap_err().field, "ids[0]");
    let mut malformed = fixture["read"].clone();
    malformed["call"]["runner"] = json!("reserved:runner");
    assert!(serde_json::from_value::<ViewReadRequest>(malformed).is_err());
}

#[test]
fn record_and_completion_vectors_enforce_flat_declared_fields() {
    let fixture = vector("records.json");
    let schema: RecordSchema = serde_json::from_value(fixture["schema"].clone()).unwrap();
    schema.validate().unwrap();
    assert_eq!(serde_json::to_value(&schema).unwrap(), fixture["schema"]);
    for case in fixture["cases"].as_array().unwrap() {
        let result = if case["kind"] == "completion" {
            validate_completion(object(&case["body"]), &schema)
        } else {
            validate_record(object(&case["body"]), &schema)
        };
        assert_eq!(
            result.is_ok(),
            case["valid"].as_bool().unwrap(),
            "{}: {result:?}",
            case["name"]
        );
        if let Err(error) = result {
            assert_eq!(
                error.field,
                case["field"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
}

#[test]
fn record_and_completion_join_drops_only_undeclared_fields() {
    let fixture = vector("records.json");
    let schema = serde_json::from_value(fixture["schema"].clone()).unwrap();
    for case in fixture["join_cases"].as_array().unwrap() {
        let body = object(&case["body"]).clone();
        let result = if case["kind"] == "completion" {
            join_completion(body, &schema)
        } else {
            join_record(body, &schema)
        };
        if let Some(field) = case["field"].as_str() {
            assert_eq!(result.unwrap_err().field, field, "{}", case["name"]);
        } else {
            assert_eq!(
                Value::Object(result.unwrap()),
                case["joined"],
                "{}",
                case["name"]
            );
        }
    }
}

#[test]
fn record_and_completion_schema_vectors_refuse_invalid_declarations() {
    let fixture = vector("records.json");
    for case in fixture["invalid_schemas"].as_array().unwrap() {
        let schema: RecordSchema = serde_json::from_value(case["schema"].clone()).unwrap();
        let expected = case["field"].as_str().unwrap();
        assert_eq!(schema.validate().unwrap_err().field, expected);
        let body = json!({"durationMs": 1, "outcome": "success"});
        assert_eq!(
            validate_record(object(&body), &schema).unwrap_err().field,
            expected
        );
        assert_eq!(
            validate_completion(object(&body), &schema)
                .unwrap_err()
                .field,
            expected
        );
    }
}

#[test]
fn record_and_completion_schema_omits_empty_completion_fields() {
    let legacy = json!({"name": "command", "revision": 1, "fields": {"exit_code": "integer"}});
    let schema: RecordSchema = serde_json::from_value(legacy.clone()).unwrap();
    assert!(schema.completion_fields.is_empty());
    assert_eq!(serde_json::to_value(&schema).unwrap(), legacy);

    let mut explicit = legacy.clone();
    explicit["completion_fields"] = json!({});
    let explicit: RecordSchema = serde_json::from_value(explicit).unwrap();
    assert_eq!(explicit, schema);
    assert_eq!(serde_json::to_value(explicit).unwrap(), legacy);
}

#[test]
fn record_and_completion_text_lines_count_unicode_scalars() {
    let line = format!("{}…", "é".repeat(199));
    let kind = FieldKind::TextLines;
    let tail = json!([{"text": line}]);
    assert!(kind.validate(&tail));
    assert!(!kind.validate_scalar(&tail));
    assert!(!kind.validate(&json!([{"text": format!("{line}é")}])));
}

#[test]
fn detail_vectors_validate_cut_metadata() {
    for case in vector("details.json").as_array().unwrap() {
        let result = validate_detail(object(&case["body"]));
        assert_eq!(result.is_ok(), case["valid"].as_bool().unwrap(), "{case}");
        if let Err(error) = result {
            assert_eq!(error.field, case["field"].as_str().unwrap());
        }
    }
}

#[test]
fn write_vectors_validate_outcomes_refusals_and_limits() {
    let fixture = vector("writes.json");
    assert_eq!(
        cortexkit_role_tool_display::APP_SERVER_CAPABILITY,
        fixture["capabilities"]["app_reader"]
    );
    assert_eq!(
        cortexkit_role_tool_display::TOOL_DISPLAY_CAPABILITY,
        fixture["capabilities"]["display_storage"]
    );
    assert_ne!(
        cortexkit_role_tool_display::APP_SERVER_CAPABILITY,
        cortexkit_role_tool_display::TOOL_DISPLAY_CAPABILITY
    );
    let limits: DisplayLimits = serde_json::from_value(fixture["limits"].clone()).unwrap();
    limits.validate().unwrap();
    let write: DisplayWrite = serde_json::from_value(fixture["write"].clone()).unwrap();
    validate_write(&write, &limits).unwrap();
    assert_eq!(serde_json::to_value(&write).unwrap(), fixture["write"]);
    for case in fixture["outcomes"].as_array().unwrap() {
        let previous = case["previous"]
            .as_object()
            .map(|body| canonical_body(body).unwrap());
        let incoming = canonical_body(object(&case["incoming"])).unwrap();
        match write_outcome(previous.as_deref(), &incoming) {
            Ok(reply) => {
                assert_eq!(serde_json::to_value(reply).unwrap(), case["reply"]);
                assert_eq!(
                    serde_json::from_value::<WriteReply>(case["reply"].clone()).unwrap(),
                    reply
                );
            }
            Err(error) => assert_eq!(error.code, case["code"]),
        }
    }
    for case in fixture["refusals"].as_array().unwrap() {
        let mut params = fixture["write"].clone();
        let mut limits = limits.clone();
        if let Some(limit) = case["max_record_bytes"].as_u64() {
            limits.max_record_bytes = limit;
        }
        for field in ["kind", "call_key", "schema_pin"] {
            if let Some(value) = case.get(field) {
                params[field] = value.clone();
            }
        }
        let write: DisplayWrite = serde_json::from_value(params).unwrap();
        let error = validate_write(&write, &limits).unwrap_err();
        assert_eq!(error.code, case["code"]);
        assert_eq!(error.detail.unwrap(), case["detail"]);
    }
    assert_eq!(not_ready().code, fixture["not_ready_code"]);
    assert!(subc_protocol::error_codes::is_retryable_route_open(
        &not_ready().code
    ));
}

#[test]
fn pull_read_vectors_round_trip_requests_replies_events_and_refusals() {
    let fixture = vector("reads.json");
    assert_eq!(fixture["request"]["name"], DISPLAY_READ);
    let read: DisplayRead =
        serde_json::from_value(fixture["request"]["arguments"].clone()).unwrap();
    read.validate().unwrap();
    assert_eq!(read, DisplayRead::new("record:1"));
    assert_eq!(
        json!({"name": DISPLAY_READ, "arguments": read}),
        fixture["request"]
    );

    let writes = vector("writes.json");
    assert_eq!(fixture["reply"], writes["write"]);
    let reply: DisplayWrite = serde_json::from_value(fixture["reply"].clone()).unwrap();
    let limits: DisplayLimits = serde_json::from_value(writes["limits"].clone()).unwrap();
    validate_write(&reply, &limits).unwrap();
    assert_eq!(serde_json::to_value(&reply).unwrap(), fixture["reply"]);

    let event = &fixture["event"];
    assert_eq!(event["name"], DISPLAY_RECORD_READY_EVENT);
    assert_eq!(event["version"], DISPLAY_RECORD_READY_VERSION);
    assert_eq!(
        event["subject"],
        format!("event.provider.{DISPLAY_RECORD_READY_EVENT}.v{DISPLAY_RECORD_READY_VERSION}")
    );
    let ready: DisplayRecordReady = serde_json::from_value(event["body"].clone()).unwrap();
    ready.validate().unwrap();
    assert_eq!(ready, DisplayRecordReady::new("record:1"));
    assert_eq!(event["headers"]["Nats-Msg-Id"], ready.record_id);
    assert_eq!(ready.record_id, read.record_id);
    assert_eq!(serde_json::to_value(&ready).unwrap(), event["body"]);
    assert_eq!(object(&event["body"]).len(), 1);

    let codes = [
        DISPLAY_READ_DENIED,
        DISPLAY_RECORD_UNKNOWN,
        cortexkit_role_tool_display::INVALID_PARAMS,
        cortexkit_role_tool_display::NOT_READY,
    ];
    assert_eq!(fixture["refusals"].as_array().unwrap().len(), codes.len());
    for (value, code) in fixture["refusals"].as_array().unwrap().iter().zip(codes) {
        let refusal: subc_protocol::ErrorBody = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(refusal.code, code);
        assert_eq!(serde_json::to_value(&refusal).unwrap(), *value);
        assert_eq!(
            subc_protocol::error_codes::is_retryable_route_open(&refusal.code),
            code == cortexkit_role_tool_display::NOT_READY
        );
    }
    assert_eq!(
        DisplayRead::new("")
            .validate()
            .unwrap_err()
            .refusal()
            .detail,
        Some(fixture["refusals"][2]["detail"].clone())
    );
}

#[test]
fn pull_read_identifiers_follow_exact_opaque_field_boundaries() {
    for valid in ["!".to_owned(), "~".repeat(256), "record:1".to_owned()] {
        DisplayRead::new(&valid).validate().unwrap();
        DisplayRecordReady::new(&valid).validate().unwrap();
    }
    for invalid in [
        "".to_owned(),
        "a".repeat(257),
        "has space".to_owned(),
        "has\tcontrol".to_owned(),
        "has\ncontrol".to_owned(),
        "has\0control".to_owned(),
        "has\u{7f}delete".to_owned(),
        "non-ascii:é".to_owned(),
    ] {
        assert_eq!(
            DisplayRead::new(&invalid).validate().unwrap_err().field,
            "record_id"
        );
        assert_eq!(
            DisplayRecordReady::new(&invalid)
                .validate()
                .unwrap_err()
                .field,
            "record_id"
        );
    }
}

#[test]
fn pull_read_and_record_ready_shapes_reject_extra_or_malformed_fields() {
    for value in [
        json!({"record_id":"record:1", "body":{}}),
        json!({}),
        json!({"record_id":null}),
        json!({"record_id":1}),
        json!({"record_id":["record:1"]}),
        json!({"record_id":{"id":"record:1"}}),
        Value::Null,
    ] {
        assert!(serde_json::from_value::<DisplayRead>(value.clone()).is_err());
        assert!(serde_json::from_value::<DisplayRecordReady>(value).is_err());
    }
    let duplicate = r#"{"record_id":"record:1","record_id":"record:2"}"#;
    assert!(serde_json::from_str::<DisplayRead>(duplicate).is_err());
    assert!(serde_json::from_str::<DisplayRecordReady>(duplicate).is_err());
}

#[test]
fn copied_views_vectors_validate_protocol_pins_and_record_schemas() {
    let fixture = vector("views.json");
    for pin in fixture["request"]["pins"].as_array().unwrap() {
        subc_protocol::tool_call::validate_schema_pin(pin.as_str().unwrap()).unwrap();
    }
    for (pin, view) in fixture["reply"]["views"].as_object().unwrap() {
        subc_protocol::tool_call::validate_schema_pin(pin).unwrap();
        if view.is_object() {
            let schema: RecordSchema =
                serde_json::from_value(view["record_schema"].clone()).unwrap();
            schema.validate().unwrap();
        } else {
            assert_eq!(view, "unknown");
        }
    }
    for case in fixture["invalid_requests"].as_array().unwrap() {
        assert!(case["pins"].as_array().unwrap().iter().any(|pin| {
            subc_protocol::tool_call::validate_schema_pin(pin.as_str().unwrap()).is_err()
        }));
    }
    for case in fixture["invalid_replies"].as_array().unwrap() {
        for view in case["views"].as_object().unwrap().values() {
            if let Some(schema) = view.get("record_schema") {
                let schema: RecordSchema = serde_json::from_value(schema.clone()).unwrap();
                assert!(schema.validate().is_err());
            }
        }
    }
}

#[test]
fn idempotency_keys_include_only_writer_runner_call_and_kind() {
    let writer = Principal::Reserved {
        module_id: "provider".into(),
    };
    let mut write: DisplayWrite =
        serde_json::from_value(vector("writes.json")["write"].clone()).unwrap();
    let key = idempotency_key(&writer, &write).unwrap();
    assert_eq!(
        key,
        br#"[{"kind":"reserved","module_id":"provider"},{"kind":"reserved","module_id":"runner"},"call:1","record"]"#
    );
    write.schema_pin = "pin:2".into();
    write.body.insert("durationMs".into(), json!(99));
    assert_eq!(idempotency_key(&writer, &write).unwrap(), key);
    // Another module writing for the same call gets its own key, so it can't
    // take the real provider's slot.
    let other = Principal::Reserved {
        module_id: "other".into(),
    };
    assert_ne!(idempotency_key(&other, &write).unwrap(), key);
    write.call_key = "call:2".into();
    assert_ne!(idempotency_key(&writer, &write).unwrap(), key);
    write.call_key = "call:1".into();
    write.runner = Principal::Direct;
    assert_ne!(idempotency_key(&writer, &write).unwrap(), key);
    write.runner = Principal::Reserved {
        module_id: "runner".into(),
    };
    write.kind = DisplayKind::Completion;
    assert_ne!(idempotency_key(&writer, &write).unwrap(), key);
}

#[test]
fn kind_reading_is_open_but_serving_is_closed() {
    let kind: DisplayKind = serde_json::from_value(json!("future")).unwrap();
    assert!(matches!(&kind, DisplayKind::Unknown(value) if value == "future"));
    assert_eq!(serde_json::to_value(kind).unwrap(), json!("future"));
    for body in [Value::Null, json!([]), json!("text")] {
        let mut params = vector("writes.json")["write"].clone();
        params["body"] = body;
        assert!(serde_json::from_value::<DisplayWrite>(params).is_err());
    }
}

#[test]
fn scalar_and_array_boundaries_are_exact() {
    assert!(validate_code(&"a".repeat(64)));
    assert!(!validate_code(&"a".repeat(65)));
    assert!(validate_id(&"a".repeat(256)));
    assert!(!validate_id(&"a".repeat(257)));
    assert!(validate_agent_id(&"a".repeat(256)));
    assert!(!validate_agent_id(&"a".repeat(257)));
    assert!(validate_project_path(&"é".repeat(512)));
    assert!(!validate_project_path(&"é".repeat(513)));
    assert!(validate_app_id(&"a".repeat(255)));
    assert!(!validate_app_id(&"a".repeat(256)));
    assert!(FieldKind::Integer.validate(&json!(vec![1; 64])));
    assert!(!FieldKind::Integer.validate(&json!(vec![1; 65])));
    assert!(!FieldKind::Integer.validate(&json!([])));
    assert!(validate_integer(&json!(i64::MIN)));
    assert!(validate_timestamp(&json!(i64::MAX)));
    assert!(!validate_integer(&json!(1.0)));
}

#[test]
fn standard_fields_cannot_be_redeclared_and_constructors_work() {
    let mut schema = RecordSchema::new("test", 1, [("durationMs".into(), FieldKind::Code)].into());
    assert_eq!(
        schema.validate().unwrap_err().field,
        "record_schema.fields.durationMs"
    );
    schema.fields.clear();
    validate_record(
        object(&json!({"durationMs":1,"outcome":"success"})),
        &schema,
    )
    .unwrap();
    let write = DisplayWrite::new(
        Principal::Direct,
        "call:1",
        DisplayKind::Detail,
        "pin:1",
        Map::new(),
    );
    validate_write(&write, &DisplayLimits::new(0, 2, 0, 0)).unwrap();
}

#[test]
fn served_and_pinned_byte_limits_are_exact_for_each_kind() {
    assert_eq!(MAX_RECORD_BYTES, 16_384);
    assert_eq!(MAX_COMPLETION_BYTES, 16_384);
    assert_eq!(MAX_DETAIL_BYTES, 3_145_728);
    assert_eq!(MAX_WRITE_FRAME_BYTES, 4_194_304);
    let limits = DisplayLimits::new(
        MAX_RECORD_BYTES,
        MAX_DETAIL_BYTES,
        MAX_COMPLETION_BYTES,
        1000,
    );
    for (kind, ceiling) in [
        (DisplayKind::Record, MAX_RECORD_BYTES),
        (DisplayKind::Detail, MAX_DETAIL_BYTES),
        (DisplayKind::Completion, MAX_COMPLETION_BYTES),
    ] {
        let mut write = DisplayWrite::new(
            Principal::Direct,
            "call:1",
            kind,
            "pin:1",
            object(&json!({"x":"a".repeat(ceiling as usize - 8)})).clone(),
        );
        assert_eq!(
            validate_write(&write, &limits).unwrap().len() as u64,
            ceiling
        );
        let frame = json!({"name":"display.write", "arguments": write});
        assert!((serde_json::to_vec(&frame).unwrap().len() as u64 + 21) < MAX_WRITE_FRAME_BYTES);
        write
            .body
            .insert("x".into(), json!("a".repeat(ceiling as usize - 7)));
        assert_eq!(
            validate_write(&write, &limits).unwrap_err().code,
            "display_too_large"
        );
    }
    for field in [
        "max_record_bytes",
        "max_detail_bytes",
        "max_completion_bytes",
    ] {
        let mut value = serde_json::to_value(&limits).unwrap();
        value[field] = json!(value[field].as_u64().unwrap() + 1);
        let invalid: DisplayLimits = serde_json::from_value(value).unwrap();
        assert_eq!(invalid.validate().unwrap_err().field, field);
    }
}

#[test]
fn only_daemon_verified_modules_may_write() {
    assert!(check_writer(&Principal::Reserved {
        module_id: "provider".into()
    })
    .is_ok());
    for writer in [Principal::Direct, Principal::Unverified] {
        let refusal = check_writer(&writer).unwrap_err();
        assert_eq!(refusal.code, DISPLAY_WRITER_UNVERIFIED);
    }
}

fn message_arguments(fixture: &Value, name: &Value) -> Value {
    let request: Value = serde_json::from_str(
        fixture["requests"][name.as_str().unwrap()]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(request["name"], DISPLAY_WRITE);
    request["arguments"].clone()
}

fn message_limits() -> DisplayLimits {
    serde_json::from_value(vector("writes.json")["limits"].clone()).unwrap()
}

#[test]
fn message_vectors_round_trip_exact_canonical_requests() {
    let fixture = vector("messages.json");
    let limits = message_limits();
    for (name, raw) in object(&fixture["requests"]) {
        let arguments = message_arguments(&fixture, &json!(name));
        let write: DisplayWrite = serde_json::from_value(arguments).unwrap();
        assert_eq!(write.kind, DisplayKind::Message);
        let stored = validate_write(&write, &limits).unwrap();
        let decoded = validate_message(&write.body).unwrap();
        let serde: MessageRecord = serde_json::from_value(Value::Object(write.body)).unwrap();
        assert_eq!(decoded, serde);
        assert_eq!(serde_jcs::to_vec(&serde).unwrap(), stored);
        let typed = DisplayWrite::new(
            write.runner,
            write.call_key,
            write.kind,
            write.schema_pin,
            object(&serde_json::to_value(&serde).unwrap()).clone(),
        );
        let frame = json!({"name": DISPLAY_WRITE, "arguments": typed});
        assert_eq!(
            serde_jcs::to_vec(&frame).unwrap(),
            raw.as_str().unwrap().as_bytes(),
            "{name}"
        );
        if name == "maximal" {
            assert_eq!(stored.len(), 16_384);
            assert_eq!(typed.body["media"].as_array().unwrap().len(), 8);
            assert_eq!(
                typed.body["media"][0]["files"].as_array().unwrap().len(),
                200
            );
            assert_eq!(serde.quote.unwrap().chars().count(), 280);
            assert_eq!(serde.key.unwrap().chars().count(), 64);
        }
    }
}

#[test]
fn message_vectors_admit_only_the_verified_writer_and_share_the_key_on_rename() {
    let fixture = vector("messages.json");
    let limits = message_limits();
    let mut stored = BTreeMap::<Vec<u8>, Vec<u8>>::new();
    for case in fixture["writes"].as_array().unwrap() {
        let write: DisplayWrite =
            serde_json::from_value(message_arguments(&fixture, &case["request"])).unwrap();
        let writer: Principal = serde_json::from_value(case["writer"].clone()).unwrap();
        let outcome = write.check_writer(&writer).and_then(|()| {
            let key = idempotency_key(&writer, &write).unwrap();
            let incoming = validate_write(&write, &limits).unwrap();
            let outcome = write.write_outcome(stored.get(&key).map(Vec::as_slice), &incoming)?;
            if outcome == WriteReply::Stored {
                assert!(stored.insert(key, incoming).is_none());
            }
            Ok(outcome)
        });
        let reply = match outcome {
            Ok(reply) => serde_json::to_value(reply).unwrap(),
            Err(refusal) => json!({"code": refusal.code}),
        };
        assert_eq!(reply, case["outcome"], "{case}");
    }
    assert_eq!(stored.len(), 3);
    assert!(stored.contains_key(br#"[{"kind":"reserved","module_id":"prefrontal"},{"kind":"reserved","module_id":"runner"},"call:say:1","message"]"#.as_slice()));
    let mut write: DisplayWrite =
        serde_json::from_value(message_arguments(&fixture, &json!("chat"))).unwrap();
    for writer in [Principal::Direct, Principal::Unverified] {
        assert_eq!(
            write.check_writer(&writer).unwrap_err().code,
            DISPLAY_WRITER_UNVERIFIED
        );
    }
    write.kind = DisplayKind::Record;
    let old = Principal::Reserved {
        module_id: "prefrontal-core".into(),
    };
    let new = Principal::Reserved {
        module_id: "prefrontal".into(),
    };
    assert_ne!(
        idempotency_key(&old, &write).unwrap(),
        idempotency_key(&new, &write).unwrap()
    );
    assert_eq!(
        write
            .write_outcome(Some(b"first"), b"different")
            .unwrap_err()
            .code,
        "display_write_conflict"
    );
}

#[test]
fn message_vectors_refuse_malformed_members_with_their_paths() {
    let fixture = vector("messages.json");
    let limits = message_limits();
    for case in fixture["invalid"].as_array().unwrap() {
        let mut arguments = message_arguments(&fixture, &case["request"]);
        if let Some(padding) = case["clear_padding"].as_str() {
            *arguments.pointer_mut(padding).unwrap() = json!("");
        }
        let path = case["path"].as_str().unwrap();
        if case["append_last"] == true {
            let items = arguments.pointer_mut(path).unwrap().as_array_mut().unwrap();
            items.push(items.last().unwrap().clone());
        } else if let Some(member) = arguments
            .pointer_mut(path)
            .filter(|_| case["remove"] != true)
        {
            *member = case["value"].clone();
        } else {
            let (parent, member) = path.rsplit_once('/').unwrap();
            let members = arguments
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap();
            if case["remove"] == true {
                assert!(members.remove(member).is_some());
            } else {
                assert!(members
                    .insert(member.into(), case["value"].clone())
                    .is_none());
            }
        }
        if case["structural"] == true {
            assert!(
                serde_json::from_value::<MessageRecord>(arguments["body"].clone()).is_err(),
                "{case}"
            );
        }
        let write: DisplayWrite = serde_json::from_value(arguments).unwrap();
        let error = validate_write(&write, &limits).unwrap_err();
        assert_eq!(error.code, "invalid_params", "{case}");
        assert_eq!(
            error.detail,
            Some(json!({"field": case["field"]})),
            "{case}"
        );
    }
}

#[test]
fn message_vectors_refuse_excess_bytes_at_the_pinned_and_served_limits() {
    let fixture = vector("messages.json");
    let case = &fixture["too_large"];
    let mut arguments = message_arguments(&fixture, &case["request"]);
    let mut limits = message_limits();
    let valid: DisplayWrite = serde_json::from_value(arguments.clone()).unwrap();
    let title = arguments
        .pointer_mut(case["append_to"].as_str().unwrap())
        .unwrap();
    *title = json!(format!("{}x", title.as_str().unwrap()));
    let oversized: DisplayWrite = serde_json::from_value(arguments).unwrap();
    let error = validate_write(&oversized, &limits).unwrap_err();
    assert_eq!(error.code, case["code"]);
    assert_eq!(error.detail, Some(case["detail"].clone()));
    limits.max_record_bytes -= 1;
    let error = validate_write(&valid, &limits).unwrap_err();
    assert_eq!(error.code, case["code"]);
    assert_eq!(
        error.detail,
        Some(json!({"kind":"message", "max_bytes":16383}))
    );
    assert_eq!(not_ready().code, fixture["not_ready_code"]);
}
