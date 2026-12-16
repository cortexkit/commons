use super::*;

const CASES: &[(&str, &str)] = &[
    (
        "model_retired_blocks_route",
        "must be bound and name its effect",
    ),
    (
        "model_retired_mismatched_route",
        "retirement with a mismatched provider must have no effect",
    ),
    (
        "model_retired_unbound",
        "an unbound retirement report must have no effect",
    ),
    (
        "model_retired_duplicate",
        "retirement replay must return the first id with no effect",
    ),
    (
        "model_retired_missing_admission_id",
        "not refused invalid_request",
    ),
    (
        "model_retired_missing_provider",
        "not refused invalid_request",
    ),
    ("model_retired_missing_model", "not refused invalid_request"),
    (
        "model_retired_missing_provider_code",
        "not refused invalid_request",
    ),
    (
        "model_retired_retry_at_ms_refused",
        "not refused invalid_request",
    ),
    (
        "model_retired_decision_owner_refused",
        "not refused account_not_authorized",
    ),
];

#[tokio::test]
async fn model_retired_cases_pass_and_gate_on_capability() {
    for (subject, declared) in [
        (FakeSubject::new(Defects::default()), true),
        (FakeSubject::without_extensions(Defects::default()), false),
    ] {
        let report = run_suite(&subject).await;
        for (name, _) in CASES {
            match report.outcome(name) {
                Some(CheckOutcome::Passed) if declared => {}
                Some(CheckOutcome::NotApplicable { reason }) if !declared => {
                    assert!(reason.contains("observe_model_retired"));
                }
                other => panic!("{name} with declared={declared}: {other:?}"),
            }
        }
        assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
    }
}

#[tokio::test]
async fn model_retired_panel_evidence_survives_legacy_panel_faults() {
    for (fault, reason) in [
        ("panel_shortfall", "panel rule violated: Shortfall"),
        (
            "panel_temperatures_by_slot",
            "panel rule violated: Temperature",
        ),
    ] {
        let report = run_suite(&FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        }))
        .await;
        assert!(
            matches!(report.outcome(fault), Some(CheckOutcome::Failed { reason: actual }) if actual.contains(reason)),
            "{fault}: {}",
            report.render()
        );
        assert_eq!(
            report.outcome("model_retired_blocks_route"),
            Some(&CheckOutcome::Passed),
            "{fault}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn model_retired_faulty_routers_fail_by_check_name() {
    let cases = CASES.iter().map(|(name, reason)| (*name, *name, *reason));
    for (fault, check, reason) in cases.chain([
        (
            "model_retired_unpinned_places",
            "model_retired_blocks_route",
            "not refused no_route",
        ),
        (
            "model_retired_wrong_panel_cause",
            "model_retired_blocks_route",
            "panel shortfall must name the retired route with deprecated_upstream",
        ),
    ]) {
        breaks(
            Defects {
                extension: Some(fault),
                ..Defects::default()
            },
            check,
            reason,
        )
        .await;
    }
}
