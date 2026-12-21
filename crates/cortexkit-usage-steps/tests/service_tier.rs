use cortexkit_role_llm_runner::service_tier::ServiceTier;
use cortexkit_usage_steps::{NotClosed, StepRow};
use serde_json::{json, Value};

#[test]
fn service_tier_row_producer_spellings_do_not_drift_from_runner() {
    let expected: Vec<_> = ServiceTier::ALL
        .iter()
        .filter(|tier| !tier.is_standard())
        .map(|tier| tier.as_str())
        .collect();
    assert_eq!(StepRow::SERVICE_TIER_APPLIED_LEVELS, expected);
    assert_eq!(
        StepRow::SERVICE_TIER_APPLIED_LEVELS,
        ["fast", "ultrafast", "priority", "flex", "spot"]
    );
    let raw: Value = serde_json::from_str(include_str!(
        "../test-vectors/usage-steps-v1/read/row-every-member.json"
    ))
    .unwrap();
    let legacy: StepRow = serde_json::from_value(raw.clone()).unwrap();
    for spelling in expected {
        let produced = legacy
            .clone()
            .with_service_tier_applied(spelling)
            .with_service_tier_served("provider-special");
        let mut expected = raw.clone();
        expected["service_tier_applied"] = json!(spelling);
        expected["service_tier_served"] = json!("provider-special");
        assert_eq!(serde_json::to_value(produced).unwrap(), expected);
        assert_eq!(StepRow::check_closed(&expected), Ok(()));
        let decoded: StepRow = serde_json::from_value(expected.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
    }
}

#[test]
fn service_tier_row_reader_keeps_unknown_levels_but_producers_refuse_them() {
    let mut raw: Value = serde_json::from_str(include_str!(
        "../test-vectors/usage-steps-v1/read/row-every-member.json"
    ))
    .unwrap();
    raw["service_tier_applied"] = json!("future-tier");
    raw["service_tier_served"] = json!("provider-special");
    let row: StepRow = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(serde_json::to_value(row).unwrap(), raw);
    for bad in [
        json!("future-tier"),
        json!("standard"),
        json!("Priority"),
        json!("flex "),
        json!(["spot"]),
        Value::Null,
    ] {
        raw["service_tier_applied"] = bad;
        assert!(
            matches!(
                StepRow::check_closed(&raw),
                Err(NotClosed::InvalidServiceTier)
            ),
            "{raw}"
        );
    }
}

#[test]
fn service_tier_rows_preserve_legacy_bytes_and_truthful_usage_samples() {
    let legacy = include_str!("../test-vectors/usage-steps-v1/read/row-every-member.json").trim();
    let row: StepRow = serde_json::from_str(legacy).unwrap();
    assert_eq!(serde_json::to_string(&row).unwrap(), legacy);
    assert_eq!(
        serde_json::to_string(
            &row.clone()
                .with_service_tier_applied(ServiceTier::Standard.as_str())
        )
        .unwrap(),
        legacy
    );
    let samples: Value =
        serde_json::from_str(include_str!("../test-vectors/service-tier-v1/cases.json")).unwrap();
    for usage in samples["usage"].as_array().unwrap() {
        let mut raw = serde_json::to_value(&row).unwrap();
        raw.as_object_mut()
            .unwrap()
            .extend(usage.as_object().unwrap().clone());
        let decoded: StepRow = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(StepRow::check_closed(&raw), Ok(()));
        assert_eq!(serde_json::to_value(decoded).unwrap(), raw);
    }
}
