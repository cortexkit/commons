use cortexkit_role_llm_runner::{
    capabilities,
    describe::check_describe,
    service_tier::{check_send_for_provider, ServiceTier, ServiceTierUsage, TierProblem},
    REQUIRED_OPS,
};
use serde_json::{json, Value};

#[test]
fn provider_examples_require_the_actual_account_provider_and_wire() {
    let rows: Value = serde_json::from_str(include_str!(
        "../test-vectors/service-tier-v1/provider-levels.json"
    ))
    .unwrap();
    let mut ops = REQUIRED_OPS.to_vec();
    ops.push(cortexkit_role_llm_runner::ops::SESSION_SEND);
    let mut raw = json!({
        "majors": [{"version": "llm-runner/v1", "stability": "stable", "ops": ops}],
        "implementation_version": "example", "capabilities": [capabilities::SERVICE_TIER],
        "session_capabilities_from": "baseline", "service_tiers": rows["service_tiers"],
    });
    let check = |raw: &Value, provider: &str, wire: &str, tier: ServiceTier| {
        check_send_for_provider(
            Some(tier),
            None,
            provider,
            wire,
            &check_describe(raw).unwrap(),
        )
    };
    let wire = "openai.responses";
    let provider = "example-direct";
    let fast = ServiceTier::Fast;
    let unsupported = Err(TierProblem::UnsupportedTier);
    assert_eq!(check(&raw, provider, wire, fast), Ok(fast));
    for level in ServiceTier::ALL.iter().filter(|t| t.is_exact_only()) {
        assert_eq!(check(&raw, provider, wire, *level), unsupported);
    }
    raw["service_tiers_by_provider"] = json!({});
    assert_eq!(check(&raw, provider, wire, fast), unsupported);
    raw["service_tiers_by_provider"] = rows["service_tiers_by_provider"].clone();
    let cases: Vec<(String, String, ServiceTier, bool)> =
        serde_json::from_value(rows["admit"].clone()).unwrap();
    assert_eq!(cases.len(), 9);
    for (provider, wire, tier, admitted) in cases {
        assert_eq!(
            check(&raw, &provider, &wire, tier),
            if admitted { Ok(tier) } else { unsupported },
            "{provider} {wire} {tier:?}"
        );
    }
    for row in rows["usage"].as_array().unwrap() {
        let usage: ServiceTierUsage = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(usage.check(), Ok(()));
        assert_eq!(serde_json::to_value(usage).unwrap(), *row);
    }
}
