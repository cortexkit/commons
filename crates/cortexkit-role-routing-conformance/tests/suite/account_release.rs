use super::*;

const CASES: &[&str] = &[
    "account_release_unknown",
    "account_release_unstarted",
    "account_release_started",
    "account_release_twice",
];

#[tokio::test]
async fn account_release_cases_pass_and_gate_on_capability() {
    for declared in [true, false] {
        let subject = if declared {
            FakeSubject::new(Defects::default())
        } else {
            FakeSubject::without_extensions(Defects::default())
        };
        let report = run_suite(&subject).await;
        assert_eq!(report.verdict, SuiteVerdict::Passed, "{}", report.render());
        for name in CASES {
            match report.outcome(name) {
                Some(CheckOutcome::Passed) if declared => {}
                Some(CheckOutcome::NotApplicable { reason }) if !declared => {
                    assert!(!reason.is_empty())
                }
                _ => panic!("{name}: {}", report.render()),
            }
        }
    }
}

#[tokio::test]
async fn account_release_faulty_routers_fail_by_name() {
    for (fault, expected) in [
        ("account_release_unknown", &CASES[..1]),
        ("account_release_invents_state", &CASES[..1]),
        // A release that does nothing also leaves nothing to release twice.
        ("account_release_unstarted", &[CASES[1], CASES[3]][..]),
        ("account_release_keeps_place", &[CASES[1], CASES[3]][..]),
        ("account_release_started", &CASES[2..3]),
        ("account_release_frees_started", &CASES[2..3]),
        ("account_release_twice", &CASES[3..]),
        ("account_release_twice_frees_next", &CASES[3..]),
    ] {
        let subject = FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        });
        let report = run_suite(&subject).await;
        assert_eq!(report.failing(), expected, "{fault}: {}", report.render());
    }
}
