use super::{reply_method::exercise, *};

const CASES_AND_FAULTS: &[(&str, &str)] = &[
    ("spending_unsettled_resumes", "moves_account"),
    ("spending_unsettled_new_send", "wrong_terminal_code"),
    (
        "spending_unsettled_survives_silence",
        "silence_extends_deadline",
    ),
    (
        "spending_unsettled_survives_silence",
        "silence_changes_reason",
    ),
    ("spending_unsettled_keeps_receipt", "erases_receipt"),
    (
        "spending_unsettled_choice_restart",
        "loses_choice_on_restart",
    ),
    (
        "spending_unsettled_missing_choice",
        "repeats_missing_choice",
    ),
    (
        "spending_unsettled_rejected_choice",
        "strips_rejected_choice",
    ),
    ("spending_unsettled_skips_cache_warmup", "warms_anyway"),
];

fn subject(declared: bool, fault: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        spending_unsettled: fault,
        ..Defects::default()
    });
    if declared {
        subject.capabilities.extend([
            Capability::SpendingUnsettled,
            Capability::SpendCheckWait,
            Capability::RunStatus,
            Capability::SendStatus,
            Capability::OnSpendLimit,
            Capability::CachePolicy,
            Capability::Plans,
            Capability::RunUsage,
        ]);
        subject.advertise_status = true;
        subject.keep_warm_fixture = true;
    }
    subject
}

#[tokio::test]
async fn spending_unsettled_cases_pass_or_skip_without_group() {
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

#[tokio::test]
async fn spending_unsettled_faults_fail_each_case_by_name() {
    for &(name, fault) in CASES_AND_FAULTS {
        let report = exercise(&subject(true, Some((name, fault)))).await;
        assert!(
            !failed(&report, name).is_empty(),
            "{name} passed with {fault}"
        );
        assert_none_failed_but(&report, &[name]);
    }
}
