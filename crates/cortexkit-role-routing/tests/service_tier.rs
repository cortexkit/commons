use cortexkit_role_routing::{
    capabilities,
    panel::{parse_select_panel_request_serving, SelectPanelRequest},
    report::{parse_report_request, Outcome, ReportAnswer, ReportRequest, Usage},
    select::{
        check_answer, parse_select_request_serving, AnswerProblem, Requirements, RouteRef,
        RunnerRef, SelectAnswer, SelectRequest,
    },
    service_tier::{self, ServiceTier},
};
use serde_json::{json, Value};

const LEVELS: [(ServiceTier, &str, bool); 6] = [
    (ServiceTier::Standard, "standard", false),
    (ServiceTier::Fast, "fast", false),
    (ServiceTier::Ultrafast, "ultrafast", false),
    (ServiceTier::Priority, "priority", true),
    (ServiceTier::Flex, "flex", true),
    (ServiceTier::Spot, "spot", true),
];

#[test]
fn service_tier_spellings_and_wire_apis_do_not_drift_from_runner() {
    use cortexkit_role_llm_runner::service_tier::{self as runner, ServiceTier as RunnerTier};
    assert_eq!(ServiceTier::ALL, LEVELS.map(|(tier, _, _)| tier));
    assert_eq!(RunnerTier::ALL.len(), LEVELS.len());
    for ((local, spelling, exact), &runner_tier) in LEVELS.into_iter().zip(RunnerTier::ALL) {
        let value = json!(spelling);
        assert_eq!(local.as_str(), spelling);
        assert_eq!(runner_tier.as_str(), spelling);
        assert_eq!(ServiceTier::parse(spelling), Some(local));
        assert_eq!(RunnerTier::parse(spelling), Some(runner_tier));
        assert_eq!(local.is_exact_only(), exact);
        assert_eq!(runner_tier.is_exact_only(), exact);
        assert_eq!(serde_json::to_value(local).unwrap(), value);
        assert_eq!(serde_json::to_value(runner_tier).unwrap(), value);
        assert_eq!(
            serde_json::from_value::<ServiceTier>(value.clone()).unwrap(),
            local
        );
        assert_eq!(
            serde_json::from_value::<RunnerTier>(value).unwrap(),
            runner_tier
        );
        let nonstandard = spelling != "standard";
        assert_eq!(
            service_tier::check_applied(Some(spelling)).is_ok(),
            nonstandard
        );
        assert_eq!(runner::check_applied(Some(spelling)).is_ok(), nonstandard);
    }
    assert_eq!(
        runner::WIRE_APIS,
        cortexkit_role_routing::spellings::WIRE_APIS
    );
}

#[test]
fn service_tier_unknown_request_is_refused_by_name_not_as_a_decode_error() {
    let caps = &[capabilities::SERVICE_TIER];
    for bad in [
        json!("future-tier"),
        json!("Priority"),
        json!("flex "),
        json!(" SPOT"),
        json!(""),
        json!(42),
        json!(true),
        json!(["priority"]),
        json!({"level":"spot"}),
    ] {
        let select = json!({"consumer":"summary","requirements":{"iq":50},"service_tier":bad});
        let panel = json!({"class":"audit","consumer":"summary","service_tier":bad});
        for refusal in [
            parse_select_request_serving(&select, caps).unwrap_err(),
            parse_select_panel_request_serving(&panel, caps).unwrap_err(),
        ] {
            assert_eq!(refusal.code.as_str(), "invalid_request", "{bad}");
            assert_eq!(
                serde_json::to_value(refusal.detail).unwrap(),
                json!({"field":"service_tier","reason":"unsupported_tier"}),
                "{bad}"
            );
        }
        assert!(
            serde_json::from_value::<ServiceTier>(bad.clone()).is_err(),
            "{bad}"
        );
        for error in [
            serde_json::from_value::<SelectRequest>(select).unwrap_err(),
            serde_json::from_value::<SelectPanelRequest>(panel).unwrap_err(),
        ] {
            let error = error.to_string();
            assert!(
                error.contains("service_tier") && error.contains("unsupported_tier"),
                "{error}"
            );
        }
    }
}

#[test]
fn service_tier_select_and_panel_round_trip_exact_spellings() {
    let caps = &[capabilities::SERVICE_TIER];
    for (tier, spelling, _) in LEVELS {
        let select = json!({"consumer":"summary","requirements":{"iq":50},"service_tier":spelling});
        let panel = json!({"class":"audit","consumer":"summary","service_tier":spelling});
        let selected = parse_select_request_serving(&select, caps).unwrap();
        let panel_selected = parse_select_panel_request_serving(&panel, caps).unwrap();
        assert_eq!(selected.service_tier, Some(tier));
        assert_eq!(panel_selected.service_tier, Some(tier));
        assert_eq!(serde_json::to_value(selected).unwrap(), select);
        assert_eq!(serde_json::to_value(panel_selected).unwrap(), panel);
    }
}

#[test]
fn service_tier_reports_and_decisions_preserve_unknown_record_levels() {
    let raw = json!({"decision_id":"d","outcome":"completed","usage":{"service_tier_applied":"future-tier","service_tier_served":"provider-special"}});
    let report = parse_report_request(&raw).unwrap();
    assert_eq!(
        report.usage.as_ref().unwrap().check_service_tier(),
        Err("unsupported_tier")
    );
    assert_eq!(serde_json::to_value(report).unwrap(), raw);
    let route = RouteRef::new("p", "m");
    let mut raw = serde_json::to_value(SelectAnswer::new(
        "d",
        route.clone(),
        RunnerRef::new("r", route),
        100,
        10,
        1,
        "ok",
    ))
    .unwrap();
    raw["service_tier_chosen"] = json!("future-tier");
    let decision: SelectAnswer = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(decision).unwrap(), raw);
}

#[test]
fn service_tier_select_requires_discovery_and_records_fallback() {
    let params = json!({"consumer":"summary","requirements":{"iq":50},"service_tier":"ultrafast"});
    assert!(parse_select_request_serving::<&str>(&params, &[]).is_err());
    let request = parse_select_request_serving(&params, &[capabilities::SERVICE_TIER]).unwrap();
    let route = RouteRef::new("p", "m");
    let answer = SelectAnswer::new(
        "d",
        route.clone(),
        RunnerRef::new("r", route),
        100,
        10,
        1,
        "ok",
    );
    assert!(check_answer(&request, &answer).is_err());
    for chosen in [
        ServiceTier::Ultrafast,
        ServiceTier::Fast,
        ServiceTier::Standard,
    ] {
        let answer = answer.clone().with_service_tier_chosen(chosen);
        assert!(check_answer(&request, &answer).is_ok());
        assert_eq!(
            serde_json::to_value(answer).unwrap()["service_tier_chosen"],
            json!(chosen)
        );
    }
    // A requested standard tier caps the answer, so fast is an upgrade.
    let standard = SelectRequest::new("summary", Requirements::iq(50))
        .with_service_tier(ServiceTier::Standard);
    assert!(check_answer(
        &standard,
        &answer.clone().with_service_tier_chosen(ServiceTier::Fast)
    )
    .is_err());
    // Without a requested tier there is no cap: the router's tier settings may
    // choose fast.
    let untiered = SelectRequest::new("summary", Requirements::iq(50));
    assert!(check_answer(
        &untiered,
        &answer.with_service_tier_chosen(ServiceTier::Fast)
    )
    .is_ok());
}

#[test]
fn service_tier_chosen_matches_the_explicit_eligibility_matrix() {
    use ServiceTier::{Fast, Flex, Priority, Spot, Standard, Ultrafast};

    // Both axes are Standard, Fast, Ultrafast, Priority, Flex, Spot.
    let allowed = [
        [true, false, false, false, false, false],
        [true, true, false, false, false, false],
        [true, true, true, false, false, false],
        [false, false, false, true, false, false],
        [false, false, false, false, true, false],
        [false, false, false, false, false, true],
    ];
    let attempt_order: [&[ServiceTier]; 6] = [
        &[Standard],
        &[Fast, Standard],
        &[Ultrafast, Fast, Standard],
        &[Priority],
        &[Flex],
        &[Spot],
    ];
    let route = RouteRef::new("p", "m");
    let answer = SelectAnswer::new(
        "d",
        route.clone(),
        RunnerRef::new("r", route),
        100,
        10,
        1,
        "ok",
    );
    let untiered = SelectRequest::new("summary", Requirements::iq(50));
    for (row, (requested, _, _)) in LEVELS.into_iter().enumerate() {
        let request = untiered.clone().with_service_tier(requested);
        assert_eq!(
            service_tier::fallback(requested).collect::<Vec<_>>(),
            attempt_order[row]
        );
        for (col, (chosen, spelling, _)) in LEVELS.into_iter().enumerate() {
            let expected = allowed[row][col];
            assert_eq!(
                service_tier::check_chosen(Some(requested), Some(spelling)),
                expected,
                "{requested:?} -> {chosen:?}"
            );
            assert_eq!(
                check_answer(&request, &answer.clone().with_service_tier_chosen(chosen)),
                if expected {
                    Ok(())
                } else {
                    Err(AnswerProblem::ServiceTier)
                },
                "{requested:?} -> {chosen:?}"
            );
        }
        assert!(!service_tier::check_chosen(Some(requested), None));
        assert!(!service_tier::check_chosen(
            Some(requested),
            Some("future-tier")
        ));
        assert_eq!(
            check_answer(&request, &answer),
            Err(AnswerProblem::ServiceTier)
        );
    }
    assert_eq!(check_answer(&untiered, &answer), Ok(()));
    for (tier, spelling, _) in LEVELS {
        assert!(service_tier::check_chosen(None, Some(spelling)));
        assert_eq!(
            check_answer(&untiered, &answer.clone().with_service_tier_chosen(tier)),
            Ok(())
        );
    }
    let mut unknown = answer;
    unknown.service_tier_chosen = Some("future-tier".into());
    assert!(!service_tier::check_chosen(None, Some("future-tier")));
    assert_eq!(
        check_answer(&untiered, &unknown),
        Err(AnswerProblem::ServiceTier)
    );
}

#[test]
fn service_tier_report_usage_round_trips_without_changing_retry_identity() {
    for (tier, spelling, _) in LEVELS
        .into_iter()
        .filter(|(tier, _, _)| !tier.is_standard())
    {
        let usage = Usage::new()
            .with_service_tier_applied(tier)
            .with_service_tier_served("provider-special");
        assert_eq!(usage.check_service_tier(), Ok(()));
        let report = ReportRequest::new("d", Outcome::Completed).with_usage(usage);
        let wire = json!({"decision_id":"d","outcome":"completed","usage":{
            "service_tier_applied":spelling,"service_tier_served":"provider-special"}});
        assert_eq!(serde_json::to_value(&report).unwrap(), wire);
        assert_eq!(parse_report_request(&wire).unwrap(), report);

        // A repeat is identified by the decoded body, not omitted versus null fields.
        let mut retry = wire;
        retry["usage"]["input_tokens"] = Value::Null;
        assert_eq!(parse_report_request(&retry).unwrap(), report);
        let mut changed = retry;
        changed["usage"]["service_tier_applied"] = json!("standard");
        assert_ne!(parse_report_request(&changed).unwrap(), report);
    }
    let acknowledgement = json!({"decision_id":"d","report_id":"r","outcome":"completed"});
    let decoded: ReportAnswer = serde_json::from_value(acknowledgement.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), acknowledgement);
}

#[test]
fn service_tier_report_accepts_only_the_two_new_usage_members() {
    let samples: Value =
        serde_json::from_str(include_str!("../test-vectors/service-tier-v1/cases.json")).unwrap();
    for usage in samples["usage"].as_array().unwrap() {
        let params = json!({"decision_id":"d", "outcome":"completed", "usage":usage});
        let report = parse_report_request(&params).unwrap();
        assert_eq!(serde_json::to_value(report).unwrap(), params);
    }
    assert!(
        parse_report_request(&json!({"decision_id":"d","outcome":"completed",
        "usage":{"service_tier_applied":"fast","extra":true}}))
        .is_err()
    );
}

#[test]
fn service_tier_legacy_select_decision_and_report_bytes_are_pinned() {
    let select = SelectRequest::new("summary", Requirements::iq(50));
    assert_eq!(
        serde_json::to_string(&select).unwrap(),
        r#"{"consumer":"summary","requirements":{"iq":50}}"#
    );
    let route = RouteRef::new("p", "m");
    let answer = SelectAnswer::new(
        "d",
        route.clone(),
        RunnerRef::new("r", route),
        100,
        10,
        1,
        "ok",
    );
    assert_eq!(
        serde_json::to_string(&answer).unwrap(),
        r#"{"decision_id":"d","route":{"provider":"p","model":"m"},"runner":{"module":"r","model":{"provider":"p","model":"m"}},"context_window":100,"max_output_tokens":10,"expires_at_ms":1,"explanation":"ok"}"#
    );
    let report =
        ReportRequest::new("d", Outcome::Completed).with_usage(Usage::new().with_input_tokens(7));
    assert_eq!(
        serde_json::to_string(&report).unwrap(),
        r#"{"decision_id":"d","outcome":"completed","usage":{"input_tokens":7}}"#
    );
    let standard = Usage::new()
        .with_input_tokens(7)
        .with_service_tier_applied(ServiceTier::Standard);
    assert_eq!(
        serde_json::to_string(&standard).unwrap(),
        r#"{"input_tokens":7}"#
    );
}
