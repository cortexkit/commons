//! The model-visible size and line-count measures and limits, against the
//! shared vectors.

use cortexkit_role_tool_provider::{
    result::{
        legacy_envelope_model_content, legacy_model_visible_bytes, legacy_model_visible_lines,
        model_visible_bytes, model_visible_lines, ContentPart, LegacyModelProjection, ToolResult,
        MAX_MODEL_VISIBLE_BYTES, MAX_MODEL_VISIBLE_LINES,
    },
    vectors,
};
use serde_json::{json, Value};

fn vectors() -> Value {
    serde_json::from_str(vectors::MODEL_VISIBLE_SIZE_JSON).unwrap()
}

#[test]
fn the_limits_are_the_vectors_limits() {
    assert_eq!(MAX_MODEL_VISIBLE_BYTES, 51_200);
    assert_eq!(MAX_MODEL_VISIBLE_LINES, 2_000);
    assert_eq!(vectors()["limit"], MAX_MODEL_VISIBLE_BYTES);
    assert_eq!(vectors()["line_limit"], MAX_MODEL_VISIBLE_LINES);
}

#[test]
fn tool_result_v1_replies_count_their_model_visible_bytes_and_lines() {
    for case in vectors()["results"].as_array().unwrap() {
        let result: ToolResult = serde_json::from_value(case["result"].clone()).unwrap();
        assert_eq!(
            model_visible_bytes(&result) as u64,
            case["bytes"].as_u64().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            model_visible_lines(&result) as u64,
            case["lines"].as_u64().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn legacy_bodies_count_only_selected_payloads() {
    for case in vectors()["legacy"].as_array().unwrap() {
        assert_eq!(
            legacy_model_visible_bytes(&case["body"]) as u64,
            case["bytes"].as_u64().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            legacy_model_visible_lines(&case["body"]) as u64,
            case["lines"].as_u64().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn boundary_cases_are_over_exactly_when_past_a_limit() {
    for case in vectors()["boundary"].as_array().unwrap() {
        let text = case["text_unit"]
            .as_str()
            .unwrap()
            .repeat(case["repeat"].as_u64().unwrap() as usize);
        let legacy = json!({"content": [{"type": "text", "text": &text} ]});
        let result = ToolResult::new(vec![ContentPart::text(text)]);
        let bytes = model_visible_bytes(&result);
        let lines = model_visible_lines(&result);
        assert_eq!(
            bytes as u64,
            case["bytes"].as_u64().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            lines as u64,
            case["lines"].as_u64().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            bytes > MAX_MODEL_VISIBLE_BYTES || lines > MAX_MODEL_VISIBLE_LINES,
            case["over"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
        assert_eq!(
            legacy_model_visible_bytes(&legacy) as u64,
            case["bytes"],
            "{}",
            case["name"]
        );
        assert_eq!(
            legacy_model_visible_lines(&legacy) as u64,
            case["lines"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn expected_legacy_envelopes_never_fall_back_to_standalone_json() {
    let empty = json!({});
    assert_eq!(legacy_model_visible_bytes(&empty), 2);
    assert_eq!(legacy_model_visible_lines(&empty), 1);
    for body in [empty, json!({"structuredContent": {"private": "ignored"}})] {
        let selected = legacy_envelope_model_content(&body);
        assert_eq!((selected.bytes(), selected.lines()), (0, 0));
        assert_eq!(
            selected.into_projection(),
            LegacyModelProjection::MissingOrMalformed
        );
    }
}
