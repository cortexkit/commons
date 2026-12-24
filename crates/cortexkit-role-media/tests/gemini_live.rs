use cortexkit_role_media::errors::{protocol_unsupported, purpose_unsupported, Refusal};
use cortexkit_role_media::realtime::*;
use cortexkit_role_media::usage::{check_usage_record, UsageRecord};
use cortexkit_role_media::CheckResult;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

fn vectors() -> Value {
    serde_json::from_str(include_str!("../test-vectors/media-v1/gemini-live.json")).unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(sample: &Value) -> T {
    let typed = serde_json::from_value::<T>(sample.clone()).unwrap();
    assert_eq!(&serde_json::to_value(&typed).unwrap(), sample);
    typed
}

#[test]
fn gemini_live_token_wire_and_redaction() {
    let v = vectors();
    let request: TokenRequest = round_trip(&v["token_request"]);
    request.validate().unwrap();
    assert!(request.offers_protocol(&CallProtocol::GeminiLive));
    assert!(request.offers_protocol(&CallProtocol::new("future_protocol")));
    let mut null_offer = v["token_request"].clone();
    null_offer["protocols"] = Value::Null;
    assert!(serde_json::from_value::<TokenRequest>(null_offer).is_err());
    let answer: TokenAnswer = round_trip(&v["token_answer"]);
    assert_eq!(answer.protocol, CallProtocol::GeminiLive);
    answer.validate().unwrap();
    let debug = format!("{answer:?}");
    assert!(!debug.contains(&answer.token));
    assert!(!debug.contains(answer.connect_url.as_deref().unwrap()));
    let refused: Refusal = round_trip(&v["protocol_unsupported"]);
    assert_eq!(
        refused,
        protocol_unsupported(&CallProtocol::GeminiLive, &answer.model)
    );
    for source in [
        "token_request",
        "tool_request",
        "report_request",
        "call_ended",
    ] {
        let mut sample = v[source].clone();
        sample["future_member"] = json!(true);
        let accepted = match source {
            "token_request" => serde_json::from_value::<TokenRequest>(sample).is_ok(),
            "tool_request" => serde_json::from_value::<ToolCallRequest>(sample).is_ok(),
            "report_request" => serde_json::from_value::<CallReportRequest>(sample).is_ok(),
            "call_ended" => serde_json::from_value::<CallEndedRequest>(sample).is_ok(),
            _ => unreachable!(),
        };
        assert!(!accepted, "{source} accepted a future request field");
    }
}

#[test]
fn gemini_live_absent_or_empty_protocols_offer_none() {
    let samples = vectors()["token_requests_offering_none"].clone();
    let samples = samples.as_array().unwrap();
    assert_eq!(samples.len(), 2);
    for sample in samples {
        let request: TokenRequest = round_trip(sample);
        request.validate().unwrap();
        for protocol in ["gemini_live", "openai_live", "openai_realtime"] {
            assert!(
                !request.offers_protocol(&CallProtocol::new(protocol)),
                "{sample} offers {protocol}"
            );
        }
    }
}

#[test]
fn gemini_live_unknown_purpose_decodes_and_is_unsupported() {
    let v = vectors();
    let refusal: Refusal = round_trip(&v["purpose_unsupported"]);
    assert_eq!(refusal, purpose_unsupported());
    let samples = v["token_requests_unknown_purpose"].as_array().unwrap();
    assert_eq!(samples.len(), 2);
    for sample in samples {
        let request: TokenRequest = round_trip(sample);
        assert!(matches!(request.purpose, RealtimePurpose::Unknown(_)));
        let error = request.validate().unwrap_err();
        assert_eq!(error.code, refusal.code);
        assert_eq!(error.field.as_deref(), Some("purpose"));
    }
}

#[test]
fn gemini_live_tool_prefix_is_ignored() {
    let v = vectors();
    let names = v["tool_names"].as_array().unwrap();
    assert!(names.len() > 1);
    for row in names {
        assert_eq!(
            tool_name_without_prefix(row["name"].as_str().unwrap()),
            row["function_result_name"],
            "{row}"
        );
    }
    let requests: Vec<ToolCallRequest> = v["tool_requests_same_tool"]
        .as_array()
        .unwrap()
        .iter()
        .map(round_trip)
        .collect();
    assert_eq!(requests.len(), 2);
    assert_ne!(requests[0].name, requests[1].name);
    for request in requests {
        request.validate().unwrap();
        assert_eq!(request.tool(), WatchTool::HandOff);
    }
}

#[test]
fn gemini_live_tool_wire_and_fixed_results() {
    let v = vectors();
    round_trip::<ToolCallRequest>(&v["tool_request"])
        .validate()
        .unwrap();
    for (sample, result, is_error) in [
        ("ask_timeout", ASK_TIMEOUT_RESULT, true),
        ("hand_off_timeout", HAND_OFF_TIMEOUT_RESULT, true),
        ("hand_off_empty", HAND_OFF_EMPTY_RESULT, false),
    ] {
        let answer: ToolCallAnswer = round_trip(&v[sample]);
        answer.validate().unwrap();
        assert_eq!(answer, ToolCallAnswer::new(result.into(), is_error));
    }
    let mut tool = v["tool_request"].clone();
    tool["name"] = json!("future_tool");
    round_trip::<ToolCallRequest>(&tool).validate().unwrap();
}

#[test]
fn gemini_live_report_applies_original_bodies_once() {
    let v = vectors();
    let request: CallReportRequest = round_trip(&v["report_request"]);
    request.validate().unwrap();
    let answer: CallReportAnswer = round_trip(&v["report_answer"]);
    assert_eq!(answer.acked_seq, request.seq);
    let mut reports = CallReports::default();
    let body = request.into_body();
    assert_eq!(reports.apply(body.clone()).unwrap(), Some(body.clone()));
    assert_eq!(reports.apply(body.clone()).unwrap(), None);

    let conflict = &v["report_conflict"];
    let request: CallReportRequest = round_trip(&conflict["request"]);
    let error = reports.apply(request.into_body()).unwrap_err();
    assert_eq!(error.code, conflict["refusal"]["code"]);
    assert_eq!(error.field.unwrap(), conflict["refusal"]["detail"]["field"]);

    let mut earlier = CallReportBody::new(1, vec![json!({"usage":1})], body.transcript, body.said);
    earlier.transcript.push(TranscriptLine::new(
        "new-line".into(),
        TranscriptSpeaker::new("future_speaker"),
        "Example".into(),
    ));
    earlier.transcript.push(earlier.transcript[1].clone());
    earlier.said.extend(["new-say".into(), "new-say".into()]);
    let delta = reports.apply(earlier.clone()).unwrap().unwrap();
    assert_eq!(delta.seq, 1);
    assert_eq!(delta.usage, earlier.usage);
    assert_eq!(delta.transcript, earlier.transcript[1..2]);
    assert_eq!(delta.said, ["new-say"]);
    assert_eq!(reports.apply(earlier).unwrap(), None);
}

#[test]
fn gemini_live_final_say_and_usage_wire() {
    let v = vectors();
    let end: CallEndedRequest = round_trip(&v["call_ended"]);
    end.validate().unwrap();
    let report: CallReportRequest = round_trip(&v["report_request"]);
    assert_eq!(end.final_report.unwrap().reports[0], report.into_body());
    let event: WatchEvent = round_trip(&v["say"]);
    assert_eq!(event.event_type, WatchType::Say);
    check_watch_event(&event).unwrap();
    let mut usage: UsageRecord = round_trip(&v["usage_record"]);
    assert!(usage.incomplete);
    check_usage_record(&usage).unwrap();
    usage.incomplete = false;
    assert!(serde_json::to_value(usage)
        .unwrap()
        .get("incomplete")
        .is_none());
}

fn check(source: &str, sample: Value) -> CheckResult {
    match source {
        "token_request" => serde_json::from_value::<TokenRequest>(sample)
            .unwrap()
            .validate(),
        "token_answer" => serde_json::from_value::<TokenAnswer>(sample)
            .unwrap()
            .validate(),
        "tool_request" => serde_json::from_value::<ToolCallRequest>(sample)
            .unwrap()
            .validate(),
        "ask_timeout" => serde_json::from_value::<ToolCallAnswer>(sample)
            .unwrap()
            .validate(),
        "report_request" => serde_json::from_value::<CallReportRequest>(sample)
            .unwrap()
            .validate(),
        "call_ended" => serde_json::from_value::<CallEndedRequest>(sample)
            .unwrap()
            .validate(),
        "say" => check_watch_event(&serde_json::from_value(sample).unwrap()),
        "usage_record" => check_usage_record(&serde_json::from_value(sample).unwrap()),
        _ => panic!("unknown vector {source}"),
    }
}

fn padded(source: &str, mut sample: Value, bytes: usize, parts: usize) -> Value {
    let placeholder = json!({"padding":""});
    match source {
        "tool_request" => sample["arguments"] = placeholder,
        "report_request" => sample["usage"] = json!([placeholder]),
        "call_ended" => {
            sample["final"]["reports"] = Value::Array(
                (1..=parts)
                    .map(|seq| json!({"seq":seq,"usage":[placeholder],"transcript":[],"said":[]}))
                    .collect(),
            );
        }
        _ => panic!("unknown padding recipe {source}"),
    }
    fn size(source: &str, sample: &Value) -> usize {
        let mut sample = match source {
            "tool_request" => sample["arguments"].clone(),
            _ => sample.clone(),
        };
        if source == "report_request" {
            sample.as_object_mut().unwrap().remove("call_id");
        }
        serde_json::to_vec(&sample).unwrap().len()
    }
    let extra = bytes - size(source, &sample);
    for i in 0..parts {
        let padding = json!("a".repeat(extra / parts + usize::from(i < extra % parts)));
        match source {
            "tool_request" => sample["arguments"]["padding"] = padding,
            "report_request" => sample["usage"][0]["padding"] = padding,
            "call_ended" => sample["final"]["reports"][i]["usage"][0]["padding"] = padding,
            _ => unreachable!(),
        }
    }
    assert_eq!(size(source, &sample), bytes);
    sample
}

fn expand(source: &str, sample: &Value, recipe: &Value, previous_size: bool) -> Value {
    let mut expanded = sample.clone();
    let pointer = recipe["pointer"].as_str().unwrap();
    let reduction = usize::from(previous_size);
    if let Some(padding) = recipe.get("padding") {
        return padded(
            source,
            expanded,
            padding["bytes"].as_u64().unwrap() as usize - reduction,
            padding["parts"].as_u64().unwrap() as usize,
        );
    }
    if recipe["remove"] == true {
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        expanded
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key)
            .unwrap();
    } else {
        *expanded.pointer_mut(pointer).unwrap() = if let Some(value) = recipe.get("value") {
            value.clone()
        } else if let Some(count) = recipe["distinct"].as_u64() {
            json!((0..count as usize - reduction)
                .map(|i| format!("p{i}"))
                .collect::<Vec<_>>())
        } else {
            let count = recipe["count"].as_u64().unwrap() as usize - reduction;
            if let Some(text) = recipe["repeat"].as_str() {
                json!(text.repeat(count))
            } else {
                Value::Array(vec![recipe["array_item"].clone(); count])
            }
        };
    }
    expanded
}

fn refusal_vectors(sources: &[&str]) {
    let v = vectors();
    let mut exercised = 0;
    for recipe in v["refused"].as_array().unwrap() {
        let source = recipe["source"].as_str().unwrap();
        if !sources.contains(&source) {
            continue;
        }
        exercised += 1;
        let sample = expand(source, &v[source], recipe, false);
        if recipe["decode_refused"] == true {
            let refused = match source {
                "token_answer" => serde_json::from_value::<TokenAnswer>(sample).is_err(),
                "usage_record" => serde_json::from_value::<UsageRecord>(sample).is_err(),
                _ => panic!("unknown decode vector {source}"),
            };
            assert!(refused, "decoded {recipe}");
            continue;
        }
        let refused =
            check(source, sample).expect_err(&format!("accepted refusal vector {recipe}"));
        assert_eq!(
            refused.code,
            recipe["code"].as_str().unwrap_or("invalid_params"),
            "{recipe}"
        );
        assert_eq!(refused.field.unwrap(), recipe["field"], "{recipe}");
        if ["count", "distinct", "padding"]
            .iter()
            .any(|key| recipe.get(key).is_some())
        {
            check(source, expand(source, &v[source], recipe, true)).unwrap();
        }
    }
    assert!(exercised > 0);
}

#[test]
fn gemini_live_protocol_bounds() {
    refusal_vectors(&["token_request", "token_answer"]);
}

#[test]
fn gemini_live_tool_bounds() {
    refusal_vectors(&["tool_request", "ask_timeout"]);
}

#[test]
fn gemini_live_report_bounds() {
    refusal_vectors(&["report_request"]);
}

#[test]
fn gemini_live_final_bounds() {
    refusal_vectors(&["call_ended"]);
}

#[test]
fn gemini_live_say_bounds() {
    refusal_vectors(&["say"]);
}

#[test]
fn gemini_live_incomplete_record_checks() {
    refusal_vectors(&["usage_record"]);
    let mut v = vectors()["usage_record"].clone();
    v.as_object_mut().unwrap().remove("call_id");
    v["stream_id"] = json!("stream-example");
    assert_eq!(
        check("usage_record", v).unwrap_err().field.as_deref(),
        Some("incomplete")
    );
}
