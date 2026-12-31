use super::{reply_method::exercise, *};

const CASES_AND_FAULTS: &[(&str, &str)] = &[
    ("spend_check_wait_new_send", "wrong_ending"),
    ("spend_check_wait_resumes_on_same_account", "moves_account"),
    ("spend_check_wait_no_card", "asks_for_card"),
    ("spend_check_wait_no_card", "never_shown"),
    ("spend_check_wait_refuse_deadline", "ignores_deadline"),
    ("spend_check_wait_keeps_limit_pause", "loses_card"),
];

fn subject(declared: bool, fault: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        spend_check_wait: fault,
        ..Defects::default()
    });
    if declared {
        subject.capabilities.extend([
            Capability::SpendCheckWait,
            Capability::RunStatus,
            Capability::SendStatus,
            Capability::OnSpendLimit,
        ]);
        subject.advertise_status = true;
    }
    subject
}

#[tokio::test]
async fn spend_check_wait_cases_pass_or_skip_without_group() {
    for declared in [true, false] {
        let report = exercise(&subject(declared, None)).await;
        for &(name, _) in CASES_AND_FAULTS {
            if declared {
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

/// A runner that starts its program first knows only later that the check
/// doesn't come. `send_status` says it then.
#[tokio::test]
async fn spend_check_wait_may_be_shown_after_the_first_answer() {
    for name in ["spend_check_wait_new_send", "spend_check_wait_no_card"] {
        let report = exercise(&subject(true, Some((name, "shown_later")))).await;
        assert_feature_passed(&report, name);
        assert_none_failed_but(&report, &[]);
    }
}

#[tokio::test]
async fn spend_check_wait_faults_fail_each_case_by_name() {
    for &(name, fault) in CASES_AND_FAULTS {
        let report = exercise(&subject(true, Some((name, fault)))).await;
        assert!(!failed(&report, name).is_empty());
        assert_none_failed_but(&report, &[name]);
    }
}
