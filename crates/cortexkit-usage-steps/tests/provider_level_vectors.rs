use cortexkit_usage_steps::StepRow;
use serde_json::Value;

#[test]
fn step_rows_keep_requested_and_reported_service_levels_distinct() {
    let rows: Value = serde_json::from_str(include_str!(
        "../test-vectors/service-tier-v1/provider-levels.json"
    ))
    .unwrap();
    let template: Value = serde_json::from_str(include_str!(
        "../test-vectors/usage-steps-v1/read/row-every-member.json"
    ))
    .unwrap();
    let examples = rows["usage"].as_array().unwrap();
    assert_eq!(examples.len(), 6);
    for usage in examples {
        let mut raw = template.clone();
        raw.as_object_mut()
            .unwrap()
            .extend(usage.as_object().unwrap().clone());
        assert_eq!(StepRow::check_closed(&raw), Ok(()));
        let row: StepRow = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(serde_json::to_value(row).unwrap(), raw);
    }
}
