use super::*;

const FIRST: &str = "spend_declined_first_step";
const RECEIPT: &str = "spend_declined_receipt";
const MID: &str = "spend_declined_mid_run";
const NEXT: &str = "spend_declined_next_send";
const KEY: &str = "spend_declined_other_key";
const DECLINE_CASES: [&str; 5] = [FIRST, RECEIPT, MID, NEXT, KEY];

async fn exercise(opt_in: bool, usage: bool, fault: Option<&'static str>) -> SuiteReport {
    exercise_with(
        opt_in,
        usage,
        Defects {
            spend_declined: fault,
            ..Defects::default()
        },
    )
    .await
}

async fn exercise_with(opt_in: bool, usage: bool, defects: Defects) -> SuiteReport {
    let mut subject = FakeSubject::new(defects);
    subject
        .capabilities
        .extend([Capability::OtherKeyAtLimit, Capability::SendStatus]);
    subject.capabilities.remove(&Capability::OnSpendLimit);
    subject.advertise_status = true;
    if opt_in {
        subject.capabilities.insert(Capability::SpendDeclined);
    }
    if usage {
        subject.capabilities.insert(Capability::RunUsage);
    }
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(|name| name.starts_with("spend_declined_")),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn spend_declined_cases_pass_without_on_spend_limit() {
    for usage in [true, false] {
        let report = exercise(true, usage, None).await;
        assert_eq!(
            report.cases.len(),
            DECLINE_CASES.len(),
            "{}",
            report.render()
        );
        for name in DECLINE_CASES {
            assert_feature_passed(&report, name);
        }
    }
}

#[tokio::test]
async fn spend_declined_cases_require_the_harness_opt_in() {
    assert_eq!(Capability::SpendDeclined.group(), None);
    let report = exercise(false, true, Some(FIRST)).await;
    for name in DECLINE_CASES {
        assert!(
            match report.outcome(name) {
                Some(CaseOutcome::Skipped { missing }) =>
                    missing.contains(&Capability::SpendDeclined),
                // Like every case about another key, so that a runner without
                // `other_key_at_limit` doesn't read that it skipped something.
                Some(CaseOutcome::Inapplicable { reason }) =>
                    name == KEY && reason.contains("spend_declined"),
                _ => false,
            },
            "{}",
            report.render()
        );
    }
}

#[tokio::test]
async fn spend_declined_faults_fail_only_their_own_case() {
    for (name, expected) in [
        (FIRST, "asked another budget question"),
        (
            RECEIPT,
            "after restart did not preserve the not_delivered detail",
        ),
        (MID, "wrong usage presence"),
        (NEXT, "the queued send did not start"),
        (KEY, "asked routing for another key"),
    ] {
        let report = exercise(true, true, Some(name)).await;
        let reason = failed(&report, name);
        assert!(
            reason.contains(expected),
            "{name}: expected {expected:?} in {reason}"
        );
        assert_none_failed_but(&report, &[name]);
    }
}

#[tokio::test]
async fn spend_declined_receipt_stays_when_the_words_are_in_the_chat() {
    for (fault, broken) in [(None, false), (Some(RECEIPT), true)] {
        let defects = Defects {
            spend_declined: fault,
            declined_words_in_chat: true,
            ..Defects::default()
        };
        let report = exercise_with(true, true, defects).await;
        if broken {
            let reason = failed(&report, RECEIPT);
            assert!(reason.contains("doesn't say nothing_ran"), "{reason}");
            assert_none_failed_but(&report, &[RECEIPT]);
        } else {
            assert_feature_passed(&report, RECEIPT);
        }
    }
}
