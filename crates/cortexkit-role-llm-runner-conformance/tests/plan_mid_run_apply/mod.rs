use super::*;

const CASE: &str = "plan_mid_run_apply_restart";

fn subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = note_subject(None);
    subject.rich_ui_stamp_group = true;
    subject.defects.plan_mid_run_apply_fixture = true;
    subject.defects.plan_mid_run_apply_declared = true;
    subject.defects.plan_mid_run_apply = defect;
    subject
}

#[tokio::test]
async fn plan_mid_run_apply_restart_passes_with_or_without_resend() {
    for mode in [None, Some("no_resend")] {
        let report = run(&subject(mode)).await;
        assert_eq!(
            report.outcome(CASE),
            Some(&CaseOutcome::Passed),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn plan_mid_run_apply_restart_passes_without_rich_ui_stamp_group() {
    let mut subject = subject(None);
    subject.rich_ui_stamp_group = false;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome(CASE),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn plan_mid_run_apply_restart_rejects_each_fault_by_name_and_reason() {
    for (mode, expected) in [
        (
            "apply_lost",
            "restart did not preserve the applied baseline",
        ),
        (
            "effective_lost",
            "restart did not preserve the applied baseline",
        ),
        (
            "old_surface",
            "step two was not sent on the applied tools and system text",
        ),
        (
            "retry_bytes_changed",
            "re-sent step two request 1 differs in bytes from its first attempt",
        ),
        (
            "stamp_moved",
            "assistant row from before the apply did not keep the old rich_ui stamp",
        ),
        (
            "late_stale_stamp",
            "assistant row from after the apply did not carry the new rich_ui stamp",
        ),
        (
            "start_restamped",
            "run_started did not keep the old rich_ui stamp",
        ),
    ] {
        let report = run(&subject(Some(mode))).await;
        assert_eq!(failed(&report, CASE), expected, "{mode}");
        assert_none_failed_but(&report, &[CASE]);
    }
}

#[tokio::test]
async fn plan_mid_run_apply_restart_is_inapplicable_for_undeclared_session() {
    let mut subject = subject(None);
    subject.defects.plan_mid_run_apply_declared = false;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome(CASE),
        Some(&CaseOutcome::Inapplicable {
            reason: "session does not declare mid_run_apply".into(),
        })
    );
}

#[tokio::test]
async fn plan_mid_run_apply_restart_is_inapplicable_without_fixture_or_opt_in() {
    let mut no_fixture = subject(None);
    no_fixture.defects.plan_notes_fixture = false;
    let no_opt_in = note_subject(None);
    for (subject, expected) in [
        (no_fixture, "adapter supplies no plan-note fixture"),
        (
            no_opt_in,
            "adapter does not opt into plan mid-run apply restart",
        ),
    ] {
        let report = run(&subject).await;
        assert_eq!(
            report.outcome(CASE),
            Some(&CaseOutcome::Inapplicable {
                reason: expected.into()
            })
        );
    }
}
