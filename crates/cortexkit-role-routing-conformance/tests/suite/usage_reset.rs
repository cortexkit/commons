use super::*;

const CASE: &str = "continue_offer_after_usage_reset";

#[tokio::test]
async fn usage_reset_passes_routers_with_and_without_saved_resets() {
    for uses_saved_resets in [false, true] {
        let mut subject = FakeSubject::new(Defects::default());
        subject.uses_saved_resets = uses_saved_resets;
        let report = run_suite(&subject).await;
        assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
        assert_eq!(report.outcome(CASE), Some(&CheckOutcome::Passed));
    }
}

#[tokio::test]
async fn usage_reset_needs_the_reading_hook() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.usage_reading_hook = false;
    let report = run_suite(&subject).await;
    assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
    assert!(matches!(
        report.outcome(CASE),
        Some(CheckOutcome::NotApplicable { reason }) if reason.contains("configure_usage_reading")
    ));
}

#[tokio::test]
async fn usage_reset_faulty_routers_fail_by_name() {
    for (fault, because) in [
        (
            "usage_reset_trusts_older_reading",
            "a reading older than the refusal does not prove a reset",
        ),
        (
            "usage_reset_trusts_near_limit",
            "a later reading just below the limit does not prove a reset",
        ),
    ] {
        breaks(
            Defects {
                extension: Some(fault),
                ..Defects::default()
            },
            CASE,
            because,
        )
        .await;
    }
}
