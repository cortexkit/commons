use cortexkit_llm_tools::{classify, complete, extract, Usage, ValidationError};
use serde_json::{json, Value};

fn request() -> complete::Request {
    serde_json::from_value(json!({"demand":{"iq":50},"prompt":"Invent a moon.",
        "max_output_tokens":16,"max_cost_usd":0.01}))
    .unwrap()
}

fn result() -> complete::Result {
    serde_json::from_value(
        json!({"text":"Paper Moon","model":{"provider":"example","model":"tiny"},
        "usage":{},"cost_usd":0.001}),
    )
    .unwrap()
}

#[test]
fn result_rejects_both_text_and_json() {
    let mut reply = result();
    reply.json = Some(json!({"invented":"moon"}));
    assert_eq!(
        complete::validate_result(&reply),
        Err(ValidationError::OutputCount)
    );
}

#[test]
fn result_rejects_neither_text_nor_json() {
    let mut reply = result();
    reply.text = None;
    assert_eq!(
        complete::validate_result(&reply),
        Err(ValidationError::OutputCount)
    );
}

#[test]
fn usage_absent_fields_stay_absent() {
    let usage: Usage = serde_json::from_str("{}").unwrap();
    assert_eq!(serde_json::to_value(usage).unwrap(), json!({}));
    let partial: Usage = serde_json::from_value(json!({"output_tokens":7})).unwrap();
    assert_eq!(
        serde_json::to_value(partial).unwrap(),
        json!({"output_tokens":7})
    );
}

#[test]
fn measured_zero_is_not_absence() {
    let usage: Usage = serde_json::from_value(json!({"input_tokens":0,"output_tokens":0})).unwrap();
    assert_eq!(
        serde_json::to_value(usage).unwrap(),
        json!({"input_tokens":0,"output_tokens":0})
    );
}

#[test]
fn reasoning_is_part_of_reported_output() {
    for value in [
        json!({"reasoning_tokens":1}),
        json!({"output_tokens":2,"reasoning_tokens":3}),
    ] {
        let usage: Usage = serde_json::from_value(value).unwrap();
        assert_eq!(usage.validate(), Err(ValidationError::ReasoningNotInOutput));
    }
    let usage: Usage =
        serde_json::from_value(json!({"output_tokens":3,"reasoning_tokens":3})).unwrap();
    assert!(usage.validate().is_ok());
}

#[test]
fn demand_bounds_have_named_failures() {
    for (field, value) in [
        ("demand.iq", -1),
        ("demand.iq", 101),
        ("demand.eq", -1),
        ("demand.eq", 101),
    ] {
        let mut req = request();
        if field == "demand.iq" {
            req.demand.iq = value;
        } else {
            req.demand.eq = Some(value);
        }
        assert_eq!(
            complete::validate_request(&req),
            Err(ValidationError::DemandOutOfRange { field })
        );
    }
    for value in [0, 100] {
        let mut req = request();
        req.demand.iq = value;
        req.demand.eq = Some(value);
        assert!(complete::validate_request(&req).is_ok());
    }
}

#[test]
fn prompt_and_token_limit_are_required_and_nonempty() {
    let mut req = request();
    req.prompt.clear();
    assert_eq!(
        complete::validate_request(&req),
        Err(ValidationError::EmptyPrompt)
    );
    req.prompt = "Invented".into();
    req.max_output_tokens = 0;
    assert_eq!(
        complete::validate_request(&req),
        Err(ValidationError::ZeroMaxOutputTokens)
    );
}

#[test]
fn schema_limit_counts_compact_utf8_bytes() {
    let mut req = request();
    let size = complete::OUTPUT_SCHEMA_MAX_BYTES;
    // The compact object adds eight bytes around the value; é uses two UTF-8 bytes.
    req.output_schema =
        Some(serde_json::from_value(json!({"x":"é".repeat((size - 8) / 2)})).unwrap());
    assert_eq!(
        serde_json::to_vec(req.output_schema.as_ref().unwrap())
            .unwrap()
            .len(),
        size
    );
    assert!(complete::validate_request(&req).is_ok());
    req.output_schema
        .as_mut()
        .unwrap()
        .insert("x".into(), json!("é".repeat((size - 8) / 2) + "a"));
    assert_eq!(
        complete::validate_request(&req),
        Err(ValidationError::OutputSchemaTooLarge {
            size: size + 1,
            limit: size
        })
    );
}

#[test]
fn cost_ceiling_is_required_and_non_negative() {
    let mut req = request();
    req.max_cost_usd = serde_json::from_str("-0.0001").unwrap();
    assert_eq!(
        complete::validate_request(&req),
        Err(ValidationError::NegativeCost {
            field: "max_cost_usd"
        })
    );
    req.max_cost_usd = 0.into();
    assert!(complete::validate_request(&req).is_ok());
    let mut value = serde_json::to_value(&req).unwrap();
    value.as_object_mut().unwrap().remove("max_cost_usd");
    assert!(serde_json::from_value::<complete::Request>(value).is_err());
}

#[test]
fn classify_request_without_max_cost_usd_is_refused() {
    let mut value = json!({"model":"example/classifier",
        "questions":{"q":{"type":"noul","instructions":"Test the invented note."}},
        "item":{"state":"An imaginary moon."}});
    let schema = jsonschema::validator_for(&classify::input_schema()).unwrap();
    assert!(!schema.is_valid(&value));
    assert_eq!(
        serde_json::from_value::<classify::Request>(value.clone())
            .unwrap_err()
            .to_string(),
        "missing field `max_cost_usd`"
    );
    value["max_cost_usd"] = json!(0);
    let mut req: classify::Request = serde_json::from_value(value.clone()).unwrap();
    assert!(schema.is_valid(&value));
    assert!(classify::validate_request(&req).is_ok());
    req.max_cost_usd = (-1).into();
    assert_eq!(
        classify::validate_request(&req),
        Err(ValidationError::NegativeCost {
            field: "max_cost_usd"
        })
    );
}

#[test]
fn classify_optional_model_and_actual_model_result_agree_with_schemas() {
    let value = json!({"questions":{"q":{"type":"noul","instructions":"Test"}},"item":{"state":"example"},"max_cost_usd":0.01});
    let request: classify::Request = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(request.model, None);
    classify::validate_request(&request).unwrap();
    assert!(jsonschema::validator_for(&classify::input_schema())
        .unwrap()
        .is_valid(&value));
    assert!(serde_json::to_value(request)
        .unwrap()
        .get("model")
        .is_none());
    let result = json!({"model":"example/classifier", "answers":{"q":{"type":"noul","noul":0.5}}, "usage":{},"cost_usd":0.001});
    let typed: classify::Result = serde_json::from_value(result.clone()).unwrap();
    classify::validate_result(&typed).unwrap();
    let schema = jsonschema::validator_for(&classify::result_schema()).unwrap();
    assert!(schema.is_valid(&result));
    let mut missing = result;
    missing.as_object_mut().unwrap().remove("model");
    assert!(!schema.is_valid(&missing));
    assert!(serde_json::from_value::<classify::Result>(missing)
        .unwrap_err()
        .to_string()
        .contains("model"));
}

#[test]
fn extract_request_without_max_cost_usd_is_refused() {
    let mut value = json!({"model":"example/extractor",
        "fields":{"color":{"type":"text"}},"item":{"state":"An imaginary blue moon."}});
    let schema = jsonschema::validator_for(&extract::input_schema()).unwrap();
    assert!(!schema.is_valid(&value));
    assert_eq!(
        serde_json::from_value::<extract::Request>(value.clone())
            .unwrap_err()
            .to_string(),
        "missing field `max_cost_usd`"
    );
    value["max_cost_usd"] = json!(0);
    let mut req: extract::Request = serde_json::from_value(value.clone()).unwrap();
    assert!(schema.is_valid(&value));
    assert!(extract::validate_request(&req).is_ok());
    req.max_cost_usd = (-1).into();
    assert_eq!(
        extract::validate_request(&req),
        Err(ValidationError::NegativeCost {
            field: "max_cost_usd"
        })
    );
}

#[test]
fn every_success_requires_a_cost() {
    let value = json!({"answers":{},"usage":{}});
    assert!(serde_json::from_value::<classify::Result>(value.clone()).is_err());
    assert!(serde_json::from_value::<extract::Result>(value).is_err());
    let mut value = serde_json::to_value(result()).unwrap();
    value.as_object_mut().unwrap().remove("cost_usd");
    assert!(serde_json::from_value::<complete::Result>(value).is_err());
}

#[test]
fn json_null_is_a_present_output() {
    let mut value = serde_json::to_value(result()).unwrap();
    value.as_object_mut().unwrap().remove("text");
    value["json"] = Value::Null;
    let reply: complete::Result = serde_json::from_value(value.clone()).unwrap();
    assert!(complete::validate_result(&reply).is_ok());
    assert_eq!(reply.json, Some(Value::Null));
    assert_eq!(serde_json::to_value(reply).unwrap(), value);
}

#[test]
fn result_branch_must_match_request_schema_presence() {
    let mut req = request();
    let mut reply = result();
    assert!(complete::validate_result_for_request(&req, &reply).is_ok());
    req.output_schema = Some(serde_json::Map::new());
    assert_eq!(
        complete::validate_result_for_request(&req, &reply),
        Err(ValidationError::OutputModeMismatch)
    );
    reply.text = None;
    reply.json = Some(json!("invented"));
    assert!(complete::validate_result_for_request(&req, &reply).is_ok());
    req.output_schema = None;
    assert_eq!(
        complete::validate_result_for_request(&req, &reply),
        Err(ValidationError::OutputModeMismatch)
    );
}

#[test]
fn validators_reuse_role_question_and_calendar_rules() {
    let req: classify::Request = serde_json::from_value(json!({"model":"example/classifier",
        "questions":{"q":{"type":"choice","instructions":"Pick","criteria":{"only":"one"}}},
        "item":{"state":"invented"},"max_cost_usd":0.01}))
    .unwrap();
    assert!(matches!(
        classify::validate_request(&req),
        Err(ValidationError::Role(_))
    ));
    let req: extract::Request = serde_json::from_value(json!({"model":"example/extractor",
        "fields":{"x":{"type":"text"}},"item":{"state":"invented","reference_date":"2028-02-30"},"max_cost_usd":0.01}))
    .unwrap();
    assert!(matches!(
        extract::validate_request(&req),
        Err(ValidationError::Role(_))
    ));
}

#[test]
fn yearly_estimates_and_date_forecasts_pass_the_schemas_and_the_validator() {
    let schemas = [
        extract::input_schema(),
        extract::input_schema_with_image_references(),
    ]
    .map(|schema| jsonschema::validator_for(&schema).unwrap());
    let with = |field: Value| {
        json!({"model":"example/extractor","fields":{"f":field},
            "item":{"state":"invented"},"max_cost_usd":0.01})
    };
    for field in [
        json!({"type":"estimate","min":"2026-01-01","max":"2028-01-01","step":"year"}),
        json!({"type":"estimate","min":"2026-01-01","max":"2028-01-01","step":"month"}),
        json!({"type":"estimate","min":0,"max":10,"step":0.5}),
        json!({"type":"forecast","min":"2026-01-01","max":"2028-01-01","horizon":2,"interval":"month"}),
        json!({"type":"forecast","min":0,"max":10,"step":0.5,"horizon":2,"interval":"month"}),
    ] {
        let value = with(field);
        for schema in &schemas {
            assert!(schema.is_valid(&value), "{value}");
        }
        let request: extract::Request = serde_json::from_value(value).unwrap();
        extract::validate_request(&request).unwrap();
        extract::validate_request_with_image_references(&request).unwrap();
    }
    // No forecast takes a calendar step.
    let value = with(
        json!({"type":"forecast","min":"2026-01-01","max":"2028-01-01",
        "step":"month","horizon":2,"interval":"month"}),
    );
    for schema in &schemas {
        assert!(!schema.is_valid(&value));
    }
    let request: extract::Request = serde_json::from_value(value).unwrap();
    assert!(extract::validate_request(&request).is_err());
}

#[test]
fn a_choice_description_is_a_string_object_array_or_null() {
    let schemas = [
        classify::input_schema(),
        classify::input_schema_with_image_references(),
    ]
    .map(|schema| jsonschema::validator_for(&schema).unwrap());
    for (description, allowed) in [
        (json!("x"), true),
        (json!({"look":"red"}), true),
        (json!(["x"]), true),
        (json!(null), true),
        (json!(true), false),
        (json!(42), false),
    ] {
        let value = json!({"questions":{"q":{"type":"choice","instructions":"Pick",
            "criteria":{"a":description,"b":"the other one"}}},
            "item":{"state":"invented"},"max_cost_usd":0.01});
        for schema in &schemas {
            assert_eq!(schema.is_valid(&value), allowed, "{value}");
        }
        let request: classify::Request = serde_json::from_value(value.clone()).unwrap();
        match classify::validate_request(&request) {
            Ok(()) => assert!(allowed, "{value}"),
            Err(ValidationError::Role(refusal)) => {
                assert!(!allowed, "{value}");
                assert_eq!(refusal.field(), Some("questions.q.criteria"));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn extractor_answers_preserve_number_spelling_and_extra_members() {
    let text = r#"{"answers":{"x":{"type":"number","value":1.2300e+2,"extra":0.0100}},"usage":{},"cost_usd":0}"#;
    let reply: extract::Result = serde_json::from_str(text).unwrap();
    assert_eq!(
        reply.answers["x"].member("value").unwrap().get(),
        "1.2300e+2"
    );
    assert_eq!(reply.answers["x"].member("extra").unwrap().get(), "0.0100");
    assert_eq!(serde_json::to_string(&reply).unwrap(), text);
}

#[test]
fn tool_identity_excludes_direct_agent_mode() {
    assert_eq!(cortexkit_llm_tools::MODES, ["codemode", "flow"]);
    assert_eq!(
        [classify::TAG, extract::TAG, complete::TAG],
        ["llm.classify/v1", "llm.extract/v1", "llm.complete/v1"]
    );
}

#[test]
fn an_image_reference_is_offered_and_accepted_only_where_references_resolve() {
    let with = |image: Value| -> Value {
        json!({"model":"example/classifier","questions":{"q":{"type":"noul","instructions":"Invented?"}},
            "item":{"state":"invented","images":[image]},"max_cost_usd":0.01})
    };
    let reference = with(json!({"handle":"shot:0001.png"}));
    let plain = jsonschema::validator_for(&classify::input_schema()).unwrap();
    let resolving =
        jsonschema::validator_for(&classify::input_schema_with_image_references()).unwrap();
    assert!(!plain.is_valid(&reference));
    assert!(resolving.is_valid(&reference));
    let request: classify::Request = serde_json::from_value(reference).unwrap();
    match classify::validate_request(&request) {
        Err(ValidationError::Role(refusal)) => {
            assert_eq!(refusal.field(), Some("item.images[0]"))
        }
        other => panic!("{other:?}"),
    }
    classify::validate_request_with_image_references(&request).unwrap();
    for bad in [
        json!({"handle":"a b"}),
        json!({"handle":"shot:1","content_type":"image/png","base64":"AAAA"}),
    ] {
        assert!(!resolving.is_valid(&with(bad.clone())), "{bad}");
    }
    let malformed: classify::Request =
        serde_json::from_value(with(json!({"handle":"a b"}))).unwrap();
    assert!(classify::validate_request_with_image_references(&malformed).is_err());

    let extract_request = json!({"model":"example/extractor","fields":{"x":{"type":"text"}},
        "item":{"state":"","images":[{"handle":"shot:0001.png"}]},"max_cost_usd":0.01});
    assert!(!jsonschema::validator_for(&extract::input_schema())
        .unwrap()
        .is_valid(&extract_request));
    assert!(
        jsonschema::validator_for(&extract::input_schema_with_image_references())
            .unwrap()
            .is_valid(&extract_request)
    );
    let request: extract::Request = serde_json::from_value(extract_request).unwrap();
    assert!(extract::validate_request(&request).is_err());
    extract::validate_request_with_image_references(&request).unwrap();
}
