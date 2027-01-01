use super::{reply_method::exercise, *};

const CASES: &[&str] = &[
    "spending_key_switch",
    "spending_key_spare_refused",
    "spending_key_wider_limit",
    "spending_key_no_key",
    "spending_key_refuse",
    "spending_key_unanswered",
    "spending_key_restart",
    "spending_key_open_card",
    "spending_key_side_question",
    "spending_key_other_refusal",
    "spending_key_decision_lookup",
];

fn subject(defect: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        spending_key: defect,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::OtherKeyAtLimit,
        Capability::DecisionAccountsOnly,
        Capability::OnSpendLimit,
    ]);
    subject
}

#[tokio::test]
async fn spending_key_cases_pass_on_the_faithful_runner() {
    let report = exercise(&subject(None)).await;
    for &name in CASES {
        assert_feature_passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

#[tokio::test]
async fn spending_key_defects_fail_only_their_own_case() {
    for &name in CASES {
        let report = exercise(&subject(Some(name))).await;
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Failed { .. })),
            "{}",
            report.render()
        );
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn a_started_admission_told_twice_is_the_same_observation() {
    for defect in [
        "spending_key_restart_new_event",
        "spending_key_restart_other_content",
    ] {
        let report = exercise(&subject(Some(defect))).await;
        let name = "spending_key_restart";
        assert!(
            matches!(report.outcome(name), Some(CaseOutcome::Failed { .. })),
            "{defect}: {}",
            report.render()
        );
        assert_none_failed_but(&report, &[name]);
    }
}
