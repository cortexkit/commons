use super::*;

const CASE: &str = "head_choices_absent_program";

#[tokio::test]
async fn absent_program_passes_and_gates_on_group_hook_and_said_reason() {
    let report = run_suite(&FakeSubject::new(Defects::default())).await;
    assert_eq!(report.outcome(CASE), Some(&CheckOutcome::Passed));
    for (subject, reason) in [
        (
            FakeSubject::without_extensions(Defects::default()),
            "head_choices",
        ),
        (
            FakeSubject::new(Defects {
                runner_serves_unsupported: true,
                ..Defects::default()
            }),
            "configure_runner_serves",
        ),
        (
            FakeSubject::new(Defects {
                extension: Some("head_choices_says_nothing"),
                ..Defects::default()
            }),
            "doesn't say why",
        ),
    ] {
        let report = run_suite(&subject).await;
        assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
        assert!(
            matches!(report.outcome(CASE), Some(CheckOutcome::NotApplicable { reason: seen }) if seen.contains(reason)),
            "{:?}",
            report.outcome(CASE)
        );
    }
}

#[tokio::test]
async fn absent_program_faulty_routers_fail_by_name() {
    for fault in [
        CASE,
        "head_choices_absent_any",
        "head_choices_absent_order",
        "head_choices_absent_unknown_word",
    ] {
        let report = run_suite(&FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        }))
        .await;
        assert_eq!(report.failing(), [CASE], "{fault}: {}", report.render());
    }
}
