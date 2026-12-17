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

async fn exercise(subject: &FakeSubject) -> SuiteReport {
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
