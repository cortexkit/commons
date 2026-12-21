use cortexkit_role_routing::{
    report::Usage,
    service_tier::{check_chosen, fallback, ServiceTier},
};
use serde_json::Value;

#[test]
fn every_explicit_choice_matches_the_shared_fallback_table() {
    let rows: Value = serde_json::from_str(include_str!(
        "../test-vectors/service-tier-v1/provider-levels.json"
    ))
    .unwrap();
    assert_eq!(rows["fallback"].as_object().unwrap().len(), 6);
    for &requested in ServiceTier::ALL {
        let expected: Vec<ServiceTier> =
            serde_json::from_value(rows["fallback"][requested.as_str()].clone()).unwrap();
        assert_eq!(fallback(requested).collect::<Vec<_>>(), expected);
        for &chosen in ServiceTier::ALL {
            assert_eq!(
                check_chosen(Some(requested), Some(chosen.as_str())),
                expected.contains(&chosen),
                "{requested:?} → {chosen:?}"
            );
        }
    }
    for row in rows["usage"].as_array().unwrap() {
        let usage: Usage = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(usage.check_service_tier(), Ok(()));
        assert_eq!(serde_json::to_value(usage).unwrap(), *row);
    }
}
