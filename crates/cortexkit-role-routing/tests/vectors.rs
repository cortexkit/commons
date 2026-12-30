//! The role's vectors under `test-vectors/routing-v1/`, read through the
//! crate's `vectors` module (the `test-vectors` feature). Every request,
//! answer and refusal is decoded into the crate's types and re-encoded, and
//! must come back as the same JSON value: a member a type drops, renames or
//! invents shows up here. Request vectors also go through the crate's
//! validators, and refused vectors must be refused with exactly the code and
//! detail they record.

use std::fmt::Debug;

use cortexkit_role_budget::SpendLimitReached;
use cortexkit_role_routing::{
    account::{parse_account_for_request, AccountForAnswer, AccountForRequest, BudgetHold},
    account_continue::{ContinueAnswer, ContinueHold},
    capabilities,
    describe::{check_describe, RoleDescribe},
    errors::{
        AccountHoldDetail, AccountUnservableDetail, AuthRequiredDetail, ConsumerNotOwnedDetail,
        FieldDetail, NoRouteDetail, NoRouteReason, PinUnavailableDetail, Refusal, RefusalCode,
        RoutingAmbiguousDetail, UnknownConsumerDetail, CONSUMER_CODES, WAITING_FOR_SAVED_RESET,
    },
    observe::{parse_account_observe_request, AccountObserveAnswer, AccountObserveRequest},
    parse_consumer_declarations,
    report::{parse_report_request, ReportAnswer, ReportRequest},
    select::{
        parse_select_request, parse_select_request_serving, SelectAnswer, SelectRequest,
        REQUIREMENT_FIELDS,
    },
    vectors, wire, ConsumerDeclarations, DeclarationError, REQUIRED_OPS,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

#[path = "vectors/descriptions.rs"]
mod descriptions;
#[path = "vectors/harness_capabilities.rs"]
mod harness_capabilities;
#[path = "vectors/media_preferred.rs"]
mod media_preferred;
#[path = "vectors/registration.rs"]
mod registration;
#[path = "vectors/spending_limit_rules.rs"]
mod spending_limit_rules;
#[path = "vectors/titles.rs"]
mod titles;
#[path = "vectors/workload.rs"]
mod workload;

/// Every vector file this test reads. A test checks this list against
/// `vectors::FILES`, which `tests/vectors_feature.rs` checks against the
/// directory, so a new file cannot land without a test reading it.
const FILES: &[&str] = &[
    "account-spend-limit.json",
    "attempt-sign-in.json",
    "consumer-declarations.json",
    "consumer-descriptions.json",
    "consumer-titles.json",
    "consumers-and-placement.json",
    "open-sets.json",
    "pool-reset.json",
    "refusals.json",
    "reply-envelope.json",
    "role-describe.json",
    "route-account-continue.json",
    "route-account-first-step.json",
    "route-account-for-optional.json",
    "route-account-for.json",
    "route-account-observe-optional.json",
    "route-account-observe.json",
    "route-account-release.json",
    "route-account-status.json",
    "route-budget-quote.json",
    "route-consumer-models.json",
    "route-engine-eval.json",
    "route-engine-report.json",
    "route-explain.json",
    "route-head-choices.json",
    "route-key-readings.json",
    "route-media-choices.json",
    "route-observe-backoff.json",
    "route-observe-credential-refused.json",
    "route-pinnable-models.json",
    "route-report-optional.json",
    "route-report-outcomes.json",
    "route-report-usage-run-id.json",
    "route-report.json",
    "route-select-available-routes.json",
    "route-select-engine.json",
    "route-select-exclude-providers.json",
    "route-select-harness-capabilities.json",
    "route-select-harness.json",
    "route-select-hold-control.json",
    "route-select-media-preferred.json",
    "route-select-panel.json",
    "route-select-pin-slot.json",
    "route-select-prefer-prompt-cache.json",
    "route-select-prefer.json",
    "route-select-settings.json",
    "route-select-task-ref.json",
    "route-select-workload.json",
    "route-select.json",
    "runner-declarations.json",
    "spending-limit-rules.json",
];

fn load(name: &str) -> Value {
    assert!(FILES.contains(&name), "{name} is not listed in FILES");
    let text = vectors::file(name).unwrap_or_else(|| panic!("{name} is not in vectors::FILES"));
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn cases<'a>(file: &'a Value, key: &str) -> &'a Vec<Value> {
    file[key]
        .as_array()
        .unwrap_or_else(|| panic!("no {key} array"))
}

fn name(case: &Value) -> &str {
    case["name"].as_str().expect("every case has a name")
}

/// Decode `value` as `T`, check it re-encodes to `expected`, and return it.
fn round_trip<T: DeserializeOwned + Serialize>(case: &str, value: &Value, expected: &Value) -> T {
    let decoded: T =
        serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{case}: {e}"));
    assert_eq!(
        &serde_json::to_value(&decoded).unwrap(),
        expected,
        "{case}: re-encoding differs"
    );
    decoded
}

/// Check a file's `requests`, `refused` and `answers` against a validator
/// and the request and answer types.
fn check_op<Req, Ans>(file: &str, parse: fn(&Value) -> Result<Req, Refusal>)
where
    Req: DeserializeOwned + Serialize + PartialEq + Debug,
    Ans: DeserializeOwned + Serialize,
{
    let file = load(file);
    for case in cases(&file, "requests") {
        let name = name(case);
        let params = &case["params"];
        let expected = case.get("encodes_as").unwrap_or(params);
        let parsed = parse(params).unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        assert_eq!(&serde_json::to_value(&parsed).unwrap(), expected, "{name}");
        let decoded: Req = round_trip(name, params, expected);
        assert_eq!(parsed, decoded, "{name}: the validator and serde disagree");
    }
    for case in cases(&file, "refused") {
        let name = name(case);
        let refusal = parse(&case["params"]).expect_err(name);
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"], "{name}");
        assert_eq!(
            Value::Object(refusal.detail.clone()),
            case["refusal"]["detail"],
            "{name}"
        );
        assert!(!refusal.message.is_empty(), "{name}");
    }
    for case in cases(&file, "answers") {
        let _: Ans = round_trip(name(case), &case["answer"], &case["answer"]);
    }
}

#[test]
fn every_file_is_read() {
    let mut shipped: Vec<&str> = vectors::FILES.iter().map(|(name, _)| *name).collect();
    shipped.sort_unstable();
    assert_eq!(shipped, FILES);
}

#[test]
fn engine_measurement_vectors_validate_and_round_trip() {
    use cortexkit_role_routing::engine_measurements::*;
    check_op::<EngineEvalRequest, EngineMeasurementAnswer>(
        "route-engine-eval.json",
        parse_engine_eval_request,
    );
    check_op::<EngineReportRequest, EngineMeasurementAnswer>(
        "route-engine-report.json",
        parse_engine_report_request,
    );
    check_op::<
        cortexkit_role_routing::select_engine::SelectEngineRequest,
        cortexkit_role_routing::select_engine::SelectEngineAnswer,
    >(
        "route-select-engine.json",
        cortexkit_role_routing::select_engine::parse_select_engine_request,
    );
}

#[test]
fn continuation_samples_round_trip_and_pin_identical_retry() {
    use cortexkit_role_routing::account_continue::{parse_continue_request, ContinueAnswer};
    let describe = RoleDescribe::new(vec![], false).with_capability(capabilities::ACCOUNT_CONTINUE);
    let vectors = load("route-account-continue.json");
    let select_less = &vectors["select_less_admission"];
    let request = parse_continue_request(&select_less["params"], &describe).unwrap();
    assert_eq!(
        serde_json::to_value(&request).unwrap(),
        select_less["params"]
    );
    assert_eq!(
        request.previous_decision_id,
        select_less["admission_reason_decision_id"]
    );
    let answer: ContinueAnswer = serde_json::from_value(select_less["answer"].clone()).unwrap();
    assert!(
        matches!(&answer, ContinueAnswer::Offer(offer) if offer.decision_id != request.previous_decision_id)
    );
    assert_eq!(serde_json::to_value(answer).unwrap(), select_less["answer"]);
    for (name, capability) in [
        ("signed_out", capabilities::ACCOUNT_CONTINUE_SIGNED_OUT),
        ("billing_exhausted", capabilities::ACCOUNT_CONTINUE_BILLING),
    ] {
        let vector = &vectors[name];
        let declared = describe.clone().with_capability(capability);
        let parsed = parse_continue_request(&vector["params"], &declared).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), vector["params"]);
        let refusal = parse_continue_request(&vector["params"], &describe).unwrap_err();
        let expected = &vector["without_capability_refusal"];
        assert_eq!(refusal.code.as_str(), expected["code"]);
        assert_eq!(json!(refusal.detail), expected["detail"]);
        let answer: ContinueAnswer = serde_json::from_value(vector["answer"].clone()).unwrap();
        assert_eq!(serde_json::to_value(answer).unwrap(), vector["answer"]);
    }
    let parsed = parse_continue_request(&vectors["request"], &describe).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), vectors["request"]);
    for case in vectors["answers"].as_array().unwrap() {
        let answer: ContinueAnswer = serde_json::from_value(case["answer"].clone()).unwrap();
        assert_eq!(serde_json::to_value(answer).unwrap(), case["answer"]);
    }
    let waiting = cases(&vectors, "answers")
        .iter()
        .find(|case| name(case) == "hold_waiting_for_saved_reset")
        .expect("no continuation vector waits for a saved reset");
    assert_eq!(
        json!(ContinueAnswer::Hold(ContinueHold::saved_reset(
            1900000005000
        ))),
        waiting["answer"]
    );
    let reopened = &vectors["reopened_account"];
    let request = parse_continue_request(&reopened["params"], &describe).unwrap();
    let ContinueAnswer::Offer(offer) = serde_json::from_value(reopened["answer"].clone()).unwrap()
    else {
        panic!("the reopened account is offered");
    };
    assert_eq!(offer.account, request.exhausted.account);
    assert_eq!(offer.credential_id, request.exhausted.credential_id);
    assert_eq!(
        json!(ContinueAnswer::Offer(offer.clone())),
        reopened["answer"]
    );
    assert_ne!(offer.decision_id, request.previous_decision_id);
    let retries = vectors["same_id_retry"].as_array().unwrap();
    assert_eq!(retries.len(), 2);
    assert_eq!(retries[0], retries[1]);
    assert_eq!(retries[0]["params"], vectors["request"]);
    assert_eq!(retries[0]["answer"], vectors["answers"][0]["answer"]);
    let second = &vectors["second_continuation"];
    let parsed = parse_continue_request(&second["params"], &describe).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), second["params"]);
    assert_eq!(
        parsed.previous_decision_id,
        retries[0]["answer"]["decision_id"]
    );
    assert_eq!(parsed.admission_id, vectors["request"]["admission_id"]);
    assert_eq!(
        parsed.exhausted.credential_id,
        retries[0]["answer"]["credential_id"]
    );
    assert_eq!(parsed.exhausted.account, retries[0]["answer"]["account"]);
    assert_ne!(parsed.selection_id, vectors["request"]["selection_id"]);
    let answer: ContinueAnswer = serde_json::from_value(second["answer"].clone()).unwrap();
    assert_eq!(serde_json::to_value(answer).unwrap(), second["answer"]);
    for case in vectors["refused"].as_array().unwrap() {
        let refusal = parse_continue_request(&case["params"], &describe).unwrap_err();
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"]);
        assert_eq!(json!(refusal.detail), case["refusal"]["detail"]);
    }
    let case = &vectors["undeclared_group"];
    let refusal =
        parse_continue_request(&case["params"], &RoleDescribe::new(vec![], false)).unwrap_err();
    assert_eq!(json!(refusal.detail), case["refusal"]["detail"]);
}

#[test]
fn consumer_declarations() {
    let file = load("consumer-declarations.json");
    for case in cases(&file, "valid") {
        let parsed = parse_consumer_declarations(&case["declaration"])
            .unwrap_or_else(|problem| panic!("{}: {problem}", name(case)));
        parsed.validate().unwrap();
        let wire = case["wire"].as_str().unwrap();
        let decoded: ConsumerDeclarations = serde_json::from_str(wire).unwrap();
        assert_eq!(parsed, decoded, "{}", name(case));
        assert_eq!(
            serde_json::to_string(&decoded).unwrap().as_bytes(),
            wire.as_bytes(),
            "{}",
            name(case)
        );
    }
    for case in cases(&file, "ignored") {
        let parsed = parse_consumer_declarations(&case["declaration"]).unwrap();
        assert_eq!(json!(parsed.ignored), case["ignored"], "{}", name(case));
        assert_eq!(
            serde_json::to_value(parsed).unwrap(),
            case["accepted"],
            "{}",
            name(case)
        );
    }
    for case in cases(&file, "invalid") {
        let expected = match case["error"].as_str().unwrap() {
            "duplicate_name" => DeclarationError::DuplicateName {
                name: "example.curate".into(),
            },
            "invalid_name" => DeclarationError::InvalidName {
                index: 0,
                name: String::new(),
            },
            "unknown_iq" => DeclarationError::UnknownMember {
                field: "consumers[0].iq".into(),
            },
            "unknown_kind" => DeclarationError::UnknownMember {
                field: "consumers[0].kind".into(),
            },
            other => panic!("unknown vector error {other}"),
        };
        assert_eq!(
            parse_consumer_declarations(&case["declaration"]),
            Err(expected),
            "{}",
            name(case)
        );
    }
}

#[test]
fn runner_declarations() {
    let file = load("runner-declarations.json");
    for case in cases(&file, "valid") {
        let parsed = parse_consumer_declarations(&case["declaration"])
            .unwrap_or_else(|problem| panic!("{}: {problem}", name(case)));
        parsed.validate().unwrap();
        let runner = parsed.runner.as_ref().unwrap();
        if let Some(expected) = case.get("harness_limits_error") {
            let error = runner.typed_harness_limits().unwrap().unwrap_err();
            assert_eq!(
                error.to_string(),
                expected.as_str().unwrap(),
                "{}",
                name(case)
            );
        } else if let Some(limits) = runner.typed_harness_limits() {
            limits.unwrap();
            assert_eq!(
                runner
                    .limits_for_harness(Some("alpha"))
                    .unwrap()
                    .starts_sessions,
                Some(false)
            );
            assert_eq!(
                runner
                    .limits_for_harness(Some("beta"))
                    .unwrap()
                    .starts_sessions,
                None
            );
        }
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            case["wire"],
            "{}",
            name(case)
        );
        let decoded: ConsumerDeclarations =
            serde_json::from_str(case["wire"].as_str().unwrap()).unwrap();
        assert_eq!(parsed, decoded, "{}", name(case));
    }
    for case in cases(&file, "invalid") {
        let field = case["field"].as_str().unwrap().into();
        let expected = if case["unknown"] == true {
            DeclarationError::UnknownMember { field }
        } else {
            DeclarationError::InvalidField { field }
        };
        assert_eq!(
            parse_consumer_declarations(&json!({"runner": case["runner"]})),
            Err(expected),
            "{}",
            name(case)
        );
    }
}

#[test]
fn route_select_harness() {
    let file = load("route-select-harness.json");
    let describe = RoleDescribe::new(vec![], false).with_capability(capabilities::SELECT_HARNESS);
    assert!(describe.serves(capabilities::SELECT_HARNESS));
    assert_eq!(check_describe(&describe), Ok(()));
    check_op::<SelectRequest, SelectAnswer>("route-select-harness.json", |params| {
        parse_select_request_serving(params, &[capabilities::SELECT_HARNESS])
    });
    for case in cases(&file, "refused_without_group") {
        let name = name(case);
        let refusal = parse_select_request(&case["params"]).expect_err(name);
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"]);
        assert_eq!(Value::Object(refusal.detail), case["refusal"]["detail"]);
    }
    for case in cases(&file, "refusals") {
        let refusal: Refusal = round_trip(name(case), &case["body"], &case["body"]);
        let detail: NoRouteDetail = refusal.detail_as().unwrap();
        assert_eq!(refusal.code, RefusalCode::NoRoute);
        assert_eq!(detail.reason.as_str(), case["body"]["detail"]["reason"]);
        assert_eq!(refusal.wait_until_ms(), None);
    }
    let absent =
        json!({"consumer": "example_summary", "requirements": {"iq": 50}, "harness": null});
    assert_eq!(parse_select_request(&absent).unwrap().harness, None);
}

#[test]
fn role_describe() {
    let file = load("role-describe.json");
    assert_eq!(file["request"], json!({}));
    let describe: RoleDescribe = round_trip("answer", &file["answer"], &file["answer"]);
    assert_eq!(check_describe(&describe), Ok(()));
    assert_eq!(describe.ops, REQUIRED_OPS);
    // This legacy vector advertises only the original required fields.
    let required: Vec<_> = REQUIREMENT_FIELDS
        .iter()
        .filter(|field| {
            !cortexkit_role_routing::select::OPTIONAL_REQUIREMENT_FIELDS.contains(field)
        })
        .copied()
        .collect();
    assert_eq!(describe.requirement_fields, required);
    assert!(describe.consumer("codemode").unwrap().priced_only);
    assert!(describe.consumer("flow").unwrap().priced_only);
}

#[test]
fn route_select() {
    check_op::<SelectRequest, SelectAnswer>("route-select.json", parse_select_request);
}

#[test]
fn route_select_hold_control() {
    let file = load("route-select-hold-control.json");
    let describe: RoleDescribe = round_trip("describe", &file["describe"], &file["describe"]);
    assert_eq!(check_describe(&describe), Ok(()));
    assert!(describe.serves(capabilities::SELECT_HOLD_CONTROL));
    assert_eq!(
        RoleDescribe::new(describe.consumers.clone(), false)
            .with_capability(capabilities::SELECT_HOLD_CONTROL),
        describe
    );

    check_op::<SelectRequest, SelectAnswer>("route-select-hold-control.json", |params| {
        parse_select_request_serving(params, &[capabilities::SELECT_HOLD_CONTROL])
    });
    for case in cases(&file, "requests_without_group") {
        let name = name(case);
        let parsed = parse_select_request(&case["params"])
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            case["encodes_as"],
            "{name}"
        );
    }
    for case in cases(&file, "refused_without_group") {
        let name = name(case);
        // Without the group the member is refused; with it, accepted.
        let refusal = parse_select_request(&case["params"]).expect_err(name);
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"], "{name}");
        assert_eq!(
            Value::Object(refusal.detail.clone()),
            case["refusal"]["detail"],
            "{name}"
        );
        parse_select_request_serving(&case["params"], &[capabilities::SELECT_HOLD_CONTROL])
            .unwrap_or_else(|refusal| panic!("{name} with the group: {refusal}"));
    }
    for case in cases(&file, "refusals") {
        let name = name(case);
        let refusal: Refusal = round_trip(name, &case["body"], &case["body"]);
        assert_eq!(
            refusal.wait_until_ms(),
            case["wait_until_ms"].as_u64(),
            "{name}"
        );
        let detail: NoRouteDetail = refusal.detail_as().expect(name);
        assert_eq!(detail.reason, NoRouteReason::AccountsBlocked, "{name}");
    }
    let answer: SelectAnswer =
        serde_json::from_value(cases(&file, "answers")[0]["answer"].clone()).unwrap();
    assert_eq!(answer.runner.harness.as_deref(), Some("example-harness"));
}

#[test]
fn route_select_prefer() {
    let file = load("route-select-prefer.json");
    let describe: RoleDescribe = round_trip("describe", &file["describe"], &file["describe"]);
    assert_eq!(check_describe(&describe), Ok(()));
    assert!(describe.serves(capabilities::SELECT_PREFER));
    assert_eq!(
        RoleDescribe::new(describe.consumers.clone(), false)
            .with_capability(capabilities::SELECT_PREFER),
        describe
    );
    check_op::<SelectRequest, SelectAnswer>("route-select-prefer.json", |params| {
        parse_select_request_serving(params, &[capabilities::SELECT_PREFER])
    });
    for case in cases(&file, "requests_without_group") {
        let name = name(case);
        let parsed = parse_select_request(&case["params"])
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            case["encodes_as"],
            "{name}"
        );
    }
    for case in cases(&file, "refused_without_group") {
        let name = name(case);
        let refusal = parse_select_request(&case["params"]).expect_err(name);
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"], "{name}");
        assert_eq!(
            Value::Object(refusal.detail.clone()),
            case["refusal"]["detail"],
            "{name}"
        );
        parse_select_request_serving(&case["params"], &[capabilities::SELECT_PREFER])
            .unwrap_or_else(|refusal| panic!("{name} with the group: {refusal}"));
    }
}

#[test]
fn route_select_task_ref() {
    let file = load("route-select-task-ref.json");
    let describe: RoleDescribe = round_trip("describe", &file["describe"], &file["describe"]);
    assert_eq!(check_describe(&describe), Ok(()));
    assert!(describe.serves(capabilities::SELECT_TASK_REF));
    check_op::<SelectRequest, SelectAnswer>("route-select-task-ref.json", |params| {
        parse_select_request_serving(params, &[capabilities::SELECT_TASK_REF])
    });
    for case in cases(&file, "requests_without_group") {
        let name = name(case);
        let parsed = parse_select_request(&case["params"])
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            case["encodes_as"],
            "{name}"
        );
    }
    for case in cases(&file, "refused_without_group") {
        let name = name(case);
        let refusal = parse_select_request(&case["params"]).expect_err(name);
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"], "{name}");
        assert_eq!(
            Value::Object(refusal.detail),
            case["refusal"]["detail"],
            "{name}"
        );
        parse_select_request_serving(&case["params"], &[capabilities::SELECT_TASK_REF])
            .unwrap_or_else(|refusal| panic!("{name} with the group: {refusal}"));
    }
}

#[test]
fn route_select_exclude_providers() {
    let file = load("route-select-exclude-providers.json");
    let describe: RoleDescribe = round_trip("describe", &file["describe"], &file["describe"]);
    assert_eq!(check_describe(&describe), Ok(()));
    assert!(describe.serves(capabilities::SELECT_EXCLUDE_PROVIDERS));
    assert_eq!(
        RoleDescribe::new(describe.consumers.clone(), false)
            .with_capability(capabilities::SELECT_EXCLUDE_PROVIDERS),
        describe
    );
    check_op::<SelectRequest, SelectAnswer>("route-select-exclude-providers.json", |params| {
        parse_select_request_serving(params, &[capabilities::SELECT_EXCLUDE_PROVIDERS])
    });
    for case in cases(&file, "requests_without_group") {
        let name = name(case);
        let parsed = parse_select_request(&case["params"])
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            case["encodes_as"],
            "{name}"
        );
    }
    for case in cases(&file, "refused_without_group") {
        let name = name(case);
        let refusal = parse_select_request(&case["params"]).expect_err(name);
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"], "{name}");
        assert_eq!(
            Value::Object(refusal.detail.clone()),
            case["refusal"]["detail"],
            "{name}"
        );
        parse_select_request_serving(&case["params"], &[capabilities::SELECT_EXCLUDE_PROVIDERS])
            .unwrap_or_else(|refusal| panic!("{name} with the group: {refusal}"));
    }
}

#[test]
fn route_report() {
    check_op::<ReportRequest, ReportAnswer>("route-report.json", parse_report_request);
    let file = load("route-report.json");
    for case in cases(&file, "bodies") {
        let first = parse_report_request(&case["first"]).unwrap();
        let second = parse_report_request(&case["second"]).unwrap();
        assert_eq!(first == second, case["same"], "{}", name(case));
    }
}

#[test]
fn route_account_for() {
    check_op::<AccountForRequest, AccountForAnswer>("route-account-for.json", |params| {
        cortexkit_role_routing::account::parse_account_for_request_serving(
            params,
            &[cortexkit_role_routing::capabilities::ACCOUNT_WARM_CREDENTIAL],
        )
    });
    let file = load("route-account-for.json");
    for case in cases(&file, "bodies") {
        let first = parse_account_for_request(&case["first"]).unwrap();
        let second = parse_account_for_request(&case["second"]).unwrap();
        assert_eq!(first.same_body(&second), case["same"], "{}", name(case));
    }
}

#[test]
fn route_account_first_step_vectors_name_every_refused_member() {
    let file = "route-account-first-step.json";
    check_op::<AccountForRequest, AccountForAnswer>(file, |params| {
        cortexkit_role_routing::account::parse_account_for_request_serving(
            params,
            &[
                capabilities::ACCOUNT_FIRST_STEP,
                capabilities::ACCOUNT_FOR_CARD,
                capabilities::ACCOUNT_FOR_OTHER_KEY,
            ],
        )
    });
    for case in cases(&load(file), "refused_without_group") {
        let refusal = parse_account_for_request(&case["params"]).expect_err(name(case));
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"]);
        assert_eq!(Value::Object(refusal.detail), case["refusal"]["detail"]);
    }
}

#[test]
fn route_account_first_step_repeat_compares_all_three_members_not_input_bytes() {
    let first = AccountForRequest::new("p", "m", "c", "a")
        .with_request_input_tokens(100)
        .with_expected_cache_read_tokens(0)
        .with_run_id("é".repeat(512));
    assert!(!first.same_body(&first.clone().with_request_input_tokens(101)));
    assert!(!first.same_body(&first.clone().with_expected_cache_read_tokens(1)));
    assert!(!first.same_body(&first.clone().with_run_id("other-run")));
    let mut unknown_cache = first.clone();
    unknown_cache.expected_cache_read_tokens = None;
    assert!(!first.same_body(&unknown_cache));
    assert!(first.same_body(&first.clone().with_initial_input_bytes(1_000)));

    let mut params = serde_json::to_value(&first).unwrap();
    params["initial_input_bytes"] = json!(1_000);
    let parse = |params: &Value| {
        cortexkit_role_routing::account::parse_account_for_request_serving(
            params,
            &[capabilities::ACCOUNT_FIRST_STEP],
        )
    };
    assert_eq!(parse(&params).unwrap(), first);
    params["run_id"] = json!("é".repeat(513));
    assert_eq!(parse(&params).unwrap_err().detail["field"], "run_id");
}

#[test]
fn route_account_observe() {
    check_op::<AccountObserveRequest, AccountObserveAnswer>(
        "route-account-observe.json",
        parse_account_observe_request,
    );
    let file = load("route-account-observe.json");
    let answers = cases(&file, "answers");
    let first: AccountObserveAnswer = serde_json::from_value(answers[0]["answer"].clone()).unwrap();
    let again: AccountObserveAnswer = serde_json::from_value(answers[1]["answer"].clone()).unwrap();
    assert!(!first.observation.duplicate);
    assert!(again.observation.duplicate);
    assert_eq!(first.observation.id, again.observation.id);
    assert!(again.observation.effects.is_empty());
}

#[test]
fn optional_members() {
    let parse_with_card = |params: &Value| {
        cortexkit_role_routing::account::parse_account_for_request_serving(
            params,
            &[capabilities::ACCOUNT_FOR_CARD],
        )
    };
    check_op::<AccountForRequest, AccountForAnswer>(
        "route-account-for-optional.json",
        parse_with_card,
    );
    for case in cases(
        &load("route-account-for-optional.json"),
        "refused_without_group",
    ) {
        let refusal = parse_account_for_request(&case["params"]).expect_err(name(case));
        assert_eq!(refusal.code.as_str(), case["refusal"]["code"]);
        assert_eq!(Value::Object(refusal.detail), case["refusal"]["detail"]);
    }
    check_op::<AccountObserveRequest, AccountObserveAnswer>(
        "route-account-observe-optional.json",
        parse_account_observe_request,
    );
    check_op::<ReportRequest, ReportAnswer>("route-report-optional.json", parse_report_request);
    for case in cases(&load("route-account-for-optional.json"), "bodies") {
        let first = parse_with_card(&case["first"]).unwrap();
        let second = parse_with_card(&case["second"]).unwrap();
        assert_eq!(first.same_body(&second), case["same"], "{}", name(case));
    }
    for case in cases(&load("route-report-optional.json"), "bodies") {
        let first = parse_report_request(&case["first"]).unwrap();
        let second = parse_report_request(&case["second"]).unwrap();
        assert_eq!(first == second, case["same"], "{}", name(case));
    }
}

#[test]
fn legacy_requests_keep_their_bytes() {
    let account = r#"{"provider":"p","model":"m","affinity_model":"m","conversation_key":"c","admission_id":"a","mode":"admit","expected_pin":{"id":"pin","generation":1},"initial_input_bytes":12,"initial_input_estimated":true,"candidates":{"view_digest":"v","accounts":[{"account_id":"a","credential_id":"c"}]},"requested_account":{"account_id":"a","credential_id":"c"},"hold_wait_max_s":9,"decision_id":"d"}"#;
    let observe = r#"{"event_id":"e","kind":"attempt","admission_id":"a","run_id":"r","served_account_id":"a","credential_id":"c","view_digest":"v","observed_at_ms":1,"upstream_origin":"upstream","headers":{"x-remaining":"4"},"limit_window":"w","resets_at_ms":2,"resets_at_source":"retry_after"}"#;
    let report = r#"{"decision_id":"d","outcome":"completed","runner_code":"ok","credential_id":"c","reset_at_ms":1,"usage":{"input_tokens":12,"output_tokens":3}}"#;
    let select = r#"{"consumer":"c","requirements":{"iq":50,"eq":3},"pin":"p/m","exclude":["p/x"],"runners":["r"],"affinity":"a","correlation_id":"w","concurrency_slots":[{"key":"k","running":1,"limit":2}],"detail":true}"#;
    let answer = r#"{"decision_id":"d","route":{"provider":"p","model":"m"},"runner":{"module":"r","model":{"provider":"p","model":"m"},"auth":{"pool":"k"}},"context_window":1,"max_output_tokens":2,"expires_at_ms":3,"explanation":"e"}"#;
    let describe = r#"{"role":"routing","version":1,"ops":["route.select"],"consumers":[{"id":"c","priced_only":false}],"requirement_fields":["iq"],"detail_supported":false}"#;
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<SelectRequest>(select).unwrap()).unwrap(),
        select
    );
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<SelectAnswer>(answer).unwrap()).unwrap(),
        answer
    );
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<RoleDescribe>(describe).unwrap()).unwrap(),
        describe
    );
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<AccountForRequest>(account).unwrap())
            .unwrap(),
        account
    );
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<AccountObserveRequest>(observe).unwrap())
            .unwrap(),
        observe
    );
    assert_eq!(
        serde_json::to_string(&serde_json::from_str::<ReportRequest>(report).unwrap()).unwrap(),
        report
    );
}

#[test]
fn account_spend_limit_admission_and_continuation() {
    let vectors = load("account-spend-limit.json");
    let admitted: AccountForAnswer =
        round_trip("budget hold", &vectors["admitted"], &vectors["admitted"]);
    let reconstructed = AccountForAnswer::new(
        admitted.admission,
        admitted.account,
        admitted.pin,
        admitted.reason,
    );
    assert!(serde_json::to_value(&reconstructed)
        .unwrap()
        .get("budget_hold")
        .is_none());
    assert_eq!(
        serde_json::to_value(
            reconstructed.with_budget_hold(BudgetHold::new("example-hold", 1_900_000_120_000))
        )
        .unwrap(),
        vectors["admitted"]
    );

    let raw = &vectors["continuation"];
    let continuation: ContinueAnswer = round_trip("spend limit continuation", raw, raw);
    let refusal: Refusal = serde_json::from_value(vectors["refusals"][0]["body"].clone()).unwrap();
    assert_eq!(refusal.code, RefusalCode::SpendLimitReached);
    let detail: SpendLimitReached = refusal.detail_as().unwrap();
    assert_eq!(detail.card_id.as_deref(), Some("example-card"));
    assert_eq!(
        continuation.wait_until_ms(),
        Some(detail.limit.resets_at_ms)
    );
    assert_eq!(
        ContinueAnswer::Hold(ContinueHold::spend_limit(&detail).unwrap()),
        continuation
    );
}

#[test]
fn spend_check_unavailable_refusal_omits_detail() {
    let file = load("refusals.json");
    let case = cases(&file, "refusals")
        .iter()
        .find(|case| name(case) == "spend_check_unavailable")
        .unwrap();
    let body = &case["body"];
    let error = Refusal::new(
        RefusalCode::SpendCheckUnavailable,
        body["message"].as_str().unwrap(),
    );
    assert_eq!(
        error.code.as_str(),
        cortexkit_role_routing::errors::SPEND_CHECK_UNAVAILABLE
    );
    assert_eq!(error.wait_until_ms(), None);
    assert_eq!(serde_json::to_value(error).unwrap(), *body);
    assert!(body.get("detail").is_none());
    assert_eq!(
        cortexkit_role_routing::SPEND_CHECK_WAIT_CONSUMER,
        "spend-check-wait/v1"
    );
}

#[test]
fn a_spending_wait_needs_every_word_it_builds_on() {
    use cortexkit_role_routing::{
        accepts_spend_check_wait, accepts_spending_unsettled, ACCOUNT_FINAL_ON_RESUME_CONSUMER,
        SPENDING_UNSETTLED_CONSUMER, SPEND_CHECK_WAIT_CONSUMER,
    };

    let all = [
        SPENDING_UNSETTLED_CONSUMER,
        SPEND_CHECK_WAIT_CONSUMER,
        ACCOUNT_FINAL_ON_RESUME_CONSUMER,
    ];
    assert!(accepts_spending_unsettled(&all));
    assert!(accepts_spend_check_wait(&all[1..]));
    assert!(!accepts_spending_unsettled(&all[1..]));
    assert!(!accepts_spend_check_wait(&all[..2]));
    assert!(!accepts_spending_unsettled(&all[..2]));
    assert!(!accepts_spend_check_wait(&all[2..]));
    assert!(!accepts_spending_unsettled(&[all[0], all[2]]));
}

#[test]
fn spending_unsettled_refusal_forwards_advice_without_a_timed_hold() {
    use cortexkit_role_routing::{
        errors::{SpendingChoice, SpendingUnsettled, SPENDING_UNSETTLED},
        SPENDING_UNSETTLED_CONSUMER,
    };

    let file = load("refusals.json");
    let body = &cases(&file, "refusals")
        .iter()
        .find(|case| name(case) == SPENDING_UNSETTLED)
        .unwrap()["body"];
    let choice = SpendingChoice::new("example-paid-choice").unwrap();
    let error = Refusal::with(
        RefusalCode::SpendingUnsettled,
        body["message"].as_str().unwrap(),
        &SpendingUnsettled::new(Some(1500), choice.clone()),
    );
    assert_eq!(error.code.as_str(), SPENDING_UNSETTLED);
    assert_eq!(
        SPENDING_UNSETTLED,
        cortexkit_role_budget::SPENDING_UNSETTLED
    );
    assert_eq!(error.wait_until_ms(), None);
    assert_eq!(serde_json::to_value(error).unwrap(), *body);
    assert_eq!(
        SPENDING_UNSETTLED_CONSUMER,
        cortexkit_role_budget::SPENDING_UNSETTLED_CONSUMER
    );
    for mut detail in [
        json!({}),
        json!({"retry_after_ms":"unknown"}),
        json!({"retry_after_ms":null}),
    ] {
        detail["choice"] = json!(choice);
        let detail = serde_json::from_value::<SpendingUnsettled>(detail).unwrap();
        assert_eq!(detail.choice, choice);
        assert_eq!(detail.retry_after_ms, 1000);
    }
    assert!(serde_json::from_value::<SpendingUnsettled>(json!({"retry_after_ms":1500})).is_err());
    for invalid in ["".to_owned(), "α".into(), "a\tb".into(), "a".repeat(257)] {
        assert!(serde_json::from_value::<SpendingUnsettled>(json!({"choice":invalid})).is_err());
    }
    for valid in ["a".to_owned(), "a b".into(), "~".repeat(256)] {
        assert_eq!(SpendingChoice::new(&valid).unwrap().as_str(), valid);
    }
}

#[test]
fn spending_unsettled_choice_constrains_a_new_grant_but_not_its_identity() {
    use cortexkit_role_routing::{
        account::{
            parse_account_for_request, parse_account_for_request_with_consumers, AccountForRequest,
        },
        account_continue::{
            parse_continue_request, parse_continue_request_with_consumers, ContinueRequest,
            ExhaustedAccount,
        },
        errors::SpendingChoice,
        ACCOUNT_FINAL_ON_RESUME_CONSUMER, SPENDING_UNSETTLED_CONSUMER, SPEND_CHECK_WAIT_CONSUMER,
    };

    let words = [
        SPENDING_UNSETTLED_CONSUMER,
        SPEND_CHECK_WAIT_CONSUMER,
        ACCOUNT_FINAL_ON_RESUME_CONSUMER,
    ];
    let choice = SpendingChoice::new("example choice").unwrap();
    let admit = AccountForRequest::new("example-provider", "example-model", "chat", "admission");
    let admit_with_choice = admit.clone().with_choice(choice.clone());
    let wire = serde_json::to_value(&admit_with_choice).unwrap();
    assert_eq!(
        parse_account_for_request(&wire).unwrap_err().detail["field"],
        "choice"
    );
    let parsed = parse_account_for_request_with_consumers::<&str>(&wire, &[], &words).unwrap();
    assert_eq!(parsed, admit_with_choice);
    assert!(parsed.same_body(&admit));
    for mode in ["renew", "reassign"] {
        let mut repeated = wire.clone();
        repeated["mode"] = json!(mode);
        repeated["expected_pin"] = json!({"id": "pin", "generation": 1});
        let parsed =
            parse_account_for_request_with_consumers::<&str>(&repeated, &[], &words).unwrap();
        assert_eq!(parsed.choice, admit_with_choice.choice, "{mode}");
        assert_eq!(
            parse_account_for_request(&repeated).unwrap_err().detail["field"],
            "choice"
        );
    }

    let describe = RoleDescribe::new(vec![], false).with_capability(capabilities::ACCOUNT_CONTINUE);
    let continuation = ContinueRequest::new(
        "run",
        "admission",
        "chat",
        "decision",
        ExhaustedAccount::new("key", "account", "five_hour", 1),
        "selection",
    );
    let continuation_with_choice = continuation.clone().with_choice(choice);
    let wire = serde_json::to_value(&continuation_with_choice).unwrap();
    assert_eq!(
        parse_continue_request(&wire, &describe).unwrap_err().detail["field"],
        "choice"
    );
    let parsed = parse_continue_request_with_consumers(&wire, &describe, &words).unwrap();
    assert_eq!(parsed, continuation_with_choice);
    assert!(parsed.same_question(&continuation));
}

#[test]
fn every_refusal_code_has_a_vector() {
    let file = load("refusals.json");
    let spend_limit = load("account-spend-limit.json");
    let mut seen = Vec::new();
    let mut waits_for_reset = false;
    for case in cases(&file, "refusals")
        .iter()
        .chain(cases(&spend_limit, "refusals"))
    {
        let name = name(case);
        let body = &case["body"];
        let mut keys: Vec<&str> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let expected_keys: &[&str] = if name == "spend_check_unavailable" {
            &["code", "message"]
        } else {
            &["code", "detail", "message"]
        };
        assert_eq!(keys, expected_keys, "{name}: refusal body members");
        let refusal: Refusal = round_trip(name, body, body);
        // The same bytes read through the wire helper.
        let read = wire::read_refusal(&serde_json::to_vec(body).unwrap()).unwrap();
        assert_eq!(read, refusal, "{name}");
        let expected_wait = case["wait_until_ms"].as_u64();
        assert_eq!(refusal.wait_until_ms(), expected_wait, "{name}");
        // Only a quota case names a usage limit; the ignored-member case pins
        // that a non-quota code carrying the member still reports none.
        let expected_window = match name {
            "pin_unavailable_quota_monthly" => Some("monthly"),
            _ => None,
        };
        assert_eq!(refusal.limit_window(), expected_window, "{name}");
        let expected_waiting = match name {
            "no_route_waiting_for_saved_reset" => Some(WAITING_FOR_SAVED_RESET),
            _ => None,
        };
        assert_eq!(refusal.waiting_for(), expected_waiting, "{name}");
        waits_for_reset |= expected_waiting.is_some();
        let ops: Vec<&str> = case["ops"]
            .as_array()
            .unwrap()
            .iter()
            .map(|op| op.as_str().unwrap())
            .collect();
        for op in &ops {
            assert!(
                REQUIRED_OPS.contains(op)
                    || cortexkit_role_routing::capabilities::OP_GROUPS
                        .iter()
                        .any(|(defined, _)| defined == op),
                "{name}: {op}"
            );
        }
        let consumer_side = CONSUMER_CODES.contains(&refusal.code.as_str());
        assert_eq!(
            ops.is_empty(),
            consumer_side || !refusal.code.is_known(),
            "{name}: only consumer-side and unknown codes name no op"
        );
        let typed = match refusal.code {
            RefusalCode::InvalidRequest | RefusalCode::InvalidRequirements => {
                refusal.detail_as::<FieldDetail>().is_some()
            }
            RefusalCode::UnknownConsumer => refusal.detail_as::<UnknownConsumerDetail>().is_some(),
            RefusalCode::ConsumerNotOwned => {
                refusal.detail_as::<ConsumerNotOwnedDetail>().is_some()
            }
            RefusalCode::PinUnavailable => refusal.detail_as::<PinUnavailableDetail>().is_some(),
            RefusalCode::NoRoute => refusal.detail_as::<NoRouteDetail>().is_some(),
            RefusalCode::NoEngine => refusal
                .detail_as::<cortexkit_role_routing::errors::NoEngineDetail>()
                .is_some(),
            // Only the plain refusal has nothing to read.
            RefusalCode::AuthRequired => {
                refusal
                    .detail_as::<AuthRequiredDetail>()
                    .map(|detail| json!(detail))
                    == (name != "auth_required").then(|| body["detail"].clone())
            }
            RefusalCode::AccountHold => refusal.detail_as::<AccountHoldDetail>().is_some(),
            RefusalCode::SpendLimitReached => refusal.detail_as::<SpendLimitReached>().is_some(),
            RefusalCode::SpendingUnsettled => refusal
                .detail_as::<cortexkit_role_routing::errors::SpendingUnsettled>()
                .is_some(),
            RefusalCode::AccountUnservable => {
                refusal.detail_as::<AccountUnservableDetail>().is_some()
            }
            RefusalCode::RoutingAmbiguous => {
                refusal.detail_as::<RoutingAmbiguousDetail>().is_some()
            }
            _ => true,
        };
        assert!(
            typed,
            "{name}: the detail decodes as the code's detail type"
        );
        seen.push(refusal.code.as_str().to_owned());
    }
    assert!(waits_for_reset, "no vector waits for a saved reset");
    for code in RefusalCode::KNOWN {
        assert!(seen.iter().any(|seen| seen == code), "no vector for {code}");
    }
    assert!(
        seen.iter().any(|code| !RefusalCode::parse(code).is_known()),
        "no vector for an unknown code"
    );
}

#[test]
fn unknown_open_set_values_decode_and_are_kept() {
    let file = load("open-sets.json");
    let mut types = Vec::new();
    for case in cases(&file, "cases") {
        let name = name(case);
        let value = &case["value"];
        let pointer = case["at"].as_str().unwrap();
        let unknown = value
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("{name}: nothing at {pointer}"));
        let kind = case["type"].as_str().unwrap();
        let (known, kept) = match kind {
            "Refusal" => {
                let decoded: Refusal = round_trip(name, value, value);
                (decoded.code.is_known(), decoded.code.as_str().to_owned())
            }
            "ReportRequest" => {
                let decoded: ReportRequest = round_trip(name, value, value);
                assert_eq!(parse_report_request(value).unwrap(), decoded, "{name}");
                (
                    decoded.outcome.is_known(),
                    decoded.outcome.as_str().to_owned(),
                )
            }
            "PinUnavailableDetail" => {
                let decoded: PinUnavailableDetail = round_trip(name, value, value);
                (
                    decoded.reason.is_known(),
                    decoded.reason.as_str().to_owned(),
                )
            }
            "NoRouteDetail" => {
                let decoded: NoRouteDetail = round_trip(name, value, value);
                (
                    decoded.reason.is_known(),
                    decoded.reason.as_str().to_owned(),
                )
            }
            "AccountObserveRequest" => {
                let decoded: AccountObserveRequest = round_trip(name, value, value);
                assert_eq!(
                    parse_account_observe_request(value).unwrap(),
                    decoded,
                    "{name}"
                );
                (decoded.kind.is_known(), decoded.kind.as_str().to_owned())
            }
            "AccountForAnswer" => {
                let decoded: AccountForAnswer = round_trip(name, value, value);
                (
                    decoded.reason.code.is_known(),
                    decoded.reason.code.as_str().to_owned(),
                )
            }
            "SelectAnswer" => {
                let decoded: SelectAnswer = round_trip(name, value, value);
                let outcome = decoded.pin_outcome.expect("pin_outcome is present");
                (outcome.is_known(), outcome.as_str().to_owned())
            }
            other => panic!("{name}: no type {other}"),
        };
        assert!(!known, "{name}: {unknown} should be unknown to this crate");
        assert_eq!(kept, unknown, "{name}");
        types.push(kind);
    }
    for kind in [
        "Refusal",
        "ReportRequest",
        "PinUnavailableDetail",
        "NoRouteDetail",
        "AccountObserveRequest",
        "AccountForAnswer",
        "SelectAnswer",
    ] {
        assert!(types.contains(&kind), "no unknown-value vector for {kind}");
    }
}

/// Read `body` as the answer type `answer` names, as a consumer of that op
/// would, and return the decoded answer as JSON.
fn read_named(answer: &str, body: &[u8]) -> Result<Value, wire::ReplyShapeError> {
    fn as_value<T: Serialize>(answer: T) -> Value {
        serde_json::to_value(answer).unwrap()
    }
    match answer {
        "RoleDescribe" => wire::read_reply::<RoleDescribe>(body).map(as_value),
        "SelectAnswer" => wire::read_reply::<SelectAnswer>(body).map(as_value),
        "ReportAnswer" => wire::read_reply::<ReportAnswer>(body).map(as_value),
        "AccountForAnswer" => wire::read_reply::<AccountForAnswer>(body).map(as_value),
        "AccountObserveAnswer" => wire::read_reply::<AccountObserveAnswer>(body).map(as_value),
        other => panic!("no answer type {other}"),
    }
}

#[test]
fn reply_envelope() {
    let file = load("reply-envelope.json");
    let mut refused = Vec::new();
    for case in cases(&file, "replies") {
        let name = name(case);
        let body = serde_json::to_vec(&case["body"]).unwrap();
        let read = read_named(case["answer"].as_str().unwrap(), &body);
        match case.get("refused") {
            None => {
                let answer = read.unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(answer, case["body"][wire::RESULT_KEY], "{name}");
                assert_eq!(
                    serde_json::from_slice::<Value>(&wire::reply_body(&answer).unwrap()).unwrap(),
                    case["body"],
                    "{name}"
                );
            }
            Some(problem) => {
                let error = read.expect_err(name);
                assert_eq!(error.name(), problem, "{name}");
                refused.push(error.name());
            }
        }
    }
    for problem in ["bare_answer", "extra_keys", "bad_answer"] {
        assert!(refused.contains(&problem), "no vector refuses {problem}");
    }
}

#[test]
fn a_router_reads_a_colon_in_a_route_key_by_the_models_it_knows() {
    use cortexkit_role_routing::select::{read_route_key, RouteKeyReading};
    let file = load("route-key-readings.json");
    let models: Vec<&str> = cases(&file, "models")
        .iter()
        .map(|model| model.as_str().unwrap())
        .collect();
    for case in cases(&file, "entries") {
        let entry = case["entry"].as_str().unwrap();
        let expected = match case["reads_as"].as_str().unwrap() {
            "model" => RouteKeyReading::Model,
            "with_variant" => RouteKeyReading::WithVariant,
            "unknown" => RouteKeyReading::Unknown,
            other => panic!("{other}"),
        };
        let reading = read_route_key(entry, |key| models.contains(&key));
        assert_eq!(reading, expected, "{entry}");
        // The validators leave every one of them to the router.
        let mut params = serde_json::json!({"consumer": "example_summary",
            "requirements": {"iq": 50}, "exclude": [entry], "prefer": [entry],
            "available_routes": [entry]});
        let group = [
            cortexkit_role_routing::capabilities::SELECT_PREFER,
            cortexkit_role_routing::capabilities::SELECT_AVAILABLE_ROUTES,
        ];
        parse_select_request_serving(&params, &group).unwrap();
        params["exclude"] = serde_json::json!(["model-without-a-provider:35b"]);
        parse_select_request_serving(&params, &group).unwrap_err();
    }
}
