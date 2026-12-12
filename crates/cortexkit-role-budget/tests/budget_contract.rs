use std::{collections::BTreeSet, fs, path::Path};

use cortexkit_role_budget::{
    decode_release_reply, decode_verdict_reply, validate_verdict_request, Kind, RefuseReason,
    ReleaseReply, ReleaseRequest, ReplyDecodeError, SpendLimit, SpendLimitReached, Verdict,
    VerdictRequest, MALFORMED, MAX_NANOS, NOT_PERMITTED, SPEND_LIMIT_REACHED,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const REQUESTS: &[&str] = &["verdict-request.json", "verdict-extension-request.json"];
const UNSYNCED_VERDICT: &str = "verdict-refuse-totals-unsynced.json";
const UNKNOWN_REASON_VERDICT: &str = "verdict-refuse-unknown-reason.json";
const UNSYNCED_REFUSAL: &str = "refusal-spend-limit-reached-totals-unsynced.json";
const VERDICTS: &[&str] = &[
    "verdict-allow-with-hold.json",
    "verdict-allow.json",
    "verdict-refuse.json",
    UNSYNCED_VERDICT,
    UNKNOWN_REASON_VERDICT,
    "verdict-pending.json",
];
const RELEASES: &[&str] = &[
    "release-request.json",
    "release-released.json",
    "release-unknown.json",
];
const REFUSALS: &[&str] = &[
    "refusal-spend-limit-reached.json",
    "refusal-malformed.json",
    "refusal-not-permitted.json",
    UNSYNCED_REFUSAL,
];

fn vectors() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/test-vectors/budget-v1"
    ))
}

fn sample(name: &str) -> Vec<u8> {
    fs::read(vectors().join(name)).unwrap()
}

fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let bytes = sample(name);
    let body: T = serde_json::from_slice(&bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
    let mut encoded = serde_json::to_vec(&body).unwrap();
    encoded.push(b'\n');
    assert_eq!(encoded, bytes, "{name}");
    body
}

#[derive(Deserialize, Serialize)]
struct ErrorBody<D> {
    code: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<D>,
}

#[test]
fn budget_samples_round_trip_exactly() {
    for name in REQUESTS {
        let body: VerdictRequest = round_trip(name);
        let raw: Value = serde_json::from_slice(&sample(name)).unwrap();
        assert_eq!(validate_verdict_request(&raw).unwrap(), body);
    }
    for name in VERDICTS {
        round_trip::<Verdict>(name);
    }
    let release: ReleaseRequest = round_trip(RELEASES[0]);
    assert_eq!(release.hold_id, "example-hold");
    assert!(round_trip::<ReleaseReply>(RELEASES[1]).released);
    assert!(!round_trip::<ReleaseReply>(RELEASES[2]).released);

    let reached: ErrorBody<SpendLimitReached> = round_trip(REFUSALS[0]);
    assert_eq!(reached.code, SPEND_LIMIT_REACHED);
    assert_eq!(
        reached.detail.unwrap().card_id.as_deref(),
        Some("example-card")
    );
    let malformed: ErrorBody<Value> = round_trip(REFUSALS[1]);
    let error = validate_verdict_request(&request(json!("r"), json!(0.5))).unwrap_err();
    assert_eq!(malformed.code, error.code);
    assert_eq!(malformed.detail, Some(json!({"field": error.field})));
    assert_eq!(
        round_trip::<ErrorBody<Value>>(REFUSALS[2]).code,
        NOT_PERMITTED
    );
}

#[test]
fn budget_refusal_reason_defaults_to_limit_reached() {
    let Verdict::Refuse { limit } = round_trip("verdict-refuse.json") else {
        panic!("expected a refusal");
    };
    assert_eq!(limit.reason, None);
    assert_eq!(limit.effective_reason(), &RefuseReason::LimitReached);

    let explicit = limit.with_reason(RefuseReason::LimitReached);
    let encoded = serde_json::to_value(&explicit).unwrap();
    assert_eq!(encoded["reason"], "limit_reached");
    assert_eq!(
        serde_json::from_value::<SpendLimit>(encoded).unwrap(),
        explicit
    );
}

#[test]
fn budget_refusal_reason_is_relayed_in_the_limit() {
    let refusal: ErrorBody<SpendLimitReached> = round_trip(UNSYNCED_REFUSAL);
    assert_eq!(refusal.code, SPEND_LIMIT_REACHED);
    for (name, reason) in [
        (UNSYNCED_VERDICT, RefuseReason::TotalsUnsynced),
        (
            UNKNOWN_REASON_VERDICT,
            RefuseReason::Other("future_reason".into()),
        ),
    ] {
        let body = sample(name);
        let Verdict::Refuse { limit } = decode_verdict_reply(&result_envelope(&body)).unwrap()
        else {
            panic!("expected a refusal in {name}");
        };
        assert_eq!(limit.reason.as_ref(), Some(&reason), "{name}");
        assert_eq!(limit.effective_reason(), &reason, "{name}");

        let detail = SpendLimitReached::new(limit);
        let expected: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            reason.as_str(),
            expected["limit"]["reason"].as_str().unwrap(),
            "{name}"
        );
        assert_eq!(
            serde_json::to_value(&detail).unwrap()["limit"],
            expected["limit"],
            "{name}"
        );
        if reason == RefuseReason::TotalsUnsynced {
            assert_eq!(refusal.detail.as_ref(), Some(&detail));
        }
    }
}

fn result_envelope(body: &[u8]) -> Vec<u8> {
    [br#"{"result":"#.as_slice(), body, b"}"].concat()
}

#[test]
fn budget_owner_reply_samples_decode_in_result_envelopes() {
    for name in VERDICTS {
        assert_eq!(
            decode_verdict_reply(&result_envelope(&sample(name))).unwrap(),
            round_trip::<Verdict>(name),
            "{name}"
        );
    }
    for name in &RELEASES[1..] {
        assert_eq!(
            decode_release_reply(&result_envelope(&sample(name))).unwrap(),
            round_trip::<ReleaseReply>(name),
            "{name}"
        );
    }
}

#[test]
fn budget_owner_reply_decoders_reject_bare_success_bodies() {
    assert!(matches!(
        decode_verdict_reply(&sample("verdict-allow.json")),
        Err(ReplyDecodeError::Unreadable(_))
    ));
    assert!(matches!(
        decode_release_reply(&sample("release-released.json")),
        Err(ReplyDecodeError::Unreadable(_))
    ));
}

#[test]
fn budget_owner_reply_refusals_preserve_code_message_and_detail() {
    fn assert_refused(error: ReplyDecodeError, expected: &ErrorBody<Value>) {
        let ReplyDecodeError::Refused {
            code,
            message,
            detail,
            ..
        } = error
        else {
            panic!("expected a refusal for {}, got {error:?}", expected.code);
        };
        assert_eq!(code, expected.code);
        assert_eq!(message, expected.message);
        assert_eq!(detail, expected.detail);
    }

    for name in REFUSALS {
        let body = sample(name);
        let expected = serde_json::from_slice(&body).unwrap();
        assert_refused(decode_verdict_reply(&body).unwrap_err(), &expected);
        assert_refused(decode_release_reply(&body).unwrap_err(), &expected);
    }

    assert_refused(
        decode_verdict_reply(br#"{"code":"new_code","message":"Reason","detail":[1]}"#)
            .unwrap_err(),
        &ErrorBody {
            code: "new_code".into(),
            message: "Reason".into(),
            detail: Some(json!([1])),
        },
    );
}

#[test]
fn budget_owner_reply_decoders_reject_unreadable_bodies() {
    let bad_bodies = [
        "not JSON",
        "[]",
        "{}",
        r#"{"result":null}"#,
        r#"{"result":[true]}"#,
        r#"{"result":{"decision":"other","released":"true"}}"#,
        r#"{"result":{"decision":"allow","released":true},"extra":true}"#,
        r#"{"result":{"decision":"allow","released":true},"code":"malformed","message":"Reason"}"#,
        r#"{"result":{"decision":"allow","released":true},"result":{"decision":"allow","released":true}}"#,
        r#"{"result":null,"code":"malformed","message":"Reason"}"#,
        r#"{"code":"malformed"}"#,
        r#"{"code":400,"message":"Reason"}"#,
    ];
    for body in bad_bodies {
        assert!(
            matches!(
                decode_verdict_reply(body.as_bytes()),
                Err(ReplyDecodeError::Unreadable(_))
            ),
            "verdict: {body}"
        );
        assert!(
            matches!(
                decode_release_reply(body.as_bytes()),
                Err(ReplyDecodeError::Unreadable(_))
            ),
            "release: {body}"
        );
    }
}

#[test]
fn budget_sample_checksums_cover_every_file() {
    let expected: BTreeSet<_> = [REQUESTS, VERDICTS, RELEASES, REFUSALS]
        .into_iter()
        .flatten()
        .copied()
        .chain(["README.md"])
        .collect();
    let disk: BTreeSet<_> = fs::read_dir(vectors())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "SHA256SUMS")
        .collect();
    assert_eq!(
        disk.iter().map(String::as_str).collect::<BTreeSet<_>>(),
        expected
    );

    let mut paths = BTreeSet::new();
    for line in include_str!("../test-vectors/budget-v1/SHA256SUMS").lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        assert!(
            expected.contains(name) && paths.insert(name),
            "unexpected entry: {name}"
        );
        assert_eq!(
            format!("{:x}", Sha256::digest(sample(name))),
            digest,
            "{name}"
        );
    }
    assert_eq!(paths, expected);
}

fn request(id: Value, nanos: Value) -> Value {
    json!({"request_id": id, "kind": "model", "est_cost_nanos": nanos})
}

fn assert_malformed(params: &Value, field: &str) {
    let error = validate_verdict_request(params).unwrap_err();
    assert_eq!(error.code, MALFORMED);
    assert_eq!(error.field, field, "{params}");
}

#[test]
fn budget_verdict_checks_request_id_and_exact_money_range() {
    for (id, nanos) in [
        ("!".into(), 0),
        ("~".repeat(128), 9_007_199_254_740_991_u64),
    ] {
        let body = validate_verdict_request(&request(json!(id), json!(nanos))).unwrap();
        assert_eq!(body.est_cost_nanos, nanos);
        assert_eq!(body.kind, Kind::Model);
    }
    for id in [
        "".into(),
        "a".repeat(129),
        "a b".into(),
        "a\n".into(),
        "\u{7f}".into(),
        "é".into(),
    ] {
        assert_malformed(&request(json!(id), json!(0)), "request_id");
    }
    for nanos in [
        json!(-1),
        json!(1.0),
        json!("0"),
        Value::Null,
        json!(9_007_199_254_740_992_u64),
    ] {
        assert_malformed(&request(json!("r"), nanos), "est_cost_nanos");
    }
    assert_eq!(
        VerdictRequest::new("r", Kind::Model, MAX_NANOS + 1)
            .validate()
            .unwrap_err()
            .field,
        "est_cost_nanos"
    );
}

#[test]
fn budget_verdict_rejects_bad_members_by_name() {
    assert_malformed(&json!([]), "params");
    for field in ["request_id", "kind", "est_cost_nanos"] {
        let mut body = request(json!("r"), json!(0));
        body.as_object_mut().unwrap().remove(field);
        assert_malformed(&body, field);
    }
    for (field, value) in [
        ("future", json!(true)),
        ("kind", json!("future")),
        ("agent_id", json!(null)),
        ("hold_id", json!(6)),
    ] {
        let mut body = request(json!("r"), json!(0));
        body[field] = value;
        assert_malformed(&body, field);
        assert!(serde_json::from_value::<VerdictRequest>(body).is_err());
    }
}

#[test]
fn budget_limit_money_is_also_exact_on_the_wire() {
    let raw = json!({"scope":"overall", "period":"month", "limit_nanos":0, "spent_nanos":9_007_199_254_740_991_u64, "resets_at_ms":1900000900000_u64});
    let mut limit: SpendLimit = serde_json::from_value(raw.clone()).unwrap();
    limit.limit_nanos = MAX_NANOS + 1;
    assert!(serde_json::to_value(limit).is_err());
    for field in ["limit_nanos", "spent_nanos"] {
        for bad in [json!(-1), json!(1.0), json!(9_007_199_254_740_992_u64)] {
            let mut out_of_range = raw.clone();
            out_of_range[field] = bad;
            assert!(serde_json::from_value::<SpendLimit>(out_of_range).is_err());
        }
    }
}

#[test]
fn budget_unknown_scope_and_period_still_decode() {
    use cortexkit_role_budget::{Period, Scope};

    // Each changed enum keeps a value it does not recognise and writes it back unchanged.
    let scope: Scope = serde_json::from_value(json!("workspace")).unwrap();
    assert_eq!(scope, Scope::Other("workspace".into()));
    assert_eq!(scope.as_str(), "workspace");
    assert_eq!(serde_json::to_value(&scope).unwrap(), json!("workspace"));
    let period: Period = serde_json::from_value(json!("week")).unwrap();
    assert_eq!(period, Period::Other("week".into()));
    assert_eq!(period.as_str(), "week");
    assert_eq!(serde_json::to_value(&period).unwrap(), json!("week"));

    // Known values still use the same wire strings as before.
    assert_eq!(
        serde_json::to_value(&Scope::SignIn).unwrap(),
        json!("sign_in")
    );
    assert_eq!(serde_json::to_value(&Period::Day).unwrap(), json!("day"));

    // An unknown value inside a spend limit does not fail the enclosing reply.
    let raw = json!({
        "scope": "workspace",
        "id": "example-workspace",
        "period": "week",
        "limit_nanos": 1_000_000_000_u64,
        "spent_nanos": 0_u64,
        "resets_at_ms": 1_900_000_900_000_u64
    });
    let limit: SpendLimit = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(limit.scope, Scope::Other("workspace".into()));
    assert_eq!(limit.period, Period::Other("week".into()));
    assert_eq!(serde_json::to_value(&limit).unwrap(), raw);

    let envelope = json!({"limit": raw});
    let decoded: SpendLimitReached = serde_json::from_value(envelope.clone()).unwrap();
    assert_eq!(decoded.limit.scope.as_str(), "workspace");
    assert_eq!(decoded.limit.period.as_str(), "week");
    assert_eq!(
        serde_json::to_value(&decoded).unwrap()["limit"],
        envelope["limit"]
    );

    let verdict: Verdict = serde_json::from_value(json!({
        "decision": "refuse",
        "limit": raw
    }))
    .unwrap();
    assert!(matches!(verdict, Verdict::Refuse { .. }));
    assert_eq!(
        serde_json::to_value(&verdict).unwrap()["limit"],
        envelope["limit"]
    );
}
