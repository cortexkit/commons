use super::*;

const UNDECLARED: &str = "turn_end_word_undeclared_refused";
const INVALID: &str = "turn_end_word_invalid_refused";
const NEXT_RUN: &str = "turn_end_word_applies_next_run";
const MODEL: &str = "turn_end_word_not_model_input";

fn subject(declared: bool, defect: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        turn_end_word: defect,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::Plans);
    if declared {
        subject
            .capabilities
            .extend([Capability::TurnEndWord, Capability::SessionChange]);
    }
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
    let report = exercise(&subject(true, None)).await;
    for name in [INVALID, NEXT_RUN, MODEL] {
        assert_feature_passed(&report, name);
    }
    assert!(matches!(
        report.outcome(UNDECLARED),
        Some(CaseOutcome::Inapplicable { .. })
    ));
    assert_none_failed_but(&report, &[]);

    let report = exercise(&subject(false, None)).await;
    assert_feature_passed(&report, UNDECLARED);
    for name in [INVALID, NEXT_RUN, MODEL] {
        assert!(matches!(
            report.outcome(name),
            Some(CaseOutcome::Inapplicable { .. })
        ));
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn defective_runners_fail_only_the_named_case() {
    for (name, fault, expected) in [
        (UNDECLARED, "accept_undeclared", "not refused"),
        (INVALID, "accept_invalid", "not refused"),
        (NEXT_RUN, "serve_pending_early", "omit the pending word"),
        (
            NEXT_RUN,
            "omit_applied",
            "serve the applied generation and its word",
        ),
        (MODEL, "model_leak", "turn_end_word reached model request"),
    ] {
        let report = exercise(&subject(name != UNDECLARED, Some((name, fault)))).await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name} ({fault}): {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn missing_raw_capture_is_not_a_pass() {
    let report = exercise(&subject(true, Some((MODEL, "no_raw_capture")))).await;
    assert!(
        matches!(report.outcome(MODEL), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("cannot supply raw model requests"))
    );
    assert_none_failed_but(&report, &[]);
}
