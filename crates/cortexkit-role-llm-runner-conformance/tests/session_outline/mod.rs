use super::{failed, run_only, run_suite_with, CaseOutcome, Defects, FakeSubject};
use cortexkit_role_llm_runner_conformance::{Capability, SuiteOptions};

fn subject(fault: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        session_outline: fault,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::ReadDisplayFacts,
        Capability::HistoryDisplay,
        Capability::SessionOutline,
        Capability::HoldToolCalls,
        Capability::SessionHold,
    ]);
    subject
}

#[tokio::test]
async fn session_outline_reference_passes_and_undeclared_skips() {
    for (subject, pass) in [
        (subject(None), true),
        (FakeSubject::new(Defects::default()), false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let report = run_suite_with(
            &subject,
            root.path(),
            SuiteOptions::new().only(|name| name.starts_with("session_outline_")),
        )
        .await
        .unwrap();
        assert_eq!(report.cases.len(), 7);
        for case in report.cases {
            if pass {
                assert!(
                    matches!(
                        case.outcome,
                        CaseOutcome::Passed | CaseOutcome::PassedWithInapplicableRule { .. }
                    ),
                    "{case:?}"
                );
            } else {
                assert!(
                    matches!(case.outcome, CaseOutcome::Inapplicable { .. }),
                    "{case:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn session_outline_named_breaks_fail_their_cases() {
    for (name, fault, rule) in [
        ("session_outline_message", "bad_text_bytes", "message"),
        ("session_outline_page", "wrong_edge", "page"),
        (
            "session_outline_select_stretches",
            "bad_stretch_sum",
            "select",
        ),
        ("session_outline_request", "accept_bad_limit", "request"),
        ("session_outline_ordinals", "omit_next_ordinal", "ordinals"),
        (
            "session_outline_stability",
            "completion_rewrites_fact",
            "stability",
        ),
        ("session_outline_restart", "restart_loses_facts", "index"),
    ] {
        let report = run_only(&subject(Some(fault)), name).await;
        assert!(
            failed(&report, name).contains(&format!("session_outline.{rule}")),
            "{fault}: {report:?}"
        );
    }
}
