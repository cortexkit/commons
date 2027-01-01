use super::{failed, run_only, run_suite_with, CaseOutcome, Defects, FakeSubject};
use cortexkit_role_llm_runner_conformance::{Capability, SuiteOptions};

fn subject(fault: Option<&'static str>) -> FakeSubject {
    let mut subject = FakeSubject::new(Defects {
        sealed_formats: Some("conforming"),
        sealed_first: fault,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::SealedFirst,
        Capability::HistoryDisplay,
        Capability::ReadDisplayFacts,
        Capability::SessionOutline,
    ]);
    subject
}

#[tokio::test]
async fn sealed_first_reference_passes_and_undeclared_skips() {
    for (subject, pass) in [
        (subject(None), true),
        (FakeSubject::new(Defects::default()), false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let report = run_suite_with(
            &subject,
            root.path(),
            SuiteOptions::new().only(|name| name.starts_with("sealed_first_")),
        )
        .await
        .unwrap();
        assert_eq!(report.cases.len(), 3);
        for case in report.cases {
            if pass {
                assert!(matches!(case.outcome, CaseOutcome::Passed), "{case:?}");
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
async fn sealed_first_named_breaks_fail_their_cases() {
    for (name, fault, rule) in [
        ("sealed_first_through", "omit_zero", "through"),
        ("sealed_first_rows_pages", "retain_harness_shape", "rows"),
        ("sealed_first_rows_pages", "seal_bumps_version", "version"),
        ("sealed_first_fallback", "no_fallback", "fallback"),
    ] {
        let report = run_only(&subject(Some(fault)), name).await;
        assert!(
            failed(&report, name).contains(&format!("sealed_first.{rule}")),
            "{fault}: {report:?}"
        );
    }
}
