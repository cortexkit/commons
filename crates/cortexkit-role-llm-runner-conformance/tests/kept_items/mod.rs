use super::{failed, run_only, run_suite_with, CaseOutcome, Defects, FakeSubject};
use crate::fake::kept_items::KeptItemsFault;
use cortexkit_role_llm_runner_conformance::{Capability, SuiteOptions, SuiteReport, CASES};

fn subject(fault: Option<KeptItemsFault>, tool_versions: bool) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        kept_items: fault,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::Plans,
        Capability::SessionChange,
        Capability::KeptItems,
    ]);
    if tool_versions {
        subject
            .capabilities
            .extend([Capability::ToolVersions, Capability::LiveEvents]);
    }
    subject
}

async fn run(subject: &FakeSubject, group_and_cases: bool) -> SuiteReport {
    let root = tempfile::tempdir().unwrap();
    let options = SuiteOptions::new().only(move |name| {
        name.starts_with("kept_items_")
            || (group_and_cases && name == "role_describe_groups_complete")
    });
    run_suite_with(subject, root.path(), options).await.unwrap()
}

#[test]
fn kept_items_is_findable_by_its_name() {
    assert_eq!(
        Capability::from_group("kept_items"),
        Some(Capability::KeptItems)
    );
    assert_eq!(
        Capability::from_group("tool_versions"),
        Some(Capability::ToolVersions)
    );
    assert_eq!(
        CASES
            .iter()
            .filter(|case| case.name.starts_with("kept_items_"))
            .count(),
        9
    );
}

#[tokio::test]
async fn kept_items_reference_runner_passes() {
    let report = run(&subject(None, true), true).await;
    for name in CASES
        .iter()
        .map(|case| case.name)
        .filter(|name| name.starts_with("kept_items_") || *name == "role_describe_groups_complete")
    {
        assert_eq!(
            report.outcome(name),
            Some(&CaseOutcome::Passed),
            "{name}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn kept_items_wrong_runners_fail_by_case_and_expectation() {
    for (fault, case, expectation) in [
        (
            KeptItemsFault::DropOnSilence,
            "kept_items_refusal",
            "expected optional item from",
        ),
        (
            KeptItemsFault::KeepOnRefetch,
            "kept_items_refetch_unavailable",
            "expected retryable fetch_unavailable",
        ),
        (
            KeptItemsFault::KeepAfterWithdrawal,
            "kept_items_answer_without_tool",
            "not to be offered after the item went away",
        ),
    ] {
        let report = run_only(&subject(Some(fault), true), case).await;
        assert!(
            failed(&report, case).contains(expectation),
            "{case}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn kept_items_missing_fixture_is_a_named_coverage_gap() {
    let report = run(&subject(Some(KeptItemsFault::NoFixture), true), false).await;
    assert!(
        matches!(report.outcome("kept_items_refusal"), Some(CaseOutcome::SkippedWithReason { reason, missing }) if missing.is_empty() && reason.contains("cannot arrange")),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn kept_items_refetch_needs_tool_versions_but_admission_does_not() {
    let report = run(&subject(None, false), false).await;
    assert_eq!(
        report.outcome("kept_items_refusal"),
        Some(&CaseOutcome::Passed)
    );
    assert!(
        matches!(report.outcome("kept_items_refetch_unavailable"), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("tool_versions"))
    );
    assert!(
        matches!(report.outcome("kept_items_never_answered"), Some(CaseOutcome::PassedWithInapplicableRule { reason }) if reason.contains("tool_versions"))
    );
}
