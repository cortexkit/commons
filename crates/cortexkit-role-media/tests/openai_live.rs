use cortexkit_role_media::errors::{offer_sdp_invalid, Refusal};
use cortexkit_role_media::realtime::*;
use cortexkit_role_media::usage::{check_usage_record, MeasurementRole, Source, UsageRecord};
use cortexkit_role_media::CheckResult;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

const OPENAI_LIVE: &str = include_str!("../test-vectors/media-v1/openai-live.json");
const REALTIME: &str = include_str!("../test-vectors/media-v1/realtime.json");
const GEMINI_LIVE: &str = include_str!("../test-vectors/media-v1/gemini-live.json");

fn vectors() -> Value {
    serde_json::from_str(OPENAI_LIVE).unwrap()
}

/// The exact text of one top-level sample. Every vector file here writes each
/// top-level sample on its own line as `"name":{...},`.
fn raw_sample<'a>(file: &'a str, name: &str) -> &'a str {
    let prefix = format!("  \"{name}\":");
    let line = file
        .lines()
        .find_map(|line| line.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("no sample {name}"));
    line.strip_suffix(',').unwrap_or(line)
}

/// Decode a sample and require that encoding it again gives the same bytes.
fn exact<T: DeserializeOwned + Serialize>(file: &str, name: &str) -> T {
    let raw = raw_sample(file, name);
    let typed: T = serde_json::from_str(raw).unwrap();
    assert_eq!(serde_json::to_string(&typed).unwrap(), raw, "{name}");
    typed
}

#[test]
fn openai_live_earlier_samples_keep_their_bytes() {
    exact::<TokenRequest>(REALTIME, "token_request")
        .validate()
        .unwrap();
    for name in ["token_answer", "token_answer_with_connect_url"] {
        exact::<TokenAnswer>(REALTIME, name).validate().unwrap();
    }
    exact::<CallEndedRequest>(REALTIME, "call_ended")
        .validate()
        .unwrap();
    exact::<TokenRequest>(GEMINI_LIVE, "token_request")
        .validate()
        .unwrap();
    exact::<TokenAnswer>(GEMINI_LIVE, "token_answer")
        .validate()
        .unwrap();
    // The Gemini Live call_ended sample is left out: its usage events are
    // free-form JSON objects, which serde_json re-encodes with sorted keys in
    // 0.2.1 as well, so its text never matched byte for byte.
    check_usage_record(&exact::<UsageRecord>(GEMINI_LIVE, "usage_record")).unwrap();
}

#[test]
fn openai_live_token_wire_and_redaction() {
    let request: TokenRequest = exact(OPENAI_LIVE, "token_request");
    request.validate().unwrap();
    request.check_offer_sdp().unwrap();
    assert!(request.offers_protocol(&CallProtocol::OpenAiLive));
    let offer = request.offer_sdp.clone().unwrap();
    assert!(!format!("{request:?}").contains(&offer));
    let built = TokenRequest::new(
        request.call_id.clone(),
        request.agent_id.clone(),
        request.purpose,
        request.model.clone(),
        request.decision_id.clone(),
    )
    .with_protocols(vec![CallProtocol::OpenAiRealtime, CallProtocol::OpenAiLive])
    .with_offer_sdp(offer);
    assert_eq!(built, request);

    let answer: TokenAnswer = exact(OPENAI_LIVE, "token_answer");
    answer.validate().unwrap();
    assert_eq!(answer.protocol, Some(CallProtocol::OpenAiLive));
    assert!(answer.token.is_empty() && answer.token_ref.is_empty());
    let answer_sdp = answer.answer_sdp.clone().unwrap();
    assert!(!format!("{answer:?}").contains(&answer_sdp));
    let built = TokenAnswer::openai_live(
        answer.expires_at_ms,
        answer.provider.clone(),
        answer.model.clone(),
        answer_sdp,
        answer.vendor_session_id.clone().unwrap(),
    );
    assert_eq!(built, answer);
    let encoded = serde_json::to_value(&built).unwrap();
    assert!(encoded.get("token").is_none() && encoded.get("token_ref").is_none());

    exact::<TokenAnswer>(OPENAI_LIVE, "other_answer")
        .validate()
        .unwrap();
    let refusal: Refusal = exact(OPENAI_LIVE, "offer_sdp_invalid");
    assert_eq!(refusal, offer_sdp_invalid());
}

#[test]
fn openai_live_video_and_usage_wire() {
    let end: CallEndedRequest = exact(OPENAI_LIVE, "call_ended");
    end.validate().unwrap();
    assert_eq!(
        end,
        CallEndedRequest::new("call-example".into()).with_video_ms(42_500)
    );
    let record: UsageRecord = exact(OPENAI_LIVE, "usage_record");
    check_usage_record(&record).unwrap();
    let measurement = &record.measurements[0];
    assert_eq!(measurement.role, MeasurementRole::InputVideo);
    assert_eq!(measurement.source, Source::CallerReported);
    let mut observed = serde_json::to_value(&record).unwrap();
    observed["measurements"][0]["measure"] = json!("observed");
    check_usage_record(&serde_json::from_value(observed).unwrap()).unwrap();
    let without: UsageRecord = exact(OPENAI_LIVE, "usage_record_without_video");
    check_usage_record(&without).unwrap();
    assert!(without.incomplete);
}

fn check(source: &str, sample: Value) -> CheckResult {
    match source {
        "token_request" => serde_json::from_value::<TokenRequest>(sample)
            .unwrap()
            .check_offer_sdp(),
        "token_answer" | "other_answer" => serde_json::from_value::<TokenAnswer>(sample)
            .unwrap()
            .validate(),
        "call_ended" => serde_json::from_value::<CallEndedRequest>(sample)
            .unwrap()
            .validate(),
        _ => panic!("unknown vector {source}"),
    }
}

fn decodes(source: &str, sample: Value) -> bool {
    match source {
        "token_request" => serde_json::from_value::<TokenRequest>(sample).is_ok(),
        "call_ended" => serde_json::from_value::<CallEndedRequest>(sample).is_ok(),
        _ => panic!("unknown decode vector {source}"),
    }
}

/// Apply one `refused` row to its source sample. `shorter` builds the
/// one-step-shorter value that a `fill` or `count` row must accept.
fn expand(sample: &Value, recipe: &Value, shorter: bool) -> Value {
    let mut expanded = sample.clone();
    let key = recipe["pointer"]
        .as_str()
        .unwrap()
        .strip_prefix('/')
        .unwrap();
    let object = expanded.as_object_mut().unwrap();
    if recipe["remove"] == true {
        object.remove(key).unwrap();
        return expanded;
    }
    let reduction = usize::from(shorter);
    let value = if let Some(fill) = recipe.get("fill") {
        let prefix = fill["prefix"].as_str().unwrap();
        let total = fill["total_bytes"].as_u64().unwrap() as usize - reduction;
        json!(format!(
            "{prefix}{}",
            fill["byte"].as_str().unwrap().repeat(total - prefix.len())
        ))
    } else if let Some(count) = recipe["count"].as_u64() {
        json!(recipe["repeat"]
            .as_str()
            .unwrap()
            .repeat(count as usize - reduction))
    } else {
        recipe["value"].clone()
    };
    object.insert(key.into(), value);
    expanded
}

#[test]
fn openai_live_refusal_vectors() {
    let v = vectors();
    let rows = v["refused"].as_array().unwrap();
    assert!(!rows.is_empty());
    for recipe in rows {
        let source = recipe["source"].as_str().unwrap();
        let sample = expand(&v[source], recipe, false);
        if recipe["decode_refused"] == true {
            assert!(!decodes(source, sample), "decoded {recipe}");
            continue;
        }
        let refused = check(source, sample).expect_err(&format!("accepted {recipe}"));
        assert_eq!(refused.code, "invalid_params", "{recipe}");
        assert_eq!(refused.field.unwrap(), recipe["field"], "{recipe}");
        if recipe.get("fill").is_some() || recipe.get("count").is_some() {
            check(source, expand(&v[source], recipe, true)).unwrap();
        }
        if let Some(accepted) = recipe.get("accepted") {
            let mut row = recipe.clone();
            row["value"] = accepted.clone();
            check(source, expand(&v[source], &row, false)).unwrap();
        }
    }
}
