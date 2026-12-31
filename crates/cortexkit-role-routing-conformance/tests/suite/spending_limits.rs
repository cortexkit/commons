use super::*;

const KEY_SEARCH_CASES: &[&str] = &[
    "key_search_admits_second",
    "key_search_exhaustion",
    "key_search_raised_second",
    "key_search_wider_limit",
    "key_search_another_key_limit",
    "key_search_pinned",
    "key_search_lost_answer",
    "key_search_older_owner",
    "key_search_provisional",
    "key_search_unknown_or_foreign_admission",
    "key_search_full_list",
    "key_search_repeat_after_prior_end",
];

const COST_CASES: &[&str] = &[
    "nothing_extra_select",
    "nothing_extra_admission",
    "nothing_extra_renewal",
    "nothing_extra_continuation",
    "nothing_extra_restart",
    "nothing_extra_unknown_decision",
    "nothing_extra_pinned",
    "nothing_extra_panel",
];

#[tokio::test]
async fn account_first_step_cases_pass_and_reject_defects_by_name() {
    let subject = FakeSubject::new(Defects {
        extension: Some("account_first_step_faithful"),
        ..Defects::default()
    });
    let report = run_suite(&subject).await;
    for spec in cortexkit_role_routing_conformance::CHECKS
        .iter()
        .filter(|spec| {
            spec.name.starts_with("account_first_step_")
                && spec.name != "account_first_step_undeclared"
        })
    {
        assert_eq!(
            report.outcome(spec.name),
            Some(&CheckOutcome::Passed),
            "{}",
            report.render()
        );
    }
    let legacy = run_suite(&FakeSubject::new(Defects::default())).await;
    assert_eq!(
        legacy.outcome("account_first_step_undeclared"),
        Some(&CheckOutcome::Passed),
        "{}",
        legacy.render()
    );
    for (fault, case) in [
        ("account_first_step_price", "account_first_step_price"),
        ("account_first_step_price_echo", "account_first_step_price"),
        (
            "account_first_step_price_not_strict",
            "account_first_step_price",
        ),
        ("account_first_step_repeat", "account_first_step_repeat"),
        (
            "account_first_step_repeat_accepts_changed_input",
            "account_first_step_repeat",
        ),
        ("account_first_step_run", "account_first_step_run"),
        (
            "account_first_step_run_leaks_to_older_owner",
            "account_first_step_run",
        ),
        ("account_first_step_unpriced", "account_first_step_unpriced"),
        (
            "account_first_step_undeclared",
            "account_first_step_undeclared",
        ),
    ] {
        let faulty = FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        });
        let report = run_suite(&faulty).await;
        assert_eq!(report.failing(), [case], "{fault}: {}", report.render());
    }
}

#[tokio::test]
async fn account_first_step_whole_run_rejects_a_first_step_amount() {
    let subject = FakeSubject::new(Defects {
        extension: Some("account_first_step_whole_run"),
        ..Defects::default()
    });
    let report = run_suite(&subject).await;
    assert_eq!(
        report.failing(),
        ["account_first_step_whole_run"],
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn spending_limits_key_search_passes_and_rejects_each_defect_by_name() {
    let subject = FakeSubject::new(Defects {
        extension: Some("key_search_faithful"),
        ..Defects::default()
    });
    let report = run_suite(&subject).await;
    for &name in KEY_SEARCH_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CheckOutcome::Passed),
            "{}",
            report.render()
        );
    }
    for &name in KEY_SEARCH_CASES {
        let subject = FakeSubject::new(Defects {
            extension: Some(name),
            ..Defects::default()
        });
        let report = run_suite(&subject).await;
        assert_eq!(report.failing(), [name], "{}", report.render());
    }
    for fault in [
        "key_search_provisional_overwrites",
        "key_search_provisional_never_moves",
    ] {
        let subject = FakeSubject::new(Defects {
            extension: Some(fault),
            ..Defects::default()
        });
        let report = run_suite(&subject).await;
        assert_eq!(
            report.failing(),
            ["key_search_provisional"],
            "{fault}: {}",
            report.render()
        );
    }
}

#[tokio::test]
async fn spending_limits_nothing_extra_passes_and_rejects_each_defect_by_name() {
    let subject = FakeSubject::new(Defects {
        extension: Some("nothing_extra_faithful"),
        ..Defects::default()
    });
    let report = run_suite(&subject).await;
    for &name in COST_CASES {
        assert_eq!(
            report.outcome(name),
            Some(&CheckOutcome::Passed),
            "{}",
            report.render()
        );
    }
    for &name in COST_CASES {
        let subject = FakeSubject::new(Defects {
            extension: Some(name),
            ..Defects::default()
        });
        let report = run_suite(&subject).await;
        assert_eq!(report.failing(), [name], "{}", report.render());
    }
}
