use super::*;
use cortexkit_role_llm_runner::ops;

const PLAN: &str = "adopt_import_gives_the_plan";
const SENDER: &str = "adopt_import_admits_the_senders";
const REFUSAL: &str = "adopt_import_refusal_writes_nothing";
const REPEAT: &str = "adopt_import_repeat_and_drift";
const NON_OWNER: &str = "adopt_import_non_owner_refused";
const NAMES: &[&str] = &[PLAN, SENDER, REFUSAL, REPEAT, NON_OWNER];

fn subject(defect: Option<(&'static str, &'static str)>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        adopt_import: defect,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::Adopt,
        Capability::AdoptImport,
        Capability::Plans,
        Capability::DeliveryOrder,
    ]);
    subject.head_sender_fixtures = true;
    subject
}

fn passed(report: &SuiteReport, case: &str) {
    assert_eq!(report.outcome(case), Some(&CaseOutcome::Passed), "{case}");
}

async fn run(subject: &FakeSubject) -> SuiteReport {
    let current = Arc::clone(&subject.current_case);
    let options = SuiteOptions::new().with_progress(move |event| {
        *current.lock().unwrap() = match event {
            SuiteProgress::CaseStarted { case, .. } => Some(*case),
            _ => None,
        };
    });
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(subject, dir.path(), options).await.unwrap()
}

#[tokio::test]
async fn adopt_import_faithful_runner_passes() {
    let report = run(&subject(None)).await;
    for name in NAMES {
        passed(&report, name);
    }
    assert_none_failed_but(&report, &[]);
}

/// A runner that backs up an imported chat may refuse to change that (§9.14).
#[tokio::test]
async fn adopt_import_keeps_the_storage_that_the_runner_chose() {
    let mut subject = subject(None);
    subject.capabilities.insert(Capability::SessionRetention);
    let report = run(&subject).await;
    for name in NAMES {
        passed(&report, name);
    }
}

async fn breaks(case: &'static str, fault: &'static str, expected: &str) {
    let report = run(&subject(Some((case, fault)))).await;
    let reason = failed(&report, case);
    assert!(reason.contains(expected), "{case} ({fault}): {reason}");
    assert_none_failed_but(&report, &[case]);
    for name in NAMES.iter().copied().filter(|name| *name != case) {
        passed(&report, name);
    }
}

#[tokio::test]
async fn adopt_import_lets_the_import_stand_as_a_run_that_has_ended() {
    for case in [PLAN, SENDER, REPEAT] {
        let report = run(&subject(Some((case, "import_as_ended_run")))).await;
        for name in NAMES {
            passed(&report, name);
        }
    }
    breaks(PLAN, "import_as_active_run", "no run but the import itself").await;
}

#[tokio::test]
async fn adopt_import_checks_the_imported_ordinal() {
    breaks(PLAN, "forget_ordinal", "last_ordinal").await;
}

#[tokio::test]
async fn adopt_import_checks_the_dispatched_model() {
    breaks(SENDER, "default_model", "expected plan model").await;
}

#[tokio::test]
async fn adopt_import_checks_refused_admission_does_not_write() {
    breaks(REFUSAL, "write_on_refusal", "changed the transcript").await;
}

#[tokio::test]
async fn adopt_import_checks_reuse_with_a_different_plan() {
    breaks(REPEAT, "replay_different_plan", "original id").await;
}

#[tokio::test]
async fn adopt_import_checks_another_caller_cannot_adopt() {
    breaks(NON_OWNER, "non_owner", "a non-owner adopting the import").await;
}

#[tokio::test]
async fn adopt_import_without_group_or_hook_is_inapplicable() {
    let mut undeclared = subject(None);
    undeclared.capabilities.remove(&Capability::AdoptImport);
    for subject in [undeclared, subject(Some((PLAN, "no_fixture")))] {
        let report = run(&subject).await;
        for name in NAMES {
            assert!(
                matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
                "{name}"
            );
        }
        assert!(subject
            .route_calls
            .lock()
            .unwrap()
            .iter()
            .all(|(case, op)| {
                !case.is_some_and(|name| NAMES.contains(&name)) || op != ops::SESSION_ADOPT
            }));
    }
}

#[tokio::test]
async fn adopt_import_sender_evidence_is_conditional() {
    let mut no_head_sender = subject(None);
    no_head_sender.head_sender_group = false;
    let report = run(&no_head_sender).await;
    assert!(
        matches!(report.outcome(SENDER), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("head_sender"))
    );
    let mut no_delivery_order = subject(None);
    no_delivery_order
        .capabilities
        .remove(&Capability::DeliveryOrder);
    let report = run(&no_delivery_order).await;
    assert!(
        matches!(report.outcome(SENDER), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("delivery_order"))
    );
    let report = run(&subject(Some((SENDER, "unobserved_model")))).await;
    assert!(
        matches!(report.outcome(SENDER), Some(CaseOutcome::PassedWithInapplicableRule { reason }) if reason.contains("did not capture its model"))
    );
    assert_none_failed_but(&report, &[]);
}
