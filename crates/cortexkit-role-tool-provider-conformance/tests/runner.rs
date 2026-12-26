//! Tests of the runner itself, against the reference fake in `fake/`.
//! Conformance of a real provider is run by that provider, never here.

mod fake;

use cortexkit_role_tool_provider_conformance::{
    harness::KillMechanism, run_suite, wire::catalog::ToolVersion, Capability, CaseOutcome,
    SetupError, SuiteReport, SuiteVerdict, CASES,
};
use fake::{
    Defects, FakeSubject, LateCustodyDefect, SystemTextDefect, VersionDefect, ViewDefect,
    WithdrawEpochs, REFUSED_LISTED_PRESET,
};

const VERSION_CASES: &[(VersionDefect, &str)] = &[
    (
        VersionDefect::RefuseOlder,
        "tool_versions_older_minor_accepted",
    ),
    (
        VersionDefect::AcceptUnknownArgument,
        "tool_versions_newer_minor_argument_refused",
    ),
    (
        VersionDefect::WrongArgumentRefusalCode,
        "tool_versions_newer_minor_argument_refused",
    ),
    (
        VersionDefect::IncorrectMajorDetail,
        "tool_versions_different_major_refused",
    ),
    (
        VersionDefect::AcceptMalformed,
        "tool_versions_malformed_pin_refused",
    ),
    (
        VersionDefect::ForgetShipped,
        "tool_versions_shipped_tp1_admitted",
    ),
];

#[tokio::test]
async fn tool_versions_checks_reject_incorrect_providers_by_name() {
    let run_versioned = |version_defect| async move {
        run(&FakeSubject::new(Defects {
            versioned: true,
            version_defect,
            ..Defects::default()
        }))
        .await
    };
    let faithful = run_versioned(None).await;
    let missing = run_versioned(Some(VersionDefect::MissingFixture)).await;
    for &(defect, case) in VERSION_CASES {
        assert_passed(&faithful, case);
        assert!(failed(&missing, case).contains("requires tool_version_fixture"));
        let observed = run_versioned(Some(defect)).await;
        failed(&observed, case);
        assert!(observed.render().contains(case));
        for &(_, unaffected) in VERSION_CASES.iter().filter(|(_, name)| *name != case) {
            assert_passed(&observed, unaffected);
        }
    }
}

#[tokio::test]
async fn tool_versions_accept_an_argument_refusal_sent_as_an_error_result() {
    let run_as_result = |version_defect| async move {
        run(&FakeSubject::new(Defects {
            versioned: true,
            version_defect,
            version_refusal_as_result: true,
            ..Defects::default()
        }))
        .await
    };
    let faithful = run_as_result(None).await;
    for &(_, case) in VERSION_CASES {
        assert_passed(&faithful, case);
    }
    for defect in [
        VersionDefect::AcceptUnknownArgument,
        VersionDefect::WrongArgumentRefusalCode,
    ] {
        let observed = run_as_result(Some(defect)).await;
        failed(&observed, "tool_versions_newer_minor_argument_refused");
    }
}

#[tokio::test]
async fn tool_versions_initial_fixture_runs_all_cases_with_or_without_shipped_tp1() {
    let initial = Defects {
        initial_version: Some(ToolVersion::new(1, 0, 0)),
        ..Defects::default()
    };
    for initial_shipped_tp1 in [true, false] {
        let report = run(&FakeSubject::new(Defects {
            initial_shipped_tp1,
            ..initial
        }))
        .await;
        for &(_, case) in VERSION_CASES {
            assert_passed(&report, case);
        }
    }
    for &(defect, case) in VERSION_CASES {
        let report = run(&FakeSubject::new(Defects {
            initial_shipped_tp1: true,
            version_defect: Some(defect),
            ..initial
        }))
        .await;
        failed(&report, case);
        for &(_, unaffected) in VERSION_CASES.iter().filter(|(_, name)| *name != case) {
            assert_passed(&report, unaffected);
        }
    }
    let wrong_digest = run(&FakeSubject::new(Defects {
        initial_shipped_tp1: true,
        version_defect: Some(VersionDefect::WrongInitialShippedDigest),
        ..initial
    }))
    .await;
    assert!(failed(&wrong_digest, "tool_versions_shipped_tp1_admitted")
        .contains("exact current digest"));
}

#[tokio::test]
async fn tool_versions_initial_fixture_rejects_non_initial_live_versions() {
    for version in [ToolVersion::new(1, 1, 0), ToolVersion::new(1, 0, 1)] {
        let report = run(&FakeSubject::new(Defects {
            initial_version: Some(version),
            ..Defects::default()
        }))
        .await;
        for &(_, case) in VERSION_CASES {
            assert_eq!(
                failed(&report, case),
                format!("initial_tool_version_fixture requires echo at MAJOR.0.0, but its live version is {version}")
            );
        }
    }
}

#[tokio::test]
async fn tool_versions_rejects_both_fixtures() {
    let report = run(&FakeSubject::new(Defects {
        versioned: true,
        initial_version: Some(ToolVersion::new(1, 0, 0)),
        ..Defects::default()
    }))
    .await;
    for &(_, case) in VERSION_CASES {
        assert!(failed(&report, case)
            .contains("supply only one of tool_version_fixture and initial_tool_version_fixture"));
    }
}

#[tokio::test]
async fn notice_templates_live_case_checks_declarers_and_non_declarers() {
    for token in [None, Some("session-notices/v1")] {
        let report = run(&FakeSubject::new(Defects {
            session_notices_token: token,
            ..Defects::default()
        }))
        .await;
        assert_passed(&report, "catalog_notice_templates");
    }
}

#[tokio::test]
async fn system_text_facts_checks_reject_incorrect_providers_by_name() {
    for (defects, case) in [
        (
            Defects {
                refuse_system_text_facts: true,
                ..Defects::default()
            },
            "system_text_facts_accepted",
        ),
        (
            Defects {
                accept_malformed_system_text_facts: true,
                ..Defects::default()
            },
            "system_text_facts_malformed_refused",
        ),
    ] {
        let report = run(&FakeSubject::new(defects)).await;
        failed(&report, case);
    }
    let mut subject = FakeSubject::new(Defects {
        refuse_system_text_facts: true,
        ..Defects::default()
    });
    subject.capabilities.remove(&Capability::SystemTextFacts);
    let report = run(&subject).await;
    assert_passed(&report, "system_text_facts_legacy_omitted");
}

async fn run(subject: &FakeSubject) -> SuiteReport {
    let dir = tempfile::tempdir().unwrap();
    run_suite(subject, dir.path()).await.unwrap()
}

#[tokio::test]
async fn call_step_accepted_rejects_a_provider_that_refuses_step() {
    let case = "call_step_accepted";
    let faithful = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&faithful, case);

    let strict = run(&FakeSubject::new(Defects {
        refuse_call_step: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&strict, case).contains("unknown member"));
    assert!(strict.render().contains(case));
    assert_passed(&strict, "terminal_frame_on_success");
}

#[tokio::test]
async fn fork_calls_without_read_only_mark_are_inapplicable() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert!(
        matches!(report.outcome("fork_calls_honour_marker"), Some(CaseOutcome::Inapplicable { reason })
        if reason == "provider does not mark any tool read_only"),
        "{}",
        report.render()
    );
}

fn failed(report: &SuiteReport, case: &str) -> String {
    match report.outcome(case) {
        Some(CaseOutcome::Failed { reason }) => reason.clone(),
        other => panic!("{case} should fail, got {other:?}\n{}", report.render()),
    }
}

fn assert_passed(report: &SuiteReport, case: &str) {
    if case == "fork_calls_honour_marker"
        && matches!(report.outcome(case), Some(CaseOutcome::Inapplicable { reason })
            if reason == "provider does not mark any tool read_only")
    {
        return;
    }
    if case.starts_with("call_yield_")
        || case.starts_with("stop_session_")
        || case.starts_with("held_release_")
    {
        if let Some(CaseOutcome::Inapplicable { reason }) = report.outcome(case) {
            assert!(reason.contains("adapter supplies no"), "{case}: {reason}");
            return;
        }
    }
    // The reference fake declares neither reply custody nor session notices,
    // so those cases are skipped or not applicable in every suite run against
    // it, whichever defect a test switches on.
    if case.starts_with("reply_custody_") {
        if let Some(CaseOutcome::Skipped { missing }) = report.outcome(case) {
            assert!(
                missing.contains(&Capability::ReplyCustody),
                "{case}: {missing:?}"
            );
            return;
        }
    }
    if case == "session_notices_describe" {
        if let Some(CaseOutcome::Inapplicable { .. }) = report.outcome(case) {
            return;
        }
    }
    assert_eq!(
        report.outcome(case),
        Some(&CaseOutcome::Passed),
        "{}",
        report.render()
    );
}

fn assert_unaffected_unversioned_case(report: &SuiteReport, case: &str) {
    if VERSION_CASES.iter().any(|(_, name)| *name == case) {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::ToolVersions],
            }),
            "{case}: {}",
            report.render(),
        );
    } else {
        assert_passed(report, case);
    }
}

#[tokio::test]
async fn a_faithful_provider_passes_every_case_but_its_simulated_kills_fail_the_run() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_eq!(report.cases.len(), CASES.len());
    for spec in CASES {
        if spec.name.starts_with("reply_custody_") {
            assert!(
                matches!(report.outcome(spec.name), Some(CaseOutcome::Skipped { missing })
                if missing.contains(&Capability::ReplyCustody))
            );
            continue;
        }
        if [
            "system_text_default_served",
            "session_notices_describe",
            "fork_calls_honour_marker",
        ]
        .contains(&spec.name)
        {
            assert!(matches!(
                report.outcome(spec.name),
                Some(CaseOutcome::Inapplicable { .. })
            ));
            continue;
        }
        assert_unaffected_unversioned_case(&report, spec.name);
    }
    assert_eq!(report.kills.len(), 2);
    assert!(report
        .kills
        .iter()
        .all(|kill| kill.mechanism == KillMechanism::FaultHook));
    match &report.verdict {
        SuiteVerdict::Failed { reasons } => {
            assert_eq!(reasons.len(), 1, "{reasons:?}");
            assert!(reasons[0].contains("no kill in this run ended a real process"));
        }
        other => panic!("expected the real-kill rule to fail the run, got {other:?}"),
    }
}

const CARRIER_CUSTODY_CASES: &[&str] = &[
    "late_results_cursor_round_trip",
    "late_results_ack",
    "crash_after_prepared_not_started",
    "crash_after_authorized_not_started",
    "tool_result_held_reply_route_gating",
];

async fn rejects_late_custody_defect(defect: LateCustodyDefect, expected: &str) {
    let subject = FakeSubject::new(Defects {
        paginate_late_results: true,
        ..Defects::default()
    });
    let principals =
        cortexkit_role_tool_provider_conformance::ToolProviderSubject::scoped_principals(&subject)
            .unwrap();
    assert_ne!(principals.carrier, principals.scope.owner);
    let faithful = run(&subject).await;
    let failures: Vec<_> = CARRIER_CUSTODY_CASES
        .iter()
        .filter(|case| faithful.outcome(case) != Some(&CaseOutcome::Passed))
        .map(|case| format!("{case}: {:?}", faithful.outcome(case)))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    let faulty = run(&FakeSubject::new(Defects {
        late_custody: Some(defect),
        paginate_late_results: true,
        ..Defects::default()
    }))
    .await;
    for case in CARRIER_CUSTODY_CASES {
        let reason = failed(&faulty, case);
        assert!(reason.contains(expected), "{case}: {reason}");
        assert!(reason.contains("carrier"), "{case}: {reason}");
        assert!(reason.contains("owner"), "{case}: {reason}");
        println!("rejected {case}: {reason}");
    }
}

#[tokio::test]
async fn carrier_custody_rejects_owner_delivery() {
    rejects_late_custody_defect(LateCustodyDefect::OwnerInsteadOfCarrier, "scope owner").await;
}

#[tokio::test]
async fn carrier_custody_rejects_owner_feed_leakage() {
    rejects_late_custody_defect(LateCustodyDefect::CopyToOwner, "scope owner").await;
}

#[tokio::test]
async fn carrier_custody_rejects_duplicate_entries() {
    rejects_late_custody_defect(LateCustodyDefect::DuplicateCarrierEntry, "found 2").await;
}

#[tokio::test]
async fn a_second_terminal_frame_on_cancel_fails_the_terminal_frame_case() {
    let report = run(&FakeSubject::new(Defects {
        double_terminal_on_cancel: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "terminal_frame_on_cancel");
    assert!(reason.contains("2 terminal frames"), "{reason}");
    assert_passed(&report, "terminal_frame_on_success");
}

#[tokio::test]
async fn refusing_a_key_never_held_fails_the_unknown_call_case() {
    let report = run(&FakeSubject::new(Defects {
        refuse_unknown_call: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "withdraw_unknown_call");
    assert!(reason.contains("not unknown_call"), "{reason}");
}

#[tokio::test]
async fn a_provider_that_wants_the_exact_epoch_fails_the_later_epoch_case() {
    let report = run(&FakeSubject::new(Defects {
        withdraw_epochs: WithdrawEpochs::OnlyOwn,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "withdraw_under_a_later_epoch");
    assert!(reason.contains("withdraw_not_permitted"), "{reason}");
    assert_passed(&report, "withdraw_under_an_earlier_epoch_refused");
}

#[tokio::test]
async fn a_provider_that_ignores_the_epoch_fails_the_earlier_epoch_case() {
    let report = run(&FakeSubject::new(Defects {
        withdraw_epochs: WithdrawEpochs::Any,
        ..Defects::default()
    }))
    .await;
    failed(&report, "withdraw_under_an_earlier_epoch_refused");
    assert_passed(&report, "withdraw_under_a_later_epoch");
}

#[tokio::test]
async fn running_a_held_call_after_restart_fails_both_crash_cases() {
    let report = run(&FakeSubject::new(Defects {
        run_held_calls_on_restart: true,
        ..Defects::default()
    }))
    .await;
    for case in [
        "crash_after_prepared_not_started",
        "crash_after_authorized_not_started",
    ] {
        let reason = failed(&report, case);
        assert!(reason.contains("ran the call"), "{case}: {reason}");
    }
}

#[tokio::test]
async fn a_root_level_union_fails_the_flatness_case() {
    let report = run(&FakeSubject::new(Defects {
        root_union_schema: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_schemas_flat");
    assert!(reason.contains("anyOf"), "{reason}");
}

#[tokio::test]
async fn an_untyped_property_fails_the_portability_case_by_tool_and_path() {
    let report = run(&FakeSubject::new(Defects {
        untyped_property: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_schemas_portable");
    assert!(reason.contains(fake::SLOW), "{reason}");
    assert!(reason.contains("/properties/surface"), "{reason}");
    assert!(reason.contains("declares no type"), "{reason}");
    // The schema is valid JSON Schema, so only the portability case objects.
    assert_passed(&report, "catalog_schemas_flat");
    assert_passed(&report, "catalog_schema_digest_stable");
    assert_passed(&report, "catalog_reply_valid");
}

#[tokio::test]
async fn an_invalid_reply_fails_the_catalog_reply_case_by_tool_and_member() {
    let report = run(&FakeSubject::new(Defects {
        invalid_reply: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_reply_valid");
    assert!(reason.contains("invalid_answer"), "{reason}");
    assert!(reason.contains(fake::QUICK), "{reason}");
    assert!(reason.contains("reply.max_ms"), "{reason}");
    assert_passed(&report, "catalog_schemas_flat");
    assert_passed(&report, "catalog_schema_digest_stable");
    assert_passed(&report, "catalog_digest_only");
}

#[tokio::test]
async fn malformed_tool_result_v1_reply_fails_by_case_tool_and_member() {
    let report = run(&FakeSubject::new(Defects {
        malformed_result: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "tool_result_v1_valid");
    assert!(reason.contains(fake::QUICK), "{reason}");
    assert!(
        reason.contains("content: must contain at least one part"),
        "{reason}"
    );
    assert_passed(&report, "catalog_schemas_flat");
    assert_passed(&report, "terminal_frame_on_success");
}

#[tokio::test]
async fn tool_result_v1_is_sent_only_to_a_route_that_declares_support() {
    let mut subject = FakeSubject::new(Defects {
        ignore_consumer_capabilities: true,
        mcp_shaped_legacy: true,
        ..Defects::default()
    });
    subject.result_calls = vec![(fake::QUICK.into(), serde_json::json!({"fail": true}))];
    let report = run(&subject).await;
    let reason = failed(&report, "tool_result_legacy_route_unchanged");
    assert!(reason.contains(fake::QUICK), "{reason}");
    assert!(reason.contains("without consumer declaration"), "{reason}");
    assert!(reason.contains("JSON pointer \"/errorCode\""), "{reason}");
    assert_passed(&report, "tool_result_v1_valid");
    assert_passed(&report, "terminal_frame_on_success");
}

#[tokio::test]
async fn mcp_shaped_legacy_reply_matches_the_supplied_fixture() {
    let mut subject = FakeSubject::new(Defects {
        mcp_shaped_legacy: true,
        ..Defects::default()
    });
    subject.result_calls = subject
        .legacy_replies
        .iter()
        .map(|(call, _)| call.clone())
        .collect();
    for (_, body) in &subject.legacy_replies {
        assert!(
            serde_json::from_value::<cortexkit_role_tool_provider::result::ToolResult>(
                body.clone()
            )
            .is_ok()
        );
    }
    let report = run(&subject).await;
    assert_passed(&report, "tool_result_legacy_route_unchanged");
    assert_passed(&report, "tool_result_v1_valid");
}

#[tokio::test]
async fn without_legacy_reply_the_legacy_case_is_skipped_never_passed() {
    let mut subject = FakeSubject::new(Defects {
        mcp_shaped_legacy: true,
        ..Defects::default()
    });
    subject.legacy_replies.clear();
    subject.capabilities.remove(&Capability::LegacyReply);
    // Skip the simulated crash_after_prepared_not_started and
    // crash_after_authorized_not_started cases: they fail the suite independently
    // of legacy-reply coverage because they cannot kill a real process.
    subject.capabilities.remove(&Capability::ApprovalExecution);
    let report = run(&subject).await;
    assert_passed(&report, "tool_result_v1_valid");
    assert_eq!(
        report.outcome("tool_result_legacy_route_unchanged"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::LegacyReply],
        })
    );
    assert_eq!(
        report.verdict,
        SuiteVerdict::ConformingForDeclaredCapabilities {
            skipped: vec![
                Capability::ToolVersions,
                Capability::ApprovalExecution,
                Capability::ReplyCustody,
                Capability::ReplyCustodyPure,
                Capability::ReplyCustodyHeld,
                Capability::ReplyCustodyRefusal,
                Capability::ReplyCustodyCatalogChange,
                Capability::LegacyReply
            ],
        },
        "{}",
        report.render()
    );
    assert!(report.render().contains(
        "SKIP tool_result_legacy_route_unchanged (requires tool-result/v1, legacy_reply; missing legacy_reply)"
    ));
}

#[tokio::test]
async fn declaring_legacy_reply_without_a_fixture_fails_by_tool_name() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.legacy_replies.clear();
    let report = run(&subject).await;
    let reason = failed(&report, "tool_result_legacy_route_unchanged");
    assert!(reason.contains(fake::QUICK), "{reason}");
    assert!(
        reason.contains("legacy_reply missing for probe"),
        "{reason}"
    );
    assert_passed(&report, "tool_result_v1_valid");
}

#[tokio::test]
async fn legacy_reply_mismatch_names_the_first_differing_json_pointer() {
    use serde_json::json;
    for (expected, pointer) in [
        (
            json!({"content": [{"type": "text", "text": "Changed."}], "isError": false}),
            "/content/0/text",
        ),
        (json!({"content": [], "isError": false}), "/content/0"),
        (
            json!({"content": [{"type": "text", "text": "Legacy greeting."}, null], "isError": false}),
            "/content/1",
        ),
        (
            json!({"content": [{"type": "text", "text": "Legacy greeting."}], "isError": false, "a~/": null}),
            "/a~0~1",
        ),
        (
            json!({"content": [{"type": "text", "text": "Legacy greeting."}]}),
            "/isError",
        ),
        (json!(null), ""),
    ] {
        let mut subject = FakeSubject::new(Defects {
            mcp_shaped_legacy: true,
            ..Defects::default()
        });
        subject.legacy_replies[0].1 = expected;
        let report = run(&subject).await;
        let reason = failed(&report, "tool_result_legacy_route_unchanged");
        assert!(reason.contains(fake::QUICK), "{reason}");
        assert!(
            reason.ends_with(&format!("JSON pointer {pointer:?}")),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn refused_reply_without_error_fails_only_the_typed_result_case() {
    let subject = |refused_without_error| {
        let mut subject = FakeSubject::new(Defects {
            refused_without_error,
            mcp_shaped_legacy: true,
            ..Defects::default()
        });
        subject
            .result_calls
            .push((fake::QUICK.into(), serde_json::json!({"fail": true})));
        subject
    };
    assert_passed(&run(&subject(false)).await, "tool_result_v1_valid");
    let report = run(&subject(true)).await;
    assert!(
        failed(&report, "tool_result_v1_valid").contains("refused: requires isError to be true")
    );
    assert_eq!(
        report
            .cases
            .iter()
            .filter(|case| matches!(case.outcome, CaseOutcome::Failed { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn held_reply_requires_both_route_declarations() {
    let report = run(&FakeSubject::new(Defects {
        held_on_content_only: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "tool_result_held_reply_route_gating");
    assert!(reason.contains("held marker disagrees"), "{reason}");
    assert!(reason.contains("[\"tool-result/v1\"]"), "{reason}");
    assert_passed(&report, "tool_result_v1_valid");
}

#[tokio::test]
async fn held_reply_case_requires_a_positive_held_marker() {
    let report = run(&FakeSubject::new(Defects {
        omit_held_marker: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "tool_result_held_reply_route_gating");
    assert!(reason.contains("held marker disagrees"), "{reason}");
    assert_passed(&report, "tool_result_v1_valid");
}

#[tokio::test]
async fn held_reply_case_validates_the_interim_body() {
    let report = run(&FakeSubject::new(Defects {
        held_is_error: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "tool_result_held_reply_route_gating");
    assert!(
        reason.contains("held: must not accompany isError: true"),
        "{reason}"
    );
    assert_passed(&report, "tool_result_v1_valid");
}

#[tokio::test]
async fn undeclared_held_reply_fixture_is_skipped_by_name() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::HeldReplyV1);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("tool_result_held_reply_route_gating"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::HeldReplyV1],
        })
    );
}

#[tokio::test]
async fn opaque_tools_skip_tool_result_v1_by_name_never_pass() {
    let mut subject = FakeSubject::new(Defects {
        opaque_result: true,
        ..Defects::default()
    });
    // Even a manually supplied flag cannot substitute for the catalog declaration.
    subject.capabilities.insert(Capability::ToolResultV1);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("tool_result_v1_valid"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::ToolResultV1],
        })
    );
    assert!(report.render().contains("SKIP tool_result_v1_valid"));
    assert_passed(&report, "terminal_frame_on_success");
}

#[tokio::test]
async fn catalog_tool_result_v1_declaration_cannot_be_opted_out_of() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::ToolResultV1);
    let report = run(&subject).await;
    assert_passed(&report, "tool_result_v1_valid");
}

#[tokio::test]
async fn capability_guides_are_refused_for_tags_no_catalog_tool_carries() {
    let report = run(&FakeSubject::new(Defects {
        uncarried_capability_guide: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_schemas_flat");
    assert!(
        reason.contains("invalid_answer: capability_guides[browser.use/v1]: no tool in the answer carries this tag"),
        "{reason}"
    );
}

#[tokio::test]
async fn invalid_modes_fail_the_catalog_case_by_tool_and_member() {
    let report = run(&FakeSubject::new(Defects {
        invalid_modes: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_modes_valid");
    assert!(reason.contains("invalid_answer: echo modes:"), "{reason}");
    assert!(reason.contains("must not be empty"), "{reason}");
}

#[tokio::test]
async fn a_null_emits_events_fails_the_boolean_case_by_tool_and_member() {
    // `null` decodes as absence, so only a check of the raw answer sees it;
    // every other catalog case still passes.
    let report = run(&FakeSubject::new(Defects {
        emits_events_override: Some("null"),
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_emits_events_boolean");
    assert!(
        reason.contains("invalid_answer: echo emits_events: must be a boolean, got null"),
        "{reason}"
    );
    assert_passed(&report, "catalog_schemas_flat");
    assert_passed(&report, "catalog_modes_valid");
}

#[tokio::test]
async fn a_string_emits_events_fails_the_boolean_case_by_tool_and_member() {
    let report = run(&FakeSubject::new(Defects {
        emits_events_override: Some("\"false\""),
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_emits_events_boolean");
    assert!(
        reason.contains("invalid_answer: echo emits_events: must be a boolean, got \"false\""),
        "{reason}"
    );
}

#[tokio::test]
async fn ignoring_bind_mode_fails_the_mode_case() {
    let report = run(&FakeSubject::new(Defects {
        ignore_call_mode: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "call_mode_matches_catalog");
    assert!(reason.contains("an unlisted-mode call"), "{reason}");
    for case in &report.cases {
        if case.case == "system_text_default_served" {
            assert!(matches!(case.outcome, CaseOutcome::Inapplicable { .. }));
        } else if case.case != "call_mode_matches_catalog" {
            assert_unaffected_unversioned_case(&report, case.case);
        }
    }
}

#[tokio::test]
async fn refusing_a_listed_mode_fails_the_mode_case() {
    let report = run(&FakeSubject::new(Defects {
        refuse_served_mode: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "call_mode_matches_catalog");
    assert!(reason.contains("the listed-mode call failed"), "{reason}");
    assert_passed(&report, "catalog_modes_valid");
    assert_passed(&report, "terminal_frame_on_success");
}

#[tokio::test]
async fn no_restricted_mode_fixture_is_skipped_by_name_never_passed() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.mode_probe = None;
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("call_mode_matches_catalog"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::CallModes],
        })
    );
    assert!(report
        .render()
        .contains("SKIP call_mode_matches_catalog (requires call_modes; missing call_modes)"));
    assert!(!report.render().contains("PASS call_mode_matches_catalog"));
    assert_passed(&report, "catalog_modes_valid");
}

#[tokio::test]
async fn accepting_malformed_model_fails_the_model_case() {
    let report = run(&FakeSubject::new(Defects {
        accept_malformed_model: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_model_malformed_refused");
    assert!(reason.contains("not an error frame"), "{reason}");
}

#[tokio::test]
async fn catalog_model_case_is_skipped_without_the_live_token() {
    let report = run(&FakeSubject::new(Defects {
        omit_catalog_model: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("catalog_model_malformed_refused"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::CatalogModel],
        })
    );
}

#[tokio::test]
async fn catalog_tools_cases_pass_when_a_provider_honors_the_list() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "catalog_tools_narrowed");
    assert_passed(&report, "catalog_tools_refused");
}

#[tokio::test]
async fn catalog_removed_passes_when_a_provider_honors_the_request() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "catalog_removed");
}

#[tokio::test]
async fn catalog_removed_fails_when_a_notice_names_a_served_tool() {
    let report = run(&FakeSubject::new(Defects {
        removed_names_served_tool: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_removed");
    assert!(reason.contains("names a served tool"), "{reason}");
    assert!(report.render().contains("FAIL catalog_removed:"));
}

#[tokio::test]
async fn catalog_removed_is_skipped_without_the_live_token() {
    let mut subject = FakeSubject::new(Defects {
        omit_catalog_removed: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::CatalogRemoved);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("catalog_removed"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::CatalogRemoved],
        })
    );
}

#[tokio::test]
async fn catalog_tools_narrowed_fails_when_the_provider_ignores_the_list() {
    let report = run(&FakeSubject::new(Defects {
        ignore_catalog_tools: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_tools_narrowed");
    assert!(
        reason.contains("unchanged entries in provider order"),
        "{reason}"
    );
    assert!(report.render().contains("FAIL catalog_tools_narrowed:"));
}

#[tokio::test]
async fn catalog_tools_refused_fails_when_the_provider_names_the_wrong_field() {
    let report = run(&FakeSubject::new(Defects {
        wrong_catalog_tools_field: true,
        ..Defects::default()
    }))
    .await;
    assert_passed(&report, "catalog_tools_narrowed");
    let reason = failed(&report, "catalog_tools_refused");
    assert!(
        reason.contains("not invalid_request {field: \"params.tools[1]\"}"),
        "{reason}"
    );
    assert!(report.render().contains("FAIL catalog_tools_refused:"));
}

#[tokio::test]
async fn catalog_tools_cases_are_skipped_without_the_live_token() {
    let mut subject = FakeSubject::new(Defects {
        omit_catalog_tools: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::CatalogTools);
    let report = run(&subject).await;
    for case in ["catalog_tools_narrowed", "catalog_tools_refused"] {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::CatalogTools],
            })
        );
    }
}

#[tokio::test]
async fn catalog_direct_cases_pass_when_a_provider_honors_the_list() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "catalog_direct_narrowed");
    assert_passed(&report, "catalog_direct_refused");
}

#[tokio::test]
async fn catalog_direct_narrowed_fails_when_the_provider_ignores_the_list() {
    let report = run(&FakeSubject::new(Defects {
        ignore_catalog_direct: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_direct_narrowed");
    assert!(reason.contains("params.direct []: expected []"), "{reason}");
    assert_passed(&report, "catalog_direct_refused");
}

#[tokio::test]
async fn catalog_direct_refused_fails_when_the_provider_names_the_wrong_field() {
    let report = run(&FakeSubject::new(Defects {
        wrong_catalog_direct_field: true,
        ..Defects::default()
    }))
    .await;
    assert_passed(&report, "catalog_direct_narrowed");
    let reason = failed(&report, "catalog_direct_refused");
    assert!(
        reason.contains("not invalid_request {field: \"params.direct[1]\"}"),
        "{reason}"
    );
}

#[tokio::test]
async fn catalog_direct_cases_are_skipped_without_the_live_token() {
    let mut subject = FakeSubject::new(Defects {
        omit_catalog_direct: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::CatalogDirect);
    let report = run(&subject).await;
    for case in ["catalog_direct_narrowed", "catalog_direct_refused"] {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::CatalogDirect],
            })
        );
    }
    assert_passed(&report, "catalog_tools_narrowed");
}

#[tokio::test]
async fn tool_views_valid_checks_served_summaries_and_reads() {
    let faithful = run(&FakeSubject::new(Defects {
        versioned: true,
        ..Defects::default()
    }))
    .await;
    assert_passed(&faithful, "tool_views_valid");
    for (defect, expected) in [
        (ViewDefect::MissingNow, "missing field `now`"),
        (ViewDefect::UndeclaredField, "summary[0].what.field"),
        (ViewDefect::MissingReadIds, "reads[0].ids"),
    ] {
        let report = run(&FakeSubject::new(Defects {
            view_defect: Some(defect),
            ..Defects::default()
        }))
        .await;
        let reason = failed(&report, "tool_views_valid");
        assert!(reason.contains(expected), "{reason}");
        assert!(report.render().contains("tool_views_valid"));
    }
}

#[tokio::test]
async fn tool_views_valid_is_skipped_without_the_live_token() {
    let mut subject = FakeSubject::new(Defects {
        omit_tool_views: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::ToolViews);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("tool_views_valid"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::ToolViews],
        })
    );
}

#[tokio::test]
async fn catalog_text_override_cases_pass_when_the_provider_honors_the_name() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "catalog_text_override_applied");
    assert_passed(&report, "catalog_text_override_refused");
}

#[tokio::test]
async fn catalog_text_override_applied_fails_when_the_provider_ignores_the_name() {
    let report = run(&FakeSubject::new(Defects {
        ignore_catalog_text_override: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_text_override_applied");
    assert!(reason.contains("expected text_override"), "{reason}");
    assert_passed(&report, "catalog_text_override_refused");
}

#[tokio::test]
async fn catalog_text_override_refused_fails_when_the_provider_gives_the_wrong_reason() {
    let report = run(&FakeSubject::new(Defects {
        wrong_catalog_text_override_reason: true,
        ..Defects::default()
    }))
    .await;
    assert_passed(&report, "catalog_text_override_applied");
    let reason = failed(&report, "catalog_text_override_refused");
    assert!(
        reason.contains("detail.reason") && reason.contains("unknown_override"),
        "{reason}"
    );
}

#[tokio::test]
async fn catalog_text_override_cases_require_a_probe_for_the_live_token() {
    let report = run(&FakeSubject::new(Defects {
        omit_catalog_text_override_probe: true,
        ..Defects::default()
    }))
    .await;
    for case in [
        "catalog_text_override_applied",
        "catalog_text_override_refused",
    ] {
        let reason = failed(&report, case);
        assert!(
            reason.contains("needs catalog_text_override_probe"),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn catalog_text_override_cases_are_skipped_without_the_live_token() {
    let mut subject = FakeSubject::new(Defects {
        omit_catalog_text_override: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::CatalogTextOverride);
    let report = run(&subject).await;
    for case in [
        "catalog_text_override_applied",
        "catalog_text_override_refused",
    ] {
        assert_eq!(
            report.outcome(case),
            Some(&CaseOutcome::Skipped {
                missing: vec![Capability::CatalogTextOverride],
            })
        );
    }
}

#[tokio::test]
async fn an_undefined_unprefixed_capability_tag_fails_the_catalog_case() {
    let report = run(&FakeSubject::new(Defects {
        undefined_unprefixed_tag: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_schemas_flat");
    assert!(reason.contains("code.refactor/v1"), "{reason}");
    assert!(reason.contains("DEFINED_CAPABILITY_TAGS"), "{reason}");
}

#[tokio::test]
async fn guessing_a_variant_for_an_undefined_preset_fails_the_unknown_preset_case() {
    let report = run(&FakeSubject::new(Defects {
        accept_any_preset: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_unknown_preset_refused");
    assert!(reason.contains("not an error frame"), "{reason}");
    assert_passed(&report, "catalog_digest_only");
}

#[tokio::test]
async fn refusing_a_listed_preset_fails_the_listed_presets_case_by_name() {
    let report = run(&FakeSubject::new(Defects {
        list_refused_preset: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "catalog_listed_presets_served");
    assert!(
        reason.contains(&format!("{REFUSED_LISTED_PRESET:?}")),
        "{reason}"
    );
    assert!(reason.contains("not a response"), "{reason}");
    assert_passed(&report, "catalog_unknown_preset_refused");
    assert_passed(&report, "catalog_digest_only");
}

#[tokio::test]
async fn a_provider_listing_no_presets_skips_the_listed_presets_case() {
    let report = run(&FakeSubject::new(Defects {
        list_no_presets: true,
        ..Defects::default()
    }))
    .await;
    assert_eq!(
        report.outcome("catalog_listed_presets_served"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::Presets],
        })
    );
    assert!(report
        .render()
        .contains("SKIP catalog_listed_presets_served (requires presets; missing presets)"));
    assert_passed(&report, "catalog_unknown_preset_refused");
}

#[tokio::test]
async fn digesting_a_json_wrapper_fails_system_text_digests_match_text_by_name() {
    let report = run(&FakeSubject::new(Defects {
        system_text: Some(SystemTextDefect::WrappedDigests),
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "system_text_digests_match_text");
    let expected = cortexkit_role_tool_provider_conformance::wire::catalog::system_text_digest(
        fake::SYSTEM_TEXT,
    );
    let received = cortexkit_role_tool_provider_conformance::wire::catalog::composition_digest(
        &serde_json::json!({ "text": fake::SYSTEM_TEXT }),
    )
    .unwrap();
    assert_ne!(received, expected);
    assert!(reason.contains("system_text.item_digest"), "{reason}");
    assert!(reason.contains(&received), "{reason}");
    assert!(
        reason.contains(&format!("expected digest {expected}")),
        "{reason}"
    );
    for spec in CASES {
        // The optional-preset case applies the same checks to its preset-less
        // answer, so the wrapped digest fails it too, under its own name.
        if spec.name == "system_text_preset_optional_served" {
            let reason = failed(&report, spec.name);
            assert!(reason.contains("system_text.item_digest"), "{reason}");
        } else if !spec.name.starts_with("reply_custody_")
            && ![
                "system_text_digests_match_text",
                "system_text_default_served",
                "session_notices_describe",
            ]
            .contains(&spec.name)
        {
            assert_unaffected_unversioned_case(&report, spec.name);
        }
    }
}

#[tokio::test]
async fn item_digest_hashes_text_and_both_digests_use_lowercase_hex() {
    use SystemTextDefect::*;
    for (defect, field) in [
        (WrappedItemDigest, "item_digest"),
        (UppercaseItemDigest, "item_digest"),
        (UppercasePreflightDigest, "preflight_digest"),
        (MissingItemDigest, "item_digest"),
        (MissingPreflightDigest, "preflight_digest"),
    ] {
        let report = run(&FakeSubject::new(Defects {
            system_text: Some(defect),
            ..Defects::default()
        }))
        .await;
        let reason = failed(&report, "system_text_digests_match_text");
        assert!(
            reason.contains(&format!("system_text.{field} received")),
            "{defect:?}: {reason}"
        );
        let expected = cortexkit_role_tool_provider_conformance::wire::catalog::system_text_digest(
            fake::SYSTEM_TEXT,
        );
        if field == "item_digest" {
            assert!(
                reason.contains(&format!("expected digest {expected}")),
                "{defect:?}: {reason}"
            );
        } else {
            assert!(reason.contains("provider-defined"), "{defect:?}: {reason}");
            assert!(
                reason.contains("64 lowercase hex characters"),
                "{defect:?}: {reason}"
            );
        }
        assert_passed(&report, "catalog_digest_only");
    }
}

#[tokio::test]
async fn system_text_requires_text_and_sorted_deduplicated_tool_names() {
    use SystemTextDefect::*;
    for (defect, field) in [
        (MissingAnswer, "system_text received"),
        (MissingText, "system_text.text received"),
        (MissingToolNames, "system_text.tool_names received"),
        (UnsortedToolNames, "system_text.tool_names received"),
        (DuplicateToolNames, "system_text.tool_names received"),
    ] {
        let report = run(&FakeSubject::new(Defects {
            system_text: Some(defect),
            ..Defects::default()
        }))
        .await;
        let reason = failed(&report, "system_text_digests_match_text");
        assert!(reason.contains(field), "{defect:?}: {reason}");
        assert_passed(&report, "catalog_digest_only");
    }
}

#[tokio::test]
async fn declaring_system_text_without_request_arguments_fails_the_case() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.system_text_arguments = None;
    let report = run(&subject).await;
    let reason = failed(&report, "system_text_digests_match_text");
    assert!(
        reason.contains("supplies no system-text catalog arguments"),
        "{reason}"
    );
    subject.system_text_arguments = Some(serde_json::json!({ "params": {} }));
    let report = run(&subject).await;
    let reason = failed(&report, "system_text_digests_match_text");
    assert!(
        reason.contains("request system_text received null"),
        "{reason}"
    );
    subject.system_text_arguments = Some(serde_json::json!({
        "system_text": { "preset": "default", "params": {} }, "digest_only": true,
    }));
    let report = run(&subject).await;
    let reason = failed(&report, "system_text_digests_match_text");
    assert!(
        reason.contains("digest_only, not a full answer"),
        "{reason}"
    );
}

#[tokio::test]
async fn a_provider_defined_preflight_digest_need_not_equal_the_text_digest() {
    let text_digest = cortexkit_role_tool_provider_conformance::wire::catalog::system_text_digest(
        fake::SYSTEM_TEXT,
    );
    assert_ne!(fake::system_text_preflight_digest(), text_digest);
    for defect in [None, Some(SystemTextDefect::WrappedPreflightDigest)] {
        let report = run(&FakeSubject::new(Defects {
            system_text: defect,
            ..Defects::default()
        }))
        .await;
        assert_passed(&report, "system_text_digests_match_text");
        assert_passed(&report, "system_text_preflight_digest_stable");
    }
}

#[tokio::test]
async fn changing_either_digest_fails_system_text_preflight_digest_stable_by_name() {
    for (defect, field) in [
        (SystemTextDefect::ChangingItemDigest, "item_digest"),
        (
            SystemTextDefect::ChangingPreflightDigest,
            "preflight_digest",
        ),
    ] {
        let report = run(&FakeSubject::new(Defects {
            system_text: Some(defect),
            ..Defects::default()
        }))
        .await;
        let reason = failed(&report, "system_text_preflight_digest_stable");
        assert!(
            reason.contains(&format!("second system_text.{field} received")),
            "{defect:?}: {reason}"
        );
        assert!(reason.contains("expected digest"), "{reason}");
        assert_passed(&report, "system_text_digests_match_text");
    }
}

#[tokio::test]
async fn refusing_a_preset_less_system_text_item_fails_the_optional_preset_case_by_name() {
    // A provider whose release still requires the item's preset refuses the
    // request as malformed; the other system-text cases, which always send a
    // preset, still pass.
    let report = run(&FakeSubject::new(Defects {
        refuse_preset_less_system_text: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "system_text_preset_optional_served");
    assert!(reason.contains("refused as invalid_params"), "{reason}");
    assert!(reason.contains("without a preset"), "{reason}");
    for spec in CASES {
        if !spec.name.starts_with("reply_custody_")
            && ![
                "system_text_preset_optional_served",
                "system_text_default_served",
                "session_notices_describe",
            ]
            .contains(&spec.name)
        {
            assert_unaffected_unversioned_case(&report, spec.name);
        }
    }
}

#[tokio::test]
async fn answering_another_variant_without_a_preset_fails_the_optional_preset_case_by_name() {
    let report = run(&FakeSubject::new(Defects {
        preset_less_system_text_is_lean: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "system_text_preset_optional_served");
    assert!(reason.contains("system_text.text received"), "{reason}");
    assert!(
        reason.contains("the answer for the default preset \"default\""),
        "{reason}"
    );
    assert_passed(&report, "system_text_digests_match_text");
    assert_passed(&report, "system_text_preflight_digest_stable");
}

#[tokio::test]
async fn an_unnamed_default_preset_checks_only_that_the_preset_less_item_is_served() {
    // Without a named default the kit cannot tell which variant answered, so
    // a wrong variant passes; a refusal still fails.
    let mut subject = FakeSubject::new(Defects {
        preset_less_system_text_is_lean: true,
        ..Defects::default()
    });
    subject.system_text_default_preset = None;
    assert_passed(&run(&subject).await, "system_text_preset_optional_served");

    let mut subject = FakeSubject::new(Defects {
        refuse_preset_less_system_text: true,
        ..Defects::default()
    });
    subject.system_text_default_preset = None;
    let report = run(&subject).await;
    let reason = failed(&report, "system_text_preset_optional_served");
    assert!(reason.contains("refused as invalid_params"), "{reason}");
}

#[tokio::test]
async fn a_provider_not_declaring_the_optional_preset_skips_the_case_by_name() {
    // An older provider refuses a preset-less item; not declaring the
    // capability reports the case as not applicable instead of failed.
    let mut subject = FakeSubject::new(Defects {
        refuse_preset_less_system_text: true,
        ..Defects::default()
    });
    subject
        .capabilities
        .remove(&Capability::SystemTextOptionalPreset);
    let report = run(&subject).await;
    assert_eq!(
        report.outcome("system_text_preset_optional_served"),
        Some(&CaseOutcome::Skipped {
            missing: vec![Capability::SystemTextOptionalPreset],
        })
    );
    assert!(report.render().contains(
        "SKIP system_text_preset_optional_served (requires system_text, \
         system_text_optional_preset; missing system_text_optional_preset)"
    ));
    assert_passed(&report, "system_text_digests_match_text");
}

#[tokio::test]
async fn a_case_whose_capability_is_undeclared_is_skipped_never_passed() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.remove(&Capability::ApprovalExecution);
    subject.capabilities.remove(&Capability::DisableTool);
    subject.capabilities.remove(&Capability::SystemText);
    let report = run(&subject).await;
    for case in [
        "catalog_disabled_tool_absent",
        "call_disabled_tool_refused_by_name",
        "system_text_digests_match_text",
        "system_text_preflight_digest_stable",
        "system_text_preset_optional_served",
        "late_results_cursor_round_trip",
        "late_results_ack",
        "crash_after_prepared_not_started",
        "crash_after_authorized_not_started",
    ] {
        assert!(
            matches!(report.outcome(case), Some(CaseOutcome::Skipped { missing }) if !missing.is_empty()),
            "{case}: {:?}",
            report.outcome(case)
        );
    }
    assert!(report.kills.is_empty());
    assert_eq!(
        report.verdict,
        SuiteVerdict::ConformingForDeclaredCapabilities {
            skipped: vec![
                Capability::ToolVersions,
                Capability::DisableTool,
                Capability::ApprovalExecution,
                Capability::ReplyCustody,
                Capability::ReplyCustodyPure,
                Capability::ReplyCustodyHeld,
                Capability::ReplyCustodyRefusal,
                Capability::ReplyCustodyCatalogChange,
                Capability::SystemText
            ],
        },
        "{}",
        report.render()
    );
}

#[tokio::test]
async fn forgetting_acks_fails_the_ack_case() {
    let report = run(&FakeSubject::new(Defects {
        forget_acks: true,
        ..Defects::default()
    }))
    .await;
    let reason = failed(&report, "late_results_ack");
    assert!(reason.contains("still served"), "{reason}");
    assert_passed(&report, "late_results_cursor_round_trip");
}

#[tokio::test]
async fn a_used_work_dir_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("left-over"), b"x").unwrap();
    let error = run_suite(&FakeSubject::new(Defects::default()), dir.path())
        .await
        .unwrap_err();
    assert!(matches!(error, SetupError::WorkDirNotEmpty(_)));
}

#[tokio::test]
async fn user_command_faults_fail_their_named_cases() {
    for (defect, case) in [
        ("catalog", "user_commands_catalog"),
        ("reply", "user_commands_reply"),
        ("repeat", "user_commands_repeat"),
        ("repeat_bytes", "user_commands_repeat"),
        ("codemode", "user_commands_codemode_refused"),
        ("flow", "user_commands_flow_refused"),
        ("accepted", "user_commands_accepted_late"),
    ] {
        let report = run(&FakeSubject::new(Defects {
            user_command: Some(defect),
            ..Defects::default()
        }))
        .await;
        failed(&report, case);
    }
}

#[tokio::test]
async fn user_command_codemode_scope_is_refused() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert_passed(&report, "user_commands_codemode_refused");
    assert_passed(&report, "user_commands_flow_refused");
}

#[tokio::test]
async fn system_text_default_served() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.insert(Capability::SystemTextDefault);
    assert_passed(&run(&subject).await, "system_text_default_served");
}

#[tokio::test]
async fn system_text_default_refusing_provider_fails_by_name() {
    let mut subject = FakeSubject::new(Defects {
        refuse_preset_less_system_text: true,
        ..Defects::default()
    });
    subject.capabilities.insert(Capability::SystemTextDefault);
    subject
        .capabilities
        .remove(&Capability::SystemTextOptionalPreset);
    let report = run(&subject).await;
    let reason = failed(&report, "system_text_default_served");
    assert!(reason.contains("refused as invalid_params"), "{reason}");
    let failures: Vec<_> = report
        .cases
        .iter()
        .filter_map(|case| matches!(case.outcome, CaseOutcome::Failed { .. }).then_some(case.case))
        .collect();
    assert_eq!(failures, ["system_text_default_served"]);
}

#[tokio::test]
async fn system_text_default_undeclared_is_not_applicable() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    assert!(matches!(report.outcome("system_text_default_served"),
        Some(CaseOutcome::Inapplicable { reason }) if reason == "provider does not declare system-text-default/v1"));
    assert!(report.render().contains("N/A system_text_default_served"));
}

#[tokio::test]
async fn reply_custody_undeclared_cases_are_skipped_never_passed() {
    let report = run(&FakeSubject::new(Defects::default())).await;
    let mut count = 0;
    for spec in CASES
        .iter()
        .filter(|spec| spec.name.starts_with("reply_custody_"))
    {
        count += 1;
        assert!(
            matches!(report.outcome(spec.name), Some(CaseOutcome::Skipped { missing })
            if missing.contains(&Capability::ReplyCustody)),
            "{}: {:?}",
            spec.name,
            report.outcome(spec.name)
        );
    }
    assert_eq!(count, 12);
}

#[tokio::test]
async fn reply_custody_declared_missing_fixtures_fail_by_case_name() {
    let mut subject = FakeSubject::new(Defects::default());
    subject.capabilities.extend([
        Capability::ReplyCustody,
        Capability::ReplyCustodyPure,
        Capability::ReplyCustodyHeld,
        Capability::ReplyCustodyRefusal,
        Capability::ReplyCustodyCatalogChange,
    ]);
    let report = run(&subject).await;
    for spec in CASES
        .iter()
        .filter(|spec| spec.name.starts_with("reply_custody_"))
    {
        let reason = failed(&report, spec.name);
        assert!(
            reason.contains("no reply-custody lifecycle fixture supplied"),
            "{}: {reason}",
            spec.name
        );
    }
}

#[tokio::test]
async fn session_notices_live_token_enables_describe_case() {
    let subject = FakeSubject::new(Defects {
        session_notices_token: Some("session-notices/v1"),
        ..Defects::default()
    });
    assert!(!subject.capabilities.contains(&Capability::SessionNotices));
    assert_passed(&run(&subject).await, "session_notices_describe");
}

#[tokio::test]
async fn session_notices_malformed_capabilities_fail_the_named_case() {
    let report = run(&FakeSubject::new(Defects {
        session_notices_token: Some("session-notices/v1"),
        malformed_notice_capabilities: true,
        ..Defects::default()
    }))
    .await;
    assert!(failed(&report, "session_notices_describe").contains("Undecodable"));
}

#[tokio::test]
async fn session_notices_unknown_or_absent_token_is_not_applicable() {
    for token in [None, Some("session-notices/future")] {
        let report = run(&FakeSubject::new(Defects {
            session_notices_token: token,
            ..Defects::default()
        }))
        .await;
        assert!(matches!(
            report.outcome("session_notices_describe"),
            Some(CaseOutcome::Inapplicable { .. })
        ));
    }
}
