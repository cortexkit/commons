use super::{reply_method::exercise, *};

const BEFORE_START: &str = "on_spend_limit_refuse_before_start";
const MID_RUN: &str = "on_spend_limit_refuse_mid_run";
const ABSENT: &str = "on_spend_limit_absent_pauses";
const REUSE: &str = "on_spend_limit_send_id_reuse";
const INVALID: &str = "on_spend_limit_invalid_refused";

const ALL_CASES: [&str; 5] = [BEFORE_START, MID_RUN, ABSENT, REUSE, INVALID];

fn subject(
    declared: bool,
    defect: Option<(&'static str, &'static str)>,
    refuse_at_send: bool,
) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        on_spend_limit: defect,
        ..Defects::default()
    });
    if declared {
        subject.capabilities.insert(Capability::OnSpendLimit);
    } else {
        subject.capabilities.remove(&Capability::OnSpendLimit);
    }
    subject
        .capabilities
        .extend([Capability::SendStatus, Capability::RunStatus]);
    subject.advertise_status = true;
    subject.spend_limit_fixture = true;
    subject.spend_limit_refuse_at_send = refuse_at_send;
    subject
}

fn is_inapplicable(report: &SuiteReport, name: &str) -> bool {
    matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. }))
}

#[tokio::test]
async fn on_spend_limit_cases_pass_or_report_inapplicable_as_registered() {
    let names = cases_of(&["on_spend_limit_"]);
    assert_eq!(names.len(), ALL_CASES.len(), "{names:?}");
    for name in ALL_CASES {
        assert!(names.contains(&name), "{name} is registered");
    }

    // Both legal ways to meet a limit before the start: refusing the send
    // with nothing stored, and accepting it before ending it not_delivered.
    for declared in [true, false] {
        for refuse_at_send in [true, false] {
            let report = exercise(&subject(declared, None, refuse_at_send)).await;
            for name in ALL_CASES {
                if declared {
                    assert_feature_passed(&report, name);
                } else {
                    assert!(
                        is_inapplicable(&report, name),
                        "{name} without on_spend_limit: {:?}",
                        report.outcome(name)
                    );
                }
            }
            assert_none_failed_but(&report, &[]);
        }
    }
}

#[tokio::test]
async fn spend_limit_hook_absence_keeps_only_hook_cases_inapplicable() {
    let mut subject = subject(true, None, true);
    subject.spend_limit_fixture = false;
    let report = exercise(&subject).await;
    for name in [BEFORE_START, MID_RUN, ABSENT] {
        assert!(
            is_inapplicable(&report, name),
            "{name} without prepare_spend_limit: {:?}",
            report.outcome(name)
        );
    }
    for name in [REUSE, INVALID] {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

/// Every defect names its own case in the tuple; a test proves that the
/// runner reports that exact case failed and no other case fails.
#[tokio::test]
async fn on_spend_limit_defects_fail_only_their_own_case() {
    for (case, fault, refuse_at_send, expected) in [
        (BEFORE_START, "pauses", true, "paused"),
        (BEFORE_START, "wrong_code", true, "not spend_limit_reached"),
        (
            BEFORE_START,
            "wrong_reason",
            false,
            "not_delivered with reason spend_limit_reached",
        ),
        (MID_RUN, "pauses", true, "paused"),
        (
            MID_RUN,
            "extra_model_request",
            true,
            "expected exactly one model request",
        ),
        (MID_RUN, "sets_cause", true, "cause absent"),
        (ABSENT, "treat_absent_as_refuse", true, "instead of pausing"),
        (REUSE, "accept_reuse", true, "not refused"),
        (REUSE, "wrong_field", true, "not send_id_reuse"),
        (REUSE, "absent_differs", true, "was refused send_id_reuse"),
        (INVALID, "accept_invalid", true, "not refused"),
        (INVALID, "wrong_field", true, "not invalid_params"),
    ] {
        let report = exercise(&subject(true, Some((case, fault)), refuse_at_send)).await;
        let reason = failed(&report, case);
        assert!(
            reason.contains(expected),
            "{case} ({fault}): expected {expected:?} in {reason}"
        );
        assert_none_failed_but(&report, &[case]);
    }
}
