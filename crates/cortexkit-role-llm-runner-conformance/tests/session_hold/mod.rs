use super::*;

const CASES: &[&str] = &[
    "session_hold_waiting_send",
    "session_hold_revision",
    "session_hold_join",
    "session_hold_restart",
    "session_hold_stranger",
    "start_refused",
];

async fn exercise(fault: Option<&'static str>, causes: bool) -> SuiteReport {
    let mut subject = FakeSubject::new(Defects {
        session_hold: fault,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::SessionHold,
        Capability::SendStatus,
        Capability::Queue,
        Capability::RunOps,
        Capability::Steer,
        Capability::TranscriptReads,
    ]);
    if causes {
        subject.capabilities.insert(Capability::Causes);
    }
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(|case| CASES.contains(&case)),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn session_hold_and_start_refusal_cases_pass() {
    let report = exercise(Some("none"), false).await;
    for name in CASES {
        assert_feature_passed(&report, name);
    }
    let report = exercise(None, false).await;
    assert!(matches!(
        report.outcome("start_refused"),
        Some(CaseOutcome::Inapplicable { .. })
    ));
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn session_hold_cases_accept_structured_causes_on_held_sends() {
    let report = exercise(Some("none"), true).await;
    for name in CASES {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn session_hold_and_start_refusal_defects_fail_only_the_named_case() {
    for (fault, case, message) in [
        (
            "start_under_hold",
            "session_hold_waiting_send",
            "must still be pending",
        ),
        (
            "accept_equal",
            "session_hold_revision",
            "revision 5 changed the hold",
        ),
        (
            "accept_lower",
            "session_hold_revision",
            "revision 4 changed the hold",
        ),
        ("block_join", "session_hold_join", "session.send"),
        (
            "forget_on_restart",
            "session_hold_restart",
            "must still be pending",
        ),
        (
            "admit_stranger",
            "session_hold_stranger",
            "stranger session.hold",
        ),
        (
            "start_reply_finished",
            "start_refused",
            "must be not_delivered with start_refused",
        ),
    ] {
        let report = exercise(Some(fault), false).await;
        assert!(
            failed(&report, case).contains(message),
            "{fault}: {}",
            report.render()
        );
        assert_none_failed_but(&report, &[case]);
    }
}
