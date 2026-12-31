use std::{collections::BTreeSet, fs, path::Path};

use cortexkit_role_budget::{
    decode_release_reply, decode_verdict_ask, decode_verdict_reply,
    decode_verdict_reply_with_approval, decode_withdraw_reply, is_wire_id,
    validate_verdict_request, ApprovalCard, CardPolicy, Covers, EstCovers, Kind, MediaKind,
    MediaPeriod, MediaRule, MediaScope, MediaSpend, MediaUse, Mode, OutputFacts, Period,
    PlacementRun, RefuseReason, ReleaseReply, ReleaseRequest, ReplyDecodeError, Scope,
    SpendApprovalPending, SpendLimit, SpendLimitReached, UnpricedVerdictRequest, Verdict,
    VerdictAsk, VerdictReply, VerdictRequest, WithdrawReply, WithdrawRequest, MALFORMED, MAX_NANOS,
    NOT_PERMITTED, SPEND_APPROVAL_PENDING, SPEND_LIMIT_REACHED, UNAVAILABLE,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const MEDIA_REQUEST: &str = "verdict-media-request.json";
const MEDIA_REQUEST_WITH_FACTS: &str = "verdict-media-request-output-facts.json";
const STACK_MEDIA_REQUEST: &str = "verdict-stack-media-request.json";
const DEFAULT_MEDIA_ASK: &str = "verdict-ask-default-media.json";
const WORKSPACE_VIDEO_ASK: &str = "verdict-ask-workspace-video.json";
const ONCE_LIMIT_ASK: &str = "verdict-ask-once-limit.json";
const MEDIA_DECLINED: &str = "verdict-declined-media.json";
const MALFORMED_MEDIA_ON_MODEL: &str = "refusal-malformed-media-on-model.json";
const MALFORMED_MEDIA_AGENT: &str = "refusal-malformed-media-agent-id.json";
const MALFORMED_MEDIA_HOLD: &str = "refusal-malformed-media-hold-id.json";
const UNAVAILABLE_REFUSAL: &str = "refusal-unavailable.json";
const CARD_NEVER_REQUEST: &str = "verdict-request-card-never.json";
const CARD_NEVER_REFUSAL: &str = "verdict-refuse-card-never.json";
const WOULD_ASK_REFUSAL: &str = "verdict-refuse-would-ask.json";
const UNPRICED_REQUEST: &str = "verdict-request-unpriced.json";
const UNPRICED_EXTENSION: &str = "verdict-extension-request-unpriced.json";
const RUN_ESTIMATE_REQUEST: &str = "verdict-request-run-estimate.json";
const REQUESTS: &[&str] = &[
    RUN_ESTIMATE_REQUEST,
    "verdict-request.json",
    CARD_NEVER_REQUEST,
    "verdict-extension-request.json",
    MEDIA_REQUEST,
    STACK_MEDIA_REQUEST,
];
const UNSYNCED_VERDICT: &str = "verdict-refuse-totals-unsynced.json";
const DECLINED_VERDICT: &str = "verdict-refuse-declined.json";
const UNKNOWN_REASON_VERDICT: &str = "verdict-refuse-unknown-reason.json";
const UNSYNCED_REFUSAL: &str = "refusal-spend-limit-reached-totals-unsynced.json";
const VERDICTS: &[&str] = &[
    "verdict-allow-with-hold.json",
    "verdict-allow.json",
    "verdict-refuse.json",
    "verdict-refuse-with-held.json",
    CARD_NEVER_REFUSAL,
    UNSYNCED_VERDICT,
    DECLINED_VERDICT,
    UNKNOWN_REASON_VERDICT,
    "verdict-pending.json",
    DEFAULT_MEDIA_ASK,
    WORKSPACE_VIDEO_ASK,
    ONCE_LIMIT_ASK,
    MEDIA_DECLINED,
];
const PENDING_BEFORE_FILING: &str = "verdict-pending-before-filing.json";
const PENDING_FILED: &str = "verdict-pending-filed.json";
const ASK_FILED: &str = "verdict-ask-filed.json";

#[test]
fn strict_placement_and_run_approval_samples() {
    let priced: VerdictRequest = round_trip("verdict-request-strict.json");
    assert_eq!(priced.strict_placement, Some(true));
    assert_eq!(
        validate_verdict_request(&serde_json::to_value(&priced).unwrap()).unwrap(),
        priced
    );
    let unpriced = UnpricedVerdictRequest::new("example-admission-unpriced", Kind::Model)
        .with_credential_id("example-sign-in")
        .with_strict_placement();
    let bytes = sample("verdict-request-strict-unpriced.json");
    assert_eq!(
        serde_json::to_string(&unpriced).unwrap() + "\n",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        decode_verdict_ask(&serde_json::from_slice(&bytes).unwrap()).unwrap(),
        VerdictAsk::Unpriced(unpriced)
    );
    let run: VerdictRequest = round_trip("verdict-request-run-id.json");
    assert_eq!(
        run,
        VerdictRequest::new("example-step-2", Kind::Model, 2_400_000_000)
            .with_credential_id("example-sign-in")
            .with_run_id("example-run")
    );
    run.validate().unwrap();
    let unused: ReleaseRequest = round_trip("release-request-nothing-sent.json");
    assert_eq!(
        unused,
        ReleaseRequest::new("example-hold").with_nothing_sent()
    );
    let release: ReleaseRequest = round_trip("release-request-ended-run-id.json");
    assert_eq!(
        release,
        ReleaseRequest::new("example-hold").with_ended_run_id("example-run")
    );
    release.validate().unwrap();

    for (name, field) in [
        (
            "refusal-malformed-strict-placement.json",
            "strict_placement",
        ),
        ("refusal-malformed-run-id.json", "run_id"),
        ("refusal-malformed-ended-run-id.json", "ended_run_id"),
    ] {
        let refusal: ErrorBody<Value> = round_trip(name);
        assert_eq!(refusal.code, MALFORMED);
        assert_eq!(refusal.detail, Some(json!({"field":field})));
    }
}

#[test]
fn strict_placement_mismatch_is_a_verdict_not_an_unknown_decision() {
    let name = "verdict-placement-mismatch.json";
    assert_eq!(round_trip::<Verdict>(name), Verdict::PlacementMismatch);
    let body = result_envelope(&sample(name));
    assert_eq!(
        decode_verdict_reply(&body).unwrap(),
        Verdict::PlacementMismatch
    );
    assert_eq!(
        decode_verdict_reply_with_approval(&body).unwrap(),
        VerdictReply::new(Verdict::PlacementMismatch)
    );
    assert!(matches!(
        decode_verdict_reply(br#"{"result":{"decision":"future"}}"#),
        Err(ReplyDecodeError::Unreadable(_))
    ));
    assert!(matches!(
        decode_verdict_reply_with_approval(
            br#"{"result":{"decision":"placement_mismatch","approval":{"elicitation_id":"el_1"}}}"#
        ),
        Err(ReplyDecodeError::Unreadable(_))
    ));
}

#[test]
fn strict_placement_requires_true_on_a_new_model_hold() {
    for estimate in [None, Some(10)] {
        let mut base = json!({"request_id":"r", "kind":"model"});
        if let Some(estimate) = estimate {
            base["est_cost_nanos"] = json!(estimate);
        }
        let old = decode_verdict_ask(&base).unwrap();
        let encoded = match old {
            VerdictAsk::Priced(value) => serde_json::to_value(value),
            VerdictAsk::Unpriced(value) => serde_json::to_value(value),
            _ => unreachable!(),
        };
        assert_eq!(encoded.unwrap(), base);
        for value in [
            json!(false),
            Value::Null,
            json!("true"),
            json!(1),
            json!({}),
            json!([]),
        ] {
            let mut bad = base.clone();
            bad["strict_placement"] = value;
            let error = decode_verdict_ask(&bad).unwrap_err();
            assert_eq!(
                (error.code, error.field.as_str()),
                (MALFORMED, "strict_placement")
            );
        }
        base["strict_placement"] = json!(true);
        decode_verdict_ask(&base).unwrap();
        for (field, value) in [("hold_id", "hold"), ("kind", "embedding")] {
            let mut bad = base.clone();
            bad[field] = json!(value);
            let error = decode_verdict_ask(&bad).unwrap_err();
            assert_eq!(
                (error.code, error.field.as_str()),
                (MALFORMED, "strict_placement")
            );
        }
    }
}

#[test]
fn run_approval_requires_model_kind_and_credential_on_both_request_shapes() {
    for estimate in [None, Some(10)] {
        let mut params =
            json!({"request_id":"r", "kind":"model", "run_id":"run", "hold_id":"hold"});
        if let Some(estimate) = estimate {
            params["est_cost_nanos"] = json!(estimate);
        }
        let assert_run_id_error = |params: &Value| {
            let error = decode_verdict_ask(params).unwrap_err();
            assert_eq!((error.code, error.field.as_str()), (MALFORMED, "run_id"));
        };
        assert_run_id_error(&params);
        params["credential_id"] = json!("sign-in");
        params["kind"] = json!("media");
        assert_run_id_error(&params);
        params["kind"] = json!("model");
        for value in [
            Value::Null,
            json!(false),
            json!(""),
            json!("run\u{85}"),
            json!("é".repeat(513)),
        ] {
            params["run_id"] = value;
            assert_run_id_error(&params);
        }
        params["run_id"] = json!("é".repeat(512));
        decode_verdict_ask(&params).unwrap();
    }
    let unpriced = UnpricedVerdictRequest::new("r", Kind::Model)
        .with_credential_id("sign-in")
        .with_run_id("run");
    unpriced.validate().unwrap();
    assert_eq!(serde_json::to_value(unpriced).unwrap()["run_id"], "run");
    for id in [String::new(), "a\x7f".into(), "é".repeat(513)] {
        let error = ReleaseRequest::new("hold")
            .with_ended_run_id(id)
            .validate()
            .unwrap_err();
        assert_eq!(
            (error.code, error.field.as_str()),
            (MALFORMED, "ended_run_id")
        );
    }
    ReleaseRequest::new("hold")
        .with_ended_run_id("é".repeat(512))
        .validate()
        .unwrap();
    assert!(serde_json::from_value::<ReleaseRequest>(
        json!({"hold_id":"hold","ended_run_id":null})
    )
    .is_err());
    assert_eq!(
        serde_json::to_value(ReleaseRequest::new("hold")).unwrap(),
        json!({"hold_id":"hold"})
    );
}

fn priced_placement() -> VerdictRequest {
    VerdictRequest::new("r", Kind::Model, 10)
        .with_max_cost_nanos(20)
        .with_credential_id("credential")
        .with_agent_id("agent")
        .with_project_id("project")
        .with_est_covers(EstCovers::Run)
}

#[test]
fn placement_run_samples_round_trip() {
    let run = PlacementRun::new("example-runner", "example-run");
    let priced = VerdictRequest::new("example-admission", Kind::Model, 2_400_000_000)
        .with_credential_id("example-sign-in")
        .with_strict_placement()
        .with_run(run.clone());
    assert_eq!(
        round_trip::<VerdictRequest>("verdict-request-placement-run.json"),
        priced
    );
    let unpriced = UnpricedVerdictRequest::new("example-admission-unpriced", Kind::Model)
        .with_credential_id("example-sign-in")
        .with_strict_placement()
        .with_run(run);
    for (name, ask, encoded) in [
        (
            "verdict-request-placement-run.json",
            VerdictAsk::Priced(priced.clone()),
            serde_json::to_string(&priced).unwrap(),
        ),
        (
            "verdict-request-placement-run-unpriced.json",
            VerdictAsk::Unpriced(unpriced.clone()),
            serde_json::to_string(&unpriced).unwrap(),
        ),
    ] {
        let bytes = sample(name);
        assert_eq!(encoded + "\n", String::from_utf8_lossy(&bytes));
        assert_eq!(
            decode_verdict_ask(&serde_json::from_slice(&bytes).unwrap()).unwrap(),
            ask
        );
    }
    let refusal: ErrorBody<Value> = round_trip("refusal-malformed-placement-run.json");
    assert_eq!(refusal.code, MALFORMED);
    assert_eq!(refusal.detail.unwrap()["field"], "run");
}

fn placement_run_params(priced: bool) -> Value {
    let mut params = json!({"request_id":"r", "kind":"model", "credential_id":"key", "run":{"runner":"runner-a", "run_id":"run-a"}});
    if priced {
        params["est_cost_nanos"] = json!(100);
    }
    params
}

fn assert_placement_run_refused(params: &Value) {
    let error = decode_verdict_ask(params).unwrap_err();
    assert_eq!(
        (error.code, error.field.as_str()),
        (MALFORMED, "run"),
        "{params}"
    );
}

#[test]
fn placement_run_forbidden_combinations_are_refused_by_name() {
    for priced in [false, true] {
        let good = placement_run_params(priced);
        decode_verdict_ask(&good).unwrap();
        for (field, value) in [
            ("kind", json!("media")),
            ("kind", json!("search")),
            ("kind", json!("connector")),
            ("kind", json!("embedding")),
            ("hold_id", json!("hold")),
            ("run_id", json!("run-a")),
            ("est_covers", json!("run")),
        ] {
            let mut params = good.clone();
            params[field] = value;
            assert_placement_run_refused(&params);
        }
        let mut no_credential = good;
        no_credential
            .as_object_mut()
            .unwrap()
            .remove("credential_id");
        assert_placement_run_refused(&no_credential);
    }
}

#[test]
fn placement_run_has_two_required_bounded_members_and_is_closed() {
    for priced in [false, true] {
        let mut params = placement_run_params(priced);
        for run in [
            Value::Null,
            json!("run-a"),
            json!({"runner":"runner-a"}),
            json!({"run_id":"run-a"}),
            json!({"runner":"runner-a","run_id":"run-a","extra":true}),
        ] {
            params["run"] = run;
            assert_placement_run_refused(&params);
        }
        params["run"] = json!({"runner":"r".repeat(255), "run_id":"é".repeat(512)});
        decode_verdict_ask(&params).unwrap();
        for runner in [
            "".into(),
            "a/b".into(),
            "a\\b".into(),
            ".".into(),
            "..".into(),
            "a\n".into(),
            "é".repeat(128),
        ] {
            params["run"]["runner"] = json!(runner);
            assert_placement_run_refused(&params);
        }
        params["run"]["runner"] = json!("runner-a");
        for run_id in [
            json!(""),
            json!("é".repeat(513)),
            json!("run\u{85}"),
            json!(32),
        ] {
            params["run"]["run_id"] = run_id;
            assert_placement_run_refused(&params);
        }
    }
}

#[test]
fn placement_run_ordinary_repeat_keeps_first_terms_but_strict_requires_same_run() {
    for priced in [false, true] {
        let first = placement_run_params(priced);
        let first_ask = decode_verdict_ask(&first).unwrap();
        let mut same = first.clone();
        same["strict_placement"] = json!(true);
        assert!(decode_verdict_ask(&same)
            .unwrap()
            .strict_placement_is_covered_by(Some(&first_ask)));
        for (field, value) in [("runner", "runner-b"), ("run_id", "run-b"), ("", "")] {
            let mut changed = first.clone();
            if field.is_empty() {
                changed.as_object_mut().unwrap().remove("run");
            } else {
                changed["run"][field] = json!(value);
            }
            if let (VerdictAsk::Priced(first), VerdictAsk::Priced(repeat)) =
                (&first_ask, decode_verdict_ask(&changed).unwrap())
            {
                assert_eq!(repeat.first_repeat_difference(first), None);
            }
            changed["strict_placement"] = json!(true);
            let repeat = decode_verdict_ask(&changed).unwrap();
            assert!(!repeat.strict_placement_is_covered_by(Some(&first_ask)));
            assert!(!first_ask.strict_placement_is_covered_by(Some(&repeat)));
        }
    }
}

fn covers(earlier: VerdictRequest, repeat: VerdictRequest) -> bool {
    VerdictAsk::Priced(repeat.with_strict_placement())
        .strict_placement_is_covered_by(Some(&VerdictAsk::Priced(earlier)))
}

#[test]
fn strict_placement_compares_credential_id_in_both_directions() {
    let original = priced_placement();
    for changed in [Some("different".into()), None] {
        let mut other = original.clone();
        other.credential_id = changed;
        assert!(!covers(original.clone(), other.clone()));
        assert!(!covers(other, original.clone()));
    }
    assert!(covers(original.clone(), original));
}

#[test]
fn strict_placement_compares_the_other_attribution_fields_and_kind() {
    let original = priced_placement();
    for changed in [Some("different".into()), None] {
        let mut other = original.clone();
        other.agent_id = changed.clone();
        assert!(!covers(original.clone(), other.clone()));
        assert!(!covers(other, original.clone()));
        let mut other = original.clone();
        other.project_id = changed;
        assert!(!covers(original.clone(), other.clone()));
        assert!(!covers(other, original.clone()));
    }
    let mut other = original.clone();
    other.est_covers = None;
    assert!(!covers(original.clone(), other.clone()));
    assert!(!covers(other, original.clone()));
    let mut other = original.clone();
    other.kind = Kind::Embedding;
    assert!(!covers(original.clone(), other.clone()));
    assert!(!covers(other, original.clone()));
    let mut other = original.clone();
    other.decision_id = Some("other-decision".into());
    other.card = Some(CardPolicy::Never);
    assert!(covers(original.clone(), other));
    assert!(!VerdictAsk::Priced(original).strict_placement_is_covered_by(None));
}

#[test]
fn strict_placement_refuses_higher_estimate_or_maximum_and_defaults_max_to_estimate() {
    let original = priced_placement();
    let lower_max = original.clone().with_max_cost_nanos(19);
    assert!(covers(original.clone(), lower_max.clone()));
    assert!(!covers(lower_max, original.clone()));
    let mut lower_est = original.clone();
    lower_est.est_cost_nanos = 9;
    assert!(covers(original.clone(), lower_est.clone()));
    assert!(!covers(lower_est, original.clone()));
    assert!(covers(original.clone(), original.clone()));

    let mut implicit_max = original.clone();
    implicit_max.max_cost_nanos = None;
    let explicit_equivalent = original.clone().with_max_cost_nanos(10);
    assert!(covers(implicit_max.clone(), explicit_equivalent.clone()));
    assert!(covers(explicit_equivalent, implicit_max.clone()));
    assert!(covers(original.clone(), implicit_max.clone()));
    assert!(!covers(implicit_max, original));
}

#[test]
fn strict_placement_distinguishes_unpriced_and_priced_even_at_zero() {
    let unpriced =
        VerdictAsk::Unpriced(UnpricedVerdictRequest::new("r", Kind::Model).with_strict_placement());
    let priced =
        VerdictAsk::Priced(VerdictRequest::new("r", Kind::Model, 0).with_strict_placement());
    assert!(unpriced.strict_placement_is_covered_by(Some(&unpriced)));
    assert!(!unpriced.strict_placement_is_covered_by(Some(&priced)));
    assert!(!priced.strict_placement_is_covered_by(Some(&unpriced)));
    let other = VerdictAsk::Unpriced(
        UnpricedVerdictRequest::new("r", Kind::Model).with_credential_id("credential"),
    );
    assert!(!other.strict_placement_is_covered_by(Some(&unpriced)));
    assert!(!unpriced.strict_placement_is_covered_by(Some(&other)));
}

#[test]
fn spend_limit_held_nanos_is_optional_and_cannot_exceed_spent() {
    let limit = SpendLimit::new(Scope::Overall, Period::Month, 100, 80, 1);
    let absent = serde_json::to_value(&limit).unwrap();
    assert!(absent.get("held_nanos").is_none());
    for held in [0, 40, 80] {
        let valid = limit.clone().with_held_nanos(held);
        let wire = serde_json::to_value(&valid).unwrap();
        assert_eq!(wire["held_nanos"], json!(held));
        assert_eq!(serde_json::from_value::<SpendLimit>(wire).unwrap(), valid);
    }
    let mut too_large = absent;
    too_large["held_nanos"] = json!(81);
    assert!(serde_json::from_value::<SpendLimit>(too_large)
        .unwrap_err()
        .to_string()
        .contains("held_nanos exceeds spent_nanos"));
    assert!(serde_json::to_value(limit.with_held_nanos(81)).is_err());
}
const DECLINED_FILED: &str = "verdict-declined-filed.json";
const APPROVAL_VERDICTS: &[&str] = &[
    PENDING_BEFORE_FILING,
    PENDING_FILED,
    ASK_FILED,
    DECLINED_FILED,
    PENDING_CARD_EXPIRES,
    ASK_CARD_EXPIRES,
];
const PENDING_CARD_EXPIRES: &str = "verdict-pending-card-expires.json";
const ASK_CARD_EXPIRES: &str = "verdict-ask-card-expires.json";
const CARD_EXPIRES_ON_DECLINED: &str = "verdict-invalid-card-expires-on-declined.json";
const APPROVAL_ON_ALLOW: &str = "verdict-invalid-approval-on-allow.json";
const INVALID_ELICITATION_ID: &str = "verdict-invalid-elicitation-id.json";
const INVALID_APPROVAL_VERDICTS: &[&str] = &[
    APPROVAL_ON_ALLOW,
    INVALID_ELICITATION_ID,
    CARD_EXPIRES_ON_DECLINED,
];
const RELEASES: &[&str] = &[
    "release-request.json",
    "release-released.json",
    "release-unknown.json",
];
const WITHDRAWS: &[&str] = &[
    "withdraw-request.json",
    "withdraw-withdrawn.json",
    "withdraw-unknown.json",
];
const APPROVAL_PENDING_REFUSAL: &str = "refusal-spend-approval-pending.json";
const REFUSALS: &[&str] = &[
    "refusal-spend-limit-reached.json",
    "refusal-malformed.json",
    "refusal-not-permitted.json",
    UNSYNCED_REFUSAL,
    MALFORMED_MEDIA_ON_MODEL,
    MALFORMED_MEDIA_AGENT,
    MALFORMED_MEDIA_HOLD,
    UNAVAILABLE_REFUSAL,
    APPROVAL_PENDING_REFUSAL,
    MALFORMED_EST_COVERS,
    "refusal-spend-limit-reached-keys-exhausted.json",
];
const MALFORMED_EST_COVERS: &str = "refusal-malformed-est-covers.json";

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
    let withdraw: WithdrawRequest = round_trip(WITHDRAWS[0]);
    assert_eq!(withdraw.request_id, "example-search-request");
    assert_eq!(withdraw.validate(), Ok(()));
    assert!(round_trip::<WithdrawReply>(WITHDRAWS[1]).withdrawn);
    assert!(!round_trip::<WithdrawReply>(WITHDRAWS[2]).withdrawn);
    let pending: ErrorBody<SpendApprovalPending> = round_trip(APPROVAL_PENDING_REFUSAL);
    assert_eq!(pending.code, SPEND_APPROVAL_PENDING);
    let detail = pending.detail.unwrap();
    assert_eq!(detail.limit.scope, Scope::Alfonso);
    assert_eq!(
        (detail.card_id.as_str(), detail.resume_id.as_str()),
        ("example-card", "example-resume")
    );
    assert_eq!(
        detail,
        SpendApprovalPending::new(detail.limit.clone(), "example-card", "example-resume")
    );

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
    assert_eq!(
        round_trip::<ErrorBody<Value>>(UNAVAILABLE_REFUSAL).code,
        UNAVAILABLE
    );
}

#[test]
fn budget_card_never_samples_show_an_embedding_request_and_a_project_refusal() {
    let request = VerdictRequest::new("example-embedding-search", Kind::Embedding, 1_500_000)
        .with_project_id("example-project")
        .with_credential_id("example-sign-in");
    assert_eq!(request.card, None);
    assert_eq!(
        round_trip::<VerdictRequest>(CARD_NEVER_REQUEST),
        request.with_card(CardPolicy::Never)
    );

    assert_eq!(
        round_trip::<VerdictReply>(CARD_NEVER_REFUSAL),
        VerdictReply::new(Verdict::Refuse {
            limit: SpendLimit::new(
                Scope::Project,
                Period::Day,
                200_000_000,
                199_000_000,
                1_900_000_300_000,
            )
            .with_id("example-project"),
        })
    );
}

#[test]
fn a_refusal_without_a_card_can_say_that_it_would_ask() {
    let plain: VerdictReply = round_trip(CARD_NEVER_REFUSAL);
    assert!(!plain.would_ask);
    assert_eq!(
        round_trip::<VerdictReply>(WOULD_ASK_REFUSAL),
        plain.with_would_ask()
    );
    // Only `true` counts, and nothing else costs the refusal.
    for other in [json!(false), json!(null), json!("true"), json!(1)] {
        let mut raw: Value = serde_json::from_slice(&sample(CARD_NEVER_REFUSAL)).unwrap();
        raw["would_ask"] = other;
        assert_eq!(
            decode_verdict_reply_with_approval(json!({ "result": raw }).to_string().as_bytes())
                .unwrap(),
            round_trip(CARD_NEVER_REFUSAL)
        );
    }
}

#[test]
fn a_missing_estimate_is_unknown_and_never_zero() {
    let raw: Value = serde_json::from_slice(&sample(UNPRICED_REQUEST)).unwrap();
    let expected = UnpricedVerdictRequest::new("example-unpriced-search", Kind::Embedding)
        .with_project_id("example-project")
        .with_credential_id("example-sign-in")
        .with_card(CardPolicy::Never);
    let mut encoded = serde_json::to_vec(&expected).unwrap();
    encoded.push(b'\n');
    assert_eq!(encoded, sample(UNPRICED_REQUEST));
    assert_eq!(decode_verdict_ask(&raw), Ok(VerdictAsk::Unpriced(expected)));
    // An owner that reads only the older form refuses it instead of reading 0.
    let refused = validate_verdict_request(&raw).unwrap_err();
    assert_eq!(refused.field, "est_cost_nanos");

    // Zero is a price, and a present but unreadable estimate is not an absent one.
    let mut priced = raw.clone();
    priced["est_cost_nanos"] = json!(0);
    let VerdictAsk::Priced(request) = decode_verdict_ask(&priced).unwrap() else {
        panic!("zero is an estimate");
    };
    assert_eq!(request.est_cost_nanos, 0);
    for bad in [Value::Null, json!(0.5), json!("1")] {
        priced["est_cost_nanos"] = bad;
        assert_eq!(
            decode_verdict_ask(&priced).unwrap_err().field,
            "est_cost_nanos"
        );
    }
    // Members that only make sense beside an estimate are refused by name.
    for (field, value) in [
        ("max_cost_nanos", json!(5)),
        ("media", json!({})),
        ("price", json!(1)),
    ] {
        let mut body = raw.clone();
        body[field] = value;
        assert_eq!(decode_verdict_ask(&body).unwrap_err().field, field);
    }
}

#[test]
fn a_step_without_a_price_can_extend_a_hold() {
    let raw: Value = serde_json::from_slice(&sample(UNPRICED_EXTENSION)).unwrap();
    let expected = UnpricedVerdictRequest::new("example-run-7:step-4", Kind::Model)
        .with_agent_id("example-agent")
        .with_hold_id("example-hold");
    let mut encoded = serde_json::to_vec(&expected).unwrap();
    encoded.push(b'\n');
    assert_eq!(encoded, sample(UNPRICED_EXTENSION));
    assert_eq!(decode_verdict_ask(&raw), Ok(VerdictAsk::Unpriced(expected)));
    // The same step with an estimate is the ordinary extension.
    let mut priced = raw.clone();
    priced["est_cost_nanos"] = json!(3);
    let VerdictAsk::Priced(request) = decode_verdict_ask(&priced).unwrap() else {
        panic!("an estimate makes it an ordinary extension");
    };
    assert_eq!(request.hold_id.as_deref(), Some("example-hold"));

    let mut unreadable = raw;
    unreadable["hold_id"] = json!(7);
    assert_eq!(
        decode_verdict_ask(&unreadable).unwrap_err().field,
        "hold_id"
    );
}

#[test]
fn an_estimate_for_a_whole_run_stands_only_where_a_hold_is_placed() {
    let expected = VerdictRequest::new("example-run-9", Kind::Model, 2_400_000_000)
        .with_max_cost_nanos(6_000_000_000)
        .with_agent_id("example-agent")
        .with_project_id("example-project")
        .with_credential_id("example-sign-in")
        .with_decision_id("example-decision")
        .with_est_covers(EstCovers::Run);
    let raw: Value = serde_json::from_slice(&sample(RUN_ESTIMATE_REQUEST)).unwrap();
    assert_eq!(
        decode_verdict_ask(&raw),
        Ok(VerdictAsk::Priced(expected.clone()))
    );

    let refused: ErrorBody<Value> = round_trip(MALFORMED_EST_COVERS);
    for (field, value) in [
        ("hold_id", Some(json!("example-hold"))),
        ("est_cost_nanos", None),
        ("est_covers", Some(json!("step"))),
        ("est_covers", Some(Value::Null)),
        ("est_covers", Some(json!(1))),
    ] {
        let mut body = raw.clone();
        match value {
            Some(value) => body[field] = value,
            None => drop(body.as_object_mut().unwrap().remove(field)),
        }
        assert_malformed(&body, "est_covers");
        let error = decode_verdict_ask(&body).unwrap_err();
        assert_eq!(refused.code, error.code);
        assert_eq!(refused.detail, Some(json!({"field": error.field})));
    }
    let mut media = media_request();
    media["est_covers"] = json!("run");
    assert_malformed(&media, "est_covers");

    // The owner's validation refuses an unknown value; plain decoding keeps it.
    let mut later = raw;
    later["est_covers"] = json!("phase");
    let decoded: VerdictRequest = serde_json::from_value(later.clone()).unwrap();
    assert_eq!(decoded.est_covers, Some(EstCovers::Unknown("phase".into())));
    assert_eq!(serde_json::to_value(decoded).unwrap(), later);
}

#[test]
fn the_end_of_a_card_stands_only_while_the_card_waits() {
    for (name, before) in [
        (PENDING_CARD_EXPIRES, PENDING_FILED),
        (ASK_CARD_EXPIRES, ASK_FILED),
    ] {
        let body = result_envelope(&sample(name));
        let expected =
            round_trip::<VerdictReply>(before).with_card_expires_at_ms(1_900_003_600_000);
        assert_eq!(round_trip::<VerdictReply>(name), expected, "{name}");
        assert_eq!(
            decode_verdict_reply_with_approval(&body).unwrap(),
            expected,
            "{name}"
        );
        // The older reader passes over the member.
        assert_eq!(decode_verdict_reply(&body).unwrap(), expected.verdict);
    }

    let unreadable = |result: Value| {
        let body = serde_json::to_vec(&json!({ "result": result })).unwrap();
        assert!(
            matches!(
                decode_verdict_reply_with_approval(&body),
                Err(ReplyDecodeError::Unreadable(_))
            ),
            "{result}"
        );
    };
    unreadable(serde_json::from_slice(&sample(CARD_EXPIRES_ON_DECLINED)).unwrap());
    for (name, value) in [
        ("verdict-allow.json", json!(1_900_003_600_000_u64)),
        ("verdict-refuse.json", json!(1_900_003_600_000_u64)),
        (PENDING_FILED, Value::Null),
        (PENDING_FILED, json!("1900003600000")),
        (PENDING_FILED, json!(-1)),
    ] {
        let mut result: Value = serde_json::from_slice(&sample(name)).unwrap();
        result["card_expires_at_ms"] = value;
        unreadable(result);
    }
}

fn media_request() -> Value {
    serde_json::from_slice(&sample(MEDIA_REQUEST)).unwrap()
}

#[test]
fn budget_media_request_builders_match_samples() {
    let request = VerdictRequest::new("example-video", Kind::Media, 300_000_000)
        .with_max_cost_nanos(350_000_000)
        .with_agent_id("example-agent")
        .with_project_id("example-project")
        .with_media(MediaSpend::new(
            MediaKind::Video,
            MediaUse::Alfonso,
            "example-media",
            "example-video-model",
            "one 8-second video",
        ));
    assert_eq!(round_trip::<VerdictRequest>(MEDIA_REQUEST), request);

    let stack = round_trip::<VerdictRequest>(STACK_MEDIA_REQUEST);
    assert_eq!(stack.media.unwrap().media_use, MediaUse::Stack);
    assert_eq!(stack.agent_id, None);
    assert_eq!(stack.max_cost_nanos, None);
}

#[test]
fn budget_media_output_facts_only_choose_words() {
    let request = round_trip::<VerdictRequest>(MEDIA_REQUEST_WITH_FACTS);
    let facts = request.media.unwrap().output_facts.unwrap();
    assert_eq!((facts.count, facts.duration_ms), (Some(1), Some(8_000)));
    assert_eq!((facts.width, facts.height), (Some(1_920), Some(1_080)));
    assert_eq!(facts.characters, None);
    assert_eq!(facts.format.as_deref(), Some("video/mp4"));

    // Nothing in there may turn a paid request away.
    let mut raw = media_request();
    for facts in [
        json!({"count": -1, "duration_ms": 1.5, "width": "wide", "height": null, "format": "mp4"}),
        json!({"count": 9_007_199_254_740_992_u64, "format": "video/\nmp4", "future": {"a": 1}}),
        json!("a video"),
    ] {
        raw["media"]["output_facts"] = facts;
        let media = validate_verdict_request(&raw).unwrap().media.unwrap();
        assert_eq!(media.output_facts.as_deref(), Some(&OutputFacts::default()));
    }
    raw["media"]["output_facts"] = json!({"count": "two", "duration_ms": 8_000});
    let facts = validate_verdict_request(&raw).unwrap().media.unwrap();
    assert_eq!(facts.output_facts.unwrap().duration_ms, Some(8_000));
}

#[test]
fn budget_media_ask_and_declined_keep_distinct_rules_and_card_ids() {
    let default = MediaRule::new_ask(MediaScope::Overall, Covers::Media).with_default();
    assert_eq!(
        round_trip::<Verdict>(DEFAULT_MEDIA_ASK),
        Verdict::Ask {
            rule: default,
            card_id: "example-default-media-card".into(),
        }
    );

    let workspace_video = MediaRule::new_ask(MediaScope::Workspace, Covers::Kind(MediaKind::Video))
        .with_id("example-workspace");
    let card_id = String::from("example-workspace-video-card");
    assert_eq!(
        round_trip::<Verdict>(WORKSPACE_VIDEO_ASK),
        Verdict::Ask {
            rule: workspace_video.clone(),
            card_id: card_id.clone(),
        }
    );
    assert_eq!(
        round_trip::<Verdict>(MEDIA_DECLINED),
        Verdict::Declined {
            rule: workspace_video,
            card_id,
        }
    );

    let one_off = MediaRule::new_limit(
        MediaScope::Project,
        Covers::Kind(MediaKind::Video),
        MediaPeriod::Once,
        500_000_000,
        200_000_000,
    )
    .with_id("example-project");
    assert_eq!(
        round_trip::<Verdict>(ONCE_LIMIT_ASK),
        Verdict::Ask {
            rule: one_off,
            card_id: "example-once-limit-card".into(),
        }
    );
}

#[test]
fn budget_media_malformed_samples_name_the_rejected_members() {
    for (name, field, value) in [
        (MALFORMED_MEDIA_ON_MODEL, "kind", Some(json!("model"))),
        (MALFORMED_MEDIA_AGENT, "agent_id", None),
        (MALFORMED_MEDIA_HOLD, "hold_id", Some(json!("example-hold"))),
    ] {
        let mut request = media_request();
        let members = request.as_object_mut().unwrap();
        if let Some(value) = value {
            members.insert(field.into(), value);
        } else {
            members.remove(field);
        }
        let expected: ErrorBody<Value> = round_trip(name);
        let error = validate_verdict_request(&request).unwrap_err();
        assert_eq!(expected.code, error.code, "{name}");
        assert_eq!(
            expected.detail,
            Some(json!({"field": error.field})),
            "{name}"
        );
    }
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
        (DECLINED_VERDICT, RefuseReason::Declined),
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

/// The limit names the key that was asked about, so only the reason keeps a
/// spender from looking for another key.
#[test]
fn a_persons_no_is_not_the_keys_own_limit() {
    let mut body: Value = serde_json::from_slice(&sample(DECLINED_VERDICT)).unwrap();
    let key = body["limit"]["id"].as_str().unwrap().to_owned();
    let declined: Verdict = serde_json::from_value(body.clone()).unwrap();
    assert!(!declined.is_own_key_limit(&key));
    body["limit"].as_object_mut().unwrap().remove("reason");
    let at_the_limit: Verdict = serde_json::from_value(body).unwrap();
    assert!(at_the_limit.is_own_key_limit(&key));
}

fn result_envelope(body: &[u8]) -> Vec<u8> {
    [br#"{"result":"#.as_slice(), body, b"}"].concat()
}

#[test]
fn budget_owner_reply_samples_decode_in_result_envelopes() {
    for name in VERDICTS {
        let body = result_envelope(&sample(name));
        let verdict = round_trip::<Verdict>(name);
        assert_eq!(decode_verdict_reply(&body).unwrap(), verdict, "{name}");
        let reply = VerdictReply::new(verdict);
        assert_eq!(
            decode_verdict_reply_with_approval(&body).unwrap(),
            reply,
            "{name}"
        );
        assert_eq!(round_trip::<VerdictReply>(name), reply, "{name}");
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
fn budget_verdict_approval_samples_keep_both_card_ids() {
    let pending = Verdict::Pending {
        limit: SpendLimit::new(
            Scope::Project,
            Period::Day,
            200_000_000,
            199_000_000,
            1_900_000_300_000,
        )
        .with_id("example-project"),
        card_id: "budget-71".into(),
    };
    let rule = MediaRule::new_ask(MediaScope::Workspace, Covers::Kind(MediaKind::Video))
        .with_id("example-workspace");
    let ask = Verdict::Ask {
        rule: rule.clone(),
        card_id: "budget-72".into(),
    };
    let declined = Verdict::Declined {
        rule,
        card_id: "budget-72".into(),
    };

    for (name, expected) in [
        (PENDING_BEFORE_FILING, VerdictReply::new(pending.clone())),
        (
            PENDING_FILED,
            VerdictReply::new(pending).with_approval(ApprovalCard::new("el_2842")),
        ),
        (
            ASK_FILED,
            VerdictReply::new(ask).with_approval(ApprovalCard::new("el_2843")),
        ),
        (
            DECLINED_FILED,
            VerdictReply::new(declined).with_approval(ApprovalCard::new("el_2843")),
        ),
    ] {
        let body = result_envelope(&sample(name));
        assert_eq!(
            decode_verdict_reply(&body).unwrap(),
            expected.verdict,
            "{name}"
        );
        assert_eq!(
            decode_verdict_reply_with_approval(&body).unwrap(),
            expected,
            "{name}"
        );
        assert_eq!(round_trip::<VerdictReply>(name), expected, "{name}");
    }
}

#[test]
fn budget_verdict_approval_rejects_invalid_samples() {
    for (name, legacy_sample, id) in [
        (APPROVAL_ON_ALLOW, "verdict-allow.json", "el_2842"),
        (INVALID_ELICITATION_ID, PENDING_BEFORE_FILING, "el 2842"),
    ] {
        let body = result_envelope(&sample(name));
        let verdict = round_trip::<Verdict>(legacy_sample);
        assert_eq!(decode_verdict_reply(&body).unwrap(), verdict, "{name}");
        assert!(
            matches!(
                decode_verdict_reply_with_approval(&body),
                Err(ReplyDecodeError::Unreadable(_))
            ),
            "{name}"
        );
        assert_eq!(
            round_trip::<VerdictReply>(name),
            VerdictReply::new(verdict).with_approval(ApprovalCard::new(id)),
            "{name}"
        );
    }
}

#[test]
fn budget_verdict_approval_rejects_refuse_and_bad_approval_shapes() {
    for (name, approval) in [
        ("verdict-refuse.json", json!({"elicitation_id": "el_2842"})),
        (PENDING_BEFORE_FILING, Value::Null),
        (PENDING_BEFORE_FILING, json!(["el_2842"])),
        (PENDING_BEFORE_FILING, json!({})),
    ] {
        let mut result: Value = serde_json::from_slice(&sample(name)).unwrap();
        result["approval"] = approval;
        let body = serde_json::to_vec(&json!({"result": result})).unwrap();
        assert!(
            matches!(
                decode_verdict_reply_with_approval(&body),
                Err(ReplyDecodeError::Unreadable(_))
            ),
            "{name}: {result}"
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
        decode_verdict_reply_with_approval(&sample(PENDING_FILED)),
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
        assert_refused(
            decode_verdict_reply_with_approval(&body).unwrap_err(),
            &expected,
        );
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
    let expected: BTreeSet<_> = [
        REQUESTS,
        VERDICTS,
        APPROVAL_VERDICTS,
        INVALID_APPROVAL_VERDICTS,
        RELEASES,
        WITHDRAWS,
        REFUSALS,
    ]
    .into_iter()
    .flatten()
    .copied()
    .chain([
        "README.md",
        MEDIA_REQUEST_WITH_FACTS,
        WOULD_ASK_REFUSAL,
        UNPRICED_REQUEST,
        UNPRICED_EXTENSION,
        "verdict-request-strict.json",
        "verdict-request-strict-unpriced.json",
        "verdict-request-run-id.json",
        "verdict-request-placement-run.json",
        "verdict-request-placement-run-unpriced.json",
        "verdict-placement-mismatch.json",
        "verdict-allow-limits-none.json",
        "verdict-allow-limits-none-with-hold.json",
        "verdict-allow-limits-set.json",
        "verdict-wait.json",
        "verdict-wait-without-retry.json",
        "release-request-ended-run-id.json",
        "release-request-nothing-sent.json",
        "refusal-malformed-strict-placement.json",
        "refusal-malformed-run-id.json",
        "refusal-malformed-placement-run.json",
        "refusal-malformed-ended-run-id.json",
    ])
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

#[test]
fn budget_exhaustion_and_own_key_limit() {
    let name = "refusal-spend-limit-reached-keys-exhausted.json";
    let refusal: ErrorBody<SpendLimitReached> = round_trip(name);
    let detail = refusal.detail.unwrap();
    assert!(detail.keys_exhausted);
    let key = "example-key-a";
    assert_eq!(
        detail,
        SpendLimitReached::new(detail.limit.clone()).with_keys_exhausted()
    );
    assert_eq!(
        cortexkit_role_budget::SPEND_KEYS_EXHAUSTED_CONSUMER,
        "spend-keys-exhausted/v1"
    );
    for bad in [
        json!(false),
        json!(null),
        json!(1),
        json!("true"),
        json!({}),
        json!([]),
    ] {
        let body: Value = serde_json::from_slice(&sample(name)).unwrap();
        let mut wire = body["detail"].clone();
        wire["keys_exhausted"] = bad;
        let decoded: SpendLimitReached = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded.limit, detail.limit);
        assert!(!decoded.keys_exhausted);
        assert!(serde_json::to_value(decoded)
            .unwrap()
            .get("keys_exhausted")
            .is_none());
    }
    let limit = detail.limit;
    let refusal = |limit| Verdict::Refuse { limit };
    assert!(refusal(limit.clone()).is_own_key_limit(key));
    assert!(refusal(limit.clone().with_reason(RefuseReason::LimitReached)).is_own_key_limit(key));
    assert!(!refusal(limit.clone()).is_own_key_limit("example-key-b"));
    assert!(
        !refusal(limit.clone().with_reason(RefuseReason::TotalsUnsynced)).is_own_key_limit(key)
    );
    assert!(!refusal(
        limit
            .clone()
            .with_reason(RefuseReason::Other("future".into()))
    )
    .is_own_key_limit(key));
    assert!(!Verdict::Pending {
        limit: limit.clone(),
        card_id: "card-1".into()
    }
    .is_own_key_limit(key));
    assert!(!Verdict::wait(1000).is_own_key_limit(key));
    let mut wider = limit;
    wider.scope = Scope::Project;
    assert!(!refusal(wider).is_own_key_limit(key));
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
fn budget_verdict_rejects_card_never_on_media() {
    let legacy_media = json!({"request_id": "voice", "kind": "media", "est_cost_nanos": 0});
    for mut body in [legacy_media, media_request()] {
        body["card"] = json!("never");
        assert_malformed(&body, "card");
    }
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
fn budget_max_cost_is_an_optional_exact_amount_at_least_the_estimate() {
    let mut raw = request(json!("r"), json!(1));
    let legacy_media = json!({"request_id": "voice", "kind": "media", "est_cost_nanos": 0});
    assert_eq!(validate_verdict_request(&legacy_media).unwrap().media, None);
    for max in [1, 9_007_199_254_740_991_u64] {
        raw["max_cost_nanos"] = json!(max);
        assert_eq!(
            validate_verdict_request(&raw).unwrap().max_cost_nanos,
            Some(max)
        );
    }
    for max in [
        json!(0),
        json!(-1),
        json!(1.0),
        json!("1"),
        Value::Null,
        json!(MAX_NANOS + 1),
    ] {
        raw["max_cost_nanos"] = max;
        assert_malformed(&raw, "max_cost_nanos");
    }
    let too_large = VerdictRequest::new("r", Kind::Model, 1).with_max_cost_nanos(MAX_NANOS + 1);
    assert!(serde_json::to_value(too_large).is_err());
}

#[test]
fn budget_media_text_bounds_count_unicode_scalars_and_output_is_one_line() {
    for (field, max) in [("provider", 256), ("model", 256), ("output", 200)] {
        let mut raw = media_request();
        for value in ["🎬".to_owned(), "🎬".repeat(max)] {
            raw["media"][field] = json!(value);
            validate_verdict_request(&raw).unwrap();
        }
        for value in [String::new(), "🎬".repeat(max + 1)] {
            raw["media"][field] = json!(value);
            assert_malformed(&raw, &format!("media.{field}"));
        }
    }
    for line_break in ['\n', '\r', '\x0b', '\x0c', '\u{85}', '\u{2028}', '\u{2029}'] {
        let mut raw = media_request();
        raw["media"]["output"] = json!(format!("first{line_break}second"));
        assert_malformed(&raw, "media.output");
    }
}

#[test]
fn budget_media_values_are_open_to_readers_but_not_to_owner_validation() {
    let mut raw = media_request();
    raw["media"]["kind"] = json!("future_kind");
    assert_malformed(&raw, "media.kind");
    raw["media"]["kind"] = json!("video");
    raw["media"]["use"] = json!("future_use");
    assert_malformed(&raw, "media.use");

    raw["media"]["kind"] = json!("future_kind");
    let decoded: VerdictRequest = serde_json::from_value(raw.clone()).unwrap();
    let media = decoded.media.as_ref().unwrap();
    assert_eq!(media.kind, MediaKind::Unknown("future_kind".into()));
    assert_eq!(media.media_use, MediaUse::Unknown("future_use".into()));
    assert_eq!(serde_json::to_value(decoded).unwrap(), raw);
}

#[test]
fn budget_media_shape_errors_name_the_bad_member() {
    let mut raw = media_request();
    raw["media"] = Value::Null;
    assert_malformed(&raw, "media");
    assert!(serde_json::from_value::<VerdictRequest>(raw).is_err());
    for field in ["kind", "use", "provider", "model", "output"] {
        let mut raw = media_request();
        raw["media"].as_object_mut().unwrap().remove(field);
        assert_malformed(&raw, &format!("media.{field}"));
        raw["media"][field] = json!(7);
        assert_malformed(&raw, &format!("media.{field}"));
    }
    let mut raw = media_request();
    raw["media"]["future"] = json!(true);
    assert_malformed(&raw, "media.future");
}

#[test]
fn budget_media_repeat_difference_checks_the_bound_facts_in_order() {
    let original = validate_verdict_request(&media_request()).unwrap();
    let mut repeat = original.clone().with_decision_id("different-attribution");
    assert_eq!(repeat.first_repeat_difference(&original), None);

    repeat.max_cost_nanos = None;
    assert_eq!(
        repeat.first_repeat_difference(&original),
        Some("max_cost_nanos")
    );
    repeat.est_cost_nanos -= 1;
    assert_eq!(
        repeat.first_repeat_difference(&original),
        Some("est_cost_nanos")
    );
    repeat.media.as_mut().unwrap().output = "one 4-second video".into();
    assert_eq!(repeat.first_repeat_difference(&original), Some("media"));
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
        ("card", json!("always")),
        ("card", Value::Null),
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
fn budget_media_rule_unknown_strings_survive_a_verdict_round_trip() {
    let raw = br#"{"decision":"ask","rule":{"scope":"future_scope","covers":"future_kind","mode":"future_mode","period":"future_period"},"card_id":"example-card"}"#;
    let verdict = decode_verdict_reply(&result_envelope(raw)).unwrap();
    let Verdict::Ask { rule, .. } = &verdict else {
        panic!("expected a media ask");
    };
    assert_eq!(rule.scope, MediaScope::Unknown("future_scope".into()));
    assert_eq!(rule.covers, Covers::Unknown("future_kind".into()));
    assert_eq!(rule.mode, Mode::Unknown("future_mode".into()));
    assert_eq!(
        rule.period,
        Some(MediaPeriod::Unknown("future_period".into()))
    );
    assert_eq!(serde_json::to_vec(&verdict).unwrap(), raw);
}

#[test]
fn budget_media_rule_default_only_writes_true_and_reads_false_as_absent() {
    let mut raw = json!({"scope": "overall", "covers": "media", "mode": "ask", "default": false});
    let mut rule: MediaRule = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(rule.default, None);
    rule.default = Some(false);
    raw.as_object_mut().unwrap().remove("default");
    assert_eq!(serde_json::to_value(rule).unwrap(), raw);

    for bad in [Value::Null, json!("true"), json!(1)] {
        raw["default"] = bad;
        assert!(serde_json::from_value::<MediaRule>(raw.clone()).is_err());
    }
}

#[test]
fn budget_media_rule_money_is_optional_but_exact_on_the_wire() {
    let rule = MediaRule::new_limit(
        MediaScope::Overall,
        Covers::Media,
        MediaPeriod::Day,
        MAX_NANOS,
        0,
    )
    .with_resets_at_ms(1_900_000_900_000);
    let raw = json!({"scope": "overall", "covers": "media", "mode": "limit", "period": "day",
        "limit_nanos": 9_007_199_254_740_991_u64, "spent_nanos": 0, "resets_at_ms": 1_900_000_900_000_u64});
    assert_eq!(serde_json::to_value(&rule).unwrap(), raw);
    assert_eq!(
        serde_json::from_value::<MediaRule>(raw.clone()).unwrap(),
        rule
    );

    for field in ["limit_nanos", "spent_nanos"] {
        for bad in [json!(-1), json!(1.0), json!(MAX_NANOS + 1), Value::Null] {
            let mut raw = raw.clone();
            raw[field] = bad;
            assert!(serde_json::from_value::<MediaRule>(raw).is_err());
        }
    }
    let mut out_of_range = rule;
    out_of_range.limit_nanos = Some(MAX_NANOS + 1);
    assert!(serde_json::to_value(out_of_range).is_err());
}

#[test]
fn budget_unknown_scope_and_period_still_decode() {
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

#[test]
fn budget_withdraw_checks_the_request_id_grammar_and_its_reply() {
    assert!(is_wire_id("r") && is_wire_id(&"x".repeat(128)));
    assert!(!is_wire_id("") && !is_wire_id(&"x".repeat(129)) && !is_wire_id("a b"));
    let error = WithdrawRequest::new("a b").validate().unwrap_err();
    assert_eq!(
        (error.code, error.field.as_str()),
        (MALFORMED, "request_id")
    );
    assert!(
        serde_json::from_value::<WithdrawRequest>(json!({"request_id": "r", "extra": 1})).is_err()
    );
    let reply = decode_withdraw_reply(&result_envelope(&sample(WITHDRAWS[1]))).unwrap();
    assert_eq!(reply, WithdrawReply::new(true));
    assert!(decode_withdraw_reply(&sample(WITHDRAWS[1])).is_err());
}

#[test]
fn a_repeat_that_is_not_for_media_gets_the_hold_whatever_terms_it_names() {
    let original = VerdictRequest::new("run-1", Kind::Model, 500)
        .with_max_cost_nanos(900)
        .with_credential_id("sign-in-1")
        .with_est_covers(EstCovers::Run);
    for repeat in [
        VerdictRequest::new("run-1", Kind::Model, 0),
        VerdictRequest::new("run-1", Kind::Model, 700).with_credential_id("sign-in-2"),
        original.clone(),
    ] {
        assert_eq!(
            repeat.first_repeat_difference(&original),
            None,
            "{repeat:?}"
        );
    }

    // A person may have approved exactly this clip, so its request id gives nothing else.
    let clip = validate_verdict_request(&media_request()).unwrap();
    let plain = VerdictRequest::new(clip.request_id.clone(), Kind::Model, 0);
    assert_eq!(plain.first_repeat_difference(&clip), Some("media"));
    assert_eq!(clip.first_repeat_difference(&plain), Some("media"));
}

/// A runner stores this detail with a paused run and gives it back later.
#[test]
fn causes_beside_a_spending_limit_are_given_back_as_sent() {
    let envelope: serde_json::Value = serde_json::from_slice(&sample(REFUSALS[0])).unwrap();
    let detail = envelope["detail"].clone();
    for causes in [
        serde_json::json!([{"code": "example.limit", "group": "limit", "later": 1}]),
        serde_json::json!("no list at all"),
    ] {
        let mut sent = detail.clone();
        sent["causes"] = causes.clone();
        let read: SpendLimitReached = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(read.causes, Some(causes));
        assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    }
    let without: SpendLimitReached = serde_json::from_value(detail.clone()).unwrap();
    assert_eq!(serde_json::to_value(&without).unwrap(), detail);
}
