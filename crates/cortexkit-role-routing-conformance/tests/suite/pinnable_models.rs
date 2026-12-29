use super::*;

const CASES: &[&str] = &[
    "pinnable_models_valid",
    "pinnable_models_unknown_consumer",
    "pinnable_models_unknown_member_refused",
    "pinnable_models_bad_query_refused",
    "pinnable_models_bad_limit_refused",
    "pinnable_models_query_matches",
    "pinnable_models_without_query",
    "pinnable_models_paging",
    "pinnable_models_cursor_query_refused",
    "pinnable_models_select_agreement",
    "pinnable_models_read_only",
];

#[tokio::test]
async fn pinnable_models_cases_are_optional_and_do_not_need_select_pin_origin() {
    let registered: Vec<_> = CHECKS
        .iter()
        .filter(|check| check.name.starts_with("pinnable_models_"))
        .map(|check| check.name)
        .collect();
    assert_eq!(registered, CASES);
    for (subject, declared) in [
        (FakeSubject::without_extensions(Defects::default()), false),
        (FakeSubject::with_pinnable_models(), true),
        (FakeSubject::new(Defects::default()), true),
    ] {
        let report = run_suite(&subject).await;
        assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
        for name in CASES {
            match report.outcome(name) {
                Some(CheckOutcome::Passed) if declared => {}
                Some(CheckOutcome::NotApplicable { reason }) if !declared => {
                    assert!(!reason.is_empty())
                }
                other => panic!("{name} with declared={declared}: {other:?}"),
            }
        }
    }
}

#[tokio::test]
async fn pinnable_models_faulty_routers_fail_only_their_named_case() {
    for name in CASES {
        let subject = FakeSubject::new(Defects {
            extension: Some(name),
            ..Defects::default()
        });
        let report = run_suite(&subject).await;
        assert_eq!(
            report.failing(),
            [*name],
            "wrong router ({name}): {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn pinnable_models_restarts_a_stale_cursor_chain_only_once() {
    for (fault, fails) in [
        ("pinnable_models_stale_cursor_once", false),
        ("pinnable_models_stale_cursor_twice", true),
    ] {
        let subject = FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        });
        let report = run_suite(&subject).await;
        let expected = if fails {
            vec!["pinnable_models_paging"]
        } else {
            vec![]
        };
        assert_eq!(
            report.failing(),
            expected,
            "wrong router ({fault}): {}",
            report.render()
        );
    }
}
