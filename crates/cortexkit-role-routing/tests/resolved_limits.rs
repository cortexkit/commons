use cortexkit_role_routing::{
    account::AccountForAnswer,
    account_continue::{ContinueAnswer, ContinueOffer},
    capabilities::{KNOWN, RESOLVED_LIMITS},
    describe::{check_describe, RoleDescribe},
    limits::{
        catalog_output_known, LimitFrom, LimitLevel, LimitSource, LimitSources, ResolvedLimits,
        PLACEHOLDER_OUTPUT_TOKENS,
    },
    select::{check_answer, check_answer_serving, AnswerProblem, SelectAnswer, SelectRequest},
};
use serde_json::{json, Value};

fn account_wire() -> Value {
    json!({
        "admission": {"id": "admission-1", "state": "admitted"},
        "account": {"provider": "example", "account_id": "account-1", "credential_id": "credential-1", "method": "api_key"},
        "pin": {"id": "pin-1", "generation": 1, "affinity_expires_at_ms": 1000,
                "admission_valid_until_ms": 1000, "lease_valid_until_ms": 1000, "mode": "admit"},
        "reason": {"code": "eligible", "decision_id": "decision-1", "policy_version": "1", "quota_age_band": "fresh"}
    })
}

fn select_wire() -> Value {
    json!({
        "decision_id": "decision-1",
        "route": {"provider": "example", "model": "model-a"},
        "runner": {"module": "runner-one", "model": {"provider": "example", "model": "model-a"}},
        "context_window": 96000,
        "max_output_tokens": 8000,
        "expires_at_ms": 1000,
        "explanation": "Selected an adequate route."
    })
}

fn offer_wire() -> Value {
    json!({"kind": "offer", "credential_id": "credential-2", "account": "account-2",
           "decision_id": "decision-2", "valid_until_ms": 1000})
}

fn select_request() -> SelectRequest {
    cortexkit_role_routing::select::parse_select_request(
        &json!({"consumer": "example", "requirements": {"iq": 50}}),
    )
    .unwrap()
}

#[test]
fn resolved_limits_legacy_answers_omit_limits() {
    let raw = account_wire();
    let admission: AccountForAnswer = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(admission.limits, None);
    assert_eq!(serde_json::to_value(admission).unwrap(), raw);

    let raw = select_wire();
    let select: SelectAnswer = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(select.limits, None);
    assert_eq!(check_answer(&select_request(), &select), Ok(()));
    assert_eq!(serde_json::to_value(select).unwrap(), raw);

    let raw = offer_wire();
    let reply: ContinueAnswer = serde_json::from_value(raw.clone()).unwrap();
    let ContinueAnswer::Offer(offer) = &reply else {
        panic!("expected a continuation offer, got {reply:?}");
    };
    assert_eq!(offer.limits, None);
    assert_eq!(serde_json::to_value(reply).unwrap(), raw);
}

#[test]
fn resolved_limits_account_answer_keeps_project_rule_provenance() {
    let mut raw = account_wire();
    raw["limits"] = json!({
        "context_tokens": 96000,
        "output_tokens": 8000,
        "source": {
            "context_tokens": {"from": "catalog"},
            "output_tokens": {"from": "rule", "level": "project", "key": "example/model-a", "workload": "example"}
        }
    });
    let answer: AccountForAnswer = serde_json::from_value(raw.clone()).unwrap();
    let built = ResolvedLimits::new()
        .with_context_tokens(96_000, LimitSource::new(LimitFrom::Catalog))
        .with_output_tokens(
            8_000,
            LimitSource::new(LimitFrom::Rule)
                .with_level(LimitLevel::Project)
                .with_key("example/model-a")
                .with_workload("example"),
        );
    assert!(built.well_formed());
    assert_eq!(answer.limits.as_ref(), Some(&built));
    let legacy: AccountForAnswer = serde_json::from_value(account_wire()).unwrap();
    assert_eq!(answer, legacy.with_limits(built));
    assert_eq!(serde_json::to_value(answer).unwrap(), raw);
}

#[test]
fn resolved_limits_continue_offer_keeps_fallback() {
    let mut raw = offer_wire();
    raw["limits"] =
        json!({"output_tokens": 32000, "source": {"output_tokens": {"from": "fallback"}}});
    let answer: ContinueAnswer = serde_json::from_value(raw.clone()).unwrap();
    let fallback = ResolvedLimits::new().with_output_tokens(
        PLACEHOLDER_OUTPUT_TOKENS,
        LimitSource::new(LimitFrom::Fallback),
    );
    assert!(fallback.well_formed());
    assert_eq!(
        answer,
        ContinueAnswer::Offer(
            ContinueOffer::new("credential-2", "account-2", "decision-2", 1000)
                .with_limits(fallback),
        )
    );
    assert_eq!(serde_json::to_value(answer).unwrap(), raw);
}

#[test]
fn resolved_limits_preserve_unknown_from_and_level() {
    let raw = json!({
        "output_tokens": 5600,
        "source": {"output_tokens": {"from": "future-source", "level": "future-level"}}
    });
    let limits: ResolvedLimits = serde_json::from_value(raw.clone()).unwrap();
    assert!(limits.well_formed());
    assert_eq!(
        limits.source,
        LimitSources::new().with_output_tokens(
            LimitSource::new(LimitFrom::Other("future-source".into()))
                .with_level(LimitLevel::Other("future-level".into())),
        )
    );
    assert_eq!(serde_json::to_value(limits).unwrap(), raw);
}

#[test]
fn resolved_limits_select_rejects_bad_pairing_and_fallback() {
    let request = select_request();
    for limits in [
        json!({"context_tokens": 96000, "source": {}}),
        json!({"output_tokens": 8000, "source": {}}),
        json!({"source": {"context_tokens": {"from": "catalog"}}}),
        json!({"source": {"output_tokens": {"from": "catalog"}}}),
        json!({"output_tokens": 8000, "source": {"output_tokens": {"from": "fallback"}}}),
    ] {
        let mut raw = select_wire();
        raw["limits"] = limits;
        let answer: SelectAnswer = serde_json::from_value(raw.clone()).unwrap();
        assert!(!answer.limits.as_ref().unwrap().well_formed(), "{raw}");
        assert_eq!(
            check_answer(&request, &answer),
            Err(AnswerProblem::InvalidLimits),
            "{raw}"
        );
    }
}

#[test]
fn resolved_limits_wrong_wire_types_fail_decoding() {
    for limits in [
        json!({"output_tokens": 8000}),
        json!({"output_tokens": 8000, "source": null}),
        json!({"context_tokens": -1, "source": {"context_tokens": {"from": "catalog"}}}),
        json!({"output_tokens": "8000", "source": {"output_tokens": {"from": "catalog"}}}),
        json!({"output_tokens": 8000, "source": {"output_tokens": {}}}),
        json!({"output_tokens": 8000, "source": {"output_tokens": {"from": "rule", "level": 1}}}),
    ] {
        let mut raw = account_wire();
        raw["limits"] = limits;
        assert!(
            serde_json::from_value::<AccountForAnswer>(raw.clone()).is_err(),
            "{raw}"
        );
    }
}

#[test]
fn resolved_limits_select_checks_both_top_level_numbers_when_resolved() {
    let mut raw = select_wire();
    raw["limits"] = json!({"context_tokens": 96000, "output_tokens": 8000,
        "source": {"context_tokens": {"from": "catalog"}, "output_tokens": {"from": "catalog"}}});
    let request = select_request();
    let answer: SelectAnswer = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(check_answer(&request, &answer), Ok(()));
    assert_eq!(serde_json::to_value(&answer).unwrap(), raw);
    for (field, different_number) in [("context_window", 95_000), ("max_output_tokens", 7_999)] {
        let mut different = raw.clone();
        different[field] = json!(different_number);
        let answer: SelectAnswer = serde_json::from_value(different).unwrap();
        assert_eq!(
            check_answer(&request, &answer),
            Err(AnswerProblem::LimitMismatch { field })
        );
    }

    let partial = answer.with_limits(
        ResolvedLimits::new().with_context_tokens(96_000, LimitSource::new(LimitFrom::Catalog)),
    );
    assert_eq!(check_answer(&request, &partial), Ok(()));
}

#[test]
fn resolved_limits_declared_group_requires_limits_on_select() {
    assert_eq!(RESOLVED_LIMITS, "resolved_limits");
    assert!(KNOWN.contains(&RESOLVED_LIMITS));
    let describe = RoleDescribe::new(vec![], false).with_capability(RESOLVED_LIMITS);
    assert_eq!(check_describe(&describe), Ok(()));

    let request = select_request();
    let answer: SelectAnswer = serde_json::from_value(select_wire()).unwrap();
    assert_eq!(
        check_answer_serving(&request, &answer, &[] as &[&str]),
        Ok(())
    );
    assert_eq!(
        check_answer_serving(&request, &answer, &describe.capabilities),
        Err("resolved_limits requires limits".into())
    );
    let answer = answer.with_limits(ResolvedLimits::new());
    assert_eq!(
        check_answer_serving(&request, &answer, &describe.capabilities),
        Ok(())
    );
}

#[test]
fn resolved_limits_catalog_placeholder_boundaries() {
    assert!(!catalog_output_known(None, None));
    assert!(!catalog_output_known(None, Some(96_000)));
    assert!(catalog_output_known(Some(95_999), Some(96_000)));
    assert!(!catalog_output_known(Some(96_000), Some(96_000)));
    assert!(!catalog_output_known(Some(96_001), Some(96_000)));
    assert!(catalog_output_known(Some(96_000), None));
}
