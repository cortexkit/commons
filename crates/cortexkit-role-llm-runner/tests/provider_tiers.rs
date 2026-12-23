use cortexkit_role_llm_runner::{
    capabilities,
    describe::{check_describe, DescribeProblem, Major, RoleDescribe},
    head_selection::{
        check_plan, check_plan_for_provider, check_send_tier, check_send_tier_for_provider,
        PlanModel, PlanModelProblem,
    },
    ops,
    service_tier::{
        check_send_for_provider, support_for_provider, ProviderServiceTiers, Served, ServiceTier,
        ServiceTiers, Support, TierProblem,
    },
    REQUIRED_OPS,
};
use serde_json::{json, Value};

use ServiceTier::{Fast, Standard, Ultrafast};
use TierProblem::{RunTierFixed, UnsupportedTier};

const WIRE: &str = "openai.responses";
const OTHER_WIRE: &str = "openai.chat_completions";

fn wire_tiers(levels: Vec<ServiceTier>, served: Served) -> ServiceTiers {
    [(WIRE.into(), Support::new(levels, served))].into()
}

fn legacy_description() -> RoleDescribe {
    let ops = REQUIRED_OPS
        .iter()
        .copied()
        .chain([ops::SESSION_HEAD, ops::SESSION_SEND])
        .map(str::to_owned)
        .collect();
    RoleDescribe::new(vec![Major::new("llm-runner/v1", ops, "stable")], "test")
        .with_session_capabilities_from("baseline")
        .with_capabilities(
            [
                capabilities::HEAD_SELECTION,
                capabilities::PLANS,
                capabilities::SERVICE_TIER,
            ]
            .map(str::to_owned)
            .to_vec(),
        )
        .with_service_tiers(wire_tiers(vec![Fast, Ultrafast], Served::Unknown))
}

fn provider_description() -> RoleDescribe {
    let tiers: ProviderServiceTiers = [
        ("direct".into(), wire_tiers(vec![Fast], Served::Reported)),
        (
            "gateway".into(),
            wire_tiers(vec![Ultrafast], Served::Unknown),
        ),
        ("empty".into(), ServiceTiers::new()),
    ]
    .into();
    let raw =
        serde_json::to_value(legacy_description().with_service_tiers_by_provider(tiers)).unwrap();
    check_describe(&raw).unwrap()
}

fn check_description_problem(raw: &Value, problem: &str) {
    assert_eq!(
        check_describe(raw),
        Err(vec![DescribeProblem::Undecodable(problem.into())]),
        "{raw}"
    );
}

#[test]
fn provider_tiers_discovery_requires_the_group_and_legacy_map() {
    let legacy = legacy_description();
    let raw = serde_json::to_value(&legacy).unwrap();
    assert!(raw.get("service_tiers_by_provider").is_none());
    assert_eq!(check_describe(&raw), Ok(legacy));

    let description = provider_description().with_service_tiers(ServiceTiers::new());
    let mut raw = serde_json::to_value(&description).unwrap();
    assert_eq!(
        raw["service_tiers_by_provider"],
        json!({
            "direct": {WIRE: {"levels": ["fast"], "served": "reported"}},
            "gateway": {WIRE: {"levels": ["ultrafast"], "served": "unknown"}},
            "empty": {}
        })
    );
    assert_eq!(check_describe(&raw), Ok(description.clone()));
    assert_eq!(
        check_send_for_provider(Some(Fast), None, "direct", WIRE, &description),
        Ok(Fast)
    );

    raw.as_object_mut().unwrap().remove("service_tiers");
    check_description_problem(&raw, "service_tiers_missing");
    raw["service_tiers"] = json!({});
    raw["capabilities"] = json!([capabilities::HEAD_SELECTION, capabilities::PLANS]);
    check_description_problem(&raw, "service_tiers_by_provider_undeclared");
    raw["service_tiers_by_provider"] = json!({});
    check_description_problem(&raw, "service_tiers_by_provider_undeclared");
}

#[test]
fn provider_tiers_null_must_not_restore_wire_only_support() {
    let mut raw = serde_json::to_value(legacy_description()).unwrap();
    let legacy = check_describe(&raw).unwrap();
    assert_eq!(
        check_send_for_provider(Some(Fast), None, "missing", WIRE, &legacy),
        Ok(Fast)
    );
    raw["service_tiers_by_provider"] = json!({});
    let empty = check_describe(&raw).unwrap();
    assert_eq!(
        check_send_for_provider(Some(Fast), None, "missing", WIRE, &empty),
        Err(TierProblem::UnsupportedTier)
    );
    raw["service_tiers_by_provider"] = Value::Null;
    assert!(check_describe(&raw).is_err());
    assert!(serde_json::from_value::<RoleDescribe>(raw).is_err());
}

#[test]
fn provider_tiers_discovery_rejects_malformed_declarations() {
    let mut raw = serde_json::to_value(legacy_description()).unwrap();
    for (wire, levels, reason) in [
        ("other.responses", json!(["fast"]), "unknown_wire_api"),
        (WIRE, json!([]), "empty_levels"),
        (WIRE, json!(["standard"]), "standard_implied"),
        (
            WIRE,
            json!(["fast", "ultrafast", "fast"]),
            "duplicate_level",
        ),
    ] {
        raw["service_tiers_by_provider"] =
            json!({"direct": {wire: {"levels": levels, "served": "reported"}}});
        check_description_problem(&raw, &format!("service_tiers_by_provider_{reason}"));
    }
    for malformed in [
        json!([]),
        json!({"direct": null}),
        json!({"direct": {WIRE: {"levels": ["fast"]}}}),
        json!({"direct": {WIRE: {"levels": ["fast"], "served": "maybe"}}}),
        json!({"direct": {WIRE: {"levels": ["future"], "served": "reported"}}}),
    ] {
        raw["service_tiers_by_provider"] = malformed;
        assert!(check_describe(&raw).is_err(), "{raw}");
    }
    for provider in ["", "UPPER", "-direct", "a/b", "a b", "aé", &"a".repeat(65)] {
        raw["service_tiers_by_provider"] = json!({provider: {}});
        check_description_problem(&raw, "service_tiers_by_provider_invalid_provider");
    }

    let max_len = format!("a9._-{}", "z".repeat(59));
    for provider in [max_len.as_str(), "302ai"] {
        raw["service_tiers_by_provider"] = json!({provider: {}});
        assert!(check_describe(&raw).is_ok(), "{provider}");
    }
    raw["service_tiers_by_provider"] = Value::Object(
        (0..1_024)
            .map(|i| (format!("provider-{i}"), json!({})))
            .collect(),
    );
    assert!(check_describe(&raw).is_ok());
    raw["service_tiers_by_provider"]["overflow"] = json!({});
    check_description_problem(&raw, "service_tiers_by_provider_too_many_providers");
}

#[test]
fn provider_tiers_use_only_the_exact_account_and_wire() {
    let describe = provider_description();
    for (provider, wire, support) in [
        (
            "direct",
            WIRE,
            Some(Support::new(vec![Fast], Served::Reported)),
        ),
        (
            "gateway",
            WIRE,
            Some(Support::new(vec![Ultrafast], Served::Unknown)),
        ),
        ("", WIRE, None),
        ("Direct", WIRE, None),
        ("catalog", WIRE, None),
        ("unlisted-gateway", WIRE, None),
        ("empty", WIRE, None),
        ("direct", OTHER_WIRE, None),
    ] {
        assert_eq!(
            support_for_provider(&describe, provider, wire),
            support.as_ref()
        );
        for requested in [None, Some(Standard), Some(Fast), Some(Ultrafast)] {
            let effective = requested.unwrap_or_default();
            let expected = if effective == Standard
                || support
                    .as_ref()
                    .is_some_and(|s| s.levels.contains(&effective))
            {
                Ok(effective)
            } else {
                Err(UnsupportedTier)
            };
            assert_eq!(
                check_send_for_provider(requested, None, provider, wire, &describe),
                expected,
                "{provider:?}, {wire}, {requested:?}"
            );
        }
    }
}

#[test]
fn provider_tiers_distinguish_omitted_empty_and_undeclared_maps() {
    let legacy = legacy_description();
    assert_eq!(
        support_for_provider(&legacy, "", WIRE),
        legacy.service_tiers.as_ref().unwrap().get(WIRE)
    );
    for tier in [Fast, Ultrafast] {
        assert_eq!(
            check_send_for_provider(Some(tier), None, "", WIRE, &legacy),
            Ok(tier)
        );
        assert_eq!(
            check_send_tier(Some(tier), None, None, WIRE, &legacy),
            Ok(tier)
        );
    }

    let empty = legacy.with_service_tiers_by_provider(ProviderServiceTiers::new());
    let raw = serde_json::to_value(empty).unwrap();
    assert_eq!(raw["service_tiers_by_provider"], json!({}));
    let empty = check_describe(&raw).unwrap();
    let mut undeclared = provider_description();
    undeclared
        .capabilities
        .retain(|cap| cap != capabilities::SERVICE_TIER);
    let mut missing_legacy = provider_description();
    missing_legacy.service_tiers = None;
    for describe in [&empty, &undeclared, &missing_legacy] {
        assert_eq!(support_for_provider(describe, "direct", WIRE), None);
        assert_eq!(
            check_send_for_provider(Some(Fast), None, "direct", WIRE, describe),
            Err(UnsupportedTier)
        );
        assert_eq!(
            check_send_for_provider(Some(Standard), None, "direct", WIRE, describe),
            Ok(Standard)
        );
    }
}

#[test]
fn provider_tiers_joins_inherit_the_exact_running_tier() {
    let describe = provider_description();
    for (provider, requested, running, expected) in [
        ("gateway", None, Ultrafast, Ok(Ultrafast)),
        ("gateway", Some(Ultrafast), Ultrafast, Ok(Ultrafast)),
        ("gateway", Some(Fast), Ultrafast, Err(RunTierFixed)),
        ("gateway", Some(Standard), Ultrafast, Err(RunTierFixed)),
        ("gateway", Some(Ultrafast), Standard, Err(RunTierFixed)),
        ("gateway", None, Fast, Err(UnsupportedTier)),
        ("missing", Some(Fast), Ultrafast, Err(RunTierFixed)),
        ("missing", None, Ultrafast, Err(UnsupportedTier)),
        ("missing", None, Standard, Ok(Standard)),
    ] {
        assert_eq!(
            check_send_for_provider(requested, Some(running), provider, WIRE, &describe),
            expected,
            "{provider}, {requested:?}, {running:?}"
        );
    }
}

#[test]
fn provider_tiers_plan_checks_the_model_provider_or_resolved_account() {
    let describe = provider_description();
    let model = PlanModel::new("direct", "model").with_service_tier(Fast);
    let plan = json!({"model": &model});
    assert_eq!(
        check_plan(&plan, &describe, |_| Some(WIRE.into())),
        Ok(Some(model))
    );
    assert_eq!(
        check_plan_for_provider(&plan, &describe, |_| Some(("gateway".into(), WIRE.into()))),
        Err(PlanModelProblem::UnsupportedTier)
    );
    let catalog = PlanModel::new("catalog", "model").with_service_tier(Ultrafast);
    let plan = json!({"model": &catalog});
    assert_eq!(
        check_plan(&plan, &describe, |_| Some(WIRE.into())),
        Err(PlanModelProblem::UnsupportedTier)
    );
    assert_eq!(
        check_plan_for_provider(&plan, &describe, |requested| {
            assert_eq!(requested.provider, "catalog");
            Some(("gateway".into(), WIRE.into()))
        }),
        Ok(Some(catalog))
    );
    assert_eq!(
        check_plan_for_provider(&plan, &describe, |_| Some((
            "gateway".into(),
            OTHER_WIRE.into()
        ))),
        Err(PlanModelProblem::UnsupportedTier)
    );
    assert_eq!(
        check_plan_for_provider(&plan, &describe, |_| None),
        Err(PlanModelProblem::UnsupportedModel)
    );

    let standard = PlanModel::new("catalog", "model").with_service_tier(Standard);
    let plan = json!({"model": &standard});
    let accepted = check_plan_for_provider(&plan, &describe, |_| Some(("".into(), WIRE.into())))
        .unwrap()
        .unwrap();
    assert_eq!(accepted.service_tier, Some(Standard));
}

#[test]
fn provider_tiers_send_checks_the_plan_provider_or_explicit_account() {
    let describe = provider_description();
    let plan = PlanModel::new("direct", "model").with_service_tier(Fast);
    assert_eq!(
        check_send_tier(None, None, Some(&plan), WIRE, &describe),
        Ok(Fast)
    );
    assert_eq!(
        check_send_tier(Some(Fast), None, None, WIRE, &describe),
        Err(UnsupportedTier)
    );
    assert_eq!(
        check_send_tier_for_provider(Some(Fast), None, None, "direct", WIRE, &describe),
        Ok(Fast)
    );
    assert_eq!(
        check_send_tier_for_provider(None, None, Some(&plan), "gateway", WIRE, &describe),
        Err(UnsupportedTier)
    );
    assert_eq!(
        check_send_tier_for_provider(
            Some(Standard),
            None,
            Some(&plan),
            "missing",
            WIRE,
            &describe
        ),
        Ok(Standard)
    );
    assert_eq!(
        check_send_tier_for_provider(
            None,
            Some(Ultrafast),
            Some(&plan),
            "gateway",
            WIRE,
            &describe
        ),
        Ok(Ultrafast)
    );
}
