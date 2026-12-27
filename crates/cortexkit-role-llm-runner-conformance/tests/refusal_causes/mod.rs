use serde_json::Value;

use super::*;

const CASE: &str = "causes_refused_send";

async fn run(mode: Option<&'static str>, declared: bool) -> SuiteReport {
    let mut subject = FakeSubject::new(Defects {
        refusal_causes: mode,
        ..Defects::default()
    });
    if declared {
        subject.capabilities.insert(Capability::Causes);
    } else {
        subject.capabilities.remove(&Capability::Causes);
    }
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(|name| name == CASE),
    )
    .await
    .unwrap()
}

async fn rejects(mode: &'static str, expected: &str) {
    let report = run(Some(mode), true).await;
    assert!(
        failed(&report, CASE).contains(expected),
        "{}",
        report.render()
    );
    assert_none_failed_but(&report, &[CASE]);
}

#[tokio::test]
async fn refusal_causes_case_applies_only_to_a_declaring_runner() {
    assert_eq!(cases_of(&["causes_refused_send"]), [CASE]);
    let rules = serde_json::from_str::<Value>(include_str!("../../rule-map.json")).unwrap();
    let rules = rules.as_object().unwrap();
    let mut mapped = BTreeSet::new();
    for (name, spec) in rules {
        if let Some(rule) = name.strip_prefix("causes.") {
            assert_eq!(spec["case"], CASE);
            assert_eq!(spec["bug_shaped"], true);
            mapped.insert(rule);
        }
    }
    assert_eq!(
        mapped,
        BTreeSet::from([
            "refusal",
            "first_entry",
            "first_owner",
            "published_entry",
            "outer_code",
            "outer_message"
        ])
    );
    for mode in [None, Some("control_has_causes")] {
        let report = run(mode, true).await;
        assert_feature_passed(&report, CASE);
        assert_none_failed_but(&report, &[]);
    }
    let report = run(None, false).await;
    assert!(
        matches!(report.outcome(CASE), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("causes")),
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn refusal_causes_rejects_an_accepted_send() {
    rejects("accepted", "not refused").await;
}

#[tokio::test]
async fn refusal_causes_rejects_a_missing_first_entry() {
    rejects("missing", "missing first detail.causes entry").await;
}

#[tokio::test]
async fn refusal_causes_rejects_another_owner_first_even_with_runner_cause_later() {
    rejects(
        "foreign_first",
        "first detail.causes entry must name module llm-runner",
    )
    .await;
}

#[tokio::test]
async fn refusal_causes_rejects_entries_the_published_list_does_not_allow() {
    for mode in ["unlisted_code", "missing_model"] {
        rejects(mode, "not allowed by the llm-runner list").await;
    }
}

#[tokio::test]
async fn refusal_causes_rejects_a_changed_outer_code() {
    rejects("changed_code", "changed the outer code").await;
}

#[tokio::test]
async fn refusal_causes_rejects_a_changed_outer_message() {
    rejects("changed_message", "changed the outer message").await;
}
