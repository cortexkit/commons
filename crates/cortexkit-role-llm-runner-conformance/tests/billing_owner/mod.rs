use super::*;

const FAULTS: &[(&str, &str, &str)] = &[
    (
        "billing_owner_same",
        "drops_allowance_on_epoch",
        "expected the run to complete",
    ),
    (
        "billing_owner_agent",
        "ignores_agent_change",
        "expected permanent billing_owner_changed",
    ),
    (
        "billing_owner_project",
        "ignores_project_change",
        "expected permanent billing_owner_changed",
    ),
    (
        "billing_owner_new_link",
        "ignores_new_link",
        "expected permanent billing_owner_changed",
    ),
    ("billing_owner_returned", "forgets_refusal", "not refused"),
    (
        "billing_owner_changed_while_down",
        "reuses_payer_on_restart",
        "expected permanent billing_owner_changed",
    ),
    (
        "billing_owner_queued",
        "wrong_queued_reason",
        "expected receipt for billing_owner_changed",
    ),
    (
        "billing_owner_in_flight",
        "reattributes_in_flight",
        "did not keep its original payer and IDs",
    ),
    (
        "billing_owner_parent_pending",
        "spends_while_pending",
        "budget question went out",
    ),
    (
        "billing_owner_parent_describe",
        "compares_pending_as_unlinked",
        "ended before 60 seconds",
    ),
    (
        "billing_owner_parent_timeout",
        "pending_timeout_permanent",
        "expected transient scope_parent_pending",
    ),
    (
        "billing_owner_parent_ended",
        "ended_treated_as_pending",
        "expected permanent scope_ended",
    ),
    (UNSCOPED, "refuses_owner_result", "scope_owner_mismatch"),
    (
        "billing_owner_non_owner",
        "uses_carrier_as_payer",
        "did not ask the budget owner with the session's payer",
    ),
    (
        "billing_owner_unlinked",
        "freezes_unlinked_owner",
        "expected the run to complete",
    ),
];

const UNSCOPED: &str = "billing_owner_unscoped_after_parent_ended";

async fn exercise(
    declared: bool,
    fixture: bool,
    fault: Option<(&'static str, &'static str)>,
) -> SuiteReport {
    let mut subject = FakeSubject::new(Defects {
        billing_owner_fixture: fixture,
        billing_owner: fault,
        ..Defects::default()
    });
    subject.capabilities.extend([
        Capability::SendStatus,
        Capability::ForkAnswer,
        Capability::DeliveryOrder,
        Capability::SessionRetention,
    ]);
    if declared {
        subject.capabilities.insert(Capability::BillingOwner);
    }
    let dir = tempfile::tempdir().unwrap();
    run_suite_with(
        &subject,
        dir.path(),
        SuiteOptions::new().only(|name| name.starts_with("billing_owner_")),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn billing_owner_cases_pass_with_fixture_and_skip_without_it() {
    for (declared, fixture) in [(true, true), (true, false), (false, true)] {
        let report = exercise(declared, fixture, None).await;
        assert_eq!(report.cases.len(), FAULTS.len(), "{}", report.render());
        for &(name, _, _) in FAULTS {
            if declared && fixture {
                assert_eq!(
                    report.outcome(name),
                    Some(&CaseOutcome::Passed),
                    "{}",
                    report.render()
                );
            } else {
                assert!(
                    matches!(report.outcome(name), Some(CaseOutcome::Inapplicable { .. })),
                    "{}",
                    report.render()
                );
            }
        }
    }
}

#[tokio::test]
async fn billing_owner_faults_fail_each_case_by_name() {
    for &(name, fault, expected) in FAULTS {
        let report = exercise(true, true, Some((name, fault))).await;
        let reason = failed(&report, name);
        assert!(reason.contains(expected), "{name}: {reason}");
        assert_none_failed_but(&report, &[name]);
    }
}

/// The request and its report agree here, so only the comparison with the grant sees it.
#[tokio::test]
async fn billing_owner_in_flight_names_the_id_that_was_granted() {
    let name = "billing_owner_in_flight";
    let report = exercise(true, true, Some((name, "bills_under_an_ungranted_id"))).await;
    let reason = failed(&report, name);
    assert!(reason.contains("granted nothing under"), "{reason}");
    assert_none_failed_but(&report, &[name]);
}

#[tokio::test]
async fn billing_owner_unscoped_rejects_excess_access_by_case_name() {
    for (fault, expected) in [
        (
            "admits_other_module",
            "another module's unscoped run.result",
        ),
        (
            "admits_parent_owner",
            "the parent owner's unscoped run.result",
        ),
        ("opens_transcript", "the owner's unscoped session.read"),
        ("lets_send_through", "the owner's unscoped session.send"),
    ] {
        let report = exercise(true, true, Some((UNSCOPED, fault))).await;
        let reason = failed(&report, UNSCOPED);
        assert!(
            reason.contains(expected) && reason.contains("not refused"),
            "{fault}: {reason}"
        );
        assert_none_failed_but(&report, &[UNSCOPED]);
    }
}

#[tokio::test]
async fn billing_owner_unscoped_names_missing_route_fixture_and_optional_methods() {
    for missing_route in [true, false] {
        let mut subject = FakeSubject::new(Defects {
            billing_owner_fixture: true,
            no_billing_unscoped_routes: missing_route,
            ..Defects::default()
        });
        subject.capabilities.insert(Capability::BillingOwner);
        let dir = tempfile::tempdir().unwrap();
        let report = run_suite_with(
            &subject,
            dir.path(),
            SuiteOptions::new().only(|name| name == UNSCOPED),
        )
        .await
        .unwrap();
        if missing_route {
            assert!(
                matches!(report.outcome(UNSCOPED), Some(CaseOutcome::Inapplicable { reason }) if reason.contains("billing_unscoped_routes")),
                "{}",
                report.render()
            );
        } else {
            assert!(
                matches!(report.outcome(UNSCOPED), Some(CaseOutcome::PassedWithInapplicableRule { reason }) if ["session.fork_ask", "session.send_status", "session.release"].iter().all(|op| reason.contains(op))),
                "{}",
                report.render()
            );
        }
    }
}
