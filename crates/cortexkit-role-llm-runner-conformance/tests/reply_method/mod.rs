use super::*;

const UNDECLARED: &[&str] = &[
    "reply_method_undeclared_refused",
    "reply_method_read_undeclared_refused",
];

fn subject(declared: bool, defect: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        reply_method: defect,
        ..Defects::default()
    });
    subject.reply_method_group = declared;
    subject.capabilities.extend([
        Capability::Plans,
        Capability::HostHistory,
        Capability::HistoryDisplay,
        Capability::LiveEvents,
        Capability::SessionChange,
    ]);
    subject
}

pub(super) async fn exercise(subject: &FakeSubject) -> SuiteReport {
    let current = subject.current_case.clone();
    let options = SuiteOptions::new().with_progress(move |progress| match progress {
        SuiteProgress::CaseStarted { case, .. } => *current.lock().unwrap() = Some(*case),
        SuiteProgress::CaseFinished { .. } => *current.lock().unwrap() = None,
        _ => {}
    });
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(subject, dir.path(), options).await.unwrap()
}

#[tokio::test]
async fn registered_cases_pass_for_correct_runners() {
    for declared in [true, false] {
        let report = exercise(&subject(declared, None)).await;
        let names = cases_of(&["reply_method_"]);
        assert_eq!(names.len(), 10);
        for name in names {
            if declared != UNDECLARED.contains(&name) {
                assert_feature_passed(&report, name);
            } else {
                assert!(matches!(
                    report.outcome(name),
                    Some(CaseOutcome::Inapplicable { .. })
                ));
            }
        }
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn mid_run_case_is_inapplicable_when_no_apply_occurs() {
    for name in ["reply_method_mid_run_apply", "reply_method_head_at_cursor"] {
        let report = exercise(&subject(true, Some((name, "no_riding_point")))).await;
        assert!(matches!(
            report.outcome(name),
            Some(CaseOutcome::Inapplicable { reason }) if reason.contains("did not establish a riding point")
        ));
        assert_none_failed_but(&report, &[]);
    }
}

const HEAD_CASES: [&str; 2] = ["reply_method_head_at_cursor", RICH_UI_HEAD];

/// A runner that both head cases apply to, with an adapter that answers `hold_error` when
/// they ask it to hold a model step.
fn head_subject(hold_error: &'static str) -> FakeSubject {
    let mut subject = subject(true, None);
    subject.rich_ui_stamp_group = true;
    subject.head_hold_error = Some(hold_error);
    // Without a real kill, every whole run fails, whatever else it finds.
    subject.claim_process_kill = true;
    subject
}

#[tokio::test]
async fn head_cases_without_a_model_hold_are_skipped_and_named_in_the_verdict() {
    let report = exercise(&head_subject(NO_MODEL_HOLD)).await;
    for name in HEAD_CASES {
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::SkippedWithReason { missing, reason })
                if missing.is_empty() && reason.contains("hold_next_model_step")),
            "{name}: {:?}",
            report.outcome(name)
        );
        assert!(
            matches!(&report.verdict, SuiteVerdict::ConformingForDeclaredCapabilities { skipped, .. }
                if skipped.contains(&Capability::CaseFixture(name))),
            "{name}: {:?}",
            report.verdict
        );
    }
}

/// An adapter that has the hold but can't make it work is broken, not incomplete.
#[tokio::test]
async fn head_cases_fail_when_the_model_hold_fails() {
    let report = exercise(&head_subject("the scripted model is gone")).await;
    for name in HEAD_CASES {
        let reason = failed(&report, name);
        assert!(
            reason.contains("failed to hold a model step: the scripted model is gone"),
            "{name}: {reason}"
        );
    }
    assert_none_failed_but(&report, &HEAD_CASES);
}

#[tokio::test]
async fn reply_method_head_rejects_newest_step_stamp_after_apply_and_clear() {
    let name = "reply_method_head_at_cursor";
    let report = exercise(&subject(true, Some((name, "head_from_step")))).await;
    let reason = failed(&report, name);
    for (boundary, stale) in [("apply", "say"), ("clear", "text")] {
        assert!(
            reason.contains(&format!(
                "after {boundary} before new words: last_run_reply_method was Some(String(\"{stale}\"))"
            )),
            "{name}: {reason}"
        );
    }
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn defective_runners_fail_only_the_named_case() {
    for (name, fault, expected) in [
        (
            "reply_method_undeclared_refused",
            "accept_plan",
            "not refused",
        ),
        ("reply_method_invalid_refused", "accept_plan", "not refused"),
        (
            "reply_method_display_stamp",
            "omit_display",
            "has reply_method None",
        ),
        (
            "reply_method_run_started",
            "omit_run_started",
            "run_started did not carry",
        ),
        (
            "reply_method_plan_view",
            "omit_plan_view",
            "plan_view did not carry",
        ),
        (
            "reply_method_read_opt_in",
            "omit_read",
            "opted-in assistant read entry did not carry",
        ),
        (
            "reply_method_read_undeclared_refused",
            "accept_read",
            "not refused",
        ),
        (
            "reply_method_mid_run_apply",
            "omit_change",
            "reply_method_changed is missing",
        ),
        ("reply_method_unstamped", "guess_method", "expected None"),
    ] {
        let report = exercise(&subject(!UNDECLARED.contains(&name), Some((name, fault)))).await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name} ({fault}): {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}
