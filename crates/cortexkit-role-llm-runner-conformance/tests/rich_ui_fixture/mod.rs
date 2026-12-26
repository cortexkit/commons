use super::*;

/// Missing plan fixtures are reported by name, never counted as a pass.
#[tokio::test]
async fn rich_ui_stamp_without_the_fixture_hooks_is_inapplicable_by_name() {
    let mut subject = rich_ui_subject(Defects::default());
    // Without a real kill, every whole run fails, whatever else it finds.
    subject.claim_process_kill = true;
    subject.rich_ui_plan_fixture = false;
    let report = run(&subject).await;
    for name in cases_of(&["rich_ui_stamp_"]) {
        if name == RICH_UI_HEAD {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::SkippedWithReason { reason, .. }) if reason.contains("rich_ui_mid_run_plans")),
                "{:?}",
                report.outcome(name)
            );
            assert!(report.render().contains(&format!("SKIP {name}")));
            assert!(
                matches!(&report.verdict, SuiteVerdict::ConformingForDeclaredCapabilities { skipped, .. }
                    if skipped.contains(&Capability::CaseFixture(RICH_UI_HEAD))),
                "{:?}",
                report.verdict
            );
            continue;
        }
        assert!(
            matches!(report.outcome(name),
                Some(CaseOutcome::Inapplicable { reason }) if reason.contains("rich_ui_plan_fields")),
            "{name}: {:?}",
            report.outcome(name)
        );
    }
    let mut subject = rich_ui_subject(Defects::default());
    subject.rich_ui_replan_fixture = false;
    let report = run(&subject).await;
    assert!(
        matches!(report.outcome(RICH_UI_FOLLOWS),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("replan_rich_ui")),
        "{:?}",
        report.outcome(RICH_UI_FOLLOWS)
    );
    for name in [
        RICH_UI_SERVED,
        RICH_UI_UNSTAMPED,
        RICH_UI_OPT_IN,
        RICH_UI_CONFLICT,
        RICH_UI_HEAD,
    ] {
        assert_eq!(report.outcome(name), Some(&CaseOutcome::Passed), "{name}");
    }
}

/// The head case asks nothing of a runner whose sessions can't apply a refresh inside
/// a run, so its missing fixture takes nothing from the verdict.
#[tokio::test]
async fn rich_ui_head_without_mid_run_apply_is_inapplicable_even_without_the_fixture() {
    let mut subject = rich_ui_subject(Defects {
        no_mid_run_apply: true,
        ..Defects::default()
    });
    subject.rich_ui_plan_fixture = false;
    assert_eq!(
        run_only(&subject, RICH_UI_HEAD).await.outcome(RICH_UI_HEAD),
        Some(&CaseOutcome::Inapplicable {
            reason: "session does not declare mid_run_apply".into()
        })
    );
}
